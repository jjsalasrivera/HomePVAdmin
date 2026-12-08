//! Servidor Modbus TCP simulado de un SUN2000.
//!
//! Permite desarrollar y probar la aplicación sin hardware. Implementa las
//! funciones FC3, FC6 y FC16, además del login propietario FC 0x41 para que
//! las secuencias de escritura reales se ejecuten de extremo a extremo.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::config::Framing;
use crate::modbus::rtu;

pub const MOCK_PASSWORD: &str = "00000a";
pub const MOCK_USERNAME: &str = "installer";
pub const DEFAULT_PORT: u16 = 15_020;

type SharedWrites = Arc<Mutex<HashMap<u16, u16>>>;

/// Arranca el servidor con Modbus TCP estándar (MBAP).
pub async fn serve(port: u16, unit_id: u8) -> anyhow::Result<()> {
    serve_with_framing(port, unit_id, Framing::Mbap).await
}

/// Arranca el servidor con el framing indicado.
pub async fn serve_with_framing(port: u16, unit_id: u8, framing: Framing) -> anyhow::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let address = listener.local_addr()?;
    let writes = Arc::new(Mutex::new(HashMap::new()));
    println!("Mock SUN2000 escuchando en {address} (unit id {unit_id}, framing {framing})");
    println!("  Contraseña de instalador: {MOCK_PASSWORD}");
    println!();
    println!("Configura la aplicación con:");
    println!("  host = \"127.0.0.1\"");
    println!("  port = {}", address.port());
    println!("  unit_id = {unit_id}");
    println!("  framing = \"{framing}\"");
    println!();
    println!("Pulsa Ctrl+C para detener el servidor.");

    loop {
        let (stream, _) = listener.accept().await?;
        let writes = writes.clone();
        tokio::spawn(async move {
            let _ = handle_connection(stream, unit_id, writes, framing).await;
        });
    }
}

/// Arranca un mock MBAP en un puerto efímero y devuelve el puerto.
pub async fn spawn(unit_id: u8) -> anyhow::Result<(u16, tokio::task::JoinHandle<()>)> {
    spawn_with_framing(unit_id, Framing::Mbap).await
}

/// Arranca un mock en un puerto efímero con el framing indicado.
pub async fn spawn_with_framing(
    unit_id: u8,
    framing: Framing,
) -> anyhow::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let writes = Arc::new(Mutex::new(HashMap::new()));
    let handle = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let writes = writes.clone();
            tokio::spawn(async move {
                let _ = handle_connection(stream, unit_id, writes, framing).await;
            });
        }
    });
    Ok((port, handle))
}

struct MockState {
    writes: SharedWrites,
    challenge: [u8; 16],
    authenticated: bool,
}

impl MockState {
    fn new(writes: SharedWrites) -> Self {
        let mut challenge = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut challenge);
        Self {
            writes,
            challenge,
            authenticated: false,
        }
    }

    fn value(&self, address: u16) -> u16 {
        self.writes
            .lock()
            .expect("mutex de registros envenenado")
            .get(&address)
            .copied()
            .or_else(|| defaults().get(&address).copied())
            .unwrap_or(0)
    }

    fn store(&self, address: u16, value: u16) {
        self.writes
            .lock()
            .expect("mutex de registros envenenado")
            .insert(address, value);
    }
}

fn requires_auth(address: u16) -> bool {
    (47_415..=47_418).contains(&address) || (40_125..=40_126).contains(&address)
}

async fn handle_connection(
    mut stream: TcpStream,
    unit_id: u8,
    writes: SharedWrites,
    framing: Framing,
) -> std::io::Result<()> {
    let mut state = MockState::new(writes);
    match framing {
        Framing::Mbap => handle_mbap(&mut stream, unit_id, &mut state).await,
        Framing::Rtu => handle_rtu(&mut stream, unit_id, &mut state).await,
    }
}

