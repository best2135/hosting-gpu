//! Sandboxes: one locked-down container per sandbox, kept until the
//! coordinator closes it. Another member's AI agent works inside through
//! `docker exec` and `docker cp`, so nothing of this host is mounted in.
//!
//! Isolation, all set here: the only mount is the sandbox's own named volume
//! at `/workspace`; no Docker socket; not privileged; every capability dropped
//! but the few package managers need; `no-new-privileges`; memory, swap, CPU
//! and process limits; GPUs only when asked for. The default bridge network
//! reaches the internet, while a helper with `NET_ADMIN` in the sandbox's
//! network namespace makes the tailnet and private ranges unreachable. That
//! keeps a sandbox from calling the coordinator as this host's owner, whose
//! tailnet address Docker's NAT would otherwise give it.

use std::{ffi::OsString, path::Path, process::Stdio, time::Duration};

use anyhow::Context;
use protocol::{
    ExecOutput, HostId, JobOutput, MAX_MESSAGE_BYTES, SandboxId, SandboxOp, SandboxReply,
    SandboxSpec,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    blobs::{BlobStore, hash_file},
    services::{docker, docker_error, docker_output},
};

const SANDBOX_LABEL: &str = "hosting-gpu.sandbox";
const HOST_LABEL: &str = "hosting-gpu.host";
const WORKSPACE: &str = "/workspace";
const JOBS_DIR: &str = "/tmp/.hosting-gpu/jobs";
/// Sets the routes in the sandbox's network namespace. Pinned so a pull
/// never changes what runs with `NET_ADMIN`.
const NET_HELPER_IMAGE: &str = "busybox:1.37";
/// The tailnet, private LANs and link-local, so a sandbox reaches neither
/// the owner's other machines nor the coordinator. The bridge's own subnet
/// is a more specific route and still works, and so does the internet.
const BLOCKED_NETS: &[&str] = &[
    "100.64.0.0/10",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
];
/// Only what `apt`, `pip` and friends need to install as root.
const CAPABILITIES: &[&str] = &[
    "CHOWN",
    "DAC_OVERRIDE",
    "FOWNER",
    "FSETID",
    "SETUID",
    "SETGID",
    "KILL",
];
const DEFAULT_EXEC_SECS: u32 = 600;
const DEFAULT_TAIL_BYTES: u32 = 64 * 1024;
/// Room for the reply's JSON framing within one agent message.
const MAX_REPLY_BYTES: usize = MAX_MESSAGE_BYTES - 16 * 1024;
/// Per stream; the rest is cut from the front.
const MAX_STREAM_BYTES: usize = 96 * 1024;
/// A download beyond this is refused, so one copy cannot fill the host's disk.
const MAX_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024 * 1024;

pub fn container_name(id: SandboxId) -> String {
    format!("hosting-gpu-sbx-{}", id.0)
}

/// The volume shares the container's name.
fn volume_name(id: SandboxId) -> String {
    container_name(id)
}

/// Does `op` and says what happened, or why it could not.
pub async fn handle(
    host_id: HostId,
    blobs: &BlobStore,
    paused: bool,
    id: SandboxId,
    op: SandboxOp,
) -> Result<SandboxReply, String> {
    if paused && !matches!(op, SandboxOp::Remove) {
        return Err("the host's owner paused it; try again after they resume".into());
    }
    let result = match op {
        SandboxOp::Create { spec } => create(host_id, id, &spec)
            .await
            .map(|()| SandboxReply::Created),
        SandboxOp::Exec {
            command,
            workdir,
            timeout_secs,
            background: false,
        } => exec(
            id,
            &command,
            workdir.as_deref(),
            timeout_secs.unwrap_or(DEFAULT_EXEC_SECS),
        )
        .await
        .map(SandboxReply::Exec),
        SandboxOp::Exec {
            command,
            workdir,
            background: true,
            ..
        } => start_job(id, &command, workdir.as_deref())
            .await
            .map(|job_id| SandboxReply::Started { job_id }),
        SandboxOp::JobOutput { job_id, tail_bytes } => {
            job_output(id, &job_id, tail_bytes.unwrap_or(DEFAULT_TAIL_BYTES))
                .await
                .map(SandboxReply::Job)
        }
        SandboxOp::Upload { blob, dest_dir } => upload(id, blobs, &blob, &dest_dir)
            .await
            .map(|()| SandboxReply::Uploaded),
        SandboxOp::Download { path } => download(id, blobs, &path)
            .await
            .map(|(blob, size_bytes)| SandboxReply::Downloaded { blob, size_bytes }),
        SandboxOp::Remove => remove(id).await.map(|()| SandboxReply::Removed),
    };
    result.map_err(|e| format!("{e:#}"))
}

