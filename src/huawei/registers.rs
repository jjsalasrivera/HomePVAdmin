//! Direcciones y constantes del mapa Modbus de Huawei SUN2000.
//!
//! Basado en la documentación pública "Solar Inverter Modbus Interface
//! Definitions" y en el mapa abierto de huawei-solar-lib. Los valores se
//! validan contra el equipo real en la fase de puesta en marcha.

// Identidad
pub const ADDR_MODEL: u16 = 30000;
pub const ADDR_SERIAL: u16 = 30015;
pub const ADDR_PN: u16 = 30025;
pub const ADDR_FIRMWARE: u16 = 30035;
pub const ADDR_MODEL_ID: u16 = 30070;
pub const ADDR_NB_PV_STRINGS: u16 = 30071;
pub const ADDR_NB_MPP_TRACKS: u16 = 30072;
pub const ADDR_RATED_POWER: u16 = 30073;
pub const ADDR_PMAX: u16 = 30075;
pub const ADDR_SMAX: u16 = 30077;

pub const INFO_BATCH: (u16, u16) = (30000, 50);
pub const SPEC_BATCH: (u16, u16) = (30070, 17);

// Estado y alarmas
pub const STATE_BATCH: (u16, u16) = (32000, 11);

// Medidas instantáneas
pub const FAST_BATCH: (u16, u16) = (32064, 27);
pub const PV_BATCH: (u16, u16) = (32016, 48);
// 32106..32119: total, diaria, mensual y anual. La anual ocupa 32118-32119,
// así que hay que leer 14 registros para no dejar su palabra baja fuera.
pub const ENERGY_BATCH: (u16, u16) = (32106, 14);

// Pico de potencia activa del día (I32, W)
pub const ADDR_DAY_ACTIVE_POWER_PEAK: u16 = 32078;

// DTSU666-H power meter
pub const POWER_METER_BATCH: (u16, u16) = (37100, 38);

// Control de exportación
pub const ADDR_EXPORT_MODE: u16 = 47415;
pub const ADDR_EXPORT_LIMIT_W: u16 = 47416;
pub const ADDR_EXPORT_LIMIT_PCT: u16 = 47418;
pub const EXPORT_BATCH: (u16, u16) = (47415, 4);

pub const MODE_UNLIMITED: u16 = 0;
pub const MODE_ZERO_EXPORT: u16 = 5;
pub const MODE_LIMIT_W: u16 = 6;
pub const MODE_LIMIT_PCT: u16 = 7;

// Sesión de instalador
pub const HEARTBEAT_REGISTER: u16 = 49999;
pub const HEARTBEAT_INTERVAL_SECS: u64 = 15;

// Rangos de seguridad
pub const MIN_EXPORT_WATTS: u32 = 1;
pub const MAX_EXPORT_PERCENT: f64 = 100.0;
pub const MIN_EXPORT_PERCENT: f64 = 0.1;
