use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::config::Framing;

use super::error::{ModbusError, exception_name};
use super::rtu;

const MAX_PDU_LEN: usize = 260;

/// Cliente Modbus TCP mínimo, suficiente para Huawei SUN2000.
///
/// Implementa FC3 (lectura de holding registers), FC6 (escritura de un
/// registro), FC16 (escritura múltiple) y PDUs propietarias (FC 0x41) para el
/// login de instalador. Soporta dos framings sobre TCP: MBAP (estándar) y
/// RTU con CRC (algunos inversores en el puerto 6607 con Local O&M).
pub struct ModbusTcpClient {
    stream: TcpStream,
    unit_id: u8,
    framing: Framing,
    timeout: Duration,
    transaction_id: u16,
}

impl ModbusTcpClient {
    /// Conecta usando Modbus TCP estándar (MBAP).
    pub async fn connect(
        host: &str,
        port: u16,
        unit_id: u8,
        connect_timeout: Duration,
        timeout: Duration,
    ) -> Result<Self, ModbusError> {
        Self::connect_with_framing(host, port, unit_id, Framing::Mbap, connect_timeout, timeout)
            .await
    }

    pub async fn connect_with_framing(
        host: &str,
        port: u16,
        unit_id: u8,
        framing: Framing,
        connect_timeout: Duration,
        timeout: Duration,
    ) -> Result<Self, ModbusError> {
        let stream = tokio::time::timeout(connect_timeout, TcpStream::connect((host, port)))
            .await
            .map_err(|_| ModbusError::Timeout)??;

        stream.set_nodelay(true).ok();

        Ok(Self {
            stream,
            unit_id,
            framing,
            timeout,
            transaction_id: 0,
        })
    }

    pub fn framing(&self) -> Framing {
        self.framing
    }

    pub fn unit_id(&self) -> u8 {
        self.unit_id
    }

    pub async fn read_holding_registers(
        &mut self,
        address: u16,
        count: u16,
    ) -> Result<Vec<u16>, ModbusError> {
        if count == 0 || count > 125 {
            return Err(ModbusError::Protocol(format!(
                "cantidad de registros inválida: {count}"
            )));
        }

        let request = [
            0x03,
            (address >> 8) as u8,
            address as u8,
            (count >> 8) as u8,
            count as u8,
        ];
        let response = self.request(&request).await?;

        if response.len() < 2 || response[0] != 0x03 {
            return Err(ModbusError::Protocol(
                "respuesta inesperada a lectura de registros".to_string(),
            ));
        }

        let byte_count = response[1] as usize;
        if response.len() != 2 + byte_count || byte_count != count as usize * 2 {
            return Err(ModbusError::Protocol(format!(
                "longitud de respuesta inválida: esperados {} bytes, recibidos {}",
                count as usize * 2,
                byte_count
            )));
        }

        let mut values = Vec::with_capacity(count as usize);
        for chunk in response[2..].chunks_exact(2) {
            values.push(u16::from_be_bytes([chunk[0], chunk[1]]));
        }
        Ok(values)
    }

    pub async fn write_single_register(
        &mut self,
        address: u16,
        value: u16,
    ) -> Result<(), ModbusError> {
        let request = [
            0x06,
            (address >> 8) as u8,
            address as u8,
            (value >> 8) as u8,
            value as u8,
        ];
        let response = self.request(&request).await?;

        if response.len() != 5 || response[0] != 0x06 {
            return Err(ModbusError::Protocol(
                "respuesta inesperada a escritura de registro".to_string(),
            ));
        }
        if response[1..] != request[1..] {
            return Err(ModbusError::Protocol(
                "la escritura no fue confirmada con los mismos valores".to_string(),
            ));
        }
        Ok(())
    }

    pub async fn write_multiple_registers(
        &mut self,
        address: u16,
        values: &[u16],
    ) -> Result<(), ModbusError> {
        if values.is_empty() || values.len() > 123 {
            return Err(ModbusError::Protocol(format!(
                "cantidad de registros a escribir inválida: {}",
                values.len()
            )));
        }

        let mut request = Vec::with_capacity(6 + values.len() * 2);
        request.push(0x10);
        request.extend_from_slice(&address.to_be_bytes());
        request.extend_from_slice(&(values.len() as u16).to_be_bytes());
        request.push((values.len() * 2) as u8);
        for value in values {
            request.extend_from_slice(&value.to_be_bytes());
        }

        let response = self.request(&request).await?;
        if response.len() != 5 || response[0] != 0x10 {
            return Err(ModbusError::Protocol(
                "respuesta inesperada a escritura múltiple".to_string(),
            ));
        }
        if response[1..3] != request[1..3] || response[3..5] != request[3..5] {
            return Err(ModbusError::Protocol(
                "la escritura múltiple no fue confirmada con los mismos valores".to_string(),
            ));
        }
        Ok(())
    }