async fn handle_mbap(
    stream: &mut TcpStream,
    unit_id: u8,
    state: &mut MockState,
) -> std::io::Result<()> {
    loop {
        let mut header = [0u8; 7];
        if stream.read_exact(&mut header).await.is_err() {
            return Ok(());
        }

        let transaction = u16::from_be_bytes([header[0], header[1]]);
        let length = u16::from_be_bytes([header[4], header[5]]) as usize;
        if !(2..=260).contains(&length) {
            return Ok(());
        }

        let mut pdu = vec![0u8; length - 1];
        stream.read_exact(&mut pdu).await?;

        let response = process(state, &pdu);
        let Some(response) = response else {
            return Ok(());
        };

        let mut frame = Vec::with_capacity(7 + response.len());
        frame.extend_from_slice(&transaction.to_be_bytes());
        frame.extend_from_slice(&0u16.to_be_bytes());
        frame.extend_from_slice(&((response.len() + 1) as u16).to_be_bytes());
        frame.push(unit_id);
        frame.extend_from_slice(&response);
        stream.write_all(&frame).await?;
        stream.flush().await?;
    }
}

async fn handle_rtu(
    stream: &mut TcpStream,
    unit_id: u8,
    state: &mut MockState,
) -> std::io::Result<()> {
    loop {
        let Some(pdu) = read_rtu_request(stream).await? else {
            return Ok(());
        };

        let response = process(state, &pdu);
        let Some(response) = response else {
            return Ok(());
        };

        let mut frame = Vec::with_capacity(2 + response.len());
        frame.push(unit_id);
        frame.extend_from_slice(&response);
        rtu::append_crc(&mut frame);
        stream.write_all(&frame).await?;
        stream.flush().await?;
    }
}

/// Lee una petición RTU completa (unit + PDU + CRC) y devuelve la PDU.
async fn read_rtu_request(stream: &mut TcpStream) -> std::io::Result<Option<Vec<u8>>> {
    let mut head = [0u8; 2];
    match stream.read_exact(&mut head).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }

    let function = head[1];
    let mut frame = vec![head[0], head[1]];
    match function {
        0x03 | 0x06 => {
            // Dirección (2) + valor/cantidad (2) + CRC (2).
            let mut rest = [0u8; 6];
            stream.read_exact(&mut rest).await?;
            frame.extend_from_slice(&rest);
        }
        0x10 => {
            // Dirección (2) + cantidad (2) + nº de bytes (1).
            let mut rest = [0u8; 5];
            stream.read_exact(&mut rest).await?;
            frame.extend_from_slice(&rest);
            let byte_count = rest[4] as usize;
            let mut data = vec![0u8; byte_count + 2];
            stream.read_exact(&mut data).await?;
            frame.extend_from_slice(&data);
        }
        0x41 => {
            let mut sub_function = [0u8; 1];
            stream.read_exact(&mut sub_function).await?;
            frame.push(sub_function[0]);
            match sub_function[0] {
                0x24 => {
                    // Parámetros de la petición (2) + CRC (2).
                    let mut rest = [0u8; 4];
                    stream.read_exact(&mut rest).await?;
                    frame.extend_from_slice(&rest);
                }
                0x25 => {
                    // Longitud (1) + payload + CRC (2).
                    let mut length = [0u8; 1];
                    stream.read_exact(&mut length).await?;
                    frame.push(length[0]);
                    let mut rest = vec![0u8; length[0] as usize + 2];
                    stream.read_exact(&mut rest).await?;
                    frame.extend_from_slice(&rest);
                }
                other => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("subfunción RTU no soportada: 0x{other:02X}"),
                    ));
                }
            }
        }
        other => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("función RTU no soportada: 0x{other:02X}"),
            ));
        }
    }

    if rtu::verify_crc(&frame).is_err() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "CRC RTU inválido",
        ));
    }

    Ok(Some(frame[1..frame.len() - 2].to_vec()))
}

fn process(state: &mut MockState, pdu: &[u8]) -> Option<Vec<u8>> {
    match *pdu.first()? {
        0x03 => read_registers(state, pdu),
        0x06 => write_single(state, pdu),
        0x10 => write_multiple(state, pdu),
        0x41 => custom(state, pdu),
        function => Some(exception(function, 0x01)),
    }
}

