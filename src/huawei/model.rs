use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub model: String,
    pub serial: String,
    pub pn: String,
    pub firmware: String,
    pub model_id: Option<u16>,
    pub nb_pv_strings: Option<u16>,
    pub nb_mpp_tracks: Option<u16>,
    pub rated_power_w: Option<u32>,
    pub pmax_w: Option<u32>,
    pub smax_va: Option<u32>,
}

impl DeviceInfo {
    pub fn display_name(&self) -> &str {
        if self.model.trim().is_empty() {
            "SUN2000"
        } else {
            self.model.trim()
        }
    }

    pub fn pmax_or_default(&self) -> u32 {
        self.pmax_w.unwrap_or(100_000).max(1)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PvString {
    pub index: u8,
    pub voltage_v: Option<f64>,
    pub current_a: Option<f64>,
    pub power_w: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PowerMeter {
    pub status: Option<u16>,
    pub phase_voltage_v: [Option<f64>; 3],
    pub phase_current_a: [Option<f64>; 3],
    /// Positive values export to the grid; negative values import from it.
    pub active_power_w: Option<i32>,
    pub reactive_power_var: Option<i32>,
    pub power_factor: Option<f64>,
    pub grid_frequency_hz: Option<f64>,
    pub energy_exported_kwh: Option<f64>,
    pub energy_imported_kwh: Option<f64>,
    pub phase_active_power_w: [Option<i32>; 3],
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveData {
    pub input_power_w: Option<i32>,
    pub active_power_w: Option<i32>,
    pub day_peak_power_w: Option<i32>,
    pub reactive_power_var: Option<i32>,
    pub power_factor: Option<f64>,
    pub grid_frequency_hz: Option<f64>,
    pub efficiency_pct: Option<f64>,
    pub internal_temp_c: Option<f64>,
    pub insulation_mohm: Option<f64>,

    pub line_voltage_ab_v: Option<f64>,
    pub line_voltage_bc_v: Option<f64>,
    pub line_voltage_ca_v: Option<f64>,
    pub phase_voltage_a_v: Option<f64>,
    pub phase_voltage_b_v: Option<f64>,
    pub phase_voltage_c_v: Option<f64>,
    pub phase_current_a_a: Option<f64>,
    pub phase_current_b_a: Option<f64>,
    pub phase_current_c_a: Option<f64>,

    pub device_status: Option<u16>,
    pub fault_code: Option<u16>,
    pub state_words: [u16; 4],
    pub alarm_words: [u16; 3],

    pub pv: Vec<PvString>,

    pub energy_total_kwh: Option<f64>,
    pub energy_daily_kwh: Option<f64>,
    pub energy_monthly_kwh: Option<f64>,
    pub energy_yearly_kwh: Option<f64>,
}

impl LiveData {
    pub fn status_name(&self) -> &'static str {
        self.device_status
            .map(crate::huawei::decode::device_status_name)
            .unwrap_or("Desconocido")
    }

    pub fn has_alarms(&self) -> bool {
        self.alarm_words.iter().any(|word| *word != 0)
    }

    pub fn alarm_hex(&self) -> String {
        format!(
            "0x{:04X} 0x{:04X} 0x{:04X}",
            self.alarm_words[0], self.alarm_words[1], self.alarm_words[2]
        )
    }

    pub fn input_power_kw(&self) -> Option<f64> {
        self.input_power_w.map(|value| value as f64 / 1000.0)
    }

    pub fn active_power_kw(&self) -> Option<f64> {
        self.active_power_w.map(|value| value as f64 / 1000.0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExportState {
    pub mode: u16,
    pub limit_w: i32,
    pub limit_pct: f64,
}

impl ExportState {
    pub fn mode_name(&self) -> &'static str {
        match self.mode {
            0 => "Sin límite",
            1 => "Programación DI",
            5 => "Exportación cero",
            6 => "Límite por potencia",
            7 => "Límite por porcentaje",
            _ => "Modo desconocido",
        }
    }

    pub fn summary(&self) -> String {
        match self.mode {
            0 => "Sin límite de exportación".to_string(),
            5 => "Exportación cero".to_string(),
            6 => format!("Máximo {} W a la red", self.limit_w),
            7 => format!("Máximo {:.1} % de potencia", self.limit_pct),
            _ => format!(
                "Modo {} ({} W, {:.1} %)",
                self.mode, self.limit_w, self.limit_pct
            ),
        }
    }

    pub fn is_zero(&self) -> bool {
        self.mode == 5
    }

    pub fn is_limited(&self) -> bool {
        matches!(self.mode, 5..=7)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub at: DateTime<Local>,
    pub info: DeviceInfo,
    pub live: LiveData,
    pub meter: Option<PowerMeter>,
    pub export: Option<ExportState>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            at: Local::now(),
            info: DeviceInfo::default(),
            live: LiveData::default(),
            meter: None,
            export: None,
        }
    }
}

impl Snapshot {
    /// Potencia neta en el punto de red en vatios, si el medidor está operativo.
    ///
    /// Positiva = exportación, negativa = importación.
    pub fn net_meter_power_w(&self) -> Option<i32> {
        self.meter
            .as_ref()
            .filter(|meter| meter.status != Some(0))
            .and_then(|meter| meter.active_power_w)
    }

    /// Potencia consumida por la vivienda en vatios.
    ///
    /// El inversor no expone un registro de consumo doméstico: se calcula con
    /// el balance entre la producción AC y la potencia neta del medidor
    /// (`AC - red`, con red positiva al exportar). Sin medidor se estima usando
    /// solo la producción AC.
    pub fn house_power_w(&self) -> Option<f64> {
        let ac_w = self.live.active_power_w? as f64;
        Some(match self.net_meter_power_w() {
            Some(meter_w) => (ac_w - meter_w as f64).max(0.0),
            None => ac_w.max(0.0),
        })
    }
}

#[derive(Debug, Clone)]
pub struct CommandOutcome {
    pub at: DateTime<Local>,
    pub success: bool,
    pub label: String,
    pub before: Option<ExportState>,
    pub after: Option<ExportState>,
    pub message: String,
    pub error: Option<String>,
    pub duration_ms: u128,
    pub registers: Vec<String>,
}

impl CommandOutcome {
    pub fn failure(
        label: impl Into<String>,
        message: impl Into<String>,
        error: impl Into<String>,
    ) -> Self {
        Self {
            at: Local::now(),
            success: false,
            label: label.into(),
            before: None,
            after: None,
            message: message.into(),
            error: Some(error.into()),
            duration_ms: 0,
            registers: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LiveData, PowerMeter, Snapshot};

    fn snapshot(ac_w: i32, meter_w: Option<i32>) -> Snapshot {
        Snapshot {
            live: LiveData {
                active_power_w: Some(ac_w),
                ..LiveData::default()
            },
            meter: meter_w.map(|power| PowerMeter {
                status: Some(1),
                active_power_w: Some(power),
                ..PowerMeter::default()
            }),
            ..Snapshot::default()
        }
    }

    #[test]
    fn house_power_subtracts_export_from_ac() {
        // 3 kW de producción y 2 kW exportados => 1 kW en casa.
        assert_eq!(snapshot(3_000, Some(2_000)).house_power_w(), Some(1_000.0));
    }

    #[test]
    fn house_power_adds_import_to_ac() {
        // 3 kW de producción y 2 kW importados => 5 kW en casa.
        assert_eq!(snapshot(3_000, Some(-2_000)).house_power_w(), Some(5_000.0));
    }

    #[test]
    fn house_power_falls_back_to_ac_without_meter() {
        assert_eq!(snapshot(2_500, None).house_power_w(), Some(2_500.0));
    }

    #[test]
    fn house_power_needs_ac_reading() {
        let mut data = snapshot(0, Some(-2_000));
        data.live.active_power_w = None;
        assert_eq!(data.house_power_w(), None);
    }
}
