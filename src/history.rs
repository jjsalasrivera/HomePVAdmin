//! Histórico en memoria para las gráficas de la TUI.

use std::collections::VecDeque;

use chrono::{DateTime, Duration, Local, NaiveDate, Timelike};

#[derive(Debug, Clone)]
pub struct Sample {
    pub at: DateTime<Local>,
    pub pv_w: f64,
    pub ac_w: f64,
    /// Potencia consumida por la vivienda (producción AC menos vertido neto).
    pub house_w: f64,
    /// Potencia importada de la red (siempre >= 0).
    pub import_w: f64,
    /// Potencia exportada a la red (siempre >= 0).
    pub export_w: f64,
    /// Contador acumulado de energía importada de red (kWh), si hay medidor.
    pub energy_imported_kwh: Option<f64>,
    /// Contador acumulado de energía exportada a red (kWh), si hay medidor.
    pub energy_exported_kwh: Option<f64>,
    pub limit_w: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct History {
    samples: VecDeque<Sample>,
    capacity: usize,
}

impl History {
    pub fn new(capacity: usize) -> Self {
        Self {
            samples: VecDeque::with_capacity(capacity.max(1)),
            capacity: capacity.max(1),
        }
    }

    /// Delta del contador de energía importada de red en la ventana cargada.
    /// Devuelve `None` si no hay lecturas de contador suficientes.
    pub fn energy_imported_delta_kwh(&self) -> Option<f64> {
        energy_delta(self.samples.iter(), |s| s.energy_imported_kwh)
    }

    /// Delta del contador de energía exportada a red en la ventana cargada.
    pub fn energy_exported_delta_kwh(&self) -> Option<f64> {
        energy_delta(self.samples.iter(), |s| s.energy_exported_kwh)
    }

    pub fn from_samples(capacity: usize, samples: Vec<Sample>) -> Self {
        let capacity = capacity.max(samples.len()).max(1);
        let mut history = Self::new(capacity);
        history.samples.extend(samples);
        history
    }

