//! Interfaz de línea de comandos.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

use crate::config::{Config, Framing};
use crate::huawei::snapshot::{read_export_state, read_full};
use crate::huawei::{ExportCommand, HuaweiClient, execute_export, registers};
use crate::logging;
use crate::modbus::ModbusError;

#[derive(Debug, Parser)]
#[command(
    name = "homepvadmin",
    version,
    about = "Monitorización y control local de Huawei SUN2000 por Modbus",
    long_about = "Aplicación de consola para monitorizar un inversor Huawei SUN2000 y, \
                  opcionalmente, limitar su exportación a la red. Las escrituras están \
                  desactivadas por defecto y siempre piden confirmación."
)]
pub struct Cli {
    /// Ruta alternativa de configuración TOML.
    #[arg(long, global = true, value_name = "RUTA")]
    pub config: Option<PathBuf>,

    /// Sobrescribe connection.host.
    #[arg(long, global = true)]
    pub host: Option<String>,

    /// Sobrescribe connection.port.
    #[arg(long, global = true)]
    pub port: Option<u16>,

    /// Sobrescribe connection.unit_id.
    #[arg(long, global = true)]
    pub unit: Option<u8>,

    /// Sobrescribe connection.framing (mbap o rtu).
    #[arg(long, global = true, value_enum)]
    pub framing: Option<Framing>,

    /// Más detalle en los logs (-v, -vv).
    #[arg(short = 'v', long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Abre la interfaz de terminal.
    Tui {
        /// Arranca con el modo escritura activado (sigue exigiendo confirmación).
        #[arg(long)]
        write: bool,
    },

    /// Comprueba la conexión y prueba puertos, unit ids y framings.
    Probe,

    /// Lee el estado actual del inversor.
    Read {
        /// Muestra todos los bloques (comportamiento por defecto).
        #[arg(long)]
        all: bool,
        /// Salida JSON.
        #[arg(long)]
        json: bool,
        /// Vuelca los registros en crudo (hexadecimal y decimal).
        #[arg(long)]
        raw: bool,
    },

    /// Control de exportación a red.
    Control {
        #[command(subcommand)]
        action: ControlAction,
    },

    /// Gestión del fichero de configuración.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },

    /// Servidor Modbus simulado para desarrollo sin hardware.
    Mock {
        #[arg(long, default_value_t = crate::mock::DEFAULT_PORT)]
        port: u16,
        #[arg(long, default_value_t = 1)]
        unit: u8,
        /// Framing del servidor: mbap (estándar) o rtu (RTU sobre TCP).
        #[arg(long, value_enum, default_value = "mbap")]
        framing: Framing,
    },
}

#[derive(Debug, Subcommand)]
pub enum ControlAction {
    /// Muestra el estado actual del control de exportación.
    Status {
        #[arg(long)]
        json: bool,
    },

