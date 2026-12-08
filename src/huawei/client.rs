use std::time::Duration;

use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use tracing::{debug, warn};

use crate::config::ConnectionConfig;
use crate::modbus::{ModbusError, ModbusTcpClient};

use super::decode;
use super::model::DeviceInfo;
use super::registers;

const PORT_6607_STARTUP_DELAY: Duration = Duration::from_millis(3_300);

#[derive(Debug, Clone)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl Credentials {
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
        }
    }
}

pub struct HuaweiClient {
    config: ConnectionConfig,
    connection: Option<ModbusTcpClient>,
    credentials: Option<Credentials>,
    info: Option<DeviceInfo>,
    logged_in: bool,
    login_error: Option<String>,
    last_heartbeat: Instant,
}

impl HuaweiClient {
    pub fn new(config: ConnectionConfig, credentials: Option<Credentials>) -> Self {
        Self {
            config,
            connection: None,
            credentials,
            info: None,
            logged_in: false,
            login_error: None,
            last_heartbeat: Instant::now(),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connection.is_some()
    }

    pub fn logged_in(&self) -> bool {
        self.logged_in
    }

    pub fn login_error(&self) -> Option<&str> {
        self.login_error.as_deref()
    }

    pub fn device_info(&self) -> Option<&DeviceInfo> {
        self.info.as_ref()
    }

    pub fn config(&self) -> &ConnectionConfig {
        &self.config
    }

    /// Conecta, lee la identidad del inversor e intenta el login de instalador.
    ///
    /// Un fallo de login no impide la monitorización: la sesión queda en modo
    /// solo lectura y el error se expone en `login_error()`.
    pub async fn connect(&mut self) -> Result<DeviceInfo, ModbusError> {
        if self.config.transport != crate::config::Transport::Tcp {
            return Err(ModbusError::Protocol(
                "solo Modbus TCP está implementado en esta versión".to_string(),
            ));
        }

        self.disconnect();

        let connection = ModbusTcpClient::connect_with_framing(
            &self.config.host,
            self.config.port,
            self.config.unit_id,
            self.config.framing,
            Duration::from_millis(self.config.connect_timeout_ms),
            Duration::from_millis(self.config.timeout_ms),
        )
        .await?;

        self.connection = Some(connection);
        self.logged_in = false;
        self.login_error = None;
        self.last_heartbeat = Instant::now();

        if self.config.port == 6607 {
            // This endpoint drops requests sent immediately after TCP accept.
            tokio::time::sleep(PORT_6607_STARTUP_DELAY).await;
        }

        let info = self.read_device_info().await?;
        self.info = Some(info.clone());

        if let Some(credentials) = self.credentials.clone() {
            match self.login(&credentials).await {
                Ok(()) => {
                    debug!("login de instalador correcto");
                    self.login_error = None;
                }
                Err(error) => {
                    warn!("login de instalador fallido: {error}");
                    self.login_error = Some(error.to_string());
                }
            }
        } else {
            self.login_error = Some("no hay contraseña de instalador configurada".to_string());
        }

        Ok(info)
    }

    pub fn disconnect(&mut self) {
        self.connection = None;
        self.logged_in = false;
    }

    pub async fn read_device_info(&mut self) -> Result<DeviceInfo, ModbusError> {
        let info_words = self
            .read_holding_registers(registers::INFO_BATCH.0, registers::INFO_BATCH.1)
            .await?;

        let mut info = DeviceInfo::default();
        decode::apply_info(&mut info, &info_words);

        match self
            .read_holding_registers(registers::SPEC_BATCH.0, registers::SPEC_BATCH.1)
            .await
        {
            Ok(spec_words) => decode::apply_specs(&mut info, &spec_words),
            Err(error) if error.is_connection() => return Err(error),
            Err(error) => warn!("no se pudieron leer las especificaciones: {error}"),
        }

        Ok(info)
    }

    fn finish<T>(
        &mut self,
        connection: ModbusTcpClient,
        result: Result<T, ModbusError>,
    ) -> Result<T, ModbusError> {
        match result {
            Ok(value) => {
                self.connection = Some(connection);
                Ok(value)
            }
            Err(error) => {
                if error.is_connection() {
                    self.connection = None;
                    self.logged_in = false;
                } else {
                    self.connection = Some(connection);
                }
                Err(error)
            }
        }
    }

    pub async fn read_holding_registers(
        &mut self,
        address: u16,
        count: u16,
    ) -> Result<Vec<u16>, ModbusError> {
        let mut connection = self.connection.take().ok_or(ModbusError::NotConnected)?;
        let result = connection.read_holding_registers(address, count).await;
        self.finish(connection, result)
    }

    pub async fn write_single_register(
        &mut self,
        address: u16,
        value: u16,
    ) -> Result<(), ModbusError> {
        let mut connection = self.connection.take().ok_or(ModbusError::NotConnected)?;
        let result = connection.write_single_register(address, value).await;
        self.finish(connection, result)
    }

    pub async fn write_multiple_registers(
        &mut self,
        address: u16,
        values: &[u16],
    ) -> Result<(), ModbusError> {
        let mut connection = self.connection.take().ok_or(ModbusError::NotConnected)?;
        let result = connection.write_multiple_registers(address, values).await;
        self.finish(connection, result)
    }

    pub async fn write_registers(
        &mut self,
        address: u16,
        values: &[u16],
    ) -> Result<(), ModbusError> {
        let mut connection = self.connection.take().ok_or(ModbusError::NotConnected)?;
        let result = connection.write_registers(address, values).await;
        self.finish(connection, result)
    }

    pub async fn custom(&mut self, pdu: &[u8]) -> Result<Vec<u8>, ModbusError> {
        let mut connection = self.connection.take().ok_or(ModbusError::NotConnected)?;
        let result = connection.custom(pdu).await;
        self.finish(connection, result)
    }

    pub async fn ensure_login(&mut self) -> Result<(), ModbusError> {
        if self.logged_in {
            return Ok(());
        }
        let credentials = self.credentials.clone().ok_or(ModbusError::NoCredentials)?;
        self.login(&credentials).await
    }

    pub async fn login(&mut self, credentials: &Credentials) -> Result<(), ModbusError> {
        let challenge_response = self.custom(&[0x41, 0x24, 0x01, 0x00]).await?;
        let inverter_challenge = parse_challenge(&challenge_response)?;

        let mut client_challenge = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut client_challenge);

        let username = credentials.username.as_bytes();
        if username.len() > 255 {
            return Err(ModbusError::Protocol(
                "nombre de usuario demasiado largo".to_string(),
            ));
        }

        let password_hash = Sha256::digest(credentials.password.as_bytes());
        let digest = hmac_sha256(&password_hash, &inverter_challenge);

        let total_length = 16 + 1 + username.len() + 1 + digest.len();
        if total_length > 255 {
            return Err(ModbusError::Protocol(
                "PDU de login demasiado grande".to_string(),
            ));
        }

        let mut pdu = Vec::with_capacity(3 + total_length);
        pdu.extend_from_slice(&[0x41, 0x25, total_length as u8]);
        pdu.extend_from_slice(&client_challenge);
        pdu.push(username.len() as u8);
        pdu.extend_from_slice(username);
        pdu.push(digest.len() as u8);
        pdu.extend_from_slice(&digest);

        let response = self.custom(&pdu).await?;
        if response.len() < 5 || response[0] != 0x41 || response[1] != 0x25 {
            return Err(ModbusError::Protocol(
                "respuesta de login inválida".to_string(),
            ));
        }

        let failure = response[3] != 0;
        if failure {
            self.logged_in = false;
            return Err(ModbusError::AuthFailed);
        }

        let mac_length = response[4] as usize;
        if response.len() < 5 + mac_length {
            return Err(ModbusError::Protocol(
                "respuesta de login truncada".to_string(),
            ));
        }
        let inverter_mac = &response[5..5 + mac_length];
        let expected_mac = hmac_sha256(&password_hash, &client_challenge);

        if inverter_mac != &expected_mac[..] {
            self.logged_in = false;
            return Err(ModbusError::Protocol(
                "el inversor devolvió una firma de login incorrecta".to_string(),
            ));
        }

        self.logged_in = true;
        self.last_heartbeat = Instant::now();
        self.login_error = None;
        Ok(())
    }