    pub fn push(&mut self, sample: Sample) {
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn latest(&self) -> Option<&Sample> {
        self.samples.back()
    }

    /// Reduce las muestras de los últimos `minutes` a `width` puntos y los
    /// devuelve como `(minuto, valor)` listos para una gráfica de líneas.
    ///
    /// El eje X va de `0` (inicio de la ventana) a `minutes` (ahora). Los
    /// valores se recortan a cero porque las gráficas muestran flujos de
    /// potencia no negativos.
    pub fn series<F>(&self, minutes: i64, width: usize, extract: F) -> Vec<(f64, f64)>
    where
        F: Fn(&Sample) -> f64,
    {
        let minutes = minutes.max(1);
        let cutoff = Local::now() - Duration::minutes(minutes);
        let span_minutes = minutes as f64;
        self.series_since(cutoff, span_minutes, width, extract)
    }

    /// Reduce las muestras desde `start` a `width` puntos.
    ///
    /// El eje X va de `0` (en `start`) a `span_minutes` (fin de la ventana).
    pub fn series_since<F>(
        &self,
        start: DateTime<Local>,
        span_minutes: f64,
        width: usize,
        extract: F,
    ) -> Vec<(f64, f64)>
    where
        F: Fn(&Sample) -> f64,
    {
        if width == 0 {
            return Vec::new();
        }
        let span_minutes = if span_minutes > 0.0 {
            span_minutes
        } else {
            1.0
        };
        let values: Vec<(f64, f64)> = self
            .samples
            .iter()
            .filter(|sample| sample.at >= start)
            .map(|sample| {
                let x = ((sample.at - start).num_milliseconds() as f64 / 60_000.0)
                    .clamp(0.0, span_minutes);
                (x, extract(sample).max(0.0))
            })
            .collect();

        Self::reduce(values, width)
    }

    /// Devuelve las muestras de un día usando minutos desde la medianoche local
    /// como eje X, siempre con un intervalo de 24 horas.
    pub fn series_for_day<F>(&self, date: NaiveDate, width: usize, extract: F) -> Vec<(f64, f64)>
    where
        F: Fn(&Sample) -> f64,
    {
        if width == 0 {
            return Vec::new();
        }
        let values = self
            .samples
            .iter()
            .filter(|sample| sample.at.date_naive() == date)
            .map(|sample| {
                let x = sample.at.time().num_seconds_from_midnight() as f64 / 60.0;
                (x, extract(sample).max(0.0))
            })
            .collect();
        Self::reduce(values, width)
    }

    fn reduce(values: Vec<(f64, f64)>, width: usize) -> Vec<(f64, f64)> {
        if values.is_empty() {
            return Vec::new();
        }
        if values.len() <= width {
            return values;
        }

        let chunk = (values.len() as f64 / width as f64).ceil() as usize;
        values
            .chunks(chunk.max(1))
            .take(width)
            .map(|chunk| {
                let x = chunk.iter().map(|(x, _)| *x).sum::<f64>() / chunk.len() as f64;
                let y = chunk.iter().map(|(_, y)| *y).sum::<f64>() / chunk.len() as f64;
                (x, y)
            })
            .collect()
    }
}

fn energy_delta<'a>(
    samples: impl Iterator<Item = &'a Sample>,
    extract: impl Fn(&Sample) -> Option<f64>,
) -> Option<f64> {
    let mut first: Option<f64> = None;
    let mut last: Option<f64> = None;
    for value in samples.filter_map(extract) {
        if first.is_none() {
            first = Some(value);
        }
        last = Some(value);
    }
    match (first, last) {
        (Some(start), Some(end)) if end >= start => Some(end - start),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(seconds_ago: i64, pv_w: f64) -> Sample {
        Sample {
            at: Local::now() - Duration::seconds(seconds_ago),
            pv_w,
            ac_w: pv_w,
            house_w: pv_w,
            import_w: 0.0,
            export_w: 0.0,
            energy_imported_kwh: None,
            energy_exported_kwh: None,
            limit_w: None,
        }
    }

    #[test]
    fn keeps_capacity() {
        let mut history = History::new(2);
        history.push(sample(3, 1.0));
        history.push(sample(2, 2.0));
        history.push(sample(1, 3.0));
        assert_eq!(history.len(), 2);
        assert_eq!(history.latest().unwrap().pv_w, 3.0);
    }

    #[test]
    fn downsamples_to_width() {
        let mut history = History::new(100);
        for index in 0..50 {
            history.push(sample(index, index as f64));
        }
        let data = history.series(60, 10, |sample| sample.pv_w);
        assert!(data.len() <= 10);
        assert!(!data.is_empty());
        assert!(data.iter().all(|(x, y)| *x >= 0.0 && *y >= 0.0));
    }

    #[test]
    fn empty_history_returns_empty_series() {
        let history = History::new(10);
        assert!(history.series(60, 10, |sample| sample.pv_w).is_empty());
    }

    #[test]
    fn day_series_excludes_samples_from_other_dates() {
        let now = Local::now();
        let mut history = History::new(10);
        history.push(Sample {
            at: now,
            pv_w: 1.0,
            ac_w: 1.0,
            house_w: 1.0,
            import_w: 0.0,
            export_w: 0.0,
            energy_imported_kwh: None,
            energy_exported_kwh: None,
            limit_w: None,
        });
        history.push(Sample {
            at: now - Duration::days(1),
            pv_w: 2.0,
            ac_w: 2.0,
            house_w: 2.0,
            import_w: 0.0,
            export_w: 0.0,
            energy_imported_kwh: None,
            energy_exported_kwh: None,
            limit_w: None,
        });

        let series = history.series_for_day(now.date_naive(), 10, |sample| sample.pv_w);
        assert_eq!(series.len(), 1);
        let expected_x = now.time().num_seconds_from_midnight() as f64 / 60.0;
        assert!((series[0].0 - expected_x).abs() < 1.0);
    }

    #[test]
    fn energy_imported_delta_uses_counter_difference() {
        let mut history = History::new(10);
        let mut a = sample(10, 0.0);
        a.energy_imported_kwh = Some(100.0);
        a.energy_exported_kwh = Some(50.0);
        let mut b = sample(5, 0.0);
        b.energy_imported_kwh = Some(101.5);
        b.energy_exported_kwh = Some(50.2);
        history.push(a);
        history.push(b);
        assert_eq!(history.energy_imported_delta_kwh(), Some(1.5));
        let exported = history.energy_exported_delta_kwh().unwrap();
        assert!((exported - 0.2).abs() < 0.0001);
    }
}
