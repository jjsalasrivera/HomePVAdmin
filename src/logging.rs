//! Registro local: log de aplicación, auditoría de comandos y telemetría (SQLite).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

use crate::history::Sample;
use crate::huawei::Snapshot;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterChange {
    pub address: u16,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub at: String,
    pub action: String,
    pub result: String,
    pub registers: Vec<RegisterChange>,
    pub message: Option<String>,
}

pub fn append_audit(dir: &Path, entry: &AuditEntry) -> Result<()> {
    fs::create_dir_all(dir)
        .with_context(|| format!("no se pudo crear el directorio de logs {}", dir.display()))?;
    let path = dir.join("audit.jsonl");
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("no se pudo abrir {}", path.display()))?;
    let line = serde_json::to_string(entry).context("no se pudo serializar la auditoría")?;
    writeln!(file, "{line}").with_context(|| format!("no se pudo escribir {}", path.display()))?;
    Ok(())
}

fn telemetry_row(
    snapshot: &Snapshot,
) -> (
    String,
    i64,
    Option<i32>,
    Option<i32>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<i32>,
    Option<i32>,
    Option<i32>,
    Option<f64>,
    Option<i32>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
) {
    let live = &snapshot.live;
    let (mode, limit_w, limit_pct) = match &snapshot.export {
        Some(export) => (
            Some(export.mode as i32),
            Some(export.limit_w),
            Some(export.limit_pct),
        ),
        None => (None, None, None),
    };
    let grid_power_w = snapshot.net_meter_power_w();
    let house_power_w = snapshot.house_power_w();
    let (energy_exported_kwh, energy_imported_kwh) = match &snapshot.meter {
        Some(meter) => (meter.energy_exported_kwh, meter.energy_imported_kwh),
        None => (None, None),
    };
    (
        snapshot.at.to_rfc3339(),
        snapshot.at.timestamp(),
        live.input_power_w,
        live.active_power_w,
        live.grid_frequency_hz,
        live.internal_temp_c,
        live.efficiency_pct,
        live.energy_daily_kwh,
        live.energy_total_kwh,
        live.device_status.map(|v| v as i32),
        mode,
        limit_w,
        limit_pct,
        grid_power_w,
        house_power_w,
        energy_exported_kwh,
        energy_imported_kwh,
    )
}

fn open_telemetry_db(dir: &Path) -> Result<rusqlite::Connection> {
    let db_path = dir.join("telemetry.db");
    let conn = rusqlite::Connection::open(&db_path)
        .with_context(|| format!("no se pudo abrir {}", db_path.display()))?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         CREATE TABLE IF NOT EXISTS samples (
            ts TEXT NOT NULL,
            ts_epoch INTEGER NOT NULL,
            pv_power_w INTEGER,
            active_power_w INTEGER,
            grid_frequency_hz REAL,
            temperature_c REAL,
            efficiency_pct REAL,
            energy_daily_kwh REAL,
            energy_total_kwh REAL,
            status INTEGER,
            export_mode INTEGER,
            export_limit_w INTEGER,
            export_limit_pct REAL,
            grid_power_w INTEGER,
            house_power_w REAL,
            energy_exported_kwh REAL,
            energy_imported_kwh REAL
         );
         CREATE INDEX IF NOT EXISTS idx_samples_ts ON samples(ts_epoch);",
    )
    .context("no se pudo inicializar telemetry.db")?;
    // Migración ligera para DBs antiguas sin columnas de energía del medidor.
    for column in [
        "ALTER TABLE samples ADD COLUMN energy_exported_kwh REAL",
        "ALTER TABLE samples ADD COLUMN energy_imported_kwh REAL",
    ] {
        match conn.execute(column, []) {
            Ok(_) => {}
            Err(err) if err.to_string().contains("duplicate column name") => {}
            Err(err) => return Err(err).context("no se pudo migrar telemetry.db"),
        }
    }
    Ok(conn)
}

pub fn append_telemetry(dir: &Path, snapshot: &Snapshot) -> Result<()> {
    fs::create_dir_all(dir)
        .with_context(|| format!("no se pudo crear el directorio de logs {}", dir.display()))?;
    let conn = open_telemetry_db(dir)?;
    let (
        ts,
        ts_epoch,
        pv,
        ac,
        freq,
        temp,
        eff,
        eday,
        etotal,
        status,
        mode,
        limit_w,
        limit_pct,
        grid_w,
        house_w,
        eexp,
        eimp,
    ) = telemetry_row(snapshot);
    conn.execute(
        "INSERT INTO samples (ts, ts_epoch, pv_power_w, active_power_w, grid_frequency_hz, temperature_c, efficiency_pct, energy_daily_kwh, energy_total_kwh, status, export_mode, export_limit_w, export_limit_pct, grid_power_w, house_power_w, energy_exported_kwh, energy_imported_kwh)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        rusqlite::params![ts, ts_epoch, pv, ac, freq, temp, eff, eday, etotal, status, mode, limit_w, limit_pct, grid_w, house_w, eexp, eimp],
    )
    .context("no se pudo insertar muestra en telemetry.db")?;
    Ok(())
}