    /// Mantiene viva la sesión de instalador. Devuelve si se envió heartbeat.
    pub async fn heartbeat_if_due(&mut self) -> Result<bool, ModbusError> {
        if !self.logged_in {
            return Ok(false);
        }
        if self.last_heartbeat.elapsed().as_secs() < registers::HEARTBEAT_INTERVAL_SECS {
            return Ok(false);
        }

        match self
            .write_single_register(registers::HEARTBEAT_REGISTER, 1)
            .await
        {
            Ok(()) => {
                self.last_heartbeat = Instant::now();
                Ok(true)
            }
            Err(error) => {
                self.logged_in = false;
                Err(error)
            }
        }
    }
}

fn parse_challenge(response: &[u8]) -> Result<[u8; 16], ModbusError> {
    if response.len() < 19 || response[0] != 0x41 || response[1] != 0x24 {
        return Err(ModbusError::Protocol(
            "respuesta de challenge inválida".to_string(),
        ));
    }
    if response[2] != 17 {
        return Err(ModbusError::Protocol(format!(
            "longitud de challenge inesperada: {}",
            response[2]
        )));
    }
    let mut challenge = [0u8; 16];
    challenge.copy_from_slice(&response[3..19]);
    Ok(challenge)
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(key).expect("HMAC acepta claves de cualquier tamaño");
    mac.update(message);
    let bytes = mac.finalize().into_bytes();
    let mut output = [0u8; 32];
    output.copy_from_slice(&bytes);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_is_deterministic() {
        let key = b"key";
        let message = b"message";
        assert_eq!(hmac_sha256(key, message), hmac_sha256(key, message));
    }

    #[test]
    fn rejects_bad_challenge() {
        assert!(parse_challenge(&[0x41, 0x24, 16]).is_err());
    }
}
