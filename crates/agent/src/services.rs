//! Always-on service containers.
//!
//! Docker restarts a container that exits (`--restart unless-stopped`, with
//! its own backoff from 100 ms doubling to a minute) and starts it again after
//! a reboot, so a service outlives the agent and the coordinator. This
//! supervisor makes the containers match the set the coordinator last sent:
//! it creates missing ones, replaces those from an older revision, stops them
//! while the host is paused, removes deleted ones, and reports what each does.
//! Creating or starting a container that fails, such as a pull error, is
//! retried here from 2 s doubling to 60 s.

use std::{collections::HashMap, ffi::OsString, process::Stdio, sync::Arc, time::Duration};

use anyhow::Context;
use protocol::{
    HostId, MAX_MESSAGE_BYTES, ServiceAssignment, ServiceId, ServiceReport, ServiceState, UnixMs,
};
use serde::Deserialize;
use tokio::{
    process::Command,
    sync::{Notify, watch},
    time::Instant,
};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    blobs::BlobStore,
    runner::{mount_arg, stage_file, validate_rel_path},
    state::StateDir,
};

const SERVICE_LABEL: &str = "hosting-gpu.service";
const REVISION_LABEL: &str = "hosting-gpu.revision";
const HOST_LABEL: &str = "hosting-gpu.host";
const PASS_INTERVAL: Duration = Duration::from_secs(5);
const FIRST_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(60);
/// `docker stop` waits this long for the process to exit before killing it.
const STOP_GRACE_SECS: u32 = 10;
/// Leaves room in the agent message for its JSON framing.
const MAX_LOG_BYTES: usize = MAX_MESSAGE_BYTES - 16 * 1024;

pub fn container_name(id: ServiceId) -> String {
    format!("hosting-gpu-svc-{}", id.0)
}

fn volume_name(id: ServiceId) -> String {
    format!("hosting-gpu-svc-{}", id.0)
}

/// What the agent hands the supervisor and reads back from it.
#[derive(Clone)]
pub struct Services {
    desired: watch::Sender<Option<Vec<ServiceAssignment>>>,
    nudge: Arc<Notify>,
    /// `None` until the first pass has looked at Docker.
    reports: watch::Receiver<Option<Vec<ServiceReport>>>,
}

impl Services {
    /// Starts supervising from the set saved by the last run, so services
    /// stop on pause and come back after a reboot without a coordinator.
    pub fn start(host_id: HostId, state: StateDir, blobs: BlobStore) -> Self {
        let saved = state.saved_services().unwrap_or_else(|e| {
            warn!("{e:#}");
            None
        });
        let (desired, desired_rx) = watch::channel(saved);
        let (reports_tx, reports) = watch::channel(None);
        let nudge = Arc::new(Notify::new());
        tokio::spawn(supervise(
            host_id,
            state,
            blobs,
            desired_rx,
            nudge.clone(),
            reports_tx,
        ));
        Services {
            desired,
            nudge,
            reports,
        }
    }

    pub fn set(&self, state: &StateDir, services: Vec<ServiceAssignment>) {
        if self.desired.borrow().as_ref() == Some(&services) {
            return;
        }
        if let Err(e) = state.save_services(&services) {
            warn!("saving services: {e:#}");
        }
        info!(count = services.len(), "service set changed");
        self.desired.send_replace(Some(services));
    }

    /// Runs a pass now, such as after the owner paused or resumed.
    pub fn nudge(&self) {
        self.nudge.notify_one();
    }

    pub fn reports(&self) -> watch::Receiver<Option<Vec<ServiceReport>>> {
        self.reports.clone()
    }

    /// The newest `tail` lines of a service's output, oldest first.
    pub async fn logs(&self, id: ServiceId, tail: u32) -> Result<Vec<String>, String> {
        docker_logs(&container_name(id), tail).await
    }
}

/// One container with the service label, from `docker inspect`.
#[derive(Debug, Clone, PartialEq)]
pub struct Container {
    pub name: String,
    pub id: ServiceId,
    pub revision: u32,
    pub status: String,
    pub exit_code: i32,
    pub restart_count: u32,
    pub started_at: Option<UnixMs>,
    pub finished_at: Option<UnixMs>,
}

