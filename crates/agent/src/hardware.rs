//! Reads specs and samples from sysinfo and NVML.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::Read,
    net::Ipv4Addr,
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

use nvml_wrapper::{
    Nvml,
    enum_wrappers::device::{Clock, TemperatureSensor},
};
use protocol::{
    CpuSpec, DiskSpec, EngineInstall, GpuSpec, GpuTelemetry, GpuVendor, HostCapabilities, HostSpec,
    Telemetry,
};
use sysinfo::{Disk, Disks, Networks, System};
use tokio::sync::watch;
use tracing::warn;

pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_OUTPUT_LIMIT: u64 = 256 * 1024;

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

    pub fn spec(
        &mut self,
        engines: Vec<EngineInstall>,
        capabilities: HostCapabilities,
    ) -> HostSpec {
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
            engines,
            capabilities,
            build: None,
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

pub(crate) fn protocol_now() -> protocol::UnixMs {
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

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
}

pub(crate) fn detect_capabilities(probe: &Probe) -> HostCapabilities {
    std::thread::scope(|s| {
        let docker_job = s.spawn(|| {
            let Some((status, stdout, _)) = probe.run("docker", &["info"], PROBE_TIMEOUT) else {
                return (false, false);
            };
            if !status.success() {
                return (false, false);
            }
            let docker_gpu = parse_docker_info_has_nvidia(&stdout)
                || find_on_path("nvidia-ctk").is_some()
                || find_on_path("nvidia-container-runtime").is_some();
            (true, docker_gpu)
        });

        let ffmpeg_job = s.spawn(|| {
            probe
                .run("ffmpeg", &["-version"], PROBE_TIMEOUT)
                .is_some_and(|(status, _, _)| status.success())
        });

        let python_job = s.spawn(|| {
            let (status, stdout, stderr) = probe.run("python3", &["--version"], PROBE_TIMEOUT)?;
            if !status.success() {
                return None;
            }
            parse_python_version(&stdout).or_else(|| parse_python_version(&stderr))
        });

        let tailscale_job = s.spawn(|| {
            let (status, stdout, _) = probe.run("tailscale", &["ip", "-4"], PROBE_TIMEOUT)?;
            if !status.success() {
                return None;
            }
            parse_tailscale_ipv4(&stdout)
        });

        let (docker, docker_gpu) = docker_job.join().unwrap_or((false, false));
        let ffmpeg = ffmpeg_job.join().unwrap_or(false);
        let python = python_job.join().unwrap_or(None);
        let tailscale_ip = tailscale_job.join().unwrap_or(None);

        HostCapabilities {
            docker,
            docker_gpu,
            ffmpeg,
            python,
            tailscale_ip,
            shell: crate::shell::script_shell().is_some(),
            powershell: crate::shell::powershell().is_some(),
        }
    })
}

pub(crate) struct Probe(pub watch::Receiver<bool>);

impl Probe {
    pub(crate) fn cancelled(&self) -> bool {
        *self.0.borrow()
    }

    pub(crate) fn run(
        &self,
        program: impl AsRef<OsStr>,
        args: &[&str],
        timeout: Duration,
    ) -> Option<(ExitStatus, String, String)> {
        if self.cancelled() {
            return None;
        }
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let stdout_reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(pipe) = stdout_pipe {
                let _ = pipe.take(PROBE_OUTPUT_LIMIT).read_to_end(&mut buf);
            }
            buf
        });
        let stderr_reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(pipe) = stderr_pipe {
                let _ = pipe.take(PROBE_OUTPUT_LIMIT).read_to_end(&mut buf);
            }
            buf
        });

        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if self.cancelled() || Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        }?;

        // A wrapper can exit while a descendant still holds its output pipes open.
        while !stdout_reader.is_finished() || !stderr_reader.is_finished() {
            if self.cancelled() || Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        let stdout = stdout_reader.join().unwrap_or_default();
        let stderr = stderr_reader.join().unwrap_or_default();
        Some((
            status,
            String::from_utf8_lossy(&stdout).into_owned(),
            String::from_utf8_lossy(&stderr).into_owned(),
        ))
    }
}