    /// Cambia el límite de exportación. Requiere confirmación explícita.
    ExportLimit {
        /// Límite en vatios.
        #[arg(long)]
        watts: Option<u32>,
        /// Límite en porcentaje de la potencia nominal.
        #[arg(long)]
        percent: Option<f64>,
        /// Prohíbe exportar a la red.
        #[arg(long)]
        zero: bool,
        /// Elimina el límite de exportación.
        #[arg(long)]
        unlimited: bool,
        /// Confirma sin preguntar (pensado para scripts).
        #[arg(long)]
        yes: bool,
        /// Muestra el plan y no escribe nada.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Crea una configuración por defecto.
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Muestra la configuración efectiva.
    Show,
    /// Imprime la ruta del fichero de configuración.
    Path,
}

pub async fn run(cli: Cli) -> Result<i32> {
    let Cli {
        config: config_path,
        host,
        port,
        unit,
        framing,
        verbose,
        command,
    } = cli;

    let (mut config, missing_default) = load_config(config_path.as_deref())?;
    if let Some(host) = host {
        config.connection.host = host;
    }
    if let Some(port) = port {
        config.connection.port = port;
    }
    if let Some(unit) = unit {
        config.connection.unit_id = unit;
    }
    if let Some(framing) = framing {
        config.connection.framing = framing;
    }
    config.validate()?;

    if let Command::Config { action } = &command {
        return config_command(&config, action, config_path.as_deref());
    }

    if missing_default {
        eprintln!(
            "No existe configuración en {}. Usando valores por defecto; \
             ejecuta `homepvadmin config init` y ajusta connection.host.",
            Config::default_path().display()
        );
    }

    let _guard = logging::init_logging(Some(&config.log_dir()?), verbose)?;

    match command {
        Command::Config { .. } => unreachable!("gestionado antes de inicializar logging"),
        Command::Tui { write } => {
            crate::tui::run(config, write).await?;
            Ok(0)
        }
        Command::Probe => probe(config).await,
        Command::Read { all, json, raw } => {
            let _ = all;
            read(config, json, raw).await
        }
        Command::Control { action } => control(config, action).await,
        Command::Mock {
            port,
            unit,
            framing,
        } => {
            crate::mock::serve_with_framing(port, unit, framing).await?;
            Ok(0)
        }
    }
}

fn load_config(path: Option<&Path>) -> Result<(Config, bool)> {
    match path {
        Some(path) => Ok((Config::load(path)?, false)),
        None => {
            let default = Config::default_path();
            if default.exists() {
                Ok((Config::load(&default)?, false))
            } else {
                Ok((Config::default(), true))
            }
        }
    }
}

fn config_command(config: &Config, action: &ConfigAction, path: Option<&Path>) -> Result<i32> {
    match action {
        ConfigAction::Init { force } => {
            let target = path
                .map(Path::to_path_buf)
                .unwrap_or_else(Config::init_path);
            if target.exists() && !force {
                bail!(
                    "ya existe {}; usa --force para sobrescribirla",
                    target.display()
                );
            }
            config.save(&target)?;
            println!("Configuración escrita en {}", target.display());
            println!("Ajusta connection.host y, si vas a escribir, control.read_only = false.");
            println!("La contraseña de instalador se lee de la variable INVERSOR_PASSWORD.");
            Ok(0)
        }
        ConfigAction::Show => {
            print!("{}", toml::to_string_pretty(config)?);
            Ok(0)
        }
        ConfigAction::Path => {
            println!("{}", Config::default_path().display());
            Ok(0)
        }
    }
}

async fn connect(config: &Config) -> Result<HuaweiClient> {
    let mut client = HuaweiClient::new(config.connection.clone(), config.credentials());
    eprintln!(
        "Conectando a {}:{} (unit {}, framing {})…",
        config.connection.host,
        config.connection.port,
        config.connection.unit_id,
        config.connection.framing
    );
    let info = client
        .connect()
        .await
        .map_err(|error| anyhow::anyhow!("no se pudo conectar con el inversor: {error}"))?;
    println!(
        "Conectado: {} · SN {} · firmware {}",
        info.display_name(),
        info.serial,
        if info.firmware.is_empty() {
            "—"
        } else {
            &info.firmware
        }
    );
    match &client.login_error() {
        Some(error) => println!("Sesión de instalador: {error}"),
        None if client.logged_in() => println!("Sesión de instalador: activa"),
        _ => {}
    }
    Ok(client)
}

async fn probe(mut config: Config) -> Result<i32> {
    let configured_port = config.connection.port;
    let configured_unit = config.connection.unit_id;
    // 6607 es el puerto de los firmwares nuevos (inversor con IP propia,
    // "Local O&M" o AP WiFi). 502 es el del SDongle y firmwares antiguos.
    let ports = unique_ports([configured_port, 6607, 502]);

    println!(
        "Probando {} con puertos {:?}\n",
        config.connection.host, ports
    );

    for port in ports {
        // Con 6607 el unit id habitual es 0 (inversor/AP); con 502 suele ser 1
        // (inversor tras el SDongle). 100 es el propio SDongle.
        let units = if port == 6607 {
            unique_units([configured_unit, 0, 1, 100, 2])
        } else {
            unique_units([configured_unit, 1, 0, 100, 2])
        };
        // El framing habitual depende del puerto, pero no es universal;
        // se prueban ambos para cubrir las variantes de firmware.
        let likely = if port == 6607 {
            Framing::Rtu
        } else {
            Framing::Mbap
        };
        let mut framings = vec![likely];
        if config.connection.framing != likely {
            framings.push(config.connection.framing);
        }
        let alternative = if likely == Framing::Rtu {
            Framing::Mbap
        } else {
            Framing::Rtu
        };
        if !framings.contains(&alternative) {
            framings.push(alternative);
        }
        println!("→ puerto {port} · unit ids {units:?} · framings {framings:?}");

        for framing in framings {
            for unit in units.iter().copied() {
                print!(
                    "   {}:{} unit {} framing {} … ",
                    config.connection.host, port, unit, framing
                );
                std::io::stdout().flush().ok();

                config.connection.port = port;
                config.connection.unit_id = unit;
                config.connection.framing = framing;
                config.connection.connect_timeout_ms = 4_000;
                config.connection.timeout_ms = 15_000;

                let mut client = HuaweiClient::new(config.connection.clone(), config.credentials());
                match client.connect().await {
                    Ok(info) => {
                        println!("OK");
                        println!("   Modelo:     {}", info.model);
                        println!("   Serie:      {}", info.serial);
                        println!("   PN:         {}", info.pn);
                        println!("   Firmware:   {}", info.firmware);
                        println!(
                            "   P_MAX:      {}",
                            info.pmax_w
                                .map(|value| format!("{value} W"))
                                .unwrap_or_else(|| "—".into())
                        );
                        println!(
                            "   Login:      {}",
                            match (client.logged_in(), client.login_error()) {
                                (true, _) => "correcto".to_string(),
                                (false, Some(error)) => format!("no disponible ({error})"),
                                (false, None) => "no intentado".to_string(),
                            }
                        );
                        match read_export_state(&mut client).await {
                            Ok(state) => {
                                println!("   Exportación: {}", state.summary());
                            }
                            Err(error) => {
                                println!("   Exportación: registros no disponibles ({error})");
                            }
                        }
                        println!();
                        println!("Configuración recomendada:");
                        println!("  host = \"{}\"", config.connection.host);
                        println!("  port = {port}");
                        println!("  unit_id = {unit}");
                        println!("  framing = \"{framing}\"");
                        return Ok(0);
                    }
                    Err(error) => println!("fallo: {error}"),
                }
            }
        }
    }

    diagnose_probe(&config.connection.host).await;
    Ok(1)
}

async fn diagnose_probe(host: &str) {
    let port_502 = port_open(host, 502).await;
    let port_6607 = port_open(host, 6607).await;

    println!("\nDiagnóstico de {host}:");
    println!(
        "  puerto 502  (SDongle / firmware antiguo): {}",
        if port_502 {
            "abierto"
        } else {
            "cerrado/filtrado"
        }
    );
    println!(
        "  puerto 6607 (firmware nuevo / Local O&M): {}",
        if port_6607 {
            "abierto"
        } else {
            "cerrado/filtrado"
        }
    );

    if port_502 || port_6607 {
        let puerto = if port_6607 { 6607 } else { 502 };
        println!(
            "\nEl puerto {puerto} acepta la conexión TCP, pero el inversor no ha\n\
             respondido a las peticiones Modbus. Causas habituales:\n\
             \n\
             1. Otro cliente ocupa el único canal Modbus del inversor/dongle\n\
                (el cliente comercial que acabas de usar, Home Assistant, EVCC,\n\
                la app FusionSolar…). Ciérralo por completo y reintenta.\n\
             2. El framing no es el correcto: en 6607 puede ser RTU sobre TCP o\n\
                MBAP, según el firmware. Prueba ambos framings.\n\
             3. El unit id no es el correcto: prueba 0 y 1.\n\
             4. Si es un SDongle, el modo Modbus TCP sin restricciones debe estar\n\
                activado en FusionSolar; si es el inversor, \"Local O&M\".\n\
             \n\
             Prueba manual:\n\
               homepvadmin probe --host {host} --port {puerto} --unit 0 --framing rtu\n\
               homepvadmin probe --host {host} --port {puerto} --unit 0 --framing mbap"
        );
    } else {
        println!(
            "\nNo hay ningún puerto Modbus abierto en {host}. Comprueba que la IP es\n\
             correcta, que el inversor/dongle está encendido y conectado a la red,\n\
             y que Modbus TCP o \"Local O&M\" está activado en FusionSolar."
        );
    }
}

async fn port_open(host: &str, port: u16) -> bool {
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tokio::net::TcpStream::connect((host, port)),
    )
    .await
    .map(|result| result.is_ok())
    .unwrap_or(false)
}

