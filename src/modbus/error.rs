use thiserror::Error;

#[derive(Debug, Error)]
pub enum ModbusError {
    #[error("no hay conexión Modbus activa")]
    NotConnected,

    #[error("tiempo de espera agotado hablando con el inversor")]
    Timeout,

    #[error("error de red: {0}")]
    Io(#[from] std::io::Error),

    #[error("excepción Modbus 0x{code:02X}: {name}")]
    Exception { code: u8, name: &'static str },

    #[error("respuesta Modbus inválida: {0}")]
    Protocol(String),

    #[error("autenticación de instalador fallida")]
    AuthFailed,

    #[error("no hay credenciales de instalador configuradas")]
    NoCredentials,
}

impl ModbusError {
    pub fn exception(code: u8) -> Self {
        Self::Exception {
            code,
            name: exception_name(code),
        }
    }

    /// Errores que invalidan la conexión TCP actual.
    pub fn is_connection(&self) -> bool {
        matches!(
            self,
            Self::NotConnected | Self::Timeout | Self::Io(_) | Self::Protocol(_)
        )
    }

    pub fn is_illegal_address(&self) -> bool {
        matches!(self, Self::Exception { code: 0x02, .. })
    }

    pub fn exception_code(&self) -> Option<u8> {
        match self {
            Self::Exception { code, .. } => Some(*code),
            _ => None,
        }
    }
}

pub fn exception_name(code: u8) -> &'static str {
    match code {
        0x01 => "función no soportada",
        0x02 => "dirección de registro no soportada",
        0x03 => "valor de dato inválido",
        0x04 => "fallo interno del dispositivo",
        0x05 => "confirmación aceptada (procesando)",
        0x06 => "dispositivo ocupado",
        0x08 => "fallo de memoria",
        0x0A => "ruta de gateway no disponible",
        0x0B => "el dispositivo de destino no respondió",
        0x80 => "permiso denegado (se requiere login de instalador)",
        _ => "excepción Modbus desconocida",
    }
}
