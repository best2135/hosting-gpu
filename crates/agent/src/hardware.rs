//! Reads specs and samples from sysinfo and NVML.

use std::{collections::BTreeMap, path::PathBuf, process::Command, time::Instant};

use nvml_wrapper::{
    Nvml,
    enum_wrappers::device::{Clock, TemperatureSensor},
};
use protocol::{
    CpuSpec, DiskSpec, Engine, EngineInstall, GpuSpec, GpuTelemetry, GpuVendor, HostSpec, Telemetry,
};
use sysinfo::{Disk, Disks, Networks, System};
use tracing::warn;

pub struct Hardware {
    system: System,
    disks: Disks,
    networks: Networks,
    nvml: Option<Nvml>,
    last_net: (Instant, u64, u64),
}

impl Hardware {
    pub fn new() -> anyhow::Result<Self> {
        let mut system = System::new()?;
        system.refresh_cpu_all();
        system.refresh_memory();
        let networks = Networks::new_with_refreshed_list()?;
        let last_net = (
            Instant::now(),
            total(&networks, |n| n.total_received()),
            total(&networks, |n| n.total_transmitted()),
        );
        let nvml = Nvml::init()
            .or_else(|_| {
                Nvml::builder()
                    .lib_path("libnvidia-ml.so.1".as_ref())
                    .init()
            })
            .inspect_err(|e| warn!("NVML unavailable, reporting no GPUs: {e}"))
            .ok();
        Ok(Hardware {
            system,
            disks: Disks::new_with_refreshed_list()?,
            networks,
            nvml,
            last_net,
        })
    }

    pub fn spec(&mut self, engines: &[EngineInstall]) -> HostSpec {
        self.disks.refresh(true);
        let cpus = self.system.cpus();
        HostSpec {
            hostname: System::host_name().unwrap_or_default(),
            os: System::long_os_version().unwrap_or_default(),
            kernel: System::kernel_version().unwrap_or_default(),
            agent_version: env!("CARGO_PKG_VERSION").into(),
            cpu: CpuSpec {
                model: cpus
                    .first()
                    .map(|c| c.brand().trim().to_string())
                    .unwrap_or_default(),
                physical_cores: System::physical_core_count().unwrap_or(0) as u32,
                threads: cpus.len() as u32,
                max_mhz: max_cpu_mhz().unwrap_or_else(|| {
                    cpus.iter().map(|c| c.frequency()).max().unwrap_or(0) as u32
                }),
            },
            ram_bytes: self.system.total_memory(),
            disks: local_disks(&self.disks)
                .map(|d| DiskSpec {
                    mount: d.mount_point().display().to_string(),
                    total_bytes: d.total_space(),
                })
                .collect(),
            gpus: self.gpu_specs(),
            engines: detect_blender()
                .into_iter()
                .chain(engines.iter().cloned())
                .collect(),
        }
    }

    fn gpu_specs(&self) -> Vec<GpuSpec> {
        let Some(nvml) = &self.nvml else {
            return vec![];
        };
        let driver_version = nvml.sys_driver_version().unwrap_or_default();
        let cuda_version = nvml
            .sys_cuda_driver_version()
            .ok()
            .map(|v| format!("{}.{}", v / 1000, v % 1000 / 10));
        (0..nvml.device_count().unwrap_or(0))
            .filter_map(|index| {
                let device = nvml
                    .device_by_index(index)
                    .inspect_err(|e| warn!("GPU {index}: {e}"))
                    .ok()?;
                Some(GpuSpec {
                    index,
                    uuid: device.uuid().unwrap_or_default(),
                    name: device.name().unwrap_or_default(),
                    vendor: GpuVendor::Nvidia,
                    vram_bytes: device.memory_info().map(|m| m.total).unwrap_or(0),
                    driver_version: driver_version.clone(),
                    cuda_version: cuda_version.clone(),
                    power_limit_w: device
                        .enforced_power_limit()
                        .ok()
                        .map(|mw| mw as f32 / 1000.0),
                })
            })
            .collect()
    }