    pub async fn write_registers(
        &mut self,
        address: u16,
        values: &[u16],
    ) -> Result<(), ModbusError> {
        match values {
            [] => Err(ModbusError::Protocol(
                "no hay registros que escribir".to_string(),
            )),
            [value] => self.write_single_register(address, *value).await,
            _ => self.write_multiple_registers(address, values).await,
        }
    }

    /// Envía una PDU propietaria y devuelve la PDU completa de respuesta.
    pub async fn custom(&mut self, pdu: &[u8]) -> Result<Vec<u8>, ModbusError> {
        if pdu.is_empty() {
            return Err(ModbusError::Protocol("PDU vacía".to_string()));
        }
        self.request(pdu).await
    }

    async fn request(&mut self, pdu: &[u8]) -> Result<Vec<u8>, ModbusError> {
        if pdu.is_empty() {
            return Err(ModbusError::Protocol("PDU vacía".to_string()));
        }
        if pdu.len() > MAX_PDU_LEN {
            return Err(ModbusError::Protocol("PDU demasiado grande".to_string()));
        }

        self.transaction_id = self.transaction_id.wrapping_add(1);
        let transaction_id = self.transaction_id;
        let framing = self.framing;

        let result = tokio::time::timeout(self.timeout, async {
            match framing {
                Framing::Mbap => self.exchange_mbap(pdu, transaction_id).await,
                Framing::Rtu => self.exchange_rtu(pdu).await,
            }
        })
        .await;

        let response = match result {
            Err(_) => return Err(ModbusError::Timeout),
            Ok(Err(error)) => return Err(error),
            Ok(Ok(response)) => response,
        };

        self.validate_response(pdu, &response)?;
        Ok(response)
    }

    async fn exchange_mbap(
        &mut self,
        pdu: &[u8],
        transaction_id: u16,
    ) -> Result<Vec<u8>, ModbusError> {
        let mut frame = Vec::with_capacity(7 + pdu.len());
        frame.extend_from_slice(&transaction_id.to_be_bytes());
        frame.extend_from_slice(&0u16.to_be_bytes());
        frame.extend_from_slice(&((pdu.len() + 1) as u16).to_be_bytes());
        frame.push(self.unit_id);
        frame.extend_from_slice(pdu);

        self.stream.write_all(&frame).await?;
        self.stream.flush().await?;

        let mut header = [0u8; 7];
        self.stream.read_exact(&mut header).await?;

        let response_transaction = u16::from_be_bytes([header[0], header[1]]);
        let protocol = u16::from_be_bytes([header[2], header[3]]);
        let length = u16::from_be_bytes([header[4], header[5]]) as usize;
        let unit = header[6];

        if response_transaction != transaction_id {
            return Err(ModbusError::Protocol(format!(
                "transaction id inesperado: {} (esperado {})",
                response_transaction, transaction_id
            )));
        }
        if protocol != 0 {
            return Err(ModbusError::Protocol(format!(
                "protocolo MBAP inesperado: {protocol}"
            )));
        }
        if unit != self.unit_id {
            return Err(ModbusError::Protocol(format!(
                "unit id inesperado: {unit} (esperado {})",
                self.unit_id
            )));
        }
        if !(2..=MAX_PDU_LEN + 1).contains(&length) {
            return Err(ModbusError::Protocol(format!(
                "longitud MBAP inválida: {length}"
            )));
        }

        let mut response = vec![0u8; length - 1];
        self.stream.read_exact(&mut response).await?;
        Ok(response)
    }

    async fn exchange_rtu(&mut self, pdu: &[u8]) -> Result<Vec<u8>, ModbusError> {
        let mut frame = Vec::with_capacity(2 + pdu.len());
        frame.push(self.unit_id);
        frame.extend_from_slice(pdu);
        rtu::append_crc(&mut frame);

        self.stream.write_all(&frame).await?;
        self.stream.flush().await?;

        self.read_rtu_response(pdu[0]).await
    }

