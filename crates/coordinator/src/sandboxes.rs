//! Sandboxes: a locked-down container on a member's host that another
//! member's AI agent works inside. The coordinator stores who opened each one
//! and decides who may use it; the host's agent runs the container.

use std::time::Duration;

use protocol::{
    HostId, HostSpec, OpenSandbox, Sandbox, SandboxId, SandboxOp, SandboxSpec, Telemetry, UnixMs,
    UserLogin,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::jobs::validate_image;

pub const DEFAULT_IMAGE: &str = "ubuntu:24.04";
const GIB: u64 = 1024 * 1024 * 1024;
const DEFAULT_MEMORY: u64 = 8 * GIB;
const MIN_MEMORY: u64 = GIB / 2;
const DEFAULT_CPUS: u32 = 4;
/// What a GPU sandbox needs free on at least one GPU when it opens.
const MIN_FREE_VRAM: u64 = 2 * GIB;
/// Room left on the host's disks for its owner. Volumes have no size limit.
const MIN_FREE_DISK: u64 = 20 * GIB;

/// Creating can pull a multi-gigabyte image.
const CREATE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const FILE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const QUICK_TIMEOUT: Duration = Duration::from_secs(60);
pub const DEFAULT_EXEC_SECS: u32 = 600;
pub const MAX_EXEC_SECS: u32 = 3600;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SandboxRecord {
    pub id: SandboxId,
    pub name: String,
    pub owner: UserLogin,
    pub host: HostId,
    pub spec: SandboxSpec,
    pub created_at: UnixMs,
    pub last_used_at: UnixMs,
}

#[derive(Debug)]
pub enum SandboxError {
    NotFound,
    /// Only the sandbox's creator and its host's owner may use or close it.
    Forbidden,
    Invalid(String),
    /// The host cannot take it now: offline, paused, out of memory, or sandboxes off.
    Unavailable(String),
    Internal(anyhow::Error),
}

/// The host as the coordinator sees it when someone opens a sandbox on it.
pub struct HostNow<'a> {
    pub spec: &'a HostSpec,
    pub latest: Option<&'a Telemetry>,
    /// Memory limits of the sandboxes already on the host.
    pub committed_memory: u64,
}

impl SandboxRecord {
    pub fn open(
        request: OpenSandbox,
        owner: UserLogin,
        host: HostNow<'_>,
        now: UnixMs,
    ) -> Result<Self, SandboxError> {
        let invalid = |reason: String| Err(SandboxError::Invalid(reason));
        let unavailable = |reason: String| Err(SandboxError::Unavailable(reason));
        let hostname = &host.spec.hostname;
        let name = request
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "sandbox".to_owned());
        if name.chars().count() > 80 {
            return invalid("name must be at most 80 characters".into());
        }
        let image = request
            .image
            .map(|i| i.trim().to_owned())
            .filter(|i| !i.is_empty())
            .unwrap_or_else(|| DEFAULT_IMAGE.to_owned());
        validate_image(&image).map_err(|e| SandboxError::Invalid(e.into()))?;
        let memory_bytes = match request.memory_gb {
            None => DEFAULT_MEMORY,
            Some(gb) if gb.is_finite() && gb > 0.0 => (gb * GIB as f64) as u64,
            Some(_) => return invalid("memory_gb must be a positive number".into()),
        };
        if memory_bytes < MIN_MEMORY {
            return invalid("memory_gb must be at least 0.5".into());
        }
        let threads = host.spec.cpu.threads.max(1);
        let cpus = request.cpus.unwrap_or(DEFAULT_CPUS.min(threads));
        if cpus == 0 || cpus > threads {
            return invalid(format!(
                "cpus must be between 1 and {threads} on {hostname}"
            ));
        }
        if !host.spec.capabilities.docker {
            return unavailable(format!("{hostname} has no Docker"));
        }
        if request.use_gpu && !host.spec.capabilities.docker_gpu {
            return unavailable(format!("Docker on {hostname} cannot use GPUs"));
        }
        let Some(latest) = host.latest else {
            return unavailable(format!(
                "{hostname} has not reported its free memory yet; try again in a few seconds"
            ));
        };
        let gib = |bytes: u64| bytes as f64 / GIB as f64;
        let free_ram = host.spec.ram_bytes.saturating_sub(latest.ram_used_bytes);
        if free_ram < memory_bytes {
            return unavailable(format!(
                "{hostname} has {:.1} GiB of RAM free, less than the {:.1} GiB this sandbox may use; ask for less memory_gb or another host",
                gib(free_ram),
                gib(memory_bytes)
            ));
        }
        if host.committed_memory + memory_bytes > host.spec.ram_bytes {
            return unavailable(format!(
                "sandboxes on {hostname} may already use {:.1} of its {:.1} GiB of RAM; close one or ask for less memory_gb",
                gib(host.committed_memory),
                gib(host.spec.ram_bytes)
            ));
        }
        if latest.disk_free_bytes < MIN_FREE_DISK {
            return unavailable(format!(
                "{hostname} has {:.1} GiB of disk free, under the {:.0} GiB a sandbox leaves its owner",
                gib(latest.disk_free_bytes),
                gib(MIN_FREE_DISK)
            ));
        }
        if request.use_gpu {
            let best_free = host
                .spec
                .gpus
                .iter()
                .map(|gpu| {
                    let used = latest
                        .gpus
                        .iter()
                        .find(|t| t.index == gpu.index)
                        .map_or(0, |t| t.vram_used_bytes);
                    gpu.vram_bytes.saturating_sub(used)
                })
                .max()
                .unwrap_or(0);
            if best_free < MIN_FREE_VRAM {
                return unavailable(format!(
                    "no GPU on {hostname} has {:.0} GiB of VRAM free ({:.1} GiB at most)",
                    gib(MIN_FREE_VRAM),
                    gib(best_free)
                ));
            }
        }
        Ok(SandboxRecord {
            id: SandboxId(Uuid::new_v4()),
            name,
            owner,
            host: request.host,
            spec: SandboxSpec {
                image,
                use_gpu: request.use_gpu,
                memory_bytes,
                cpus,
            },
            created_at: now,
            last_used_at: now,
        })
    }

    /// The creator, or the owner of the machine it runs on.
    pub fn may_use(&self, caller: &UserLogin, host_owner: Option<&UserLogin>) -> bool {
        &self.owner == caller || host_owner == Some(caller)
    }

    pub fn idle_since(&self, now: UnixMs, idle: Duration) -> bool {
        now - self.last_used_at >= idle.as_millis() as UnixMs
    }

    pub fn view(&self, idle: Duration) -> Sandbox {
        Sandbox {
            id: self.id,
            name: self.name.clone(),
            owner: self.owner.clone(),
            host: self.host,
            spec: self.spec.clone(),
            created_at: self.created_at,
            last_used_at: self.last_used_at,
            expires_at: self.last_used_at + idle.as_millis() as UnixMs,
        }
    }
}

