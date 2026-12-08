use std::time::Instant;

use chrono::Local;
use tracing::warn;

use crate::config::Config;
use crate::logging::{AuditEntry, RegisterChange, append_audit};
use crate::modbus::ModbusError;

use super::client::HuaweiClient;
use super::codec::{encode_i32_words, encode_percent_tenths};
use super::model::{CommandOutcome, ExportState};
use super::registers;
use super::snapshot::read_export_state;

#[derive(Debug, Clone, PartialEq)]
pub enum ExportCommand {
    SetWatts(u32),
    SetPercent(f64),
    Zero,
    Unlimited,
}

impl ExportCommand {
    pub fn label(&self) -> String {
        match self {
            Self::SetWatts(watts) => format!("Limitar exportación a {watts} W"),
            Self::SetPercent(percent) => format!("Limitar exportación a {percent:.1} %"),
            Self::Zero => "Exportación cero".to_string(),
            Self::Unlimited => "Quitar límite de exportación".to_string(),
        }
    }

    pub fn effect(&self) -> String {
        match self {
            Self::SetWatts(watts) => {
                format!("El inversor no verterá más de {watts} W a la red.")
            }
            Self::SetPercent(percent) => {
                format!("El inversor limitará la exportación al {percent:.1} % de su potencia.")
            }
            Self::Zero => {
                "No se exportará energía a la red; la producción se limitará al consumo instantáneo."
                    .to_string()
            }
            Self::Unlimited => {
                "Se elimina el límite de exportación; el inversor podrá verter toda la producción disponible."
                    .to_string()
            }
        }
    }

    /// Comandos que pueden cambiar de forma importante el comportamiento de
    /// la instalación y exigen escribir "ENVIAR".
    pub fn requires_typed_confirmation(&self) -> bool {
        matches!(self, Self::Zero | Self::Unlimited)
    }

    pub fn register_plan(&self) -> String {
        match self {
            Self::SetWatts(watts) => format!(
                "47416 = {watts} (2 registros), 47415 = {}",
                registers::MODE_LIMIT_W
            ),
            Self::SetPercent(percent) => format!(
                "47418 = {:.0} (décimas de %), 47415 = {}",
                percent * 10.0,
                registers::MODE_LIMIT_PCT
            ),
            Self::Zero => format!(
                "47415 = {}, 47416 = 0, 47418 = 0",
                registers::MODE_ZERO_EXPORT
            ),
            Self::Unlimited => format!(
                "47415 = {}, 47416 = 0, 47418 = 0",
                registers::MODE_UNLIMITED
            ),
        }
    }

    pub fn validate(&self, pmax_w: u32, margin: f64) -> Result<(), String> {
        match self {
            Self::SetWatts(watts) => {
                if *watts < registers::MIN_EXPORT_WATTS {
                    return Err(format!(
                        "la potencia debe ser al menos {} W",
                        registers::MIN_EXPORT_WATTS
                    ));
                }
                let maximum = ((pmax_w.max(1) as f64) * margin).floor() as u32;
                if *watts > maximum {
                    return Err(format!(
                        "la potencia solicitada ({watts} W) supera el máximo seguro \
                         del inversor ({maximum} W, P_MAX {pmax_w} W)"
                    ));
                }
                Ok(())
            }
            Self::SetPercent(percent) => {
                if !(registers::MIN_EXPORT_PERCENT..=registers::MAX_EXPORT_PERCENT)
                    .contains(percent)
                {
                    return Err(format!(
                        "el porcentaje debe estar entre {:.1} y {:.1}",
                        registers::MIN_EXPORT_PERCENT,
                        registers::MAX_EXPORT_PERCENT
                    ));
                }
                Ok(())
            }
            Self::Zero | Self::Unlimited => Ok(()),
        }
    }

    fn writes(&self) -> Vec<(u16, Vec<u16>)> {
        match self {
            Self::SetWatts(watts) => vec![
                (
                    registers::ADDR_EXPORT_LIMIT_W,
                    encode_i32_words(*watts as i32).to_vec(),
                ),
                (registers::ADDR_EXPORT_MODE, vec![registers::MODE_LIMIT_W]),
            ],
            Self::SetPercent(percent) => vec![
                (
                    registers::ADDR_EXPORT_LIMIT_PCT,
                    vec![encode_percent_tenths(*percent)],
                ),
                (registers::ADDR_EXPORT_MODE, vec![registers::MODE_LIMIT_PCT]),
            ],
            Self::Zero => vec![
                (
                    registers::ADDR_EXPORT_MODE,
                    vec![registers::MODE_ZERO_EXPORT],
                ),
                (registers::ADDR_EXPORT_LIMIT_W, vec![0, 0]),
                (registers::ADDR_EXPORT_LIMIT_PCT, vec![0]),
            ],
            Self::Unlimited => vec![
                (registers::ADDR_EXPORT_MODE, vec![registers::MODE_UNLIMITED]),
                (registers::ADDR_EXPORT_LIMIT_W, vec![0, 0]),
                (registers::ADDR_EXPORT_LIMIT_PCT, vec![0]),
            ],
        }
    }

