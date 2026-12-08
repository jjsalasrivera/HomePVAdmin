use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::huawei::client::Credentials;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub connection: ConnectionConfig,
    pub polling: PollingConfig,
    pub control: ControlConfig,
    pub logging: LoggingConfig,
    pub installer: InstallerConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Tcp,
    Rtu,
}

impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tcp => write!(f, "tcp"),
            Self::Rtu => write!(f, "rtu"),
        }
    }
}

/// Cómo se enmarcan las PDUs Modbus dentro de la conexión TCP.
///
/// El SDongle y los firmwares antiguos suelen hablar Modbus TCP estándar
/// (cabecera MBAP). Algunos equipos en el puerto 6607 usan RTU encapsulado en
/// TCP (unit id, PDU y CRC); otros usan MBAP. El puerto por sí solo no determina
/// el framing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Framing {
    #[default]
    Mbap,
    Rtu,
}

impl std::fmt::Display for Framing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mbap => write!(f, "mbap"),
            Self::Rtu => write!(f, "rtu"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnectionConfig {
    pub transport: Transport,
    pub host: String,
    /// Puerto Modbus TCP. Huawei usa 502 habitualmente, pero algunos
    /// firmwares exponen 6607.
    pub port: u16,
    /// 1 con SDongle, 0 con el AP WiFi del inversor.
    pub unit_id: u8,
    /// Framing de los mensajes sobre TCP: MBAP o RTU sobre TCP.
    pub framing: Framing,
    pub timeout_ms: u64,
    pub connect_timeout_ms: u64,
    /// Sólo para Modbus RTU serie (reservado).
    pub serial_port: String,
    pub baudrate: u32,
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            transport: Transport::Tcp,
            host: "192.168.1.100".to_string(),
            port: 502,
            unit_id: 1,
            framing: Framing::Mbap,
            timeout_ms: 15_000,
            connect_timeout_ms: 5_000,
            serial_port: "/dev/ttyUSB0".to_string(),
            baudrate: 9_600,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PollingConfig {
    pub fast_ms: u64,
}

impl Default for PollingConfig {
    fn default() -> Self {
        Self { fast_ms: 5_000 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlConfig {
    /// Por defecto la aplicación nunca escribe en el inversor.
    pub read_only: bool,
    /// Margen de seguridad aplicado a los límites de potencia.
    pub max_power_margin: f64,
}

impl Default for ControlConfig {
    fn default() -> Self {
        Self {
            read_only: true,
            max_power_margin: 0.98,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    pub dir: String,
    pub telemetry: bool,
    pub audit: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            dir: "binary".to_string(),
            telemetry: true,
            audit: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InstallerConfig {
    pub username: String,
    /// Variable de entorno de la que se lee la contraseña.
    pub password_env: String,
    /// Alternativa menos segura. Si existe, se usa cuando la variable de
    /// entorno no está definida.
    pub password: Option<String>,
}

impl Default for InstallerConfig {
    fn default() -> Self {
        Self {
            username: "installer".to_string(),
            password_env: "INVERSOR_PASSWORD".to_string(),
            password: None,
        }
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        PathBuf::from(env!("INVERSOR_DEFAULT_CONFIG"))
    }

    pub fn source_path() -> PathBuf {
        PathBuf::from(env!("INVERSOR_SOURCE_CONFIG"))
    }

    pub fn init_path() -> PathBuf {
        PathBuf::from(env!("INVERSOR_CONFIG_PATH"))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("no se pudo leer la configuración {}", path.display()))?;
        let config: Config = toml::from_str(&text)
            .with_context(|| format!("configuración TOML inválida en {}", path.display()))?;
        Ok(config)
    }

    pub fn load_or_default(path: &Path) -> Result<Self> {
        if path.exists() {
            Self::load(path)
        } else {
            Ok(Self::default())
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("no se pudo crear {}", parent.display()))?;
        }
        let body =
            toml::to_string_pretty(self).context("no se pudo serializar la configuración")?;
        let text = format!(
            "# Configuración de HomePVAdmin\n\
             # Habilita Modbus TCP en FusionSolar (menú de instalador) y asigna\n\
             # una IP fija al equipo. Un solo cliente Modbus puede conectarse\n\
             # al inversor al mismo tiempo.\n\
             #\n\
             # connection.framing:\n\
             #   \"mbap\" = Modbus TCP estándar (SDongle, puerto 502).\n\
             #   \"rtu\"  = Modbus RTU sobre TCP con CRC; el framing depende del equipo.\n\
             #\n\
             # Para permitir escrituras, cambia control.read_only a false.\n\
             # La contraseña de instalador se lee de INVERSOR_PASSWORD.\n\n{body}"
        );
        fs::write(path, text)
            .with_context(|| format!("no se pudo escribir la configuración {}", path.display()))?;
        Ok(())
    }

    pub fn log_dir(&self) -> Result<PathBuf> {
        if self.logging.dir == "binary" {
            let executable =
                std::env::current_exe().context("no se pudo determinar la ruta del ejecutable")?;
            return executable
                .parent()
                .map(Path::to_path_buf)
                .context("el ejecutable no tiene directorio padre");
        }

        Ok(expand_tilde(&self.logging.dir))
    }

    pub fn credentials(&self) -> Option<Credentials> {
        if self.installer.username.trim().is_empty() {
            return None;
        }

        let from_env = if self.installer.password_env.trim().is_empty() {
            None
        } else {
            std::env::var(&self.installer.password_env).ok()
        };

        let password = from_env
            .filter(|p| !p.is_empty())
            .or_else(|| self.installer.password.clone().filter(|p| !p.is_empty()))?;

        Some(Credentials {
            username: self.installer.username.clone(),
            password,
        })
    }

    pub fn has_credentials(&self) -> bool {
        self.credentials().is_some()
    }

    pub fn validate(&self) -> Result<()> {
        if self.connection.host.trim().is_empty() {
            anyhow::bail!("connection.host no puede estar vacío");
        }
        if self.connection.port == 0 {
            anyhow::bail!("connection.port no puede ser 0");
        }
        if self.polling.fast_ms < 1_000 {
            anyhow::bail!("polling.fast_ms debe ser al menos 1000");
        }
        if self.connection.timeout_ms < 500 {
            anyhow::bail!("connection.timeout_ms debe ser al menos 500");
        }
        if !(0.1..=1.0).contains(&self.control.max_power_margin) {
            anyhow::bail!("control.max_power_margin debe estar entre 0.1 y 1.0");
        }
        Ok(())
    }
}

pub fn expand_tilde(value: &str) -> PathBuf {
    if value == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    }
    if let Some(rest) = value.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_safe() {
        let config = Config::default();
        assert!(config.control.read_only);
        assert_eq!(config.connection.port, 502);
        assert_eq!(config.connection.unit_id, 1);
        assert_eq!(config.connection.framing, Framing::Mbap);
    }

    #[test]
    fn copies_source_config_and_defaults_logs_beside_executable() {
        let path = Config::default_path();
        assert!(
            path.exists(),
            "compiled config missing at {}",
            path.display()
        );
        assert_eq!(
            fs::read(&path).unwrap(),
            fs::read(Config::source_path()).unwrap()
        );

        let executable_dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        assert_eq!(Config::default().log_dir().unwrap(), executable_dir);
    }

    #[test]
    fn framing_parses_from_toml() {
        let config: Config = toml::from_str(
            r#"
[connection]
framing = "rtu"
port = 6607
unit_id = 0
"#,
        )
        .unwrap();
        assert_eq!(config.connection.framing, Framing::Rtu);
    }

    #[test]
    fn toml_round_trip() {
        let config = Config::default();
        let text = toml::to_string_pretty(&config).unwrap();
        let parsed: Config = toml::from_str(&text).unwrap();
        assert!(parsed.control.read_only);
        assert_eq!(parsed.connection.host, config.connection.host);
    }
}
