use super::codec::{
    decode_percent_tenths, i16_at, i32_at, scaled_i16, scaled_u16, string_at, u16_at, u32_at,
};
use super::model::{DeviceInfo, ExportState, LiveData, PowerMeter, PvString};
use super::registers;

pub fn apply_info(info: &mut DeviceInfo, words: &[u16]) {
    info.model = string_at(words, 0, 15).unwrap_or_default();
    info.serial = string_at(words, 15, 10).unwrap_or_default();
    info.pn = string_at(words, 25, 10).unwrap_or_default();
    info.firmware = string_at(words, 35, 15).unwrap_or_default();
}

pub fn apply_specs(info: &mut DeviceInfo, words: &[u16]) {
    info.model_id = u16_at(words, 0);
    info.nb_pv_strings = u16_at(words, 1);
    info.nb_mpp_tracks = u16_at(words, 2);
    info.rated_power_w = u32_at(words, 3);
    info.pmax_w = u32_at(words, 5);
    info.smax_va = u32_at(words, 7);
}

pub fn apply_state(live: &mut LiveData, words: &[u16]) {
    live.state_words[0] = u16_at(words, 0).unwrap_or(0);
    live.state_words[1] = u16_at(words, 2).unwrap_or(0);
    if let Some(state3) = u32_at(words, 3) {
        live.state_words[2] = (state3 >> 16) as u16;
        live.state_words[3] = state3 as u16;
    }
    live.alarm_words[0] = u16_at(words, 8).unwrap_or(0);
    live.alarm_words[1] = u16_at(words, 9).unwrap_or(0);
    live.alarm_words[2] = u16_at(words, 10).unwrap_or(0);
}

pub fn apply_fast(live: &mut LiveData, words: &[u16]) {
    live.input_power_w = i32_at(words, 0);
    live.line_voltage_ab_v = scaled_u16(words, 2, 10.0);
    live.line_voltage_bc_v = scaled_u16(words, 3, 10.0);
    live.line_voltage_ca_v = scaled_u16(words, 4, 10.0);
    live.phase_voltage_a_v = scaled_u16(words, 5, 10.0);
    live.phase_voltage_b_v = scaled_u16(words, 6, 10.0);
    live.phase_voltage_c_v = scaled_u16(words, 7, 10.0);
    live.phase_current_a_a = i32_at(words, 8).map(|value| value as f64 / 1000.0);
    live.phase_current_b_a = i32_at(words, 10).map(|value| value as f64 / 1000.0);
    live.phase_current_c_a = i32_at(words, 12).map(|value| value as f64 / 1000.0);
    live.day_peak_power_w = i32_at(words, 14);
    live.active_power_w = i32_at(words, 16);
    live.reactive_power_var = i32_at(words, 18);
    live.power_factor = scaled_i16(words, 20, 1000.0);
    live.grid_frequency_hz = scaled_u16(words, 21, 100.0);
    live.efficiency_pct = scaled_u16(words, 22, 100.0);
    live.internal_temp_c = scaled_i16(words, 23, 10.0);
    live.insulation_mohm = scaled_u16(words, 24, 1000.0);
    live.device_status = u16_at(words, 25);
    live.fault_code = u16_at(words, 26);
}

pub fn apply_energy(live: &mut LiveData, words: &[u16]) {
    live.energy_total_kwh = u32_at(words, 0).map(|value| value as f64 / 100.0);
    live.energy_daily_kwh = u32_at(words, 8).map(|value| value as f64 / 100.0);
    live.energy_monthly_kwh = u32_at(words, 10).map(|value| value as f64 / 100.0);
    live.energy_yearly_kwh = u32_at(words, 12).map(|value| value as f64 / 100.0);
}

