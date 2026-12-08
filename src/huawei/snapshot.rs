use chrono::Local;
use tracing::warn;

use crate::modbus::ModbusError;

use super::client::HuaweiClient;
use super::decode;
use super::model::{DeviceInfo, ExportState, LiveData, Snapshot};
use super::registers;

pub async fn read_export_state(client: &mut HuaweiClient) -> Result<ExportState, ModbusError> {
    let words = client
        .read_holding_registers(registers::EXPORT_BATCH.0, registers::EXPORT_BATCH.1)
        .await?;
    Ok(decode::decode_export(&words))
}

pub async fn read_full(
    client: &mut HuaweiClient,
    info: DeviceInfo,
) -> Result<Snapshot, ModbusError> {
    let state_words = client
        .read_holding_registers(registers::STATE_BATCH.0, registers::STATE_BATCH.1)
        .await?;
    let fast_words = client
        .read_holding_registers(registers::FAST_BATCH.0, registers::FAST_BATCH.1)
        .await?;
    let energy_words = client
        .read_holding_registers(registers::ENERGY_BATCH.0, registers::ENERGY_BATCH.1)
        .await?;

    let pv_words = match client
        .read_holding_registers(registers::PV_BATCH.0, registers::PV_BATCH.1)
        .await
    {
        Ok(words) => words,
        Err(error) if error.is_illegal_address() => {
            warn!("el inversor no soporta el bloque de strings PV: {error}");
            Vec::new()
        }
        Err(error) => return Err(error),
    };

    let export = match read_export_state(client).await {
        Ok(state) => Some(state),
        Err(error) if error.is_illegal_address() => {
            warn!("el inversor no soporta el bloque de límite de exportación: {error}");
            None
        }
        Err(error) => return Err(error),
    };

    let meter = match client
        .read_holding_registers(
            registers::POWER_METER_BATCH.0,
            registers::POWER_METER_BATCH.1,
        )
        .await
    {
        Ok(words) => Some(decode::decode_power_meter(&words)),
        Err(error) if error.is_illegal_address() => {
            warn!("el inversor no expone el bloque del medidor de red: {error}");
            None
        }
        Err(error) => return Err(error),
    };

    let mut live = LiveData::default();
    decode::apply_state(&mut live, &state_words);
    decode::apply_fast(&mut live, &fast_words);
    decode::apply_energy(&mut live, &energy_words);
    live.pv = decode::decode_pv(&pv_words, info.nb_pv_strings);

    Ok(Snapshot {
        at: Local::now(),
        info,
        live,
        meter,
        export,
    })
}