fn read_registers(state: &MockState, pdu: &[u8]) -> Option<Vec<u8>> {
    if pdu.len() < 5 {
        return Some(exception(0x03, 0x03));
    }
    let address = u16::from_be_bytes([pdu[1], pdu[2]]);
    let count = u16::from_be_bytes([pdu[3], pdu[4]]);
    if count == 0 || count > 125 {
        return Some(exception(0x03, 0x03));
    }

    let mut response = Vec::with_capacity(2 + count as usize * 2);
    response.push(0x03);
    response.push((count * 2) as u8);
    for offset in 0..count {
        let value = state.value(address.wrapping_add(offset));
        response.extend_from_slice(&value.to_be_bytes());
    }
    Some(response)
}

fn write_single(state: &mut MockState, pdu: &[u8]) -> Option<Vec<u8>> {
    if pdu.len() < 5 {
        return Some(exception(0x06, 0x03));
    }
    let address = u16::from_be_bytes([pdu[1], pdu[2]]);
    let value = u16::from_be_bytes([pdu[3], pdu[4]]);

    if requires_auth(address) && !state.authenticated {
        return Some(exception(0x06, 0x80));
    }

    state.store(address, value);
    Some(pdu[..5].to_vec())
}

fn write_multiple(state: &mut MockState, pdu: &[u8]) -> Option<Vec<u8>> {
    if pdu.len() < 6 {
        return Some(exception(0x10, 0x03));
    }
    let address = u16::from_be_bytes([pdu[1], pdu[2]]);
    let count = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
    let byte_count = pdu[5] as usize;

    if count == 0 || count > 123 || pdu.len() != 6 + byte_count || byte_count != count * 2 {
        return Some(exception(0x10, 0x03));
    }

    if !state.authenticated
        && (0..count as u16).any(|offset| requires_auth(address.wrapping_add(offset)))
    {
        return Some(exception(0x10, 0x80));
    }

    for index in 0..count {
        let high = pdu[6 + index * 2];
        let low = pdu[6 + index * 2 + 1];
        state.store(
            address.wrapping_add(index as u16),
            u16::from_be_bytes([high, low]),
        );
    }

    Some(vec![0x10, pdu[1], pdu[2], pdu[3], pdu[4]])
}

fn custom(state: &mut MockState, pdu: &[u8]) -> Option<Vec<u8>> {
    match pdu.get(1).copied() {
        Some(0x24) => {
            let mut response = Vec::with_capacity(19);
            response.extend_from_slice(&[0x41, 0x24, 17]);
            response.extend_from_slice(&state.challenge);
            Some(response)
        }
        Some(0x25) => {
            if pdu.len() < 3 {
                return Some(exception(0x41, 0x03));
            }
            let total = pdu[2] as usize;
            if pdu.len() < 3 + total || total < 18 {
                return Some(exception(0x41, 0x03));
            }
            let payload = &pdu[3..3 + total];
            let client_challenge = &payload[0..16];
            let username_length = payload[16] as usize;
            if payload.len() < 17 + username_length + 1 {
                return Some(exception(0x41, 0x03));
            }
            let username = &payload[17..17 + username_length];
            let mac_length = payload[17 + username_length] as usize;
            let mac_start = 18 + username_length;
            if payload.len() < mac_start + mac_length {
                return Some(exception(0x41, 0x03));
            }
            let client_mac = &payload[mac_start..mac_start + mac_length];

            let password_hash = Sha256::digest(MOCK_PASSWORD.as_bytes());
            let expected = hmac_sha256(&password_hash, &state.challenge);
            let valid = username == MOCK_USERNAME.as_bytes() && client_mac == expected.as_slice();

            if !valid {
                state.authenticated = false;
                return Some(vec![0x41, 0x25, 5, 1, 0]);
            }

            state.authenticated = true;
            let response_mac = hmac_sha256(&password_hash, client_challenge);
            let mut response = Vec::with_capacity(5 + response_mac.len());
            response.extend_from_slice(&[0x41, 0x25, 37, 0, 32]);
            response.extend_from_slice(&response_mac);
            Some(response)
        }
        _ => Some(exception(0x41, 0x01)),
    }
}