    fn expected_after(&self, before: &ExportState) -> ExportState {
        match self {
            Self::SetWatts(watts) => ExportState {
                mode: registers::MODE_LIMIT_W,
                limit_w: *watts as i32,
                limit_pct: before.limit_pct,
            },
            Self::SetPercent(percent) => ExportState {
                mode: registers::MODE_LIMIT_PCT,
                limit_w: before.limit_w,
                limit_pct: *percent,
            },
            Self::Zero => ExportState {
                mode: registers::MODE_ZERO_EXPORT,
                limit_w: 0,
                limit_pct: 0.0,
            },
            Self::Unlimited => ExportState {
                mode: registers::MODE_UNLIMITED,
                limit_w: 0,
                limit_pct: 0.0,
            },
        }
    }
}

/// Ejecuta un comando de exportación con validación, escritura, verificación,
/// rollback y auditoría.
pub async fn execute_export<F>(
    client: &mut HuaweiClient,
    config: &Config,
    command: ExportCommand,
    mut progress: F,
) -> CommandOutcome
where
    F: FnMut(&str),
{
    let started = Instant::now();
    let label = command.label();

    if config.control.read_only {
        return finish_failure(
            config,
            &label,
            None,
            "La aplicación está en modo solo lectura.",
            "control.read_only = true",
            started,
        );
    }

    if !client.is_connected() {
        return finish_failure(
            config,
            &label,
            None,
            "No hay conexión con el inversor.",
            "conexión Modbus no disponible",
            started,
        );
    }

    progress("Iniciando sesión de instalador…");
    if let Err(error) = client.ensure_login().await {
        return finish_failure(
            config,
            &label,
            None,
            "No se pudo iniciar sesión como instalador.",
            &error.to_string(),
            started,
        );
    }

    progress("Leyendo estado actual del control de exportación…");
    let before = match read_export_state(client).await {
        Ok(state) => state,
        Err(error) => {
            return finish_failure(
                config,
                &label,
                None,
                "No se pudo leer el estado actual.",
                &error.to_string(),
                started,
            );
        }
    };

    let pmax = client
        .device_info()
        .map(|info| info.pmax_or_default())
        .unwrap_or(100_000);
    if let Err(message) = command.validate(pmax, config.control.max_power_margin) {
        return finish_failure(
            config,
            &label,
            Some(before),
            "El comando no pasó la validación de seguridad.",
            &message,
            started,
        );
    }

    let expected = command.expected_after(&before);
    progress("Escribiendo registros del control de exportación…");

    let mut write_error: Option<String> = None;
    for (address, values) in command.writes() {
        if let Err(error) = client.write_registers(address, &values).await {
            write_error = Some(format!("fallo al escribir el registro {address}: {error}"));
            break;
        }
    }

    if let Some(error) = write_error {
        progress("Restaurando el estado anterior…");
        let rollback = restore(client, &before).await;
        let mut message = error;
        if let Err(rollback_error) = rollback {
            message.push_str(&format!(
                " Además, el rollback falló: {rollback_error}. Revisa el inversor."
            ));
        }
        let after = read_export_state(client).await.ok();
        return finish_failure_with_states(
            config,
            &label,
            Some(before),
            after,
            "La escritura falló y se intentó restaurar el estado anterior.",
            &message,
            started,
        );
    }

    progress("Verificando los valores leídos de vuelta…");
    let after = match read_export_state(client).await {
        Ok(state) => state,
        Err(error) => {
            return finish_failure_with_states(
                config,
                &label,
                Some(before.clone()),
                None,
                "La escritura se envió, pero no se pudo verificar.",
                &error.to_string(),
                started,
            );
        }
    };

    if !matches_expected(&after, &expected) {
        progress("La verificación falló; restaurando el estado anterior…");
        let rollback_error = restore(client, &before).await.err();
        let mut message = format!(
            "El inversor no quedó en el estado solicitado. Esperado: {}. Leído: {}.",
            expected.summary(),
            after.summary()
        );
        if let Some(error) = rollback_error {
            message.push_str(&format!(
                " El rollback también falló: {error}. Revisa el inversor."
            ));
        }
        return finish_failure_with_states(
            config,
            &label,
            Some(before),
            Some(after),
            "La verificación del comando falló.",
            &message,
            started,
        );
    }

    progress("Comando verificado correctamente.");
    let outcome = CommandOutcome {
        at: Local::now(),
        success: true,
        label,
        before: Some(before.clone()),
        after: Some(after.clone()),
        message: format!("Comando aplicado y verificado: {}", after.summary()),
        error: None,
        duration_ms: started.elapsed().as_millis(),
        registers: changes(&before, &after, &command),
    };
    audit(config, &outcome);
    outcome
}