    pub fn sample(&mut self) -> Telemetry {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.disks.refresh(false);
        self.networks.refresh(true);
        let now = Instant::now();
        let (rx, tx) = (
            total(&self.networks, |n| n.total_received()),
            total(&self.networks, |n| n.total_transmitted()),
        );
        let (then, last_rx, last_tx) = std::mem::replace(&mut self.last_net, (now, rx, tx));
        let secs = now.duration_since(then).as_secs_f64().max(1e-3);
        let rate = |now: u64, then: u64| (now.saturating_sub(then) as f64 / secs) as u64;
        Telemetry {
            at: protocol_now(),
            cpu_util_pct: self.system.global_cpu_usage(),
            ram_used_bytes: self.system.used_memory(),
            disk_free_bytes: local_disks(&self.disks).map(|d| d.available_space()).sum(),
            net_rx_bytes_per_s: rate(rx, last_rx),
            net_tx_bytes_per_s: rate(tx, last_tx),
            gpus: self.gpu_samples(),
        }
    }

    fn gpu_samples(&self) -> Vec<GpuTelemetry> {
        let Some(nvml) = &self.nvml else {
            return vec![];
        };
        (0..nvml.device_count().unwrap_or(0))
            .filter_map(|index| {
                let device = nvml.device_by_index(index).ok()?;
                Some(GpuTelemetry {
                    index,
                    util_pct: device
                        .utilization_rates()
                        .map(|u| u.gpu as f32)
                        .unwrap_or(0.0),
                    vram_used_bytes: device.memory_info().map(|m| m.used).unwrap_or(0),
                    temp_c: device
                        .temperature(TemperatureSensor::Gpu)
                        .map(|t| t as f32)
                        .unwrap_or(0.0),
                    power_w: device.power_usage().ok().map(|mw| mw as f32 / 1000.0),
                    sm_clock_mhz: device.clock_info(Clock::SM).ok(),
                    mem_clock_mhz: device.clock_info(Clock::Memory).ok(),
                    fan_pct: device.fan_speed(0).ok().map(|f| f as f32),
                })
            })
            .collect()
    }
}

fn protocol_now() -> protocol::UnixMs {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock before 1970")
        .as_millis() as i64
}

/// Byte counters summed over every interface except loopback.
fn total(networks: &Networks, counter: impl Fn(&sysinfo::NetworkData) -> u64) -> u64 {
    networks
        .iter()
        .filter(|(name, _)| name.as_os_str() != "lo")
        .map(|(_, data)| counter(data))
        .sum()
}

/// One entry per block device. Btrfs subvolumes and bind mounts show the same
/// device several times; keep its shortest mount point.
fn local_disks(disks: &Disks) -> impl Iterator<Item = &Disk> {
    let mut by_device: BTreeMap<&std::ffi::OsStr, &Disk> = BTreeMap::new();
    for disk in disks
        .iter()
        .filter(|d| !d.is_removable() && d.total_space() > 0)
    {
        let entry = by_device.entry(disk.name()).or_insert(disk);
        if disk.mount_point().as_os_str().len() < entry.mount_point().as_os_str().len() {
            *entry = disk;
        }
    }
    by_device.into_values()
}

fn max_cpu_mhz() -> Option<u32> {
    let khz =
        std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq").ok()?;
    Some(khz.trim().parse::<u32>().ok()? / 1000)
}

fn detect_blender() -> Option<EngineInstall> {
    let path = find_on_path("blender")?;
    let out = Command::new(&path).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text
        .lines()
        .find_map(|l| l.strip_prefix("Blender "))?
        .split_whitespace()
        .next()?
        .to_string();
    Some(EngineInstall {
        engine: Engine::Blender,
        version,
        path: path.display().to_string(),
    })
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}