    /// Lee una respuesta RTU completa. No hay cabecera de longitud, así que se
    /// deduce a partir de la función y de los campos de la propia respuesta.
    async fn read_rtu_response(&mut self, request_function: u8) -> Result<Vec<u8>, ModbusError> {
        // unit id + función + tercer byte significativo
        let mut head = [0u8; 3];
        self.stream.read_exact(&mut head).await?;

        if head[0] != self.unit_id {
            return Err(ModbusError::Protocol(format!(
                "unit id RTU inesperado: {} (esperado {})",
                head[0], self.unit_id
            )));
        }

        let function = head[1];
        let mut frame = vec![head[0], head[1], head[2]];

        if function == request_function | 0x80 {
            // Excepción: unit + función + código + CRC(2).
            let mut rest = [0u8; 2];
            self.stream.read_exact(&mut rest).await?;
            frame.extend_from_slice(&rest);
            rtu::verify_crc(&frame)?;
            return Ok(frame[1..frame.len() - 2].to_vec());
        }

        if function != request_function {
            return Err(ModbusError::Protocol(format!(
                "función de respuesta RTU inesperada: 0x{function:02X} \
                 (esperada 0x{request_function:02X})"
            )));
        }

        match function {
            0x03 | 0x04 => {
                let byte_count = head[2] as usize;
                let mut rest = vec![0u8; byte_count + 2];
                self.stream.read_exact(&mut rest).await?;
                frame.extend_from_slice(&rest);
                rtu::verify_crc(&frame)?;
                Ok(frame[1..frame.len() - 2].to_vec())
            }
            0x06 | 0x10 => {
                // Dirección (2) + valor/cantidad (2) + CRC (2); ya leímos el
                // primer byte de la dirección.
                let mut rest = [0u8; 5];
                self.stream.read_exact(&mut rest).await?;
                frame.extend_from_slice(&rest);
                rtu::verify_crc(&frame)?;
                Ok(frame[1..frame.len() - 2].to_vec())
            }
            0x41 => self.read_rtu_custom(&mut frame).await,
            other => Err(ModbusError::Protocol(format!(
                "no se puede delimitar una respuesta RTU de la función 0x{other:02X}"
            ))),
        }
    }

    async fn read_rtu_custom(&mut self, frame: &mut Vec<u8>) -> Result<Vec<u8>, ModbusError> {
        let sub_function = frame[2];
        match sub_function {
            0x24 => {
                // [0x41, 0x24, longitud=17, 16 bytes de challenge]
                let mut length = [0u8; 1];
                self.stream.read_exact(&mut length).await?;
                frame.push(length[0]);
                if length[0] < 1 {
                    return Err(ModbusError::Protocol(
                        "longitud de challenge RTU inválida".to_string(),
                    ));
                }
                let mut rest = vec![0u8; length[0] as usize - 1 + 2];
                self.stream.read_exact(&mut rest).await?;
                frame.extend_from_slice(&rest);
            }
            0x25 => {
                // [0x41, 0x25, longitud, fallo, longitud_mac, mac...]
                let mut meta = [0u8; 3];
                self.stream.read_exact(&mut meta).await?;
                frame.extend_from_slice(&meta);
                let mac_length = meta[2] as usize;
                let mut rest = vec![0u8; mac_length + 2];
                self.stream.read_exact(&mut rest).await?;
                frame.extend_from_slice(&rest);
            }
            other => {
                return Err(ModbusError::Protocol(format!(
                    "no se puede delimitar una respuesta RTU de la subfunción 0x{other:02X}"
                )));
            }
        }
        rtu::verify_crc(frame)?;
        Ok(frame[1..frame.len() - 2].to_vec())
    }

    fn validate_response(&self, pdu: &[u8], response: &[u8]) -> Result<(), ModbusError> {
        if response.is_empty() {
            return Err(ModbusError::Protocol("respuesta Modbus vacía".to_string()));
        }

        let request_function = pdu[0];
        let response_function = response[0];

        if response_function == request_function | 0x80 {
            let code = response.get(1).copied().unwrap_or(0);
            return Err(ModbusError::Exception {
                code,
                name: exception_name(code),
            });
        }

        if response_function != request_function {
            return Err(ModbusError::Protocol(format!(
                "función de respuesta inesperada: 0x{response_function:02X} \
                 (esperada 0x{request_function:02X})"
            )));
        }

        Ok(())
    }
}