impl Container {
    fn active(&self) -> bool {
        matches!(self.status.as_str(), "running" | "restarting" | "paused")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Removes any container with this service's name, then runs a new one.
    Create(ServiceAssignment),
    /// Starts the stopped container of this revision.
    Start(ServiceId, u32),
    Stop(ServiceId),
    /// The service was deleted.
    Remove(ServiceId),
}

/// A failed create or start, waiting to be tried again.
#[derive(Debug, Clone, PartialEq)]
pub struct Retry {
    pub revision: u32,
    pub delay: Duration,
    pub next_at: Instant,
    pub error: String,
}

/// Retries per service. A new revision starts over.
#[derive(Debug, Default)]
pub struct Retries(HashMap<ServiceId, Retry>);

impl Retries {
    pub fn failed(&mut self, id: ServiceId, revision: u32, error: String, now: Instant) {
        let delay = match self.0.get(&id) {
            Some(retry) if retry.revision == revision => (retry.delay * 2).min(MAX_RETRY),
            _ => FIRST_RETRY,
        };
        self.0.insert(
            id,
            Retry {
                revision,
                delay,
                next_at: now + delay,
                error,
            },
        );
    }

    pub fn succeeded(&mut self, id: ServiceId) {
        self.0.remove(&id);
    }

    fn get(&self, id: ServiceId, revision: u32) -> Option<&Retry> {
        self.0.get(&id).filter(|r| r.revision == revision)
    }

