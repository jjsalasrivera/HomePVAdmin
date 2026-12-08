//! Utilidades de Modbus RTU sobre TCP.
//!
//! El puerto 6607 del inversor (Local O&M) y algunos clientes comerciales usan
//! RTU encapsulado en TCP: la trama es `unit id + PDU + CRC-16`, sin cabecera
//! MBAP. Estas funciones construyen y validan el CRC; el cliente Modbus se
//! encarga del framing completo.

use super::error::ModbusError;

/// CRC-16/Modbus (polinomio 0xA001, valor inicial 0xFFFF).
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for byte in data {
        crc ^= u16::from(*byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

/// Añade el CRC al final de la trama, en orden bajo-alto (como Modbus RTU).
pub fn append_crc(frame: &mut Vec<u8>) {
    let crc = crc16(frame);
    frame.push((crc & 0xFF) as u8);
    frame.push((crc >> 8) as u8);
}

/// Comprueba el CRC de una trama RTU completa (incluidos los dos bytes de CRC).
pub fn verify_crc(frame: &[u8]) -> Result<(), ModbusError> {
    if frame.len() < 3 {
        return Err(ModbusError::Protocol(
            "trama RTU demasiado corta para validar el CRC".to_string(),
        ));
    }
    let split = frame.len() - 2;
    let expected = crc16(&frame[..split]);
    let received = u16::from_le_bytes([frame[split], frame[split + 1]]);
    if expected != received {
        return Err(ModbusError::Protocol(format!(
            "CRC RTU inválido: esperado 0x{expected:04X}, recibido 0x{received:04X}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_commercial_client_frame() {
        // Trama real de Modbux: lectura de 32114, 2 registros, unit 0.
        let body = [0x00, 0x03, 0x7D, 0x72, 0x00, 0x02];
        assert_eq!(crc16(&body), 0xAD7D);
    }

    #[test]
    fn append_and_verify_round_trip() {
        let mut frame = vec![0x00, 0x03, 0x75, 0x30, 0x00, 0x01];
        append_crc(&mut frame);
        assert_eq!(frame, vec![0x00, 0x03, 0x75, 0x30, 0x00, 0x01, 0x9F, 0xD8]);
        assert!(verify_crc(&frame).is_ok());
    }

    #[test]
    fn rejects_corrupt_frame() {
        let frame = [0x00, 0x03, 0x04, 0x00, 0x00, 0x04, 0xFF, 0xA8, 0x00];
        assert!(verify_crc(&frame).is_err());
    }
}
