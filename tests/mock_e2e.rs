use std::time::Duration;

use homepvadmin::config::{Config, Framing};
use homepvadmin::huawei::client::{Credentials, HuaweiClient};
use homepvadmin::huawei::commands::{ExportCommand, execute_export};
use homepvadmin::huawei::snapshot::{read_export_state, read_full};

fn mock_config(port: u16) -> Config {
    let mut config = Config::default();
    config.connection.host = "127.0.0.1".to_string();
    config.connection.port = port;
    config.connection.unit_id = 1;
    config.connection.timeout_ms = 2_000;
    config.connection.connect_timeout_ms = 2_000;
    config.control.read_only = false;
    config.logging.telemetry = false;
    config.logging.audit = false;
    config
}

fn credentials() -> Option<Credentials> {
    Some(Credentials::new("installer", "00000a"))
}

#[tokio::test]
async fn reads_identity_and_live_data() {
    let (port, handle) = homepvadmin::mock::spawn(1).await.unwrap();
    let config = mock_config(port);
    let mut client = HuaweiClient::new(config.connection.clone(), credentials());

    let info = client.connect().await.unwrap();
    assert_eq!(info.model, "SUN2000-5KTL-L1");
    assert_eq!(info.serial, "HV2140000001");
    assert_eq!(info.pmax_w, Some(5_000));
    assert!(client.logged_in(), "el login del mock debería funcionar");

    let snapshot = read_full(&mut client, info).await.unwrap();
    let meter = snapshot.meter.as_ref().expect("el mock expone el medidor");
    assert_eq!(meter.status, Some(1));
    assert_eq!(meter.active_power_w, Some(-800));
    assert_eq!(meter.energy_imported_kwh, Some(2345.67));
    assert_eq!(meter.energy_exported_kwh, Some(1234.56));
    assert_eq!(snapshot.live.day_peak_power_w, Some(4_600));
    assert_eq!(snapshot.live.energy_yearly_kwh, Some(3456.78));

    let export = read_export_state(&mut client).await.unwrap();
    assert_eq!(export.mode, 0);
    assert!(export.summary().contains("Sin límite"));

    handle.abort();
}

#[tokio::test]
async fn rtu_over_tcp_round_trip() {
    let (port, handle) = homepvadmin::mock::spawn_with_framing(0, Framing::Rtu)
        .await
        .unwrap();
    let mut config = mock_config(port);
    config.connection.unit_id = 0;
    config.connection.framing = Framing::Rtu;

    let mut client = HuaweiClient::new(config.connection.clone(), credentials());
    let info = client.connect().await.unwrap();
    assert_eq!(info.model, "SUN2000-5KTL-L1");
    assert!(client.logged_in(), "el login RTU debería funcionar");

    let export = read_export_state(&mut client).await.unwrap();
    assert_eq!(export.mode, 0);

    let outcome =
        execute_export(&mut client, &config, ExportCommand::SetWatts(3_000), |_| {}).await;
    assert!(outcome.success, "falló: {}", outcome.message);

    let state = read_export_state(&mut client).await.unwrap();
    assert_eq!(state.mode, 6);
    assert_eq!(state.limit_w, 3_000);

    handle.abort();
}

#[tokio::test]
async fn export_limit_by_watts_round_trip() {
    let (port, handle) = homepvadmin::mock::spawn(1).await.unwrap();
    let config = mock_config(port);
    let mut client = HuaweiClient::new(config.connection.clone(), credentials());
    client.connect().await.unwrap();

    let outcome =
        execute_export(&mut client, &config, ExportCommand::SetWatts(3_000), |_| {}).await;
    assert!(outcome.success, "falló: {}", outcome.message);

    let state = read_export_state(&mut client).await.unwrap();
    assert_eq!(state.mode, 6);
    assert_eq!(state.limit_w, 3_000);

    handle.abort();
}

#[tokio::test]
async fn zero_and_unlimited_round_trip() {
    let (port, handle) = homepvadmin::mock::spawn(1).await.unwrap();
    let config = mock_config(port);
    let mut client = HuaweiClient::new(config.connection.clone(), credentials());
    client.connect().await.unwrap();

    let zero = execute_export(&mut client, &config, ExportCommand::SetWatts(2_000), |_| {}).await;
    assert!(zero.success);
    let zero = execute_export(&mut client, &config, ExportCommand::Zero, |_| {}).await;
    assert!(zero.success, "{}", zero.message);
    assert_eq!(read_export_state(&mut client).await.unwrap().mode, 5);

    let unlimited = execute_export(&mut client, &config, ExportCommand::Unlimited, |_| {}).await;
    assert!(unlimited.success, "{}", unlimited.message);
    assert_eq!(read_export_state(&mut client).await.unwrap().mode, 0);

    handle.abort();
}

#[tokio::test]
async fn read_only_blocks_writes() {
    let (port, handle) = homepvadmin::mock::spawn(1).await.unwrap();
    let mut config = mock_config(port);
    config.control.read_only = true;

    let mut client = HuaweiClient::new(config.connection.clone(), credentials());
    client.connect().await.unwrap();

    let outcome =
        execute_export(&mut client, &config, ExportCommand::SetWatts(3_000), |_| {}).await;
    assert!(!outcome.success);
    assert_eq!(read_export_state(&mut client).await.unwrap().mode, 0);

    handle.abort();
}

#[tokio::test]
async fn writes_fail_without_installer_login() {
    let (port, handle) = homepvadmin::mock::spawn(1).await.unwrap();
    let config = mock_config(port);

    let mut client = HuaweiClient::new(
        config.connection.clone(),
        Some(Credentials::new("installer", "contraseña-incorrecta")),
    );
    client.connect().await.unwrap();
    assert!(!client.logged_in());

    let outcome =
        execute_export(&mut client, &config, ExportCommand::SetWatts(3_000), |_| {}).await;
    assert!(!outcome.success);
    handle.abort();
}

#[tokio::test]
async fn rejects_watts_above_pmax() {
    let (port, handle) = homepvadmin::mock::spawn(1).await.unwrap();
    let config = mock_config(port);
    let mut client = HuaweiClient::new(config.connection.clone(), credentials());
    client.connect().await.unwrap();

    let outcome =
        execute_export(&mut client, &config, ExportCommand::SetWatts(6_000), |_| {}).await;
    assert!(!outcome.success);
    assert_eq!(read_export_state(&mut client).await.unwrap().mode, 0);
    handle.abort();
}

#[tokio::test]
async fn modbus_tcp_client_has_generous_timeout_and_reads_registers() {
    let (port, handle) = homepvadmin::mock::spawn(1).await.unwrap();
    let mut client = homepvadmin::modbus::ModbusTcpClient::connect(
        "127.0.0.1",
        port,
        1,
        Duration::from_secs(2),
        Duration::from_secs(2),
    )
    .await
    .unwrap();

    let words = client.read_holding_registers(30_000, 15).await.unwrap();
    assert_eq!(words.len(), 15);
    handle.abort();
}