pub fn decode_power_meter(words: &[u16]) -> PowerMeter {
    PowerMeter {
        status: u16_at(words, 0),
        phase_voltage_v: [
            i32_at(words, 1).map(|value| value as f64 / 10.0),
            i32_at(words, 3).map(|value| value as f64 / 10.0),
            i32_at(words, 5).map(|value| value as f64 / 10.0),
        ],
        phase_current_a: [
            i32_at(words, 7).map(|value| value as f64 / 100.0),
            i32_at(words, 9).map(|value| value as f64 / 100.0),
            i32_at(words, 11).map(|value| value as f64 / 100.0),
        ],
        active_power_w: i32_at(words, 13),
        reactive_power_var: i32_at(words, 15),
        power_factor: scaled_i16(words, 17, 1000.0),
        grid_frequency_hz: scaled_i16(words, 18, 100.0),
        energy_exported_kwh: i32_at(words, 19).map(|value| value as f64 / 100.0),
        energy_imported_kwh: i32_at(words, 21).map(|value| value as f64 / 100.0),
        phase_active_power_w: [i32_at(words, 32), i32_at(words, 34), i32_at(words, 36)],
    }
}

pub fn decode_pv(words: &[u16], nb_strings: Option<u16>) -> Vec<PvString> {
    let max = nb_strings.unwrap_or(24).min(24) as usize;
    let mut strings = Vec::new();
    for index in 0..max {
        let base = index * 2;
        let voltage = i16_at(words, base).map(|value| value as f64 / 10.0);
        let current = i16_at(words, base + 1).map(|value| value as f64 / 100.0);
        let power = match (voltage, current) {
            (Some(v), Some(c)) => Some(v * c),
            _ => None,
        };
        if voltage.unwrap_or(0.0) > 0.0 || current.unwrap_or(0.0) > 0.0 {
            strings.push(PvString {
                index: (index + 1) as u8,
                voltage_v: voltage,
                current_a: current,
                power_w: power,
            });
        }
    }
    strings
}

pub fn decode_export(words: &[u16]) -> ExportState {
    ExportState {
        mode: u16_at(words, 0).unwrap_or(0),
        limit_w: i32_at(words, 1).unwrap_or(0),
        limit_pct: u16_at(words, 3).map(decode_percent_tenths).unwrap_or(0.0),
    }
}

pub fn export_mode_name(mode: u16) -> &'static str {
    match mode {
        registers::MODE_UNLIMITED => "Sin límite",
        registers::MODE_ZERO_EXPORT => "Exportación cero",
        registers::MODE_LIMIT_W => "Límite por potencia",
        registers::MODE_LIMIT_PCT => "Límite por porcentaje",
        1 => "Programación DI",
        _ => "Modo desconocido",
    }
}

