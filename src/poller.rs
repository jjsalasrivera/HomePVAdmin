//! Actor de conexión: es el único propietario del cliente Modbus.
//!
//! La TUI nunca bloquea la conexión. Envía comandos por un canal y recibe
//! eventos por otro. El actor sondea el inversor, mantiene el heartbeat de
//! instalador y ejecuta los comandos de escritura de forma serializada.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::{Instant, interval};
use tracing::{debug, warn};

use crate::config::Config;
use crate::huawei::commands::execute_export;
use crate::huawei::snapshot::read_full;
use crate::huawei::{DeviceInfo, ExportCommand, HuaweiClient};
use crate::logging;

const RECONNECT_DELAY: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum AppEvent {
    Connecting,
    Connected(Box<DeviceInfo>),
    Snapshot(Box<crate::huawei::Snapshot>),
    Disconnected(String),
    LoginResult(Result<(), String>),
    CommandProgress(String),
    CommandDone(Box<crate::huawei::CommandOutcome>),
    Notice(String),
    TelemetryError(String),
}

#[derive(Debug)]
pub enum PollerCommand {
    Poll,
    Execute(ExportCommand),
    Shutdown,
}

pub async fn run(
    config: Config,
    events: mpsc::UnboundedSender<AppEvent>,
    mut commands: mpsc::Receiver<PollerCommand>,
) {
    let mut client = HuaweiClient::new(config.connection.clone(), config.credentials());
    let mut ticker = interval(Duration::from_millis(config.polling.fast_ms));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut next_attempt = Instant::now();

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if client.is_connected() {
                    poll_once(&mut client, &config, &events).await;
                } else if Instant::now() >= next_attempt {
                    let _ = events.send(AppEvent::Connecting);
                    match client.connect().await {
                        Ok(info) => {
                            let _ = events.send(AppEvent::Connected(Box::new(info)));
                            match (client.logged_in(), client.login_error()) {
                                (true, _) => { let _ = events.send(AppEvent::LoginResult(Ok(()))); }
                                (false, Some(error)) => {
                                    let _ = events.send(AppEvent::LoginResult(Err(error.to_string())));
                                }
                                (false, None) => {}
                            }
                            poll_once(&mut client, &config, &events).await;
                        }
                        Err(error) => {
                            warn!("conexión fallida: {error}");
                            let _ = events.send(AppEvent::Disconnected(error.to_string()));
                            next_attempt = Instant::now() + RECONNECT_DELAY;
                        }
                    }
                }
            }
            command = commands.recv() => {
                match command {
                    Some(PollerCommand::Poll) => {
                        if client.is_connected() {
                            poll_once(&mut client, &config, &events).await;
                        } else {
                            let _ = events.send(AppEvent::Notice(
                                "Sin conexión: esperando reintento automático".to_string(),
                            ));
                        }
                    }
                    Some(PollerCommand::Execute(export_command)) => {
                        run_command(&mut client, &config, &events, export_command).await;
                    }
                    Some(PollerCommand::Shutdown) | None => break,
                }
            }
        }
    }

    debug!("actor Modbus detenido");
}

async fn run_command(
    client: &mut HuaweiClient,
    config: &Config,
    events: &mpsc::UnboundedSender<AppEvent>,
    command: ExportCommand,
) {
    if !client.is_connected() {
        let _ = events.send(AppEvent::CommandProgress(
            "Reconectando antes de enviar el comando…".to_string(),
        ));
        match client.connect().await {
            Ok(info) => {
                let _ = events.send(AppEvent::Connected(Box::new(info)));
            }
            Err(error) => {
                let outcome = crate::huawei::CommandOutcome::failure(
                    command.label(),
                    "No se pudo conectar con el inversor.",
                    error.to_string(),
                );
                let _ = events.send(AppEvent::CommandDone(Box::new(outcome)));
                return;
            }
        }
    }

    let outcome = execute_export(client, config, command, |message| {
        let _ = events.send(AppEvent::CommandProgress(message.to_string()));
    })
    .await;

    let connection_lost = !client.is_connected();
    let _ = events.send(AppEvent::CommandDone(Box::new(outcome)));
    if connection_lost {
        let _ = events.send(AppEvent::Disconnected(
            "la conexión se perdió durante el comando".to_string(),
        ));
    }
}

async fn poll_once(
    client: &mut HuaweiClient,
    config: &Config,
    events: &mpsc::UnboundedSender<AppEvent>,
) {
    if client.logged_in() {
        if let Err(error) = client.heartbeat_if_due().await {
            let _ = events.send(AppEvent::Notice(format!(
                "No se pudo mantener la sesión de instalador: {error}"
            )));
        }
    }

    let info = match client.device_info() {
        Some(info) => info.clone(),
        None => match client.read_device_info().await {
            Ok(info) => info,
            Err(error) => {
                handle_read_error(client, events, &error);
                return;
            }
        },
    };

    match read_full(client, info).await {
        Ok(snapshot) => {
            if config.logging.telemetry {
                if let Err(error) = config
                    .log_dir()
                    .and_then(|dir| logging::append_telemetry(&dir, &snapshot))
                {
                    let _ = events.send(AppEvent::TelemetryError(error.to_string()));
                }
            }
            let _ = events.send(AppEvent::Snapshot(Box::new(snapshot)));
        }
        Err(error) => handle_read_error(client, events, &error),
    }
}

fn handle_read_error(
    client: &mut HuaweiClient,
    events: &mpsc::UnboundedSender<AppEvent>,
    error: &crate::modbus::ModbusError,
) {
    if error.is_connection() {
        client.disconnect();
        let _ = events.send(AppEvent::Disconnected(error.to_string()));
    } else {
        let _ = events.send(AppEvent::Notice(format!("Lectura incompleta: {error}")));
    }
}