fn unique_ports<const N: usize>(values: [u16; N]) -> Vec<u16> {
    let mut result = Vec::new();
    for value in values {
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
}

fn unique_units<const N: usize>(values: [u8; N]) -> Vec<u8> {
    let mut result = Vec::new();
    for value in values {
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
}

async fn read(config: Config, json: bool, raw: bool) -> Result<i32> {
    let mut client = connect(&config).await?;
    let info = client.device_info().cloned().unwrap_or_default();
    let snapshot = read_full(&mut client, info)
        .await
        .map_err(|error| anyhow::anyhow!("no se pudo leer el inversor: {error}"))?;

    if json {
        println!("{}", serde_json::to_string_pretty(&snapshot)?);
        return Ok(0);
    }

    if raw {
        dump_raw(&mut client).await;
    }

    print_snapshot(&snapshot);
    Ok(0)
}

async fn dump_raw(client: &mut HuaweiClient) {
    let batches = [
        ("identidad", 30_000u16, 50u16),
        ("especificaciones", 30_070, 17),
        ("estado", 32_000, 11),
        ("strings PV", 32_016, 48),
        ("medidas", 32_064, 27),
        ("energía", 32_106, 13),
        ("medidor de red", 37_100, 38),
        ("exportación", 47_415, 4),
    ];

    println!("Registros en crudo:");
    for (label, address, count) in batches {
        match client.read_holding_registers(address, count).await {
            Ok(words) => {
                println!("  [{label}] {address}..{}", address + count - 1);
                for (index, word) in words.iter().enumerate() {
                    println!(
                        "    {}: 0x{:04X}  {}",
                        address + index as u16,
                        word,
                        *word as i16
                    );
                }
            }
            Err(error) => println!("  [{label}] no disponible: {error}"),
        }
    }
    println!();
}

fn print_snapshot(snapshot: &crate::huawei::Snapshot) {
    let info = &snapshot.info;
    let live = &snapshot.live;

    println!();
    println!("{} · SN {}", info.display_name(), info.serial);
    println!("Firmware: {}", info.firmware);
    println!("Estado:   {}", live.status_name());
    println!();
    println!("Potencia PV:      {}", fmt(live.input_power_kw(), "kW", 2));
    println!("Potencia AC:      {}", fmt(live.active_power_kw(), "kW", 2));
    println!("Frecuencia:       {}", fmt(live.grid_frequency_hz, "Hz", 2));
    println!("Temperatura:      {}", fmt(live.internal_temp_c, "°C", 1));
    println!("Eficiencia:       {}", fmt(live.efficiency_pct, "%", 2));
    println!("Energía hoy:      {}", fmt(live.energy_daily_kwh, "kWh", 2));
    println!("Energía total:    {}", fmt(live.energy_total_kwh, "kWh", 2));
    println!(
        "Alarmas:          {}",
        if live.has_alarms() {
            live.alarm_hex()
        } else {
            "ninguna".to_string()
        }
    );

    if !live.pv.is_empty() {
        println!();
        println!("Strings PV:");
        for string in &live.pv {
            println!(
                "  #{:<2} {:>8} {:>8} {:>9}",
                string.index,
                fmt(string.voltage_v, "V", 1),
                fmt(string.current_a, "A", 2),
                fmt(string.power_w.map(|value| value / 1000.0), "kW", 2),
            );
        }
    }

    match &snapshot.export {
        Some(export) => {
            println!();
            println!("Control de exportación: {}", export.mode_name());
            println!("  {}", export.summary());
            println!(
                "  registros: 47415={} 47416={} W 47418={:.1} %",
                export.mode, export.limit_w, export.limit_pct
            );
        }
        None => {
            println!();
            println!("Control de exportación: registros no disponibles en este firmware");
        }
    }

    match &snapshot.meter {
        Some(meter) => {
            let status = match meter.status {
                Some(1) => "normal",
                Some(0) => "sin conexión",
                Some(_) => "desconocido",
                None => "sin estado",
            };
            println!();
            println!("Medidor de red: {status}");
            if let Some(power) = meter.active_power_w {
                let direction = match power.cmp(&0) {
                    std::cmp::Ordering::Greater => "exportando",
                    std::cmp::Ordering::Less => "importando",
                    std::cmp::Ordering::Equal => "balance neutro",
                };
                println!("  Potencia: {} W ({direction})", power.unsigned_abs());
            }
            println!(
                "  Energía importada: {}",
                fmt(meter.energy_imported_kwh, "kWh", 2)
            );
            println!(
                "  Energía exportada: {}",
                fmt(meter.energy_exported_kwh, "kWh", 2)
            );
        }
        None => {
            println!();
            println!("Medidor de red: bloque no disponible en este firmware");
        }
    }
}

fn fmt(value: Option<f64>, unit: &str, decimals: usize) -> String {
    match value {
        Some(value) => format!("{value:.decimals$} {unit}"),
        None => format!("— {unit}"),
    }
}

async fn control(config: Config, action: ControlAction) -> Result<i32> {
    match action {
        ControlAction::Status { json } => control_status(config, json).await,
        ControlAction::ExportLimit {
            watts,
            percent,
            zero,
            unlimited,
            yes,
            dry_run,
        } => control_export(config, watts, percent, zero, unlimited, yes, dry_run).await,
    }
}

async fn control_status(config: Config, json: bool) -> Result<i32> {
    let mut client = connect(&config).await?;
    let state = read_export_state(&mut client)
        .await
        .map_err(|error| anyhow::anyhow!("no se pudo leer el control de exportación: {error}"))?;

    if json {
        println!("{}", serde_json::to_string_pretty(&state)?);
    } else {
        println!("Modo:      {} ({})", state.mode_name(), state.mode);
        println!("Resumen:   {}", state.summary());
        println!("Límite W:  {}", state.limit_w);
        println!("Límite %:  {:.1}", state.limit_pct);
    }
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
async fn control_export(
    config: Config,
    watts: Option<u32>,
    percent: Option<f64>,
    zero: bool,
    unlimited: bool,
    yes: bool,
    dry_run: bool,
) -> Result<i32> {
    let mut choices = 0;
    if watts.is_some() {
        choices += 1;
    }
    if percent.is_some() {
        choices += 1;
    }
    if zero {
        choices += 1;
    }
    if unlimited {
        choices += 1;
    }
    if choices != 1 {
        bail!("elige exactamente una opción: --watts, --percent, --zero o --unlimited");
    }

    let command = match (watts, percent) {
        (Some(watts), _) => ExportCommand::SetWatts(watts),
        (_, Some(percent)) => ExportCommand::SetPercent(percent),
        (None, None) if zero => ExportCommand::Zero,
        _ => ExportCommand::Unlimited,
    };

    if config.control.read_only {
        bail!(
            "control.read_only = true. Cambia ese valor a false en la configuración \
             para permitir escrituras"
        );
    }

    let mut client = connect(&config).await?;
    let before = read_export_state(&mut client)
        .await
        .map_err(|error| anyhow::anyhow!("no se pudo leer el estado actual: {error}"))?;
    let info = client.device_info().cloned().unwrap_or_default();
    let pmax = info.pmax_or_default();
    command
        .validate(pmax, config.control.max_power_margin)
        .map_err(|error| anyhow::anyhow!("validación de seguridad: {error}"))?;

    print_warning(&info, &command, &before);

    if dry_run {
        println!("\n--dry-run: no se ha enviado nada.");
        return Ok(0);
    }

    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!(
                "no hay terminal interactiva. Usa --yes para confirmar \
                 o --dry-run para revisar el plan"
            );
        }
        print!("\n¿Enviar comando? [y/N]: ");
        std::io::stdout().flush().ok();
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .context("no se pudo leer la confirmación")?;
        let answer = answer.trim().to_ascii_lowercase();
        if !matches!(answer.as_str(), "y" | "yes" | "s" | "si" | "sí") {
            println!("Cancelado. No se ha escrito nada.");
            return Ok(0);
        }
    }

    let outcome = execute_export(&mut client, &config, command, |message| {
        println!("  · {message}");
    })
    .await;

    print_outcome(&outcome);
    Ok(if outcome.success { 0 } else { 2 })
}

fn print_warning(
    info: &crate::huawei::DeviceInfo,
    command: &ExportCommand,
    before: &crate::huawei::ExportState,
) {
    let width = 72;
    let rule = "─".repeat(width);
    println!("┌{rule}┐");
    println!("│ ⚠  CONFIRMAR ESCRITURA EN EL INVERSOR{:<34}│", "");
    println!("├{rule}┤");
    println!("│ Equipo:  {:<61}│", info.display_name());
    println!("│ Serie:   {:<61}│", info.serial);
    println!("│ Acción:  {:<61}│", command.label());
    println!("│ Ahora:   {:<61}│", before.summary());
    println!("│ Después: {:<61}│", expected_summary(command));
    println!("│ Registros: {:<59}│", command.register_plan());
    println!("│ Efecto:  {:<61}│", command.effect());
    println!("└{rule}┘");
}

fn expected_summary(command: &ExportCommand) -> String {
    match command {
        ExportCommand::SetWatts(watts) => format!("máximo {watts} W vertidos a la red"),
        ExportCommand::SetPercent(percent) => {
            format!("máximo {percent:.1} % de la potencia a la red")
        }
        ExportCommand::Zero => "no se verterá energía a la red".to_string(),
        ExportCommand::Unlimited => "sin límite de exportación".to_string(),
    }
}

fn print_outcome(outcome: &crate::huawei::CommandOutcome) {
    println!();
    if outcome.success {
        println!("✔ Comando verificado correctamente.");
    } else {
        println!("✖ El comando no se completó.");
    }
    println!("  Acción:  {}", outcome.label);
    println!("  Mensaje: {}", outcome.message);
    if let Some(error) = &outcome.error {
        println!("  Error:   {error}");
    }
    if let Some(before) = &outcome.before {
        println!("  Antes:   {}", before.summary());
    }
    if let Some(after) = &outcome.after {
        println!("  Después: {}", after.summary());
    }
    println!("  Duración: {} ms", outcome.duration_ms);
    if !outcome.registers.is_empty() {
        println!("  Registros:");
        for register in &outcome.registers {
            println!("    {register}");
        }
    }
}

#[allow(dead_code)]
fn print_modbus_error(error: &ModbusError) {
    eprintln!("error Modbus: {error}");
}

#[allow(dead_code)]
const _REGISTERS: &[u16] = &[
    registers::ADDR_EXPORT_MODE,
    registers::ADDR_EXPORT_LIMIT_W,
    registers::ADDR_EXPORT_LIMIT_PCT,
];