/// How long to wait for the agent's answer to `op`.
pub fn answer_timeout(op: &SandboxOp) -> Duration {
    match op {
        SandboxOp::Create { .. } => CREATE_TIMEOUT,
        SandboxOp::Exec {
            timeout_secs,
            background: false,
            ..
        } => Duration::from_secs(u64::from(timeout_secs.unwrap_or(DEFAULT_EXEC_SECS)) + 30),
        SandboxOp::Upload { .. } | SandboxOp::Download { .. } => FILE_TIMEOUT,
        SandboxOp::Exec { .. } | SandboxOp::JobOutput { .. } | SandboxOp::Remove => QUICK_TIMEOUT,
    }
}

/// An op a caller may send to an open sandbox.
pub fn check_work_op(op: &SandboxOp) -> Result<(), String> {
    match op {
        SandboxOp::Create { .. } | SandboxOp::Remove => {
            Err("open and close sandboxes with POST and DELETE /api/sandboxes".into())
        }
        SandboxOp::Exec {
            command,
            timeout_secs,
            ..
        } => {
            if command.trim().is_empty() || command.contains('\0') {
                return Err("command must be non-empty and cannot contain NUL".into());
            }
            if timeout_secs.is_some_and(|t| t == 0 || t > MAX_EXEC_SECS) {
                return Err(format!(
                    "timeout_secs must be between 1 and {MAX_EXEC_SECS}; run longer work with background: true"
                ));
            }
            Ok(())
        }
        SandboxOp::JobOutput { job_id, .. } => {
            if job_id.is_empty() || !job_id.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err("job_id is the id a background exec returned".into());
            }
            Ok(())
        }
        SandboxOp::Upload { dest_dir: path, .. } | SandboxOp::Download { path } => {
            if path.trim().is_empty() || path.contains('\0') {
                return Err("path must be non-empty and cannot contain NUL".into());
            }
            Ok(())
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use protocol::{GpuSpec, GpuTelemetry, GpuVendor};

    use super::*;
    use crate::registry::tests::{alice, bob, spec};

    pub fn telemetry(ram_used: u64, vram_used: u64) -> Telemetry {
        Telemetry {
            at: 0,
            cpu_util_pct: 0.0,
            ram_used_bytes: ram_used,
            disk_free_bytes: 500 * GIB,
            net_rx_bytes_per_s: 0,
            net_tx_bytes_per_s: 0,
            gpus: vec![GpuTelemetry {
                index: 0,
                util_pct: 0.0,
                vram_used_bytes: vram_used,
                temp_c: 40.0,
                power_w: None,
                sm_clock_mhz: None,
                mem_clock_mhz: None,
                fan_pct: None,
            }],
        }
    }

    pub fn docker_host(name: &str) -> HostSpec {
        let mut host = spec(name);
        host.capabilities.docker = true;
        host.capabilities.docker_gpu = true;
        host.ram_bytes = 32 * GIB;
        host.cpu.threads = 16;
        host.gpus.push(GpuSpec {
            index: 0,
            uuid: "GPU-0".into(),
            name: "RTX".into(),
            vendor: GpuVendor::Nvidia,
            vram_bytes: 16 * GIB,
            driver_version: "570".into(),
            cuda_version: Some("12.8".into()),
            power_limit_w: None,
        });
        host
    }

    pub fn request(host: HostId) -> OpenSandbox {
        OpenSandbox {
            host,
            name: None,
            image: None,
            use_gpu: false,
            memory_gb: None,
            cpus: None,
        }
    }

    fn open(
        request: OpenSandbox,
        host: &HostSpec,
        latest: &Telemetry,
        committed: u64,
    ) -> Result<SandboxRecord, SandboxError> {
        SandboxRecord::open(
            request,
            alice(),
            HostNow {
                spec: host,
                latest: Some(latest),
                committed_memory: committed,
            },
            0,
        )
    }

    #[test]
    fn defaults_fill_in_and_bad_requests_are_invalid() {
        let host = docker_host("box");
        let idle = telemetry(4 * GIB, 0);
        let record = open(request(HostId(Uuid::nil())), &host, &idle, 0).unwrap();
        assert_eq!(record.spec.image, DEFAULT_IMAGE);
        assert_eq!(
            (record.spec.memory_bytes, record.spec.cpus),
            (DEFAULT_MEMORY, 4)
        );
        assert_eq!(record.owner, alice());

        for bad in [
            OpenSandbox {
                image: Some("two words".into()),
                ..request(HostId(Uuid::nil()))
            },
            OpenSandbox {
                cpus: Some(64),
                ..request(HostId(Uuid::nil()))
            },
            OpenSandbox {
                memory_gb: Some(-1.0),
                ..request(HostId(Uuid::nil()))
            },
        ] {
            assert!(matches!(
                open(bad, &host, &idle, 0),
                Err(SandboxError::Invalid(_))
            ));
        }
    }

    #[test]
    fn a_host_short_of_ram_vram_or_docker_refuses_with_a_reason() {
        let host = docker_host("box");
        let reason = |result: Result<SandboxRecord, SandboxError>| match result {
            Err(SandboxError::Unavailable(reason)) => reason,
            other => panic!("expected unavailable, got {other:?}"),
        };
        let busy = telemetry(28 * GIB, 0);
        assert!(reason(open(request(HostId(Uuid::nil())), &host, &busy, 0)).contains("RAM free"));
        let idle = telemetry(GIB, 0);
        assert!(
            reason(open(request(HostId(Uuid::nil())), &host, &idle, 28 * GIB))
                .contains("may already use")
        );
        let gpu = OpenSandbox {
            use_gpu: true,
            ..request(HostId(Uuid::nil()))
        };
        let full_gpu = telemetry(GIB, host.gpus[0].vram_bytes - GIB / 2);
        assert!(reason(open(gpu.clone(), &host, &full_gpu, 0)).contains("VRAM"));
        assert!(open(gpu.clone(), &host, &idle, 0).is_ok());
        let mut no_gpu = host.clone();
        no_gpu.capabilities.docker_gpu = false;
        assert!(reason(open(gpu, &no_gpu, &idle, 0)).contains("cannot use GPUs"));
        let mut no_docker = host;
        no_docker.capabilities.docker = false;
        assert!(
            reason(open(request(HostId(Uuid::nil())), &no_docker, &idle, 0)).contains("no Docker")
        );
    }

    #[test]
    fn only_the_creator_and_the_host_owner_may_use_a_sandbox() {
        let host = docker_host("box");
        let record = open(request(HostId(Uuid::nil())), &host, &telemetry(0, 0), 0).unwrap();
        let carol = UserLogin("carol@github".into());
        assert!(record.may_use(&alice(), Some(&bob())));
        assert!(record.may_use(&bob(), Some(&bob())));
        assert!(!record.may_use(&carol, Some(&bob())));
        assert!(!record.may_use(&carol, None));
    }

    #[test]
    fn work_ops_are_checked_before_they_reach_the_agent() {
        let exec = |command: &str, timeout_secs| SandboxOp::Exec {
            command: command.into(),
            workdir: None,
            timeout_secs,
            background: false,
        };
        assert!(check_work_op(&exec("ls", None)).is_ok());
        assert!(check_work_op(&exec(" ", None)).is_err());
        assert!(check_work_op(&exec("ls", Some(MAX_EXEC_SECS + 1))).is_err());
        assert!(check_work_op(&SandboxOp::Remove).is_err());
        assert!(
            check_work_op(&SandboxOp::JobOutput {
                job_id: "../etc".into(),
                tail_bytes: None
            })
            .is_err()
        );
        assert_eq!(
            answer_timeout(&exec("sleep 5", Some(100))),
            Duration::from_secs(130)
        );
    }
}