/// `docker run` for a new sandbox. Its command only waits, so nothing the
/// sandbox's user wrote runs before the network is locked down.
pub fn run_args(host_id: HostId, id: SandboxId, spec: &SandboxSpec) -> Vec<OsString> {
    let memory = spec.memory_bytes.to_string();
    let mut args: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        container_name(id),
        "--hostname".into(),
        "sandbox".into(),
        "--label".into(),
        format!("{SANDBOX_LABEL}={}", id.0),
        "--label".into(),
        format!("{HOST_LABEL}={}", host_id.0),
        "--init".into(),
        "--restart".into(),
        "no".into(),
        "--cap-drop".into(),
        "ALL".into(),
    ];
    for cap in CAPABILITIES {
        args.extend(["--cap-add".into(), (*cap).into()]);
    }
    args.extend([
        "--security-opt".into(),
        "no-new-privileges".into(),
        "--memory".into(),
        memory.clone(),
        "--memory-swap".into(),
        memory,
        "--cpus".into(),
        spec.cpus.to_string(),
        "--pids-limit".into(),
        "4096".into(),
        "--shm-size".into(),
        "1g".into(),
        "--network".into(),
        "bridge".into(),
        // The host's resolver may sit on a range the sandbox cannot reach.
        "--dns".into(),
        "1.1.1.1".into(),
        "--dns".into(),
        "8.8.8.8".into(),
        "--mount".into(),
        format!("type=volume,src={},dst={WORKSPACE}", volume_name(id)),
        "--workdir".into(),
        WORKSPACE.into(),
        "--log-driver".into(),
        "json-file".into(),
        "--log-opt".into(),
        "max-size=1m".into(),
    ]);
    if spec.use_gpu {
        args.extend([
            "--gpus".into(),
            "all".into(),
            // Graphics and display too, so Vulkan and OpenGL games run, not only CUDA.
            "-e".into(),
            "NVIDIA_DRIVER_CAPABILITIES=all".into(),
        ]);
    }
    args.extend([
        "--entrypoint".into(),
        "sh".into(),
        spec.image.clone(),
        "-c".into(),
        "trap 'exit 0' TERM; while :; do sleep 3600 & wait $!; done".into(),
    ]);
    args.into_iter().map(OsString::from).collect()
}

async fn create(host_id: HostId, id: SandboxId, spec: &SandboxSpec) -> anyhow::Result<()> {
    if running(id).await?.is_some() {
        return ensure_running(id).await;
    }
    info!(sandbox = %id.0, image = spec.image, gpu = spec.use_gpu, "creating sandbox");
    let volume = volume_name(id);
    let sandbox = format!("{SANDBOX_LABEL}={}", id.0);
    let host = format!("{HOST_LABEL}={}", host_id.0);
    docker(
        [
            "volume", "create", "--label", &sandbox, "--label", &host, &volume,
        ]
        .map(OsString::from),
    )
    .await?;
    let started = async {
        docker(run_args(host_id, id, spec)).await?;
        lock_network(id).await
    }
    .await;
    if let Err(e) = started {
        if let Err(cleanup) = remove(id).await {
            warn!(sandbox = %id.0, "removing a sandbox that failed to start: {cleanup:#}");
        }
        return Err(e);
    }
    Ok(())
}

/// A container's network namespace is new on every start, so this runs
/// after each one. The sandbox lacks `NET_ADMIN` and cannot undo it.
async fn lock_network(id: SandboxId) -> anyhow::Result<()> {
    let script = format!(
        "for net in {}; do ip route replace unreachable \"$net\" || exit 1; done",
        BLOCKED_NETS.join(" ")
    );
    let network = format!("container:{}", container_name(id));
    docker(
        [
            "run",
            "--rm",
            "--network",
            &network,
            "--cap-drop",
            "ALL",
            "--cap-add",
            "NET_ADMIN",
            NET_HELPER_IMAGE,
            "sh",
            "-c",
            &script,
        ]
        .map(OsString::from),
    )
    .await
    .context("locking the sandbox out of the tailnet and LAN")
}

