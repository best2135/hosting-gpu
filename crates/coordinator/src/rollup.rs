//! Folds one-second samples into one-minute `TelemetryRollup`s.

use std::collections::BTreeMap;

use protocol::{GpuRollup, Telemetry, TelemetryRollup, UnixMs};

pub const MINUTE_MS: UnixMs = 60_000;

pub fn minute_of(at: UnixMs) -> UnixMs {
    at.div_euclid(MINUTE_MS) * MINUTE_MS
}

/// Sums, counts and maxima of some samples of one minute. Two folds of the
/// same minute merge by adding counts and sums and taking maxima, which is how
/// the store combines a minute flushed more than once.
#[derive(Debug, Clone, PartialEq)]
pub struct MinuteFold {
    pub minute: UnixMs,
    pub samples: u32,
    pub cpu_sum: f64,
    pub ram_max: u64,
    pub gpus: BTreeMap<u32, GpuFold>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpuFold {
    pub samples: u32,
    pub util_sum: f64,
    pub vram_max: u64,
    pub temp_max: f32,
    pub power_sum: f64,
    pub power_samples: u32,
}

impl MinuteFold {
    pub fn new(sample: &Telemetry) -> Self {
        let mut fold = MinuteFold {
            minute: minute_of(sample.at),
            samples: 0,
            cpu_sum: 0.0,
            ram_max: 0,
            gpus: BTreeMap::new(),
        };
        fold.add(sample);
        fold
    }

    /// Adds `sample` to this minute, or returns the finished fold and starts the
    /// sample's minute when the sample belongs to a later one. A sample from an
    /// earlier minute (agent clock stepped back) stays in the open minute.
    pub fn push(&mut self, sample: &Telemetry) -> Option<MinuteFold> {
        if minute_of(sample.at) > self.minute {
            Some(std::mem::replace(self, MinuteFold::new(sample)))
        } else {
            self.add(sample);
            None
        }
    }

    fn add(&mut self, sample: &Telemetry) {
        self.samples += 1;
        self.cpu_sum += f64::from(sample.cpu_util_pct);
        self.ram_max = self.ram_max.max(sample.ram_used_bytes);
        for gpu in &sample.gpus {
            let fold = self.gpus.entry(gpu.index).or_default();
            fold.samples += 1;
            fold.util_sum += f64::from(gpu.util_pct);
            fold.vram_max = fold.vram_max.max(gpu.vram_used_bytes);
            fold.temp_max = fold.temp_max.max(gpu.temp_c);
            if let Some(power) = gpu.power_w {
                fold.power_sum += f64::from(power);
                fold.power_samples += 1;
            }
        }
    }

    pub fn close(self) -> TelemetryRollup {
        TelemetryRollup {
            minute: self.minute,
            cpu_util_avg: (self.cpu_sum / f64::from(self.samples)) as f32,
            ram_used_max: self.ram_max,
            gpus: self
                .gpus
                .into_iter()
                .map(|(index, g)| GpuRollup {
                    index,
                    util_avg: (g.util_sum / f64::from(g.samples)) as f32,
                    vram_used_max: g.vram_max,
                    temp_max: g.temp_max,
                    power_avg: (g.power_samples > 0)
                        .then(|| (g.power_sum / f64::from(g.power_samples)) as f32),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use protocol::GpuTelemetry;

    use super::*;

    pub fn sample(at: UnixMs, cpu: f32, ram: u64, gpus: Vec<GpuTelemetry>) -> Telemetry {
        Telemetry {
            at,
            cpu_util_pct: cpu,
            ram_used_bytes: ram,
            disk_free_bytes: 0,
            net_rx_bytes_per_s: 0,
            net_tx_bytes_per_s: 0,
            gpus,
        }
    }

    pub fn gpu(index: u32, util: f32, vram: u64, temp: f32, power: Option<f32>) -> GpuTelemetry {
        GpuTelemetry {
            index,
            util_pct: util,
            vram_used_bytes: vram,
            temp_c: temp,
            power_w: power,
            sm_clock_mhz: None,
            mem_clock_mhz: None,
            fan_pct: None,
        }
    }

    const T0: UnixMs = 1_700_000_040_000; // a minute boundary

    #[test]
    fn a_minute_closes_when_the_next_minute_starts() {
        let mut fold = MinuteFold::new(&sample(
            T0 + 1_000,
            10.0,
            100,
            vec![gpu(0, 20.0, 5, 40.0, Some(100.0))],
        ));
        assert_eq!(
            fold.push(&sample(
                T0 + 30_000,
                30.0,
                300,
                vec![gpu(0, 60.0, 9, 55.0, Some(200.0))]
            )),
            None
        );
        assert_eq!(
            fold.push(&sample(
                T0 + 59_999,
                20.0,
                200,
                vec![gpu(0, 40.0, 7, 50.0, None)]
            )),
            None
        );

        let closed = fold
            .push(&sample(T0 + 60_000, 99.0, 999, vec![]))
            .map(MinuteFold::close);

        assert_eq!(
            closed,
            Some(TelemetryRollup {
                minute: T0,
                cpu_util_avg: 20.0,
                ram_used_max: 300,
                gpus: vec![GpuRollup {
                    index: 0,
                    util_avg: 40.0,
                    vram_used_max: 9,
                    temp_max: 55.0,
                    power_avg: Some(150.0),
                }],
            })
        );
        let next = fold.close();
        assert_eq!(next.minute, T0 + 60_000);
        assert_eq!(next.cpu_util_avg, 99.0);
        assert!(next.gpus.is_empty());
    }

    #[test]
    fn each_gpu_is_averaged_over_the_samples_that_reported_it() {
        let mut fold = MinuteFold::new(&sample(
            T0,
            0.0,
            0,
            vec![gpu(0, 10.0, 1, 30.0, None), gpu(1, 80.0, 2, 70.0, None)],
        ));
        fold.push(&sample(
            T0 + 1_000,
            0.0,
            0,
            vec![gpu(0, 30.0, 1, 30.0, None)],
        ));

        let rollup = fold.close();

        assert_eq!(rollup.gpus.len(), 2);
        assert_eq!(rollup.gpus[0].util_avg, 20.0);
        assert_eq!(rollup.gpus[1].util_avg, 80.0);
        assert_eq!(rollup.gpus[1].power_avg, None);
    }

    #[test]
    fn a_sample_from_an_earlier_minute_does_not_close_the_open_one() {
        let mut fold = MinuteFold::new(&sample(T0 + 60_000, 10.0, 0, vec![]));

        assert_eq!(fold.push(&sample(T0 + 59_000, 30.0, 0, vec![])), None);

        let rollup = fold.close();
        assert_eq!(rollup.minute, T0 + 60_000);
        assert_eq!(rollup.cpu_util_avg, 20.0);
    }
}