#[cfg(test)]
impl Default for Probe {
    fn default() -> Self {
        Self(watch::channel(false).1)
    }
}

pub(crate) fn parse_docker_info_has_nvidia(output: &str) -> bool {
    output.lines().any(|line| {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        let value = if let Some(rest) = lower.strip_prefix("runtimes:") {
            rest
        } else if let Some(rest) = lower.strip_prefix("default runtime:") {
            rest
        } else {
            return false;
        };
        value
            .split_whitespace()
            .any(|token| token == "nvidia" || token.contains("nvidia"))
    })
}

pub(crate) fn parse_python_version(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let first = parts.next()?;
        if first.eq_ignore_ascii_case("python") {
            let version = parts.next()?;
            if version.starts_with(|c: char| c.is_ascii_digit()) {
                return Some(version.to_string());
            }
        }
    }
    None
}

pub(crate) fn parse_tailscale_ipv4(output: &str) -> Option<String> {
    let first = output.lines().map(str::trim).find(|l| !l.is_empty())?;
    first.parse::<Ipv4Addr>().ok().map(|ip| ip.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_docker_info_nvidia_runtime() {
        let with_nvidia = "\
Server:
 Containers: 2
 Runtimes: io.containerd.runc.v2 nvidia runc
 Default Runtime: runc
";
        assert!(parse_docker_info_has_nvidia(with_nvidia));

        let default_nvidia = " Default Runtime: nvidia\n";
        assert!(parse_docker_info_has_nvidia(default_nvidia));

        let without_nvidia = "\
Server:
 Name: nvidia-workstation
 Runtimes: io.containerd.runc.v2 runc
 Default Runtime: runc
";
        assert!(!parse_docker_info_has_nvidia(without_nvidia));
    }

    #[test]
    fn parses_python_version_string() {
        assert_eq!(
            parse_python_version("Python 3.13.1\n").as_deref(),
            Some("3.13.1")
        );
        assert_eq!(
            parse_python_version("Python 3.14.8 (main, Nov 2026)").as_deref(),
            Some("3.14.8")
        );
        assert_eq!(parse_python_version("python3: not found"), None);
        assert_eq!(parse_python_version(""), None);
    }

    #[test]
    fn parses_tailscale_ipv4_address() {
        assert_eq!(
            parse_tailscale_ipv4("100.65.213.80\n").as_deref(),
            Some("100.65.213.80")
        );
        assert_eq!(
            parse_tailscale_ipv4("  100.100.1.2  \nfd7a:115c:a1e0::1\n").as_deref(),
            Some("100.100.1.2")
        );
        assert_eq!(parse_tailscale_ipv4("fd7a:115c:a1e0::1\n"), None);
        assert_eq!(parse_tailscale_ipv4("Tailscale is stopped.\n"), None);
        assert_eq!(parse_tailscale_ipv4(""), None);
    }

    #[cfg(unix)]
    #[test]
    fn probe_timeout_kills_hanging_command() {
        let start = Instant::now();
        let res = Probe::default().run("sleep", &["10"], Duration::from_millis(150));
        assert!(res.is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn shutdown_cancels_a_running_probe() {
        let start = Instant::now();
        let (shutdown, receiver) = watch::channel(false);
        let worker = std::thread::spawn(move || {
            Probe(receiver).run("sleep", &["10"], Duration::from_secs(10))
        });
        std::thread::sleep(Duration::from_millis(100));
        shutdown.send(true).unwrap();
        assert!(worker.join().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn probe_timeout_covers_inherited_output_pipes() {
        let start = Instant::now();
        let res = Probe::default().run(
            "sh",
            &["-c", "sleep 3 & exit 0"],
            Duration::from_millis(150),
        );
        assert!(res.is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