/// `Some(running)` for an existing container, `None` for none.
async fn running(id: SandboxId) -> anyhow::Result<Option<bool>> {
    let output = Command::new("docker")
        .args(["inspect", "-f", "{{.State.Running}}", &container_name(id)])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .context("running docker")?;
    if output.status.success() {
        return Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim() == "true",
        ));
    }
    let error = docker_error(&output.stderr);
    if gone(&error) {
        return Ok(None);
    }
    anyhow::bail!("docker inspect: {error}")
}

/// Starts a sandbox stopped by a pause or a reboot.
async fn ensure_running(id: SandboxId) -> anyhow::Result<()> {
    match running(id).await? {
        Some(true) => Ok(()),
        Some(false) => {
            docker(["start".into(), container_name(id).into()]).await?;
            lock_network(id).await
        }
        None => anyhow::bail!("the sandbox's container is gone; close it and open another"),
    }
}

fn resolve(path: &str) -> String {
    if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{WORKSPACE}/{path}")
    }
}

fn exec_args(id: SandboxId, workdir: Option<&str>) -> Vec<String> {
    let mut args = vec!["exec".to_owned()];
    if let Some(workdir) = workdir {
        args.extend(["-w".into(), resolve(workdir)]);
    }
    args.push(container_name(id));
    args
}

/// The end of a stream, and how long it was.
struct Tail {
    bytes: Vec<u8>,
    total: u64,
}

async fn read_tail(mut reader: impl AsyncRead + Unpin, keep: usize) -> std::io::Result<Tail> {
    let mut bytes = Vec::new();
    let mut total = 0u64;
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return Ok(Tail { bytes, total });
        }
        total += n as u64;
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > 2 * keep {
            bytes.drain(..bytes.len() - keep);
        }
    }
}