async fn restore(client: &mut HuaweiClient, before: &ExportState) -> Result<(), ModbusError> {
    client
        .write_registers(
            registers::ADDR_EXPORT_LIMIT_W,
            &encode_i32_words(before.limit_w),
        )
        .await?;
    client
        .write_single_register(
            registers::ADDR_EXPORT_LIMIT_PCT,
            encode_percent_tenths(before.limit_pct),
        )
        .await?;
    client
        .write_single_register(registers::ADDR_EXPORT_MODE, before.mode)
        .await?;
    Ok(())
}

fn matches_expected(actual: &ExportState, expected: &ExportState) -> bool {
    if actual.mode != expected.mode {
        return false;
    }
    match expected.mode {
        registers::MODE_LIMIT_W => actual.limit_w == expected.limit_w,
        registers::MODE_LIMIT_PCT => (actual.limit_pct - expected.limit_pct).abs() < 0.05,
        registers::MODE_ZERO_EXPORT | registers::MODE_UNLIMITED => true,
        _ => true,
    }
}

fn changes(before: &ExportState, after: &ExportState, command: &ExportCommand) -> Vec<String> {
    let mut changes = vec![
        format!("47415: {} → {}", before.mode, after.mode),
        format!("47416: {} → {} W", before.limit_w, after.limit_w),
        format!("47418: {:.1} → {:.1} %", before.limit_pct, after.limit_pct),
    ];
    changes.push(format!("plan: {}", command.register_plan()));
    changes
}

fn finish_failure(
    config: &Config,
    label: &str,
    before: Option<ExportState>,
    message: &str,
    error: &str,
    started: Instant,
) -> CommandOutcome {
    finish_failure_with_states(config, label, before, None, message, error, started)
}

fn finish_failure_with_states(
    config: &Config,
    label: &str,
    before: Option<ExportState>,
    after: Option<ExportState>,
    message: &str,
    error: &str,
    started: Instant,
) -> CommandOutcome {
    warn!("{message}: {error}");
    let outcome = CommandOutcome {
        at: Local::now(),
        success: false,
        label: label.to_string(),
        before,
        after,
        message: message.to_string(),
        error: Some(error.to_string()),
        duration_ms: started.elapsed().as_millis(),
        registers: Vec::new(),
    };
    audit(config, &outcome);
    outcome
}

fn audit(config: &Config, outcome: &CommandOutcome) {
    if !config.logging.audit {
        return;
    }
    let changes = match (&outcome.before, &outcome.after) {
        (Some(before), Some(after)) => vec![
            RegisterChange {
                address: registers::ADDR_EXPORT_MODE,
                before: before.mode.to_string(),
                after: after.mode.to_string(),
            },
            RegisterChange {
                address: registers::ADDR_EXPORT_LIMIT_W,
                before: before.limit_w.to_string(),
                after: after.limit_w.to_string(),
            },
            RegisterChange {
                address: registers::ADDR_EXPORT_LIMIT_PCT,
                before: format!("{:.1}", before.limit_pct),
                after: format!("{:.1}", after.limit_pct),
            },
        ],
        _ => Vec::new(),
    };
    let entry = AuditEntry {
        at: outcome.at.to_rfc3339(),
        action: outcome.label.clone(),
        result: if outcome.success { "ok" } else { "error" }.to_string(),
        registers: changes,
        message: Some(match (&outcome.message, &outcome.error) {
            (message, Some(error)) => format!("{message} {error}"),
            (message, None) => message.clone(),
        }),
    };
    if let Err(error) = config.log_dir().and_then(|dir| append_audit(&dir, &entry)) {
        warn!("no se pudo escribir la auditoría: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_watts_against_pmax() {
        let over = ExportCommand::SetWatts(5_000);
        assert!(over.validate(5_000, 0.98).is_err());
        let ok = ExportCommand::SetWatts(4_000);
        assert!(ok.validate(5_000, 0.98).is_ok());
    }

    #[test]
    fn validates_percent_range() {
        assert!(ExportCommand::SetPercent(0.0).validate(5_000, 1.0).is_err());
        assert!(ExportCommand::SetPercent(50.0).validate(5_000, 1.0).is_ok());
        assert!(
            ExportCommand::SetPercent(101.0)
                .validate(5_000, 1.0)
                .is_err()
        );
    }

    #[test]
    fn high_impact_commands_require_typed_confirmation() {
        assert!(ExportCommand::Zero.requires_typed_confirmation());
        assert!(ExportCommand::Unlimited.requires_typed_confirmation());
        assert!(!ExportCommand::SetWatts(1000).requires_typed_confirmation());
    }
}