    fn waiting(&self, id: ServiceId, revision: u32, now: Instant) -> bool {
        self.get(id, revision).is_some_and(|r| r.next_at > now)
    }
}

/// Docker clears `ExitCode` when it starts a container again, so the last
/// exit of each container is kept from the passes that saw it stopped.
#[derive(Debug, Default)]
pub struct Exits(HashMap<String, i32>);

impl Exits {
    pub fn fill(&mut self, observed: &mut [Container]) {
        self.0
            .retain(|name, _| observed.iter().any(|c| &c.name == name));
        for c in observed {
            if c.status == "running" {
                match self.0.get(&c.name) {
                    Some(code) => c.exit_code = *code,
                    // It exited between two passes; the code is gone.
                    None => c.finished_at = None,
                }
            } else if c.finished_at.is_some() {
                self.0.insert(c.name.clone(), c.exit_code);
            }
        }
    }
}

/// What to do so the containers match `desired`. Without a set from the
/// coordinator, only a pause is acted on.
pub fn plan(
    desired: Option<&[ServiceAssignment]>,
    observed: &[Container],
    paused: bool,
    retries: &Retries,
    now: Instant,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let Some(desired) = desired else {
        if paused {
            actions.extend(
                observed
                    .iter()
                    .filter(|c| c.active())
                    .map(|c| Action::Stop(c.id)),
            );
        }
        return actions;
    };
    for container in observed {
        if !desired.iter().any(|d| d.id == container.id) {
            actions.push(Action::Remove(container.id));
        }
    }
    for service in desired {
        let want_running = service.running && !paused;
        let container = observed.iter().find(|c| c.id == service.id);
        let current = container.filter(|c| c.revision == service.revision);
        let action = match (want_running, container, current) {
            (true, _, None) => Action::Create(service.clone()),
            (true, _, Some(c)) if !c.active() => Action::Start(service.id, service.revision),
            (false, Some(c), _) if c.active() => Action::Stop(service.id),
            _ => continue,
        };
        let retried = matches!(action, Action::Create(_) | Action::Start(..));
        if !(retried && retries.waiting(service.id, service.revision, now)) {
            actions.push(action);
        }
    }
    actions
}

/// What each service is doing, for the coordinator. A container no service
/// claims is reported too, so the coordinator can say it was deleted.
pub fn report(
    desired: Option<&[ServiceAssignment]>,
    observed: &[Container],
    paused: bool,
    retries: &Retries,
) -> Vec<ServiceReport> {
    let mut reports = Vec::new();
    for service in desired.unwrap_or_default() {
        let current = observed
            .iter()
            .find(|c| c.id == service.id && c.revision == service.revision);
        let error = retries
            .get(service.id, service.revision)
            .map(|r| r.error.clone());
        let state = match current.map(|c| c.status.as_str()) {
            _ if paused => ServiceState::Stopped,
            Some("running" | "paused") => ServiceState::Running,
            Some("restarting") => ServiceState::Restarting,
            _ if !service.running => ServiceState::Stopped,
            Some(_) => ServiceState::Restarting,
            None if error.is_some() => ServiceState::Restarting,
            None => ServiceState::Starting,
        };
        reports.push(ServiceReport {
            id: service.id,
            revision: service.revision,
            state,
            restart_count: current.map_or(0, |c| c.restart_count),
            exit_code: current.and_then(|c| c.finished_at.map(|_| c.exit_code)),
            started_at: current.and_then(|c| c.started_at),
            error,
        });
    }
    for container in observed {
        if !reports.iter().any(|r| r.id == container.id) {
            reports.push(ServiceReport {
                id: container.id,
                revision: container.revision,
                state: if container.active() {
                    ServiceState::Running
                } else {
                    ServiceState::Stopped
                },
                restart_count: container.restart_count,
                exit_code: container.finished_at.map(|_| container.exit_code),
                started_at: container.started_at,
                error: None,
            });
        }
    }
    reports
}

async fn supervise(
    host_id: HostId,
    state: StateDir,
    blobs: BlobStore,
    mut desired: watch::Receiver<Option<Vec<ServiceAssignment>>>,
    nudge: Arc<Notify>,
    reports: watch::Sender<Option<Vec<ServiceReport>>>,
) {
    let mut retries = Retries::default();
    let mut exits = Exits::default();
    loop {
        let wanted = desired.borrow_and_update().clone();
        let paused = state.is_paused();
        let next = match pass(
            host_id,
            &state,
            &blobs,
            wanted.as_deref(),
            paused,
            &mut retries,
            &mut exits,
        )
        .await
        {
            Ok(next) => Some(next),
            // No Docker, and nothing to run: nothing to say.
            Err(_) if wanted.as_ref().is_none_or(Vec::is_empty) => Some(Vec::new()),
            Err(e) => {
                let error = format!("{e:#}");
                Some(
                    wanted
                        .iter()
                        .flatten()
                        .map(|s| ServiceReport {
                            id: s.id,
                            revision: s.revision,
                            state: if s.running && !paused {
                                ServiceState::Restarting
                            } else {
                                ServiceState::Stopped
                            },
                            restart_count: 0,
                            exit_code: None,
                            started_at: None,
                            error: Some(error.clone()),
                        })
                        .collect(),
                )
            }
        };
        reports.send_if_modified(|current| {
            let changed = *current != next;
            *current = next;
            changed
        });
        tokio::select! {
            _ = tokio::time::sleep(PASS_INTERVAL) => {}
            _ = nudge.notified() => {}
            changed = desired.changed() => if changed.is_err() { return },
        }
    }
}

/// Looks at Docker, acts, and looks again if anything changed.
async fn pass(
    host_id: HostId,
    state: &StateDir,
    blobs: &BlobStore,
    desired: Option<&[ServiceAssignment]>,
    paused: bool,
    retries: &mut Retries,
    exits: &mut Exits,
) -> anyhow::Result<Vec<ServiceReport>> {
    let mut observed = list_containers(host_id).await?;
    let actions = plan(desired, &observed, paused, retries, Instant::now());
    if !actions.is_empty() {
        for action in actions {
            act(host_id, state, blobs, action, retries).await;
        }
        observed = list_containers(host_id).await?;
    }
    exits.fill(&mut observed);
    Ok(report(desired, &observed, paused, retries))
}

async fn act(
    host_id: HostId,
    state: &StateDir,
    blobs: &BlobStore,
    action: Action,
    retries: &mut Retries,
) {
    // Only bringing a service up backs off; stops and removes retry every pass.
    let (result, retried) = match action {
        Action::Create(service) => {
            info!(
                service = service.name,
                revision = service.revision,
                "creating service container"
            );
            let result = create(host_id, state, blobs, &service).await;
            (result, Some((service.id, service.revision)))
        }
        Action::Start(id, revision) => {
            info!(service = %id.0, "starting service container");
            let result = docker(["start".into(), container_name(id).into()]).await;
            (result, Some((id, revision)))
        }
        Action::Stop(id) => {
            info!(service = %id.0, "stopping service container");
            let grace = STOP_GRACE_SECS.to_string();
            (
                docker([
                    "stop".into(),
                    "-t".into(),
                    grace.into(),
                    container_name(id).into(),
                ])
                .await,
                None,
            )
        }
        Action::Remove(id) => {
            info!(service = %id.0, "removing deleted service container");
            retries.succeeded(id);
            let result = docker(["rm".into(), "-f".into(), container_name(id).into()]).await;
            let _ = tokio::fs::remove_dir_all(state.service_dir(id)).await;
            (result, None)
        }
    };
    match (result, retried) {
        (Ok(()), Some((id, _))) => retries.succeeded(id),
        (Ok(()), None) => {}
        (Err(e), Some((id, revision))) => {
            warn!(service = %id.0, "{e:#}");
            retries.failed(id, revision, format!("{e:#}"), Instant::now());
        }
        (Err(e), None) => warn!("{e:#}"),
    }
}

async fn create(
    host_id: HostId,
    state: &StateDir,
    blobs: &BlobStore,
    service: &ServiceAssignment,
) -> anyhow::Result<()> {
    let files = state.service_files(service.id, service.revision);
    if !service.spec.inputs.is_empty() {
        let _ = tokio::fs::remove_dir_all(&files).await;
        for input in &service.spec.inputs {
            let rel = validate_rel_path(&input.rel_path)?;
            let cached = blobs
                .ensure_blob(&input.hash)
                .await
                .with_context(|| format!("downloading {}", input.rel_path))?;
            stage_file(&cached, &files.join(rel), true).await?;
        }
    }
    let name = container_name(service.id);
    docker(["rm".into(), "-f".into(), name.clone().into()]).await?;
    docker(run_args(host_id, service, &files)).await?;
    // Older revisions' files are no longer mounted.
    if let Ok(mut dir) = tokio::fs::read_dir(state.service_dir(service.id)).await {
        while let Ok(Some(entry)) = dir.next_entry().await {
            if entry.path() != files {
                let _ = tokio::fs::remove_dir_all(entry.path()).await;
            }
        }
    }
    Ok(())
}

/// `docker run` for one revision of a service. Files are at `/work`, and
/// `persist_data` keeps a volume at `/data` across revisions.
pub fn run_args(
    host_id: HostId,
    service: &ServiceAssignment,
    files: &std::path::Path,
) -> Vec<OsString> {
    let id = service.id;
    let mut args: Vec<OsString> = [
        "run".to_owned(),
        "-d".into(),
        "--name".into(),
        container_name(id),
        "--restart".into(),
        "unless-stopped".into(),
        "--init".into(),
        "--label".into(),
        format!("{SERVICE_LABEL}={}", id.0),
        "--label".into(),
        format!("{REVISION_LABEL}={}", service.revision),
        "--label".into(),
        format!("{HOST_LABEL}={}", host_id.0),
        // A service runs for months, so its log must not fill the disk.
        "--log-driver".into(),
        "json-file".into(),
        "--log-opt".into(),
        "max-size=10m".into(),
        "--log-opt".into(),
        "max-file=3".into(),
        "-e".into(),
        format!("SERVICE_NAME={}", service.name),
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    for var in &service.spec.env {
        args.push("-e".into());
        args.push(format!("{}={}", var.key, var.value).into());
    }
    if !service.spec.inputs.is_empty() {
        args.push("-v".into());
        args.push(mount_arg(files, "/work"));
        args.push("-w".into());
        args.push("/work".into());
    }
    if service.spec.persist_data {
        args.push("-v".into());
        args.push(format!("{}:/data", volume_name(id)).into());
    }
    if service.spec.use_gpu {
        args.push("--gpus".into());
        args.push("all".into());
    }
    args.push(service.spec.image.clone().into());
    args.extend(service.spec.command.iter().map(OsString::from));
    args
}

pub(crate) async fn docker<I: IntoIterator<Item = OsString>>(args: I) -> anyhow::Result<()> {
    let args: Vec<OsString> = args.into_iter().collect();
    let output = Command::new("docker")
        .args(&args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .context("running docker")?;
    if output.status.success() {
        return Ok(());
    }
    let verb = args
        .first()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_default();
    anyhow::bail!("docker {verb}: {}", docker_error(&output.stderr))
}

/// The line of Docker's stderr that says what went wrong, without its usage hint.
pub(crate) fn docker_error(stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let line = stderr
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with("Run '"))
        .unwrap_or_default();
    line.strip_prefix("docker: ").unwrap_or(line).to_owned()
}

pub(crate) async fn docker_output(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let output = Command::new("docker")
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .context("running docker")?;
    anyhow::ensure!(
        output.status.success(),
        "docker {}: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

async fn list_containers(host_id: HostId) -> anyhow::Result<Vec<Container>> {
    let filter = format!("label={HOST_LABEL}={}", host_id.0);
    let names = docker_output(&["ps", "-a", "--filter", &filter, "--format", "{{.Names}}"]).await?;
    let names: Vec<&str> = std::str::from_utf8(&names)?
        .lines()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["inspect"];
    args.extend(&names);
    // A container removed between the two calls fails the inspect; the next pass sees it gone.
    parse_inspect(&docker_output(&args).await?)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Inspected {
    name: String,
    #[serde(default)]
    restart_count: u32,
    state: InspectedState,
    config: InspectedConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedState {
    status: String,
    #[serde(default)]
    exit_code: i32,
    #[serde(default)]
    started_at: String,
    #[serde(default)]
    finished_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedConfig {
    #[serde(default)]
    labels: Option<HashMap<String, String>>,
}

/// The labelled containers in `docker inspect` output.
pub fn parse_inspect(json: &[u8]) -> anyhow::Result<Vec<Container>> {
    let inspected: Vec<Inspected> =
        serde_json::from_slice(json).context("parsing docker inspect")?;
    Ok(inspected
        .into_iter()
        .filter_map(|c| {
            let labels = c.config.labels?;
            let id = ServiceId(Uuid::parse_str(labels.get(SERVICE_LABEL)?).ok()?);
            let revision = labels.get(REVISION_LABEL)?.parse().ok()?;
            Some(Container {
                name: c.name.trim_start_matches('/').to_owned(),
                id,
                revision,
                status: c.state.status,
                exit_code: c.state.exit_code,
                restart_count: c.restart_count,
                started_at: parse_docker_time(&c.state.started_at),
                finished_at: parse_docker_time(&c.state.finished_at),
            })
        })
        .collect())
}

/// Unix ms from Docker's RFC 3339 UTC times. Docker writes year 1 for "never".
pub fn parse_docker_time(time: &str) -> Option<UnixMs> {
    let (date, rest) = time.split_once('T')?;
    let mut date = date.split('-').map(|p| p.parse::<i64>());
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    if year < 1970 {
        return None;
    }
    let rest = rest.strip_suffix('Z')?;
    let (clock, fraction) = rest.split_once('.').unwrap_or((rest, ""));
    let mut clock = clock.split(':').map(|p| p.parse::<i64>());
    let (h, m, s) = (
        clock.next()?.ok()?,
        clock.next()?.ok()?,
        clock.next()?.ok()?,
    );
    let millis = format!("{fraction:0<3}").get(..3)?.parse::<i64>().ok()?;
    // Days from the civil date, after Howard Hinnant's `days_from_civil`.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + m) * 60_000 + s * 1000 + millis)
}

async fn docker_logs(name: &str, tail: u32) -> Result<Vec<String>, String> {
    let output = Command::new("docker")
        .args(["logs", "--timestamps", "--tail", &tail.to_string(), name])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("running docker: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.contains("No such container") {
            "The service has no container yet.".into()
        } else {
            format!("docker logs: {}", stderr.trim())
        });
    }
    Ok(merge_logs(&output.stdout, &output.stderr))
}

/// Interleaves `docker logs --timestamps` stdout and stderr by time, keeping
/// the newest lines that fit in one agent message.
pub fn merge_logs(stdout: &[u8], stderr: &[u8]) -> Vec<String> {
    let mut lines: Vec<String> = String::from_utf8_lossy(stdout)
        .lines()
        .chain(String::from_utf8_lossy(stderr).lines())
        .map(str::to_owned)
        .collect();
    // Timestamps are RFC 3339 UTC, so text order is time order to the second.
    lines.sort_by(|a, b| a.get(..19).cmp(&b.get(..19)));
    let mut bytes = 0;
    let keep = lines
        .iter()
        .rev()
        .take_while(|line| {
            bytes += line.len() + 8;
            bytes <= MAX_LOG_BYTES
        })
        .count();
    lines.split_off(lines.len() - keep)
}

#[cfg(test)]
mod tests {
    use protocol::{EnvVar, ServiceSpec};

    use super::*;

    fn service(n: u128, revision: u32, running: bool) -> ServiceAssignment {
        ServiceAssignment {
            id: ServiceId(Uuid::from_u128(n)),
            revision,
            name: format!("svc{n}"),
            spec: ServiceSpec {
                image: "node:22-alpine".into(),
                command: vec!["node".into(), "bot.js".into()],
                env: vec![EnvVar {
                    key: "DISCORD_TOKEN".into(),
                    value: "abc".into(),
                }],
                inputs: vec![],
                use_gpu: false,
                persist_data: true,
            },
            running,
        }
    }

    fn container(n: u128, revision: u32, status: &str) -> Container {
        Container {
            name: container_name(ServiceId(Uuid::from_u128(n))),
            id: ServiceId(Uuid::from_u128(n)),
            revision,
            status: status.into(),
            exit_code: 0,
            restart_count: 0,
            started_at: Some(1),
            finished_at: None,
        }
    }

    fn id(n: u128) -> ServiceId {
        ServiceId(Uuid::from_u128(n))
    }

    #[test]
    fn a_matching_running_container_is_left_alone_after_a_reconnect() {
        let desired = [service(1, 3, true)];
        let observed = [container(1, 3, "running")];
        let now = Instant::now();
        assert_eq!(
            plan(Some(&desired), &observed, false, &Retries::default(), now),
            vec![]
        );
        // Docker is already restarting a crashed one; the agent does not interfere.
        let observed = [container(1, 3, "restarting")];
        assert_eq!(
            plan(Some(&desired), &observed, false, &Retries::default(), now),
            vec![]
        );
    }

    #[test]
    fn plan_creates_replaces_starts_stops_and_removes() {
        let now = Instant::now();
        let none = Retries::default();
        let desired = [
            service(1, 1, true),
            service(2, 2, true),
            service(3, 1, true),
            service(4, 1, false),
        ];
        let observed = [
            container(2, 1, "running"),
            container(3, 1, "exited"),
            container(4, 1, "running"),
            container(9, 1, "running"),
        ];
        assert_eq!(
            plan(Some(&desired), &observed, false, &none, now),
            vec![
                Action::Remove(id(9)),
                Action::Create(desired[0].clone()),
                Action::Create(desired[1].clone()),
                Action::Start(id(3), 1),
                Action::Stop(id(4)),
            ]
        );
    }

    #[test]
    fn a_paused_host_stops_its_services_even_before_the_coordinator_answers() {
        let now = Instant::now();
        let none = Retries::default();
        let observed = [container(1, 1, "running"), container(2, 1, "exited")];
        assert_eq!(
            plan(None, &observed, true, &none, now),
            vec![Action::Stop(id(1))]
        );
        assert_eq!(plan(None, &observed, false, &none, now), vec![]);

        let desired = [service(1, 1, true), service(2, 1, true)];
        assert_eq!(
            plan(Some(&desired), &observed, true, &none, now),
            vec![Action::Stop(id(1))]
        );
        // Resuming starts both again, without replacing them.
        assert_eq!(
            plan(
                Some(&desired),
                &[container(1, 1, "exited"), container(2, 1, "exited")],
                false,
                &none,
                now
            ),
            vec![Action::Start(id(1), 1), Action::Start(id(2), 1)]
        );
        let reports = report(Some(&desired), &observed, true, &none);
        assert!(reports.iter().all(|r| r.state == ServiceState::Stopped));
    }

    #[test]
    fn failed_creates_back_off_from_two_seconds_doubling_to_a_minute() {
        let start = Instant::now();
        let desired = [service(1, 1, true)];
        let mut retries = Retries::default();
        let mut now = start;
        let mut delays = Vec::new();
        for _ in 0..8 {
            assert_eq!(
                plan(Some(&desired), &[], false, &retries, now),
                vec![Action::Create(desired[0].clone())]
            );
            retries.failed(id(1), 1, "pull access denied".into(), now);
            let retry = retries.get(id(1), 1).unwrap().clone();
            delays.push(retry.delay.as_secs());
            assert_eq!(
                plan(
                    Some(&desired),
                    &[],
                    false,
                    &retries,
                    retry.next_at - Duration::from_millis(1)
                ),
                vec![],
                "waits out the delay"
            );
            now = retry.next_at;
        }
        assert_eq!(delays, [2, 4, 8, 16, 32, 60, 60, 60]);

        let reports = report(Some(&desired), &[], false, &retries);
        assert_eq!(reports[0].state, ServiceState::Restarting);
        assert_eq!(reports[0].error.as_deref(), Some("pull access denied"));

        // A redeploy is a new revision, so it starts over right away.
        let redeployed = [service(1, 2, true)];
        assert_eq!(
            plan(Some(&redeployed), &[], false, &retries, now),
            vec![Action::Create(redeployed[0].clone())]
        );
        retries.failed(id(1), 2, "still failing".into(), now);
        assert_eq!(retries.get(id(1), 2).unwrap().delay, FIRST_RETRY);
        retries.succeeded(id(1));
        assert!(retries.get(id(1), 2).is_none());
    }

    #[test]
    fn reports_cover_each_service_and_unclaimed_containers() {
        let none = Retries::default();
        let desired = [
            service(1, 2, true),
            service(2, 1, false),
            service(3, 1, true),
        ];
        let mut crashed = container(1, 2, "restarting");
        crashed.restart_count = 4;
        crashed.exit_code = 1;
        crashed.finished_at = Some(9);
        let observed = [
            crashed,
            container(2, 1, "exited"),
            container(8, 1, "running"),
        ];
        let reports = report(Some(&desired), &observed, false, &none);
        let states: Vec<_> = reports.iter().map(|r| (r.id, r.state)).collect();
        assert_eq!(
            states,
            vec![
                (id(1), ServiceState::Restarting),
                (id(2), ServiceState::Stopped),
                (id(3), ServiceState::Starting),
                (id(8), ServiceState::Running),
            ]
        );
        assert_eq!(
            (reports[0].restart_count, reports[0].exit_code),
            (4, Some(1))
        );
        assert_eq!(reports[1].exit_code, None);
    }

    #[test]
    fn the_last_exit_code_outlives_the_restart_that_clears_it() {
        let mut exits = Exits::default();
        let mut crashed = container(1, 1, "restarting");
        crashed.exit_code = 3;
        crashed.finished_at = Some(5);
        let mut observed = [crashed.clone()];
        exits.fill(&mut observed);
        let mut restarted = Container {
            status: "running".into(),
            exit_code: 0,
            ..crashed
        };
        let mut observed = [restarted.clone()];
        exits.fill(&mut observed);
        assert_eq!(observed[0].exit_code, 3);

        // Without a pass that saw it stopped, the code is unknown, not 0.
        let mut fresh = Exits::default();
        restarted.name = "other".into();
        let mut observed = [restarted];
        fresh.fill(&mut observed);
        let reports = report(None, &observed, false, &Retries::default());
        assert_eq!(reports[0].exit_code, None);
    }

    #[test]
    fn run_args_label_the_container_and_mount_files_and_data() {
        let host = HostId(Uuid::from_u128(5));
        let mut svc = service(1, 7, true);
        svc.spec.inputs = vec![protocol::InputFile {
            rel_path: "bot.js".into(),
            hash: protocol::BlobHash("ab".repeat(32)),
            size_bytes: 1,
        }];
        let args: Vec<String> = run_args(host, &svc, std::path::Path::new("/state/services/x/r7"))
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect();
        let joined = args.join(" ");
        for expected in [
            "run -d --name hosting-gpu-svc-00000000-0000-0000-0000-000000000001",
            "--restart unless-stopped",
            "--label hosting-gpu.service=00000000-0000-0000-0000-000000000001",
            "--label hosting-gpu.revision=7",
            "--label hosting-gpu.host=00000000-0000-0000-0000-000000000005",
            "-e DISCORD_TOKEN=abc",
            "-v /state/services/x/r7:/work -w /work",
            "-v hosting-gpu-svc-00000000-0000-0000-0000-000000000001:/data",
            "node:22-alpine node bot.js",
        ] {
            assert!(
                joined.contains(expected),
                "{expected} missing from {joined}"
            );
        }
        assert!(!joined.contains("--gpus"), "CPU-only by default");
        svc.spec.use_gpu = true;
        let args = run_args(host, &svc, std::path::Path::new("/x"));
        assert!(args.windows(2).any(|w| w[0] == "--gpus" && w[1] == "all"));
    }

    #[test]
    fn docker_errors_keep_the_reason_and_drop_the_usage_hint() {
        let stderr = b"Unable to find image 'x:1' locally\ndocker: Error response from daemon: pull access denied\n\nRun 'docker run --help' for more information\n";
        assert_eq!(
            docker_error(stderr),
            "Error response from daemon: pull access denied"
        );
    }

    #[test]
    fn parses_docker_inspect_and_times() {
        let json = br#"[{
            "Name": "/hosting-gpu-svc-00000000-0000-0000-0000-000000000001",
            "RestartCount": 3,
            "State": {"Status": "running", "ExitCode": 0,
                      "StartedAt": "2026-12-05T10:11:12.345678901Z",
                      "FinishedAt": "0001-01-01T00:00:00Z"},
            "Config": {"Labels": {"hosting-gpu.service": "00000000-0000-0000-0000-000000000001",
                                  "hosting-gpu.revision": "2"}}
        }, {
            "Name": "/unrelated", "State": {"Status": "running"}, "Config": {"Labels": null}
        }]"#;
        let containers = parse_inspect(json).unwrap();
        assert_eq!(containers.len(), 1);
        let c = &containers[0];
        assert_eq!((c.id, c.revision, c.restart_count), (id(1), 2, 3));
        assert_eq!(c.finished_at, None);
        assert_eq!(c.started_at, Some(1_796_465_472_345));
        assert_eq!(parse_docker_time("1970-01-01T00:00:01Z"), Some(1000));
        assert_eq!(
            parse_docker_time("2000-03-01T00:00:00.5Z"),
            Some(951_868_800_500)
        );
    }

    #[test]
    fn logs_interleave_by_time_and_keep_the_newest_that_fit() {
        let out = b"2026-01-01T00:00:01.1Z ready\n2026-01-01T00:00:03.0Z tick\n";
        let err = b"2026-01-01T00:00:02.0Z warn\n";
        assert_eq!(
            merge_logs(out, err),
            vec![
                "2026-01-01T00:00:01.1Z ready",
                "2026-01-01T00:00:02.0Z warn",
                "2026-01-01T00:00:03.0Z tick"
            ]
        );
        let line = format!("2026-01-01T00:00:00Z {}\n", "x".repeat(1000));
        let many = line.repeat(1000);
        let kept = merge_logs(many.as_bytes(), b"");
        assert!(
            kept.len() < 1000 && kept.iter().map(|l| l.len() + 8).sum::<usize>() <= MAX_LOG_BYTES
        );
    }
}