impl Tail {
    fn into_text(mut self, name: &str, cut: &mut Vec<String>) -> String {
        if self.bytes.len() > MAX_STREAM_BYTES {
            self.bytes.drain(..self.bytes.len() - MAX_STREAM_BYTES);
        }
        if (self.bytes.len() as u64) < self.total {
            cut.push(format!(
                "{name}: kept the last {} of {} bytes",
                self.bytes.len(),
                self.total
            ));
        }
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}

/// Cuts the front of the longer text until the reply fits one message.
/// JSON escapes control bytes six times over, so a tail within the byte
/// limit can still overflow the message.
fn fit<T: serde::Serialize>(
    reply: &mut T,
    longest: impl Fn(&mut T) -> &mut String,
    truncated: impl Fn(&mut T) -> &mut Option<String>,
) {
    let mut cut = false;
    while serde_json::to_vec(reply).map_or(usize::MAX, |json| json.len()) > MAX_REPLY_BYTES {
        let text = longest(reply);
        let mut start = text.len() / 2;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text.drain(..start);
        cut = true;
    }
    if cut {
        let note = "cut further to fit one message; redirect the output to a file and download it";
        let truncated = truncated(reply);
        *truncated = Some(match truncated.take() {
            Some(earlier) => format!("{earlier}; {note}"),
            None => note.into(),
        });
    }
}

fn fit_exec(output: &mut ExecOutput) {
    fit(
        output,
        |o| {
            if o.stdout.len() >= o.stderr.len() {
                &mut o.stdout
            } else {
                &mut o.stderr
            }
        },
        |o| &mut o.truncated,
    );
}

async fn exec(
    id: SandboxId,
    command: &str,
    workdir: Option<&str>,
    timeout_secs: u32,
) -> anyhow::Result<ExecOutput> {
    ensure_running(id).await?;
    // `timeout` kills the command's whole process group, so nothing it
    // started keeps running. Images without it rely on the outer timeout.
    let script = "if command -v timeout >/dev/null 2>&1; then exec timeout -k 5 \"$1\" sh -c \"$2\"; else exec sh -c \"$2\"; fi";
    let mut args = exec_args(id, workdir);
    args.extend(["sh".into(), "-c".into(), script.into(), "sh".into()]);
    args.extend([timeout_secs.to_string(), command.to_owned()]);
    let mut child = Command::new("docker")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("running docker")?;
    let stdout = child.stdout.take().context("docker exec stdout")?;
    let stderr = child.stderr.take().context("docker exec stderr")?;
    let started = tokio::time::Instant::now();
    let limit = Duration::from_secs(u64::from(timeout_secs) + 15);
    let waited = tokio::time::timeout(limit, async {
        let (out, err, status) = tokio::join!(
            read_tail(stdout, MAX_STREAM_BYTES),
            read_tail(stderr, MAX_STREAM_BYTES),
            child.wait()
        );
        anyhow::Ok((out?, err?, status?))
    })
    .await;
    let Ok(waited) = waited else {
        anyhow::bail!("the command outlived its {timeout_secs}s timeout and its exec was killed");
    };
    let (out, err, status) = waited?;
    let timed_out = started.elapsed() >= Duration::from_secs(u64::from(timeout_secs))
        && matches!(status.code(), Some(124 | 137));
    let mut cut = Vec::new();
    let stdout = out.into_text("stdout", &mut cut);
    let mut stderr = err.into_text("stderr", &mut cut);
    if timed_out {
        stderr.push_str(&format!(
            "\n[hosting-gpu] killed after {timeout_secs}s; pass a longer timeout_secs or background: true"
        ));
    }
    let mut output = ExecOutput {
        exit_code: if timed_out { None } else { status.code() },
        stdout,
        stderr,
        truncated: (!cut.is_empty()).then(|| cut.join("; ")),
    };
    fit_exec(&mut output);
    Ok(output)
}

/// Runs `command` detached; its output and exit code go to files in the
/// sandbox, which `job_output` reads.
async fn start_job(id: SandboxId, command: &str, workdir: Option<&str>) -> anyhow::Result<String> {
    ensure_running(id).await?;
    let job_id = Uuid::new_v4().simple().to_string();
    let dir = format!("{JOBS_DIR}/{job_id}");
    docker(["exec", &container_name(id), "mkdir", "-p", &dir].map(OsString::from)).await?;
    let script = "d=\"$1\"; sh -c \"$2\" > \"$d/out\" 2>&1 < /dev/null; echo $? > \"$d/exit.tmp\"; mv \"$d/exit.tmp\" \"$d/exit\"";
    let mut args = exec_args(id, workdir);
    args.insert(1, "-d".into());
    args.extend([
        "sh".into(),
        "-c".into(),
        script.into(),
        "sh".into(),
        dir,
        command.to_owned(),
    ]);
    docker(args.into_iter().map(OsString::from)).await?;
    Ok(job_id)
}

async fn job_output(id: SandboxId, job_id: &str, tail_bytes: u32) -> anyhow::Result<JobOutput> {
    anyhow::ensure!(
        !job_id.is_empty() && job_id.chars().all(|c| c.is_ascii_alphanumeric()),
        "no such job"
    );
    ensure_running(id).await?;
    let keep = (tail_bytes as usize).min(MAX_STREAM_BYTES);
    let dir = format!("{JOBS_DIR}/{job_id}");
    let script = "[ -d \"$1\" ] || { echo 'no such job' >&2; exit 3; }; cat \"$1/exit\" 2>/dev/null || echo running; wc -c < \"$1/out\" 2>/dev/null || echo 0; tail -c \"$2\" \"$1/out\" 2>/dev/null";
    let keep_arg = keep.to_string();
    let output = docker_output(&[
        "exec",
        &container_name(id),
        "sh",
        "-c",
        script,
        "sh",
        &dir,
        &keep_arg,
    ])
    .await?;
    let text = String::from_utf8_lossy(&output);
    let mut lines = text.splitn(3, '\n');
    let exit = lines.next().unwrap_or_default().trim();
    let output_bytes: u64 = lines.next().unwrap_or_default().trim().parse().unwrap_or(0);
    let output = lines.next().unwrap_or_default().to_owned();
    let truncated = ((output.len() as u64) < output_bytes)
        .then(|| format!("kept the last {} of {output_bytes} bytes", output.len()));
    let mut job = JobOutput {
        exit_code: exit.parse().ok(),
        output,
        output_bytes,
        truncated,
    };
    fit(&mut job, |j| &mut j.output, |j| &mut j.truncated);
    Ok(job)
}

async fn upload(
    id: SandboxId,
    blobs: &BlobStore,
    blob: &protocol::BlobHash,
    dest_dir: &str,
) -> anyhow::Result<()> {
    ensure_running(id).await?;
    let dest = resolve(dest_dir);
    let tar = blobs
        .ensure_blob(blob)
        .await
        .context("downloading the upload")?;
    docker(["exec", &container_name(id), "mkdir", "-p", &dest].map(OsString::from)).await?;
    let copied = copy_in(id, &tar, &dest).await;
    // The cache would otherwise keep a copy of everything sent to sandboxes.
    if let Err(e) = tokio::fs::remove_file(&tar).await {
        warn!("removing {}: {e}", tar.display());
    }
    copied
}

async fn copy_in(id: SandboxId, tar: &Path, dest: &str) -> anyhow::Result<()> {
    let file = std::fs::File::open(tar).with_context(|| format!("opening {}", tar.display()))?;
    let output = Command::new("docker")
        .args(["cp", "-", &format!("{}:{dest}", container_name(id))])
        .stdin(file)
        .kill_on_drop(true)
        .output()
        .await
        .context("running docker")?;
    anyhow::ensure!(
        output.status.success(),
        "docker cp: {}",
        docker_error(&output.stderr)
    );
    Ok(())
}

/// Uploads a tar of `path` to the coordinator as a blob.
async fn download(
    id: SandboxId,
    blobs: &BlobStore,
    path: &str,
) -> anyhow::Result<(protocol::BlobHash, u64)> {
    let source = format!("{}:{}", container_name(id), resolve(path));
    let dir = blobs.cache_dir().join("sandbox-downloads");
    tokio::fs::create_dir_all(&dir)
        .await
        .with_context(|| format!("creating {}", dir.display()))?;
    let tar = dir.join(format!("{}.tar", Uuid::new_v4()));
    let result = async {
        let mut child = Command::new("docker")
            .args(["cp", &source, "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("running docker")?;
        let mut stdout = child.stdout.take().context("docker cp stdout")?;
        let mut stderr = child.stderr.take().context("docker cp stderr")?;
        let mut file = tokio::fs::File::create(&tar)
            .await
            .with_context(|| format!("creating {}", tar.display()))?;
        let mut limited = (&mut stdout).take(MAX_DOWNLOAD_BYTES + 1);
        let copied = tokio::io::copy(&mut limited, &mut file).await?;
        anyhow::ensure!(
            copied <= MAX_DOWNLOAD_BYTES,
            "{path} is over {} GiB; download parts of it",
            MAX_DOWNLOAD_BYTES >> 30
        );
        let mut error = Vec::new();
        stderr.read_to_end(&mut error).await?;
        let status = child.wait().await?;
        anyhow::ensure!(status.success(), "docker cp: {}", docker_error(&error));
        let (hash, size) = hash_file(&tar).await?;
        blobs.upload_missing(&[(hash.clone(), tar.clone())]).await?;
        anyhow::Ok((hash, size))
    }
    .await;
    if let Err(e) = tokio::fs::remove_file(&tar).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn!("removing {}: {e}", tar.display());
    }
    result
}

/// Removes the container, then its volume. Gone already counts as removed.
async fn remove(id: SandboxId) -> anyhow::Result<()> {
    info!(sandbox = %id.0, "removing sandbox");
    let name = container_name(id);
    if let Err(e) = docker(["rm", "-f", &name].map(OsString::from)).await
        && !gone(&e.to_string())
    {
        return Err(e);
    }
    match docker(["volume", "rm", "-f", &volume_name(id)].map(OsString::from)).await {
        Err(e) if !gone(&e.to_string()) => Err(e),
        _ => Ok(()),
    }
}

/// Docker versions differ in case: "No such container", "no such object".
fn gone(error: &str) -> bool {
    error.to_ascii_lowercase().contains("no such")
}

async fn labelled(kind: &str, host_id: HostId) -> anyhow::Result<Vec<SandboxId>> {
    let host = format!("label={HOST_LABEL}={}", host_id.0);
    let sandbox = format!("label={SANDBOX_LABEL}");
    let format = format!("{{{{.Label \"{SANDBOX_LABEL}\"}}}}");
    let mut args = vec![kind];
    args.extend(match kind {
        "ps" => ["-a", "--filter"].as_slice(),
        _ => ["ls", "--filter"].as_slice(),
    });
    args.extend([host.as_str(), "--filter", &sandbox, "--format", &format]);
    let output = docker_output(&args).await?;
    Ok(String::from_utf8_lossy(&output)
        .lines()
        .filter_map(|line| Uuid::parse_str(line.trim()).ok().map(SandboxId))
        .collect())
}

/// Removes every sandbox on this host that is not in `keep`.
pub async fn keep_only(host_id: HostId, keep: &[SandboxId]) -> anyhow::Result<()> {
    let mut found = labelled("ps", host_id).await?;
    found.extend(labelled("volume", host_id).await?);
    found.sort();
    found.dedup();
    for id in found.into_iter().filter(|id| !keep.contains(id)) {
        remove(id).await?;
    }
    Ok(())
}

/// Stops every sandbox on this host, for a pause. Files are kept, and the
/// next op starts it again.
pub async fn stop_all(host_id: HostId) {
    let result = async {
        for id in labelled("ps", host_id).await? {
            if running(id).await? == Some(true) {
                docker(["stop", "-t", "5", &container_name(id)].map(OsString::from)).await?;
            }
        }
        anyhow::Ok(())
    }
    .await;
    if let Err(e) = result {
        warn!("stopping sandboxes for a pause: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(use_gpu: bool) -> SandboxSpec {
        SandboxSpec {
            image: "ubuntu:24.04".into(),
            use_gpu,
            memory_bytes: 8 << 30,
            cpus: 4,
        }
    }

    fn args(spec: &SandboxSpec) -> Vec<String> {
        run_args(
            HostId(Uuid::from_u128(1)),
            SandboxId(Uuid::from_u128(2)),
            spec,
        )
        .into_iter()
        .map(|a| a.into_string().unwrap())
        .collect()
    }

    fn value<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
            .collect()
    }

    #[test]
    fn the_only_mount_is_the_sandboxs_own_volume_and_privileges_are_dropped() {
        let args = args(&spec(false));
        assert_eq!(
            value(&args, "--mount"),
            vec![format!(
                "type=volume,src=hosting-gpu-sbx-{},dst=/workspace",
                Uuid::from_u128(2)
            )]
        );
        for host_access in [
            "-v",
            "--volume",
            "--volumes-from",
            "--privileged",
            "--pid",
            "--ipc",
            "--userns",
            "--device",
        ] {
            assert!(
                !args
                    .iter()
                    .any(|a| a == host_access || a.starts_with(&format!("{host_access}="))),
                "{host_access} must not be passed"
            );
        }
        assert!(!args.iter().any(|a| a.contains("docker.sock")));
        assert!(!args.iter().any(|a| a.contains("type=bind")));
        assert_eq!(value(&args, "--cap-drop"), vec!["ALL"]);
        assert!(
            !value(&args, "--cap-add")
                .iter()
                .any(|c| c.contains("ADMIN"))
        );
        assert_eq!(value(&args, "--security-opt"), vec!["no-new-privileges"]);
        assert_eq!(value(&args, "--memory"), value(&args, "--memory-swap"));
        assert_eq!(value(&args, "--cpus"), vec!["4"]);
        assert_eq!(value(&args, "--network"), vec!["bridge"]);
        assert!(value(&args, "--gpus").is_empty());
    }

    #[test]
    fn gpus_are_passed_only_when_asked_for() {
        let args = args(&spec(true));
        assert_eq!(value(&args, "--gpus"), vec!["all"]);
        assert!(value(&args, "-e").contains(&"NVIDIA_DRIVER_CAPABILITIES=all"));
    }

    #[test]
    fn relative_paths_are_under_the_workspace() {
        assert_eq!(resolve("game/out"), "/workspace/game/out");
        assert_eq!(resolve("/tmp/x"), "/tmp/x");
    }

    #[test]
    fn long_output_is_cut_from_the_front_to_fit_one_message() {
        let mut output = ExecOutput {
            exit_code: Some(0),
            stdout: "\u{1}".repeat(200_000),
            stderr: "tail".into(),
            truncated: None,
        };
        fit_exec(&mut output);
        assert!(serde_json::to_vec(&output).unwrap().len() <= MAX_REPLY_BYTES);
        assert!(output.truncated.is_some());
        assert_eq!(output.stderr, "tail");
    }

    #[tokio::test]
    async fn a_tail_keeps_the_end_and_counts_everything() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let tail = read_tail(&data[..], 1000).await.unwrap();
        assert_eq!(tail.total, 100_000);
        assert!(tail.bytes.ends_with(&data[data.len() - 1000..]));
    }
}