fn exception(function: u8, code: u8) -> Vec<u8> {
    vec![function | 0x80, code]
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

fn defaults() -> &'static HashMap<u16, u16> {
    static DEFAULTS: OnceLock<HashMap<u16, u16>> = OnceLock::new();
    DEFAULTS.get_or_init(build_defaults)
}

fn build_defaults() -> HashMap<u16, u16> {
    let mut map = HashMap::new();

    put_string(&mut map, 30_000, "SUN2000-5KTL-L1", 15);
    put_string(&mut map, 30_015, "HV2140000001", 10);
    put_string(&mut map, 30_025, "01075894", 10);
    put_string(&mut map, 30_035, "V100R001C00SPC180", 15);

    map.insert(30_070, 0x0101);
    map.insert(30_071, 2);
    map.insert(30_072, 2);
    put_u32(&mut map, 30_073, 5_000);
    put_u32(&mut map, 30_075, 5_000);
    put_u32(&mut map, 30_077, 5_500);

    map.insert(32_000, 0x0200);
    map.insert(32_003, 0x0200);

    put_i32(&mut map, 32_064, 4_500);
    for address in 32_066..=32_068 {
        map.insert(address, 2_300);
    }
    for address in 32_069..=32_071 {
        map.insert(address, 2_300);
    }
    put_i32(&mut map, 32_072, 12_300);
    put_i32(&mut map, 32_074, 0);
    put_i32(&mut map, 32_076, 0);
    put_i32(&mut map, 32_078, 4_600);
    put_i32(&mut map, 32_080, 4_400);
    put_i32(&mut map, 32_082, 0);
    map.insert(32_084, 1_000);
    map.insert(32_085, 5_001);
    map.insert(32_086, 9_760);
    map.insert(32_087, 423);
    map.insert(32_088, 2_000);
    map.insert(32_089, 0x0200);
    map.insert(32_090, 0);

    map.insert(32_016, 5_000);
    map.insert(32_017, 620);
    map.insert(32_018, 4_950);
    map.insert(32_019, 380);

    put_u32(&mut map, 32_106, 1_234_567);
    put_u32(&mut map, 32_114, 2_345);
    put_u32(&mut map, 32_116, 56_789);
    put_u32(&mut map, 32_118, 345_678);

    // Medidor DTSU666-H: 0,8 kW importando de la red.
    map.insert(37_100, 1);
    for address in [37_101, 37_103, 37_105] {
        put_i32(&mut map, address, 2_300);
    }
    for address in [37_107, 37_109, 37_111] {
        put_i32(&mut map, address, 1_230);
    }
    put_i32(&mut map, 37_113, -800);
    put_i32(&mut map, 37_115, 0);
    map.insert(37_117, 990);
    map.insert(37_118, 5_001);
    put_i32(&mut map, 37_119, 123_456);
    put_i32(&mut map, 37_121, 234_567);
    put_i32(&mut map, 37_132, -300);
    put_i32(&mut map, 37_134, -250);
    put_i32(&mut map, 37_136, -250);

    for address in 47_415..=47_418 {
        map.insert(address, 0);
    }

    map
}

fn put_string(map: &mut HashMap<u16, u16>, start: u16, text: &str, words: u16) {
    let bytes = text.as_bytes();
    for index in 0..words as usize {
        let high = bytes.get(index * 2).copied().unwrap_or(0);
        let low = bytes.get(index * 2 + 1).copied().unwrap_or(0);
        map.insert(start + index as u16, u16::from_be_bytes([high, low]));
    }
}

fn put_u32(map: &mut HashMap<u16, u16>, start: u16, value: u32) {
    map.insert(start, (value >> 16) as u16);
    map.insert(start + 1, value as u16);
}

fn put_i32(map: &mut HashMap<u16, u16>, start: u16, value: i32) {
    put_u32(map, start, value as u32);
}