pub fn device_status_name(code: u16) -> &'static str {
    match code {
        0x0000 => "Standby: inicializando",
        0x0001 => "Standby: midiendo aislamiento",
        0x0002 => "Standby: detectando irradiancia",
        0x0003 => "Standby: detectando red",
        0x0100 => "Arrancando",
        0x0200 => "En red",
        0x0201 => "En red: potencia limitada",
        0x0202 => "En red: autoderating",
        0x0203 => "Modo isla: funcionando",
        0x0300 => "Apagado: fallo",
        0x0301 => "Apagado: comando",
        0x0302 => "Apagado: protección de tensión",
        0x0303 => "Apagado: comunicación perdida",
        0x0304 => "Apagado: potencia limitada",
        0x0305 => "Apagado: arranque manual necesario",
        0x0306 => "Apagado: interruptores DC abiertos",
        0x0307 => "Apagado: corte rápido",
        0x0308 => "Apagado: entrada sin potencia",
        0x030C => "Apagado: fin de descarga ESS",
        0x0401 => "Programación de red: curva cosphi-P",
        0x0402 => "Programación de red: curva Q-U",
        0x0403 => "Programación de red: curva PF-U",
        0x0404 => "Programación de red: contacto seco",
        0x0405 => "Programación de red: curva Q-P",
        0x0500 => "Listo para inspección",
        0x0501 => "En inspección",
        0x0600 => "Inspeccionando",
        0x0700 => "Autochequeo AFCI",
        0x0800 => "Escaneo I-V",
        0x0900 => "Detección de entrada DC",
        0x0A00 => "Funcionando: carga en isla",
        0xA000 => "Standby: sin irradiancia",
        _ => "Estado desconocido",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_export_state() {
        let words = [6, 0, 3000, 500];
        let state = decode_export(&words);
        assert_eq!(state.mode, 6);
        assert_eq!(state.limit_w, 3000);
        assert_eq!(state.limit_pct, 50.0);
        assert_eq!(state.mode_name(), "Límite por potencia");
    }

    #[test]
    fn decodes_pv_strings() {
        let mut words = vec![0u16; 48];
        words[0] = 5000; // 500.0 V
        words[1] = 1200; // 12.00 A
        let strings = decode_pv(&words, Some(2));
        assert_eq!(strings.len(), 1);
        assert_eq!(strings[0].voltage_v, Some(500.0));
        assert_eq!(strings[0].current_a, Some(12.0));
        assert_eq!(strings[0].power_w, Some(6000.0));
    }

    #[test]
    fn decodes_power_meter_import_export_and_phase_values() {
        let mut words = vec![0u16; 38];
        words[0] = 1;
        words[1..3].copy_from_slice(&crate::huawei::codec::encode_i32_words(2300));
        words[7..9].copy_from_slice(&crate::huawei::codec::encode_i32_words(1234));
        words[13..15].copy_from_slice(&crate::huawei::codec::encode_i32_words(-1200));
        words[17] = 980;
        words[18] = 5000;
        words[19..21].copy_from_slice(&crate::huawei::codec::encode_i32_words(123456));
        words[21..23].copy_from_slice(&crate::huawei::codec::encode_i32_words(234567));
        words[32..34].copy_from_slice(&crate::huawei::codec::encode_i32_words(-400));

        let meter = decode_power_meter(&words);
        assert_eq!(meter.status, Some(1));
        assert_eq!(meter.phase_voltage_v[0], Some(230.0));
        assert_eq!(meter.phase_current_a[0], Some(12.34));
        assert_eq!(meter.active_power_w, Some(-1200));
        assert_eq!(meter.power_factor, Some(0.98));
        assert_eq!(meter.grid_frequency_hz, Some(50.0));
        assert_eq!(meter.energy_exported_kwh, Some(1234.56));
        assert_eq!(meter.energy_imported_kwh, Some(2345.67));
        assert_eq!(meter.phase_active_power_w[0], Some(-400));
    }

    #[test]
    fn decodes_status() {
        assert_eq!(device_status_name(0x0200), "En red");
    }

    #[test]
    fn decodes_specs_including_mpp_tracks() {
        let mut words = vec![0u16; 17];
        words[0] = 0x0101;
        words[1] = 2;
        words[2] = 2;
        words[3..5].copy_from_slice(&crate::huawei::codec::encode_u32_words(5_000));
        words[5..7].copy_from_slice(&crate::huawei::codec::encode_u32_words(5_500));
        words[7..9].copy_from_slice(&crate::huawei::codec::encode_u32_words(6_000));

        let mut info = DeviceInfo::default();
        apply_specs(&mut info, &words);
        assert_eq!(info.nb_pv_strings, Some(2));
        assert_eq!(info.nb_mpp_tracks, Some(2));
        assert_eq!(info.rated_power_w, Some(5_000));
        assert_eq!(info.pmax_w, Some(5_500));
        assert_eq!(info.smax_va, Some(6_000));
    }

    #[test]
    fn decodes_day_peak_power() {
        let mut words = vec![0u16; 27];
        words[14..16].copy_from_slice(&crate::huawei::codec::encode_i32_words(4_321));
        let mut live = LiveData::default();
        apply_fast(&mut live, &words);
        assert_eq!(live.day_peak_power_w, Some(4_321));
    }

    #[test]
    fn decodes_yearly_energy_from_full_14_register_block() {
        let mut words = vec![0u16; registers::ENERGY_BATCH.1 as usize];
        words[0..2].copy_from_slice(&crate::huawei::codec::encode_u32_words(123_456));
        words[8..10].copy_from_slice(&crate::huawei::codec::encode_u32_words(2_345));
        words[10..12].copy_from_slice(&crate::huawei::codec::encode_u32_words(56_789));
        words[12..14].copy_from_slice(&crate::huawei::codec::encode_u32_words(345_678));

        let mut live = LiveData::default();
        apply_energy(&mut live, &words);
        assert_eq!(live.energy_total_kwh, Some(1234.56));
        assert_eq!(live.energy_daily_kwh, Some(23.45));
        assert_eq!(live.energy_monthly_kwh, Some(567.89));
        assert_eq!(live.energy_yearly_kwh, Some(3456.78));
    }
}