/// Carga las muestras de una fecha local concreta.
pub fn load_history_for_day(dir: &Path, date: NaiveDate) -> Result<Vec<Sample>> {
    let db_path = dir.join("telemetry.db");
    if !db_path.exists() {
        return Ok(Vec::new());
    }

    let start = local_midnight_epoch(date)?;
    let end_date = date
        .succ_opt()
        .context("no se pudo calcular el día siguiente")?;
    let end = local_midnight_epoch(end_date)?;

    let conn = open_telemetry_db(dir)?;
    let mut stmt = conn.prepare(
        "SELECT ts, pv_power_w, active_power_w, grid_power_w, house_power_w, energy_exported_kwh, energy_imported_kwh
         FROM samples WHERE ts_epoch >= ?1 AND ts_epoch < ?2 ORDER BY ts_epoch ASC",
    )?;
    let rows = stmt.query_map([start, end], |row| {
        let ts: String = row.get(0)?;
        let pv: Option<f64> = row.get::<_, Option<f64>>(1)?;
        let ac: Option<f64> = row.get::<_, Option<f64>>(2)?;
        let grid: Option<i32> = row.get(3)?;
        let house: Option<f64> = row.get(4)?;
        let energy_exported_kwh: Option<f64> = row.get(5)?;
        let energy_imported_kwh: Option<f64> = row.get(6)?;
        Ok((ts, pv, ac, grid, house, energy_exported_kwh, energy_imported_kwh))
    })?;

    let mut samples = Vec::new();
    for row in rows {
        let (ts, pv, ac, grid, house, energy_exported_kwh, energy_imported_kwh) = row?;
        let Ok(ts) = DateTime::parse_from_rfc3339(&ts) else {
            continue;
        };
        let at: DateTime<Local> = ts.with_timezone(&Local);
        if at.date_naive() != date {
            continue;
        }
        let pv_w = pv.unwrap_or(0.0);
        let ac_w = ac.unwrap_or(0.0);
        let (import_w, export_w) = match grid {
            Some(p) if p > 0 => (0.0, p as f64),
            Some(p) => ((-p) as f64, 0.0),
            None => (0.0, 0.0),
        };
        let house_w = house.unwrap_or_else(|| match grid {
            Some(m) => (ac_w - m as f64).max(0.0),
            None => ac_w.max(0.0),
        });
        samples.push(Sample {
            at,
            pv_w,
            ac_w,
            house_w,
            import_w,
            export_w,
            energy_imported_kwh,
            energy_exported_kwh,
            limit_w: None,
        });
    }

    Ok(samples)
}

fn local_midnight_epoch(date: NaiveDate) -> Result<i64> {
    let midnight = date.and_hms_opt(0, 0, 0).context("fecha local inválida")?;
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map(|datetime| datetime.timestamp())
        .context("no se pudo resolver la medianoche local")
}

/// Inicializa `tracing`. Con directorio escribe sólo a fichero (la TUI no
/// puede compartir stderr); sin directorio escribe a stderr para CLI.
pub fn init_logging(dir: Option<&Path>, verbosity: u8) -> Result<Option<WorkerGuard>> {
    let level = match verbosity {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("homepvadmin={level},warn")));

    match dir {
        Some(dir) => {
            fs::create_dir_all(dir).with_context(|| {
                format!("no se pudo crear el directorio de logs {}", dir.display())
            })?;
            let appender = tracing_appender::rolling::daily(dir, "homepvadmin.log");
            let (writer, guard) = tracing_appender::non_blocking(appender);
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(writer)
                .with_ansi(false)
                .init();
            Ok(Some(guard))
        }
        None => {
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr)
                .init();
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_table_creation_creates_timestamp_index() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_telemetry_db(dir.path()).unwrap();

        let index_exists: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM sqlite_master
                    WHERE type = 'index' AND name = 'idx_samples_ts'
                )",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert!(index_exists);
    }

    #[test]
    fn loads_only_samples_from_the_requested_local_day() {
        let dir = tempfile::tempdir().unwrap();
        let date = NaiveDate::from_ymd_opt(2024, 1, 15).unwrap();
        let at_time = |hour, minute| {
            let local = date.and_hms_opt(hour, minute, 0).unwrap();
            Local.from_local_datetime(&local).single().unwrap()
        };
        let midnight = at_time(0, 0);
        let first = at_time(1, 0);
        let last = at_time(23, 59);
        let following_day = Local
            .from_local_datetime(&date.succ_opt().unwrap().and_hms_opt(0, 0, 0).unwrap())
            .single()
            .unwrap();

        let conn = open_telemetry_db(dir.path()).unwrap();
        for at in [midnight, first, last, following_day] {
            conn.execute(
                "INSERT INTO samples (ts, ts_epoch, pv_power_w, active_power_w, grid_power_w, house_power_w)
                     VALUES (?1, ?2, 1000, 900, 100, 800)",
                rusqlite::params![at.to_rfc3339(), at.timestamp()],
            )
            .unwrap();
        }

        let samples = load_history_for_day(dir.path(), date).unwrap();
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[0].at, midnight);
        assert_eq!(samples[1].at, first);
        assert_eq!(samples[2].at, last);
        assert_eq!(samples[0].ac_w, 900.0);
    }
}
