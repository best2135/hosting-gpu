//! What the coordinator knows about hosts and active jobs. Each transition
//! returns the browser events and database writes it causes, and `hub` runs them.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    net::{IpAddr, Ipv4Addr},
};

use protocol::{
    AgentBuild, AgentUpdate, BrowserEvent, ChatMessage, CoordinatorMessage, Engine, EngineInstall,
    GpuSpec, Host, HostId, HostSpec, HostStatus, HostWithRecent, Job, JobId, JobSpec, JobStatus,
    OpenSandbox, OutputFile, SandboxId, SandboxList, SandboxOp, SandboxReply, Service, ServiceId,
    ServiceReport, SessionRuntime, TaskAssignment, TaskId, TaskOutcome, TaskPayload, TaskStatus,
    Telemetry, UnixMs, UserLogin,
};
use tokio::sync::{
    mpsc::{self, error::TrySendError},
    oneshot,
};
use tracing::warn;
use uuid::Uuid;

use crate::{
    jobs::{
        JobChange, JobKey, Jobs, RenderJob, SlotOccupancy, TaskUpdate, cuda_version, live,
        progress, requeue, single_attempt, whole_host,
    },
    rollup::MinuteFold,
    sandboxes::{HostNow, SandboxError, SandboxRecord},
    services::ServiceRecord,
};

pub const RECENT_SAMPLES: usize = 120;
pub const OFFLINE_AFTER_MS: UnixMs = 10_000;

/// Milliseconds on a monotonic clock, for timeouts a wall clock step must not trip.
pub type MonoMs = i64;

/// The time of a transition: wall clock for what browsers see, monotonic
/// clock for deadlines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub wall: UnixMs,
    pub mono: MonoMs,
}

/// One agent WebSocket connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnId(pub u64);

/// Messages waiting for an agent's socket. Full means the agent is not reading,
/// and a message that does not fit is dropped.
pub type AgentTx = mpsc::Sender<CoordinatorMessage>;
/// Room for an 8-GPU host running 8 tasks per GPU.
pub const AGENT_QUEUE: usize = 64;

// One per host, so boxing the online state would save nothing worth the indirection.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
enum Presence {
    Offline,
    Online(Online),
}

#[derive(Debug)]
struct Online {
    conn: ConnId,
    peer_ip: IpAddr,
    /// Dropping this closes the agent's socket.
    agent: AgentTx,
    paused: bool,
    last_report: MonoMs,
    pending_cancels: VecDeque<(TaskId, u32)>,
    /// Engine changes sent to this agent and not yet answered. Dropping one
    /// tells its caller the host went offline.
    engine_requests: HashMap<Uuid, EngineAnswer>,
    /// Service log reads sent to this agent and not yet answered.
    log_requests: HashMap<Uuid, LogsAnswer>,
    /// Inbox deliveries sent to this agent and not yet answered.
    inbox_requests: HashMap<Uuid, InboxAnswer>,
    /// The SHA-256 of the build last offered to this agent.
    offered_build: Option<String>,
}

impl Online {
    fn silent_at(&self, now: Now) -> bool {
        now.mono - self.last_report >= OFFLINE_AFTER_MS
    }
}

#[derive(Debug)]
struct Entry {
    owner: UserLogin,
    spec: HostSpec,
    last_seen: UnixMs,
    presence: Presence,
    recent: VecDeque<Telemetry>,
    minute: Option<MinuteFold>,
    /// The build its agent said it is restarting into, until it says hello again.
    updating_to: Option<String>,
    update: AgentUpdate,
}

impl Entry {
    fn new(owner: UserLogin, spec: HostSpec, last_seen: UnixMs) -> Self {
        Entry {
            owner,
            spec,
            last_seen,
            presence: Presence::Offline,
            recent: VecDeque::new(),
            minute: None,
            updating_to: None,
            update: AgentUpdate::Unknown,
        }
    }

    /// Recomputes `update` against the served builds, and offers an online
    /// agent a build it should switch to and has not been offered yet.
    /// Returns whether `update` changed.
    fn refresh_update(&mut self, builds: &[AgentBuild]) -> bool {
        let latest = self
            .spec
            .build
            .as_ref()
            .and_then(|running| protocol::replacement_for(builds, &running.target));
        let update = update_state(&self.spec, latest, self.updating_to.as_deref());
        if let (AgentUpdate::Pending, Some(build), Presence::Online(online)) =
            (update, latest, &mut self.presence)
            && online.offered_build.as_ref() != Some(&build.sha256)
        {
            let offer = CoordinatorMessage::UpdateAvailable {
                build: build.clone(),
            };
            if online.agent.try_send(offer).is_ok() {
                online.offered_build = Some(build.sha256.clone());
            }
        }
        std::mem::replace(&mut self.update, update) != update
    }

    fn status(&self, busy: bool) -> HostStatus {
        match &self.presence {
            Presence::Offline => HostStatus::Offline,
            Presence::Online(Online { paused: true, .. }) => HostStatus::Paused,
            Presence::Online(_) if busy => HostStatus::Busy,
            Presence::Online(_) => HostStatus::Idle,
        }
    }

    fn host(&self, id: HostId, busy: bool) -> Host {
        Host {
            id,
            owner: self.owner.clone(),
            spec: self.spec.clone(),
            status: self.status(busy),
            last_seen: self.last_seen,
            update: self.update,
        }
    }
}

/// How an agent running `spec.build` compares with `latest`, the build served
/// for its target.
fn update_state(
    spec: &HostSpec,
    latest: Option<&AgentBuild>,
    updating_to: Option<&str>,
) -> AgentUpdate {
    let (Some(running), Some(latest)) = (&spec.build, latest) else {
        return AgentUpdate::Unknown;
    };
    if running.sha256 == latest.sha256 {
        AgentUpdate::Current
    } else if updating_to == Some(latest.sha256.as_str()) {
        AgentUpdate::Updating
    } else if running.rejected.contains(&latest.sha256) {
        AgentUpdate::Failed
    } else if !running.auto_update {
        AgentUpdate::Manual
    } else {
        AgentUpdate::Pending
    }
}

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Write {
    Host(Host),
    Rollup(HostId, MinuteFold),
}

#[derive(Debug, Default, PartialEq)]
pub struct Effects {
    pub events: Vec<BrowserEvent>,
    pub writes: Vec<Write>,
    pub jobs: BTreeMap<JobId, JobChange>,
    pub logs: Vec<LogWrite>,
    pub reschedule: bool,
}

#[derive(Debug, PartialEq)]
pub enum LogWrite {
    Append(TaskId, Vec<String>),
    Reset(TaskId),
}

/// Assignments reserve space in the bounded channel before a task can leave
/// the queue. The hub delivers them after persisting the new attempt.
pub struct Dispatch {
    pub permit: mpsc::OwnedPermit<CoordinatorMessage>,
    pub assignment: TaskAssignment,
}

struct ScheduleSlot<'a> {
    host: HostId,
    index: u32,
    gpu: Option<&'a GpuSpec>,
    agent: &'a AgentTx,
    occupancy: Option<SlotOccupancy>,
}

impl ScheduleSlot<'_> {
    fn allows(&self, job: JobId, limit: u32) -> bool {
        self.occupancy
            .is_none_or(|active| active.job == job && active.count < limit)
    }

    fn reserve(&mut self, job: JobId) {
        self.occupancy
            .get_or_insert(SlotOccupancy { job, count: 0 })
            .count += 1;
    }
}

struct Reservation {
    task: TaskId,
    host: HostId,
    gpu: u32,
    permit: mpsc::OwnedPermit<CoordinatorMessage>,
    master_addr: Option<IpAddr>,
}

#[derive(Debug, Clone)]
pub struct SessionUpstream {
    pub url: reqwest::Url,
    pub runtime: SessionRuntime,
    pub auth_token: String,
}

/// What an agent's `Hello` claims, plus the login of the connection that sent it.
#[derive(Debug)]
pub struct Hello {
    pub owner: UserLogin,
    pub host_id: HostId,
    pub spec: HostSpec,
    pub paused: bool,
    pub peer_ip: IpAddr,
}

/// A `Hello` that `Registry::admit` accepted, and the host record to store
/// before `Registry::join`.
#[derive(Debug)]
pub struct Admission {
    host: Host,
    now: Now,
    peer_ip: IpAddr,
}

impl Admission {
    pub fn host(&self) -> &Host {
        &self.host
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelloError {
    OwnedBy(UserLogin),
    AlreadyConnected,
    /// The host could not be stored, so it was not registered.
    NotStored,
}

/// Why a request only a host's owner may make did not reach its agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostRequestError {
    UnknownHost,
    NotOwner,
    Offline,
    /// The agent is not reading its queue, so the request was not sent.
    AgentBusy,
}

/// An owner's change to a host's engine list, for its agent to check and apply.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineChange {
    Add {
        engine: Engine,
        path: String,
        version: Option<String>,
    },
    Remove { path: String },
}

/// The agent's answer to an engine change: the install, or why it refused.
pub type EngineResult = Result<EngineInstall, String>;
pub type EngineAnswer = oneshot::Sender<EngineResult>;
/// The agent's answer to a service log read: the lines, or why it could not.
pub type LogsResult = Result<Vec<String>, String>;
pub type LogsAnswer = oneshot::Sender<LogsResult>;
/// The agent's answer to a sandbox op, or why it failed.
pub type SandboxResult = Result<SandboxReply, String>;
pub type SandboxAnswer = oneshot::Sender<SandboxResult>;
/// The agent's answer to an inbox delivery: delivered, or why not.
pub type InboxResult = Result<(), String>;
pub type InboxAnswer = oneshot::Sender<InboxResult>;

#[derive(Debug, Default)]
pub struct Registry {
    hosts: BTreeMap<HostId, Entry>,
    conns: HashMap<ConnId, HostId>,
    jobs: Jobs,
    log_batches: BTreeMap<TaskId, Vec<String>>,
    upstreams: HashMap<TaskId, SessionUpstream>,
    services: BTreeMap<ServiceId, ServiceRecord>,
    /// The last report about each service from the agent of its host.
    service_reports: HashMap<ServiceId, ServiceReport>,
    /// The agent builds served, one per target triple.
    agent_builds: Vec<AgentBuild>,
    sandboxes: BTreeMap<SandboxId, SandboxRecord>,
    /// Hosts whose owner turned sandboxes off.
    sandboxes_off: BTreeSet<HostId>,
    /// Hosts that missed the removal of a closed sandbox while offline.
    sandbox_cleanup: BTreeSet<HostId>,
    /// Sandbox ops sent to an agent connection and not yet answered.
    sandbox_requests: HashMap<Uuid, (ConnId, SandboxAnswer)>,
}

impl Registry {
    /// Hosts loaded from the database start offline until their agent says hello.
    pub fn load(hosts: Vec<Host>) -> Self {
        let hosts = hosts
            .into_iter()
            .map(|h| (h.id, Entry::new(h.owner, h.spec, h.last_seen)))
            .collect();
        Registry {
            hosts,
            ..Self::default()
        }
    }

    pub fn hosts(&self) -> Vec<HostWithRecent> {
        self.hosts
            .iter()
            .map(|(id, e)| HostWithRecent {
                host: e.host(*id, self.busy(*id)),
                recent: e.recent.iter().cloned().collect(),
            })
            .collect()
    }

    pub fn snapshot(&self, jobs: Vec<Job>) -> BrowserEvent {
        BrowserEvent::Snapshot {
            hosts: self.hosts(),
            jobs,
            active_tasks: self.jobs.active_tasks().cloned().collect(),
            services: self.services(),
        }
    }

    /// Checks a `Hello`. A session for the same host that has been silent for
    /// `OFFLINE_AFTER_MS` is dead, so it goes offline here and its effects come
    /// back with the admission. `hub` stores the admitted host before `join`
    /// puts it online, so a host is never welcomed before its ownership is durable.
    pub fn admit(&mut self, hello: Hello, now: Now) -> Result<(Admission, Effects), HelloError> {
        let Hello {
            owner,
            host_id: id,
            spec,
            paused,
            peer_ip,
        } = hello;
        let mut expired = Effects::default();
        if let Some(existing) = self.hosts.get(&id) {
            if existing.owner != owner {
                return Err(HelloError::OwnedBy(existing.owner.clone()));
            }
            match &existing.presence {
                Presence::Online(online) if online.silent_at(now) => {
                    self.go_offline(id, &mut expired)
                }
                Presence::Online(_) => return Err(HelloError::AlreadyConnected),
                Presence::Offline => {}
            }
        }
        let status = if paused {
            HostStatus::Paused
        } else {
            HostStatus::Idle
        };
        let host = Host {
            id,
            owner,
            spec,
            status,
            last_seen: now.wall,
            update: AgentUpdate::Unknown,
        };
        Ok((Admission { host, now, peer_ip }, expired))
    }

    /// Puts an admitted host online and welcomes its agent.
    pub fn join(&mut self, admission: Admission, conn: ConnId, agent: AgentTx) -> BrowserEvent {
        let Admission { host, now, peer_ip } = admission;
        // The agent hears Welcome before anything the registry sends later.
        let _ = agent.try_send(CoordinatorMessage::Welcome {
            owner: host.owner.clone(),
        });
        let online = Online {
            conn,
            peer_ip,
            agent,
            paused: host.status == HostStatus::Paused,
            last_report: now.mono,
            pending_cancels: VecDeque::new(),
            engine_requests: HashMap::new(),
            log_requests: HashMap::new(),
            inbox_requests: HashMap::new(),
            offered_build: None,
        };
        let entry = self
            .hosts
            .entry(host.id)
            .or_insert_with(|| Entry::new(host.owner.clone(), host.spec.clone(), host.last_seen));
        entry.spec = host.spec.clone();
        entry.last_seen = host.last_seen;
        entry.presence = Presence::Online(online);
        entry.updating_to = None;
        entry.refresh_update(&self.agent_builds);
        let host = entry.host(host.id, false);
        self.conns.insert(conn, host.id);
        // Services the agent already runs keep running: it compares this set
        // with its containers and changes only what differs. A host with no
        // services hears an empty set once its agent reports a container.
        if self.services.values().any(|r| r.host == host.id) {
            self.push_services(host.id);
        }
        // Sandboxes closed while the host was away are removed now.
        let ids = self.sandbox_ids(host.id);
        if (!ids.is_empty() || self.sandbox_cleanup.contains(&host.id))
            && let Presence::Online(online) = entry_presence(&self.hosts, host.id)
            && online
                .agent
                .try_send(CoordinatorMessage::SetSandboxes { ids })
                .is_ok()
        {
            self.sandbox_cleanup.remove(&host.id);
        }
        BrowserEvent::HostUpserted { host }
    }

    pub fn telemetry(&mut self, conn: ConnId, mut sample: Telemetry, now: Now) -> Effects {
        let Some((id, entry)) = self.connected(conn) else {
            return Effects::default();
        };
        let Presence::Online(online) = &mut entry.presence else {
            return Effects::default();
        };
        online.last_report = now.mono;
        entry.last_seen = now.wall;
        // A GPU the hello did not register has no spec to chart or roll up against.
        sample
            .gpus
            .retain(|gpu| entry.spec.gpus.iter().any(|spec| spec.index == gpu.index));
        let mut effects = Effects::default();
        match &mut entry.minute {
            None => entry.minute = Some(MinuteFold::new(&sample)),
            Some(fold) => {
                if let Some(closed) = fold.push(&sample) {
                    effects.writes.push(Write::Rollup(id, closed));
                }
            }
        }
        if entry.recent.len() == RECENT_SAMPLES {
            entry.recent.pop_front();
        }
        entry.recent.push_back(sample.clone());
        effects.events.push(BrowserEvent::HostTelemetry {
            host_id: id,
            sample,
        });
        effects
    }

    pub fn paused_changed(&mut self, conn: ConnId, paused: bool) -> Effects {
        let Some((id, entry)) = self.connected(conn) else {
            return Effects::default();
        };
        let Presence::Online(online) = &mut entry.presence else {
            return Effects::default();
        };
        if online.paused == paused {
            return Effects::default();
        }
        online.paused = paused;
        let now = entry.last_seen;
        let mut effects = upserted(self.hosts[&id].host(id, self.busy(id)));
        if paused {
            self.reclaim_host(id, now, false, &mut effects);
        }
        effects.events.extend(self.service_events(id));
        effects.reschedule = true;
        effects
    }

    /// The engine list the agent reports after an owner changed it.
    pub fn engines_changed(&mut self, conn: ConnId, engines: Vec<EngineInstall>) -> Effects {
        let Some((id, entry)) = self.connected(conn) else {
            return Effects::default();
        };
        entry.spec.engines = engines;
        let mut effects = upserted(self.hosts[&id].host(id, self.busy(id)));
        effects.reschedule = true;
        effects
    }

    /// Hands the agent's answer to whoever is waiting on `request_id`.
    pub fn engine_result(&mut self, conn: ConnId, request_id: Uuid, result: EngineResult) {
        if let Some((_, entry)) = self.connected(conn)
            && let Presence::Online(online) = &mut entry.presence
            && let Some(answer) = online.engine_requests.remove(&request_id)
        {
            let _ = answer.send(result);
        }
    }

    /// The agent builds now served. Online agents of a host with a different
    /// build hear about it, and browsers see each host whose state changed.
    pub fn set_agent_builds(&mut self, builds: Vec<AgentBuild>) -> Effects {
        if builds == self.agent_builds {
            return Effects::default();
        }
        self.agent_builds = builds;
        let mut effects = Effects::default();
        let ids: Vec<HostId> = self.hosts.keys().copied().collect();
        for id in ids {
            let entry = self.hosts.get_mut(&id).expect("known host");
            if !entry.refresh_update(&self.agent_builds) {
                continue;
            }
            let busy = self.busy(id);
            effects.events.push(BrowserEvent::HostUpserted {
                host: self.hosts[&id].host(id, busy),
            });
        }
        effects
    }

    /// The agent is restarting into `sha256`.
    pub fn agent_updating(&mut self, conn: ConnId, sha256: String) -> Effects {
        let Some(&id) = self.conns.get(&conn) else {
            return Effects::default();
        };
        let entry = self.hosts.get_mut(&id).expect("connected host");
        entry.updating_to = Some(sha256);
        entry.refresh_update(&self.agent_builds);
        let busy = self.busy(id);
        Effects {
            events: vec![BrowserEvent::HostUpserted {
                host: self.hosts[&id].host(id, busy),
            }],
            ..Effects::default()
        }
    }

    pub fn disconnected(&mut self, conn: ConnId) -> Effects {
        let mut effects = Effects::default();
        if let Some(&id) = self.conns.get(&conn) {
            self.go_offline(id, &mut effects);
        }
        effects
    }

    /// Takes offline every host whose agent has not reported for `OFFLINE_AFTER_MS`.
    pub fn tick(&mut self, now: Now) -> Effects {
        let mut effects = self.go_offline_where(|online| online.silent_at(now));
        // An agent too old to answer engine changes leaves requests whose callers gave up.
        for entry in self.hosts.values_mut() {
            if let Presence::Online(online) = &mut entry.presence {
                online
                    .engine_requests
                    .retain(|_, answer| !answer.is_closed());
                online.log_requests.retain(|_, answer| !answer.is_closed());
            }
        }
        self.sandbox_requests
            .retain(|_, (_, answer)| !answer.is_closed());
        // Cancels that found an agent's queue full go out as soon as it drains.
        self.flush_cancels();
        effects.events.extend(
            std::mem::take(&mut self.log_batches)
                .into_iter()
                .map(|(task_id, lines)| BrowserEvent::TaskLog { task_id, lines }),
        );
        effects
    }

    /// Takes every host offline because the coordinator is stopping, which
    /// writes each open minute and `last_seen` and closes every agent socket.
    pub fn shutdown(&mut self) -> Effects {
        self.go_offline_where(|_| true)
    }

    fn go_offline_where(&mut self, pred: impl Fn(&Online) -> bool) -> Effects {
        let leaving: Vec<HostId> = self
            .hosts
            .iter()
            .filter(|(_, e)| matches!(&e.presence, Presence::Online(o) if pred(o)))
            .map(|(id, _)| *id)
            .collect();
        let mut effects = Effects::default();
        for id in leaving {
            self.go_offline(id, &mut effects);
        }
        effects
    }

    /// Asks the host's agent to pause or resume. Status changes only when the
    /// agent confirms with `PausedChanged`.
    pub fn request_pause(
        &mut self,
        id: HostId,
        caller: &UserLogin,
        paused: bool,
    ) -> Result<(), HostRequestError> {
        self.send_for_owner(id, caller, CoordinatorMessage::SetPaused { paused })
            .map(drop)
    }

    /// Asks the host's agent to add or remove an engine. The receiver gets
    /// the agent's answer, or closes if the host goes offline first.
    pub fn request_engine_change(
        &mut self,
        id: HostId,
        caller: &UserLogin,
        change: EngineChange,
    ) -> Result<oneshot::Receiver<EngineResult>, HostRequestError> {
        let request_id = Uuid::new_v4();
        let message = match change {
            EngineChange::Add {
                engine,
                path,
                version,
            } => CoordinatorMessage::AddEngine {
                request_id,
                engine,
                path,
                version,
            },
            EngineChange::Remove { path } => CoordinatorMessage::RemoveEngine { request_id, path },
        };
        let online = self.send_for_owner(id, caller, message)?;
        let (answer, receiver) = oneshot::channel();
        online.engine_requests.insert(request_id, answer);
        Ok(receiver)
    }

    /// Sends `message` to the agent of a host that `caller` owns.
    fn send_for_owner(
        &mut self,
        id: HostId,
        caller: &UserLogin,
        message: CoordinatorMessage,
    ) -> Result<&mut Online, HostRequestError> {
        let entry = self
            .hosts
            .get_mut(&id)
            .ok_or(HostRequestError::UnknownHost)?;
        if &entry.owner != caller {
            return Err(HostRequestError::NotOwner);
        }
        let Presence::Online(online) = &mut entry.presence else {
            return Err(HostRequestError::Offline);
        };
        match online.agent.try_send(message) {
            Ok(()) => Ok(online),
            Err(TrySendError::Full(_)) => {
                warn!(host = %id.0, "agent is not reading; refused an owner request");
                Err(HostRequestError::AgentBusy)
            }
            Err(TrySendError::Closed(_)) => Err(HostRequestError::Offline),
        }
    }

    /// The host that `conn` currently speaks for.
    fn connected(&mut self, conn: ConnId) -> Option<(HostId, &mut Entry)> {
        let id = *self.conns.get(&conn)?;
        Some((id, self.hosts.get_mut(&id)?))
    }

    fn go_offline(&mut self, id: HostId, effects: &mut Effects) {
        let entry = self.hosts.get_mut(&id).expect("known host");
        let Presence::Online(online) = std::mem::replace(&mut entry.presence, Presence::Offline)
        else {
            return;
        };
        self.conns.remove(&online.conn);
        // Dropping an answer tells its caller the host went offline.
        self.sandbox_requests
            .retain(|_, (conn, _)| *conn != online.conn);
        let host = entry.host(id, false);
        effects
            .events
            .push(BrowserEvent::HostUpserted { host: host.clone() });
        effects.writes.push(Write::Host(host));
        if let Some(fold) = entry.minute.take() {
            effects.writes.push(Write::Rollup(id, fold));
        }
        let now = entry.last_seen;
        // If the old socket is still open, it drains these before closing.
        for task_id in self.jobs.host_tasks(id) {
            let task = self.jobs.task(task_id).expect("assigned task");
            let _ = online.agent.try_send(CoordinatorMessage::CancelTask {
                task_id,
                attempt: task.attempt,
            });
        }
        self.reclaim_host(id, now, true, effects);
        effects.events.extend(self.service_events(id));
    }

    fn busy(&self, host: HostId) -> bool {
        self.jobs.host_tasks(host).next().is_some()
    }

    pub fn insert_job(&mut self, entry: RenderJob) {
        self.jobs.insert(entry);
    }

    pub fn recover_jobs(&mut self, jobs: Vec<RenderJob>, now: UnixMs) -> Effects {
        let mut effects = Effects::default();
        for entry in jobs {
            let active: Vec<_> = entry
                .tasks
                .iter()
                .filter(|task| live(task))
                .map(|task| task.id)
                .collect();
            self.insert_job(entry);
            for id in active {
                let task = self.jobs.task(id).expect("recovered task");
                if !live(task) {
                    continue;
                }
                if single_attempt(&task.payload) {
                    self.jobs.end(
                        self.jobs.key_for_task(id),
                        JobStatus::Cancelled,
                        now,
                        &mut effects.jobs,
                    );
                    break;
                }
                self.requeue_task(id, now, &mut effects);
            }
        }
        for change in effects.jobs.values() {
            self.remove_finished(change);
        }
        effects
    }

    fn requeue_task(&mut self, id: TaskId, now: UnixMs, effects: &mut Effects) {
        self.jobs.mutate(id, now, &mut effects.jobs, requeue);
        self.reset_log(id, effects);
        effects.reschedule = true;
    }

    fn reset_log(&mut self, id: TaskId, effects: &mut Effects) {
        self.log_batches.remove(&id);
        effects.logs.push(LogWrite::Reset(id));
    }

    fn reclaim_host(
        &mut self,
        host: HostId,
        now: UnixMs,
        disconnected: bool,
        effects: &mut Effects,
    ) {
        let tasks: Vec<_> = self.jobs.host_tasks(host).collect();
        for id in tasks {
            // Cancelling one single-attempt task ends its job, removing siblings on this host.
            let Some(task) = self.jobs.task(id) else {
                continue;
            };
            if single_attempt(&task.payload) {
                // Keep the attempt live during a soft reclaim so the agent can report its deadline.
                if disconnected {
                    self.cancel_tasks(self.jobs.key_for_task(id), Some(id), now, effects);
                }
            } else if disconnected || !matches!(task.payload, TaskPayload::Container { .. }) {
                self.queue_cancel(id);
                self.requeue_task(id, now, effects);
            }
        }
    }

    fn queue_cancel(&mut self, id: TaskId) {
        let task = self.jobs.task(id).expect("live task");
        if let Some(host) = task.host
            && let Presence::Online(online) =
                &mut self.hosts.get_mut(&host).expect("assigned host").presence
        {
            online.pending_cancels.push_back((id, task.attempt));
        }
    }

    fn flush_cancels(&mut self) {
        for entry in self.hosts.values_mut() {
            if let Presence::Online(online) = &mut entry.presence {
                while let Some(&(task_id, attempt)) = online.pending_cancels.front() {
                    if online
                        .agent
                        .try_send(CoordinatorMessage::CancelTask { task_id, attempt })
                        .is_err()
                    {
                        break;
                    }
                    online.pending_cancels.pop_front();
                }
            }
        }
    }

    pub fn schedule(&mut self, now: UnixMs) -> (Effects, Vec<Dispatch>) {
        self.flush_cancels();
        let mut slots = Vec::new();
        let mut idle = BTreeSet::new();
        for (&host, entry) in &self.hosts {
            let Presence::Online(online) = &entry.presence else {
                continue;
            };
            if online.paused
                || online.agent.is_closed()
                || online.agent.capacity() == 0
                || self.jobs.host_reserved(host)
            {
                continue;
            }
            if !self.busy(host) {
                idle.insert(host);
            }
            let mut seen = BTreeSet::new();
            let mut add_slot = |index, gpu| {
                slots.push(ScheduleSlot {
                    host,
                    index,
                    gpu,
                    agent: &online.agent,
                    occupancy: self.jobs.occupancy(host, index),
                });
            };
            for gpu in &entry.spec.gpus {
                if seen.insert(gpu.index) {
                    add_slot(gpu.index, Some(gpu));
                }
            }
            if entry.spec.gpus.is_empty() {
                add_slot(0, None);
            }
        }
        slots.sort_unstable_by_key(|slot| (slot.host, slot.index));

        let mut reservations = Vec::new();
        for entry in self.jobs.entries.values() {
            if slots.is_empty() {
                break;
            }
            let spec = &entry.job.spec;
            let reserve_host = whole_host(spec);
            let limit = if reserve_host || matches!(spec, JobSpec::Distributed { .. }) {
                1
            } else {
                entry.job.tasks_per_gpu
            };
            let mut eligible: BTreeSet<_> = slots
                .iter()
                .filter(|slot| {
                    let host = &slot.host;
                    if !slot.allows(entry.job.id, limit)
                        || (!entry.job.target_hosts.is_empty()
                            && !entry.job.target_hosts.contains(host))
                    {
                        return false;
                    }
                    let host_spec = &self.hosts[host].spec;
                    if reserve_host {
                        idle.contains(host)
                            && slot.gpu.is_some()
                            && host_spec
                                .gpus
                                .iter()
                                .all(|gpu| eligible_slot(spec, host_spec, Some(gpu)))
                    } else {
                        eligible_slot(spec, host_spec, slot.gpu)
                    }
                })
                .map(|slot| (slot.host, slot.index))
                .collect();
            if eligible.is_empty() {
                continue;
            }

            if let JobSpec::Distributed { nodes, .. } = spec {
                let mut selected = BTreeSet::new();
                let mut gang = Vec::new();
                let ranks = slots
                    .iter()
                    .filter(|slot| eligible.contains(&(slot.host, slot.index)))
                    .filter(|slot| selected.insert(slot.host))
                    .filter_map(|slot| {
                        slot.agent
                            .clone()
                            .try_reserve_owned()
                            .ok()
                            .map(|permit| (slot.host, slot.index, permit))
                    });
                for (task, (host, gpu, permit)) in entry.queued().zip(ranks) {
                    gang.push(Reservation {
                        task: task.id,
                        host,
                        gpu,
                        permit,
                        master_addr: None,
                    });
                }
                if gang.len() != *nodes as usize {
                    continue;
                }
                let master_addr = self.rendezvous_ip(gang[0].host);
                for reservation in &mut gang {
                    reservation.master_addr = Some(master_addr);
                    idle.remove(&reservation.host);
                }
                slots.retain(|slot| {
                    !gang.iter().any(|rank| {
                        rank.host == slot.host && (reserve_host || rank.gpu == slot.index)
                    })
                });
                reservations.extend(gang);
                continue;
            }

            for task in entry.queued() {
                while let Some(index) = slots.iter().position(|slot| {
                    eligible.contains(&(slot.host, slot.index))
                        && !task.failed_on.contains(&slot.host)
                }) {
                    let slot = &mut slots[index];
                    let (host, gpu) = (slot.host, slot.index);
                    match slot.agent.clone().try_reserve_owned() {
                        Ok(permit) => {
                            reservations.push(Reservation {
                                task: task.id,
                                host,
                                gpu,
                                permit,
                                master_addr: None,
                            });
                            idle.remove(&host);
                            if reserve_host {
                                slots.retain(|other| other.host != host);
                                eligible.retain(|(other, _)| *other != host);
                            } else {
                                slot.reserve(entry.job.id);
                                if !slot.allows(entry.job.id, limit) {
                                    slots.swap_remove(index);
                                    eligible.remove(&(host, gpu));
                                }
                            }
                            break;
                        }
                        Err(_) => {
                            slots.retain(|other| other.host != host);
                            eligible.retain(|(other, _)| *other != host);
                        }
                    }
                }
                if eligible.is_empty() {
                    break;
                }
            }
        }

        let mut effects = Effects::default();
        let mut dispatches = Vec::new();
        for Reservation {
            task: id,
            host,
            gpu,
            permit,
            master_addr,
        } in reservations
        {
            let before = self.host_status(host);
            self.jobs.mutate(id, now, &mut effects.jobs, |task| {
                task.status = TaskStatus::Assigned;
                task.attempt += 1;
                task.host = Some(host);
                task.gpu_index = Some(gpu);
                task.error = None;
                if let TaskPayload::Distributed {
                    master_addr: addr, ..
                } = &mut task.payload
                {
                    *addr = master_addr.expect("gang rendezvous address").to_string();
                }
            });
            self.reset_log(id, &mut effects);
            self.emit_status_if_changed(host, before, &mut effects);
            let key = self.jobs.key_for_task(id);
            let entry = &self.jobs.entries[&key];
            let task = self.jobs.task(id).expect("assigned task");
            dispatches.push(Dispatch {
                permit,
                assignment: TaskAssignment {
                    tasks_per_gpu: entry.job.tasks_per_gpu,
                    task_id: id,
                    job_id: task.job_id,
                    attempt: task.attempt,
                    gpu_index: gpu,
                    inputs: entry.inputs.clone(),
                    payload: task.payload.clone(),
                },
            });
        }
        (effects, dispatches)
    }

    fn rendezvous_ip(&self, host: HostId) -> IpAddr {
        let entry = &self.hosts[&host];
        if let Some(ip) = entry
            .spec
            .capabilities
            .tailscale_ip
            .as_deref()
            .and_then(|ip| ip.parse().ok())
        {
            return ip;
        }
        match &entry.presence {
            Presence::Online(online) if !online.peer_ip.is_unspecified() => online.peer_ip,
            _ => IpAddr::V4(Ipv4Addr::LOCALHOST),
        }
    }

    pub fn session_upstream(&self, id: TaskId) -> Option<SessionUpstream> {
        self.upstreams.get(&id).cloned()
    }

    /// The job's ready session replicas, in task order. Jupyter serves only its own
    /// `/sessions/{task_id}` base path, so it never answers on a swarm URL.
    pub fn swarm_upstreams(&self, job: JobId) -> Vec<(TaskId, SessionUpstream)> {
        let mut replicas: Vec<_> = self
            .upstreams
            .iter()
            .filter(|(_, upstream)| upstream.runtime != SessionRuntime::Jupyter)
            .filter_map(|(id, upstream)| {
                let task = self.jobs.task(*id).filter(|task| task.job_id == job)?;
                Some((task.index, *id, upstream.clone()))
            })
            .collect();
        replicas.sort_unstable_by_key(|(index, ..)| *index);
        replicas
            .into_iter()
            .map(|(_, id, upstream)| (id, upstream))
            .collect()
    }

    pub fn output_path_conflicts(&self, id: TaskId, outputs: &[OutputFile]) -> bool {
        self.jobs.output_path_conflicts(id, outputs)
    }

    pub fn accepts(&self, conn: ConnId, id: TaskId, attempt: u32) -> bool {
        self.conns.get(&conn).is_some_and(|host| {
            self.jobs.task(id).is_some_and(|task| {
                live(task) && task.host.as_ref() == Some(host) && task.attempt == attempt
            })
        })
    }

    pub fn report(
        &mut self,
        conn: ConnId,
        id: TaskId,
        attempt: u32,
        update: TaskUpdate,
        now: Now,
    ) -> Effects {
        if !self.accepts(conn, id, attempt) {
            return Effects::default();
        }
        let (host, entry) = self.connected(conn).expect("accepted connection");
        if let Presence::Online(online) = &mut entry.presence {
            online.last_report = now.mono;
        }
        entry.last_seen = now.wall;

        let mut effects = Effects::default();
        match update {
            TaskUpdate::Started => {
                if self.jobs.task(id).expect("accepted task").status == TaskStatus::Assigned {
                    self.jobs.mutate(id, now.wall, &mut effects.jobs, |task| {
                        task.status = TaskStatus::Running;
                        task.started_at = Some(now.wall);
                    });
                }
            }
            TaskUpdate::Progress {
                frames_done,
                frame_progress,
            } => {
                self.jobs.mutate(id, now.wall, &mut effects.jobs, |task| {
                    progress(task, frames_done, frame_progress)
                });
            }
            TaskUpdate::Log(lines) if !lines.is_empty() => {
                self.log_batches
                    .entry(id)
                    .or_default()
                    .extend(lines.iter().cloned());
                effects.logs.push(LogWrite::Append(id, lines));
            }
            TaskUpdate::Log(_) => {}
            TaskUpdate::Endpoint(url) => {
                let task = self.jobs.task(id).expect("accepted task");
                let TaskPayload::Session {
                    runtime,
                    auth_token,
                    base_path,
                    ..
                } = &task.payload
                else {
                    return effects;
                };
                let Ok(url) = reqwest::Url::parse(&url) else {
                    return effects;
                };
                if !matches!(url.scheme(), "http" | "https")
                    || url.host().is_none()
                    || url.path() != "/"
                    || url.query().is_some()
                    || url.fragment().is_some()
                    || !url.username().is_empty()
                    || url.password().is_some()
                {
                    return effects;
                }
                let upstream = SessionUpstream {
                    url,
                    runtime: *runtime,
                    auth_token: auth_token.clone(),
                };
                let endpoint = match upstream.runtime {
                    SessionRuntime::Jupyter => {
                        format!("{base_path}/?token={}", upstream.auth_token)
                    }
                    _ => format!("{base_path}/"),
                };
                self.upstreams.insert(id, upstream);
                self.jobs.mutate(id, now.wall, &mut effects.jobs, |task| {
                    task.endpoint_url = Some(endpoint);
                });
            }
            TaskUpdate::Reclaiming(deadline) => {
                self.jobs.mutate(id, now.wall, &mut effects.jobs, |task| {
                    task.reclaim_deadline_at = Some(deadline);
                });
            }
            TaskUpdate::Finished(TaskOutcome::Cancelled) => {
                let payload = &self.jobs.task(id).expect("accepted task").payload;
                if single_attempt(payload) {
                    self.cancel_tasks(self.jobs.key_for_task(id), Some(id), now.wall, &mut effects);
                } else if matches!(payload, TaskPayload::Container { .. }) {
                    let before = self.host_status(host);
                    self.requeue_task(id, now.wall, &mut effects);
                    self.emit_status_if_changed(host, before, &mut effects);
                } else {
                    // Acknowledgements of coordinator cancels are already stale.
                    return self.paused_changed(conn, true);
                }
            }
            TaskUpdate::Finished(outcome) => {
                let mut statuses = BTreeMap::from([(host, self.host_status(host))]);
                let task = self.jobs.task(id).expect("accepted task");
                let key = self.jobs.key_for_task(id);
                if matches!(outcome, TaskOutcome::Failed { .. })
                    && task.failed_on.len() + 1 >= task.max_attempts as usize
                {
                    statuses.extend(self.queue_job_cancels(key, Some(id)));
                }
                self.jobs
                    .finish(id, host, outcome, now.wall, &mut effects.jobs);
                if self
                    .jobs
                    .task(id)
                    .is_some_and(|task| task.status == TaskStatus::Queued)
                {
                    self.reset_log(id, &mut effects);
                }
                for (id, before) in statuses {
                    self.emit_status_if_changed(id, before, &mut effects);
                }
                effects.reschedule = true;
                self.remove_finished(&effects.jobs[&key.1]);
            }
        }
        effects
    }

    pub fn cancel_job(&mut self, job: &Job, now: UnixMs) -> Effects {
        let mut effects = Effects::default();
        self.cancel_tasks((job.created_at, job.id), None, now, &mut effects);
        effects
    }

    fn cancel_tasks(
        &mut self,
        key: JobKey,
        stopped: Option<TaskId>,
        now: UnixMs,
        effects: &mut Effects,
    ) {
        let mut statuses = self.queue_job_cancels(key, stopped);
        if let Some(host) = stopped.and_then(|id| self.jobs.task(id)?.host) {
            statuses
                .entry(host)
                .or_insert_with(|| self.host_status(host));
        }
        self.jobs
            .end(key, JobStatus::Cancelled, now, &mut effects.jobs);
        for (id, before) in statuses {
            self.emit_status_if_changed(id, before, effects);
        }
        effects.reschedule = true;
        self.remove_finished(&effects.jobs[&key.1]);
    }

    fn queue_job_cancels(
        &mut self,
        key: JobKey,
        except: Option<TaskId>,
    ) -> BTreeMap<HostId, HostStatus> {
        let tasks: Vec<_> = self.jobs.entries[&key]
            .tasks
            .iter()
            .filter(|task| live(task) && Some(task.id) != except)
            .map(|task| (task.id, task.host.expect("assigned host")))
            .collect();
        let mut statuses = BTreeMap::new();
        for (id, host) in tasks {
            statuses
                .entry(host)
                .or_insert_with(|| self.host_status(host));
            self.queue_cancel(id);
        }
        statuses
    }

    fn remove_finished(&mut self, change: &JobChange) {
        for task in change.tasks.values().filter(|task| !live(task)) {
            self.upstreams.remove(&task.id);
        }
        self.jobs.remove_finished(&change.job);
    }

    fn host_status(&self, id: HostId) -> HostStatus {
        self.hosts[&id].status(self.busy(id))
    }

    fn emit_status_if_changed(&self, id: HostId, before: HostStatus, effects: &mut Effects) {
        let entry = &self.hosts[&id];
        let busy = self.busy(id);
        if entry.status(busy) != before {
            effects.events.push(BrowserEvent::HostUpserted {
                host: entry.host(id, busy),
            });
        }
    }
}

/// Services. The coordinator stores what each should be, its host's agent
/// makes it so, and reports what its containers are doing.
impl Registry {
    pub fn load_services(&mut self, records: Vec<ServiceRecord>) {
        self.services = records.into_iter().map(|r| (r.id, r)).collect();
    }

    pub fn services(&self) -> Vec<Service> {
        self.services
            .values()
            .map(|r| self.service_view(r))
            .collect()
    }

    pub fn service(&self, id: ServiceId) -> Option<&ServiceRecord> {
        self.services.get(&id)
    }

    pub fn service_view(&self, record: &ServiceRecord) -> Service {
        let host = self
            .hosts
            .get(&record.host)
            .map_or(HostStatus::Offline, |e| e.status(false));
        record.view(host, self.service_reports.get(&record.id))
    }

    /// The owner and spec of a known host, online or not.
    pub fn host_info(&self, id: HostId) -> Option<(&UserLogin, &HostSpec)> {
        self.hosts.get(&id).map(|e| (&e.owner, &e.spec))
    }

    /// Takes a record that is already stored, and tells the agents of its old
    /// and new host.
    pub fn put_service(&mut self, record: ServiceRecord) -> Effects {
        let old_host = self.services.get(&record.id).map(|r| r.host);
        let host = record.host;
        let view = self.service_view(&record);
        self.services.insert(record.id, record);
        if let Some(old) = old_host.filter(|old| *old != host) {
            self.push_services(old);
        }
        self.push_services(host);
        Effects {
            events: vec![BrowserEvent::ServiceUpserted { service: view }],
            ..Effects::default()
        }
    }

    pub fn remove_service(&mut self, id: ServiceId) -> Effects {
        let Some(record) = self.services.remove(&id) else {
            return Effects::default();
        };
        self.service_reports.remove(&id);
        self.push_services(record.host);
        Effects {
            events: vec![BrowserEvent::ServiceRemoved { id }],
            ..Effects::default()
        }
    }

    /// A host's full report. A service it leaves out has no container there.
    pub fn service_reports(&mut self, conn: ConnId, reports: Vec<ServiceReport>) -> Effects {
        let Some(&host) = self.conns.get(&conn) else {
            return Effects::default();
        };
        let mut reports: HashMap<ServiceId, ServiceReport> =
            reports.into_iter().map(|r| (r.id, r)).collect();
        let mut effects = Effects::default();
        let ids: Vec<ServiceId> = self
            .services
            .values()
            .filter(|r| r.host == host)
            .map(|r| r.id)
            .collect();
        for id in ids {
            let before = self.service_view(&self.services[&id]);
            match reports.remove(&id) {
                Some(report) => self.service_reports.insert(id, report),
                None => self.service_reports.remove(&id),
            };
            let after = self.service_view(&self.services[&id]);
            if after != before {
                effects
                    .events
                    .push(BrowserEvent::ServiceUpserted { service: after });
            }
        }
        // The agent runs something deleted, or moved, while it was away.
        if !reports.is_empty() {
            self.push_services(host);
        }
        effects
    }

    /// Asks the agent of the service's host for its last `tail` lines.
    pub fn request_service_logs(
        &mut self,
        id: ServiceId,
        tail: u32,
    ) -> Result<oneshot::Receiver<LogsResult>, HostRequestError> {
        let host = self
            .services
            .get(&id)
            .ok_or(HostRequestError::UnknownHost)?
            .host;
        let Some(Presence::Online(online)) = self.hosts.get_mut(&host).map(|e| &mut e.presence)
        else {
            return Err(HostRequestError::Offline);
        };
        let request_id = Uuid::new_v4();
        match online.agent.try_send(CoordinatorMessage::ServiceLogs {
            request_id,
            service_id: id,
            tail,
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return Err(HostRequestError::AgentBusy),
            Err(TrySendError::Closed(_)) => return Err(HostRequestError::Offline),
        }
        let (answer, receiver) = oneshot::channel();
        online.log_requests.insert(request_id, answer);
        Ok(receiver)
    }

    /// Asks the agent of one of `recipient`'s online hosts (skipping any in
    /// `tried`) to hand `messages` to their T3 Code inbox. Hosts that report a
    /// build (auto-update era, with `AgentUpdate::Current` first) take
    /// precedence over older agents that predate `DeliverInbox`; within a tier,
    /// `HostId` order keeps the inbox thread on one machine while it stays up.
    pub fn request_inbox_delivery(
        &mut self,
        recipient: &UserLogin,
        messages: Vec<ChatMessage>,
        tried: &[HostId],
    ) -> Result<(HostId, oneshot::Receiver<InboxResult>), HostRequestError> {
        let has_modern = self.hosts.values().any(|entry| {
            &entry.owner == recipient
                && matches!(entry.presence, Presence::Online(_))
                && entry.spec.build.is_some()
        });
        let mut candidates: Vec<(bool, HostId)> = self
            .hosts
            .iter()
            .filter(|(id, entry)| {
                &entry.owner == recipient
                    && matches!(entry.presence, Presence::Online(_))
                    && (!has_modern || entry.spec.build.is_some())
                    && !tried.contains(id)
            })
            .map(|(id, entry)| (entry.update == AgentUpdate::Current, *id))
            .collect();
        candidates.sort_by(|(a_current, a_id), (b_current, b_id)| {
            b_current.cmp(a_current).then_with(|| a_id.cmp(b_id))
        });
        let mut last_error = HostRequestError::Offline;
        for (_, host_id) in candidates {
            let Some(entry) = self.hosts.get_mut(&host_id) else {
                continue;
            };
            let Presence::Online(online) = &mut entry.presence else {
                continue;
            };
            let request_id = Uuid::new_v4();
            match online.agent.try_send(CoordinatorMessage::DeliverInbox {
                request_id,
                messages: messages.clone(),
            }) {
                Ok(()) => {
                    let (answer, receiver) = oneshot::channel();
                    online.inbox_requests.insert(request_id, answer);
                    return Ok((host_id, receiver));
                }
                Err(TrySendError::Full(_)) => last_error = HostRequestError::AgentBusy,
                Err(TrySendError::Closed(_)) => last_error = HostRequestError::Offline,
            }
        }
        Err(last_error)
    }

    pub fn inbox_result(&mut self, conn: ConnId, request_id: Uuid, result: InboxResult) {
        if let Some((_, entry)) = self.connected(conn)
            && let Presence::Online(online) = &mut entry.presence
            && let Some(answer) = online.inbox_requests.remove(&request_id)
        {
            let _ = answer.send(result);
        }
    }

    pub fn service_logs_result(&mut self, conn: ConnId, request_id: Uuid, result: LogsResult) {
        if let Some((_, entry)) = self.connected(conn)
            && let Presence::Online(online) = &mut entry.presence
            && let Some(answer) = online.log_requests.remove(&request_id)
        {
            let _ = answer.send(result);
        }
    }

    /// Sends the host's agent every service it should run. A full queue drops
    /// it, and the agent keeps its last set until the next change or hello.
    fn push_services(&self, host: HostId) {
        let Some(Entry {
            presence: Presence::Online(online),
            ..
        }) = self.hosts.get(&host)
        else {
            return;
        };
        let services = self
            .services
            .values()
            .filter(|r| r.host == host)
            .map(ServiceRecord::assignment)
            .collect();
        if online
            .agent
            .try_send(CoordinatorMessage::SetServices { services })
            .is_err()
        {
            warn!(host = %host.0, "agent is not reading; could not send its services");
        }
    }

    /// Fresh views of a host's services, after its status changed.
    pub fn service_events(&self, host: HostId) -> Vec<BrowserEvent> {
        self.services
            .values()
            .filter(|r| r.host == host)
            .map(|r| BrowserEvent::ServiceUpserted {
                service: self.service_view(r),
            })
            .collect()
    }
}

fn entry_presence(hosts: &BTreeMap<HostId, Entry>, id: HostId) -> &Presence {
    hosts.get(&id).map_or(&Presence::Offline, |e| &e.presence)
}

/// Sandboxes. The coordinator keeps who opened each and forwards work to the
/// agent of its host, which runs the container.
impl Registry {
    pub fn load_sandboxes(&mut self, records: Vec<SandboxRecord>, off: Vec<HostId>) {
        self.sandboxes = records.into_iter().map(|r| (r.id, r)).collect();
        self.sandboxes_off = off.into_iter().collect();
    }

    fn sandbox_ids(&self, host: HostId) -> Vec<SandboxId> {
        self.sandboxes
            .values()
            .filter(|r| r.host == host)
            .map(|r| r.id)
            .collect()
    }

    fn host_owner(&self, host: HostId) -> Option<&UserLogin> {
        self.hosts.get(&host).map(|e| &e.owner)
    }

    /// The caller's sandboxes, and every sandbox on a host they own.
    pub fn sandbox_list(&self, caller: &UserLogin, idle: std::time::Duration) -> SandboxList {
        SandboxList {
            sandboxes: self
                .sandboxes
                .values()
                .filter(|r| r.may_use(caller, self.host_owner(r.host)))
                .map(|r| r.view(idle))
                .collect(),
            disabled_hosts: self.sandboxes_off.iter().copied().collect(),
        }
    }

    /// Checks that the host can take a new sandbox and builds its record.
    /// Nothing changes until `insert_sandbox`.
    pub fn new_sandbox(
        &self,
        request: OpenSandbox,
        caller: UserLogin,
        now: UnixMs,
    ) -> Result<SandboxRecord, SandboxError> {
        let host = request.host;
        let entry = self
            .hosts
            .get(&host)
            .ok_or_else(|| SandboxError::Invalid("unknown host; call list_hosts".into()))?;
        self.check_ready(host)?;
        let committed_memory = self
            .sandboxes
            .values()
            .filter(|r| r.host == host)
            .map(|r| r.spec.memory_bytes)
            .sum();
        SandboxRecord::open(
            request,
            caller,
            HostNow {
                spec: &entry.spec,
                latest: entry.recent.back(),
                committed_memory,
            },
            now,
        )
    }

    /// Takes a stored record and asks its host's agent to create the container.
    pub fn insert_sandbox(
        &mut self,
        record: SandboxRecord,
    ) -> Result<oneshot::Receiver<SandboxResult>, SandboxError> {
        let (id, host) = (record.id, record.host);
        let op = SandboxOp::Create {
            spec: record.spec.clone(),
        };
        let answer = self.send_sandbox(host, id, op)?;
        self.sandboxes.insert(id, record);
        Ok(answer)
    }

    /// Sends work to a sandbox the caller may use, and marks it used.
    pub fn sandbox_op(
        &mut self,
        caller: &UserLogin,
        id: SandboxId,
        op: SandboxOp,
        now: UnixMs,
    ) -> Result<(oneshot::Receiver<SandboxResult>, SandboxRecord), SandboxError> {
        let record = self.usable_sandbox(caller, id)?;
        self.check_ready(record.host)?;
        let host = record.host;
        let answer = self.send_sandbox(host, id, op)?;
        let record = self.sandboxes.get_mut(&id).expect("checked above");
        record.last_used_at = now;
        Ok((answer, record.clone()))
    }

    /// Forgets the sandbox and asks its agent to remove the container and
    /// volume. `None` while the host is offline: its agent removes them when
    /// it returns. `caller` is `None` when the coordinator reclaims it.
    pub fn close_sandbox(
        &mut self,
        caller: Option<&UserLogin>,
        id: SandboxId,
    ) -> Result<Option<oneshot::Receiver<SandboxResult>>, SandboxError> {
        let host = match caller {
            Some(caller) => self.usable_sandbox(caller, id)?.host,
            None => self.sandboxes.get(&id).ok_or(SandboxError::NotFound)?.host,
        };
        self.sandboxes.remove(&id);
        let answer = self.send_sandbox(host, id, SandboxOp::Remove).ok();
        if answer.is_none() {
            self.sandbox_cleanup.insert(host);
        }
        Ok(answer)
    }

    pub fn idle_sandboxes(&self, now: UnixMs, idle: std::time::Duration) -> Vec<SandboxId> {
        self.sandboxes
            .values()
            .filter(|r| r.idle_since(now, idle))
            .map(|r| r.id)
            .collect()
    }

    /// Only the host's owner turns its sandboxes on or off.
    pub fn set_sandboxes_enabled(
        &mut self,
        caller: &UserLogin,
        host: HostId,
        enabled: bool,
    ) -> Result<(), SandboxError> {
        match self.host_owner(host) {
            None => return Err(SandboxError::NotFound),
            Some(owner) if owner != caller => return Err(SandboxError::Forbidden),
            Some(_) => {}
        }
        if enabled {
            self.sandboxes_off.remove(&host);
        } else {
            self.sandboxes_off.insert(host);
        }
        Ok(())
    }

    pub fn sandbox_result(&mut self, conn: ConnId, request_id: Uuid, result: SandboxResult) {
        if self
            .sandbox_requests
            .get(&request_id)
            .is_some_and(|(sent_to, _)| *sent_to == conn)
            && let Some((_, answer)) = self.sandbox_requests.remove(&request_id)
        {
            let _ = answer.send(result);
        }
    }

    fn usable_sandbox(
        &self,
        caller: &UserLogin,
        id: SandboxId,
    ) -> Result<&SandboxRecord, SandboxError> {
        let record = self.sandboxes.get(&id).ok_or(SandboxError::NotFound)?;
        if record.may_use(caller, self.host_owner(record.host)) {
            Ok(record)
        } else {
            Err(SandboxError::Forbidden)
        }
    }

    /// Online, not paused, and its owner allows sandboxes.
    fn check_ready(&self, host: HostId) -> Result<(), SandboxError> {
        let unavailable = |reason: &str| Err(SandboxError::Unavailable(reason.into()));
        if self.sandboxes_off.contains(&host) {
            return unavailable("the host's owner turned sandboxes off on it");
        }
        match entry_presence(&self.hosts, host) {
            Presence::Offline => unavailable("the host is offline"),
            Presence::Online(Online { paused: true, .. }) => {
                unavailable("the host's owner paused it; try again after they resume")
            }
            Presence::Online(_) => Ok(()),
        }
    }

    fn send_sandbox(
        &mut self,
        host: HostId,
        sandbox_id: SandboxId,
        op: SandboxOp,
    ) -> Result<oneshot::Receiver<SandboxResult>, SandboxError> {
        let offline = || SandboxError::Unavailable("the host is offline".into());
        let Some(Presence::Online(online)) = self.hosts.get_mut(&host).map(|e| &mut e.presence)
        else {
            return Err(offline());
        };
        let request_id = Uuid::new_v4();
        match online.agent.try_send(CoordinatorMessage::SandboxRequest {
            request_id,
            sandbox_id,
            op,
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                return Err(SandboxError::Unavailable(
                    "the host's agent isn't responding; try again in a few seconds".into(),
                ));
            }
            Err(TrySendError::Closed(_)) => return Err(offline()),
        }
        let conn = online.conn;
        let (answer, receiver) = oneshot::channel();
        self.sandbox_requests.insert(request_id, (conn, answer));
        Ok(receiver)
    }
}

fn eligible_slot(spec: &JobSpec, host: &HostSpec, gpu: Option<&GpuSpec>) -> bool {
    let installed = |engine, version: Option<&str>| {
        host.engines.iter().any(|install| {
            install.engine == engine
                && version.is_none_or(|v| protocol::engine_version_matches(&install.version, v))
        })
    };
    let (min_vram_bytes, min_cuda, gpu_required) = match spec {
        JobSpec::Blender { .. } => return gpu.is_some() && installed(Engine::Blender, None),
        JobSpec::Unreal { engine_version, .. } => {
            return gpu.is_some() && installed(Engine::Unreal, engine_version.as_deref());
        }
        // `-nographics` needs no GPU, so it may take a host's CPU slot.
        JobSpec::Unity {
            engine_version,
            no_graphics,
            ..
        } => {
            return (gpu.is_some() || *no_graphics)
                && installed(Engine::Unity, engine_version.as_deref());
        }
        JobSpec::Command {
            min_vram_bytes,
            min_cuda,
            whole_host,
            ..
        } => (*min_vram_bytes, min_cuda, *whole_host),
        JobSpec::Session {
            min_vram_bytes,
            min_cuda,
            use_gpu,
            whole_host,
            ..
        }
        | JobSpec::Distributed {
            min_vram_bytes,
            min_cuda,
            use_gpu,
            whole_host,
            ..
        }
        | JobSpec::Container {
            min_vram_bytes,
            min_cuda,
            use_gpu,
            whole_host,
            ..
        } => {
            if !host.capabilities.docker || (*use_gpu && !host.capabilities.docker_gpu) {
                return false;
            }
            (*min_vram_bytes, min_cuda, *use_gpu || *whole_host)
        }
    };
    match gpu {
        None => !gpu_required && min_vram_bytes == 0 && min_cuda.is_none(),
        Some(gpu) => {
            gpu.vram_bytes >= min_vram_bytes
                && min_cuda.as_deref().is_none_or(|required| {
                    cuda_version(required).is_some_and(|required| {
                        gpu.cuda_version
                            .as_deref()
                            .and_then(cuda_version)
                            .is_some_and(|installed| installed >= required)
                    })
                })
        }
    }
}

fn upserted(host: Host) -> Effects {
    Effects {
        events: vec![BrowserEvent::HostUpserted { host: host.clone() }],
        writes: vec![Write::Host(host)],
        ..Effects::default()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use protocol::{CpuSpec, GpuVendor};
    use tokio::sync::mpsc::{Receiver, channel, error::TryRecvError};
    use uuid::Uuid;

    use super::*;
    use crate::rollup::tests::{gpu, sample};

    const T0: UnixMs = 1_700_000_040_000;

    /// Tests run both clocks together.
    fn at(wall: UnixMs) -> Now {
        Now { wall, mono: wall }
    }

    pub fn spec(hostname: &str) -> HostSpec {
        HostSpec {
            hostname: hostname.into(),
            os: "Linux".into(),
            kernel: "6".into(),
            agent_version: "0.1.0".into(),
            cpu: CpuSpec {
                model: "cpu".into(),
                physical_cores: 8,
                threads: 16,
                max_mhz: 5000,
            },
            ram_bytes: 64,
            disks: vec![],
            gpus: vec![],
            engines: vec![],
            capabilities: Default::default(),
            build: None,
        }
    }

    pub fn alice() -> UserLogin {
        UserLogin("alice@github".into())
    }

    pub fn bob() -> UserLogin {
        UserLogin("bob@github".into())
    }

    pub fn host_id(n: u128) -> HostId {
        HostId(Uuid::from_u128(n))
    }

    struct Agent {
        conn: ConnId,
        rx: Receiver<CoordinatorMessage>,
    }

    impl Agent {
        fn received(&mut self) -> Vec<CoordinatorMessage> {
            std::iter::from_fn(|| self.rx.try_recv().ok()).collect()
        }

        fn socket_closed(&mut self) -> bool {
            self.received();
            self.rx.try_recv() == Err(TryRecvError::Disconnected)
        }
    }

    fn connect(
        reg: &mut Registry,
        conn: u64,
        owner: UserLogin,
        id: HostId,
        paused: bool,
        now: UnixMs,
    ) -> (Agent, Result<Effects, HelloError>) {
        let (tx, rx) = channel(AGENT_QUEUE);
        let hello = Hello {
            owner,
            host_id: id,
            spec: spec("box"),
            paused,
            peer_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
        };
        let result = reg.admit(hello, at(now)).map(|(admission, mut effects)| {
            effects.events.push(reg.join(admission, ConnId(conn), tx));
            effects
        });
        (
            Agent {
                conn: ConnId(conn),
                rx,
            },
            result,
        )
    }

    fn status(reg: &Registry, id: HostId) -> HostStatus {
        reg.hosts()
            .into_iter()
            .find(|h| h.host.id == id)
            .unwrap()
            .host
            .status
    }

    #[test]
    fn hello_registers_an_idle_host_owned_by_the_caller() {
        let mut reg = Registry::default();
        let (mut agent, result) = connect(&mut reg, 1, alice(), host_id(1), false, T0);

        let effects = result.unwrap();
        let host = reg.hosts()[0].host.clone();
        assert_eq!(
            (host.id, host.owner.clone(), host.status, host.last_seen),
            (host_id(1), alice(), HostStatus::Idle, T0)
        );
        assert_eq!(effects.events, vec![BrowserEvent::HostUpserted { host }]);
        assert_eq!(
            agent.received(),
            vec![CoordinatorMessage::Welcome { owner: alice() }]
        );
    }

    #[test]
    fn hello_from_another_owner_is_rejected_and_the_host_keeps_its_owner() {
        let mut reg = Registry::default();
        connect(&mut reg, 1, alice(), host_id(1), false, T0)
            .1
            .unwrap();

        let (mut intruder, result) = connect(&mut reg, 2, bob(), host_id(1), true, T0);

        assert_eq!(result, Err(HelloError::OwnedBy(alice())));
        assert!(intruder.socket_closed());
        assert_eq!(reg.hosts()[0].host.owner, alice());
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);
    }

    #[test]
    fn repeated_hello_after_disconnect_updates_the_same_host() {
        let mut reg = Registry::default();
        let (first, res) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        res.unwrap();
        reg.disconnected(first.conn);
        let (tx, _rx) = channel(AGENT_QUEUE);

        let hello = Hello {
            owner: alice(),
            host_id: host_id(1),
            spec: spec("renamed"),
            paused: false,
            peer_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
        };
        let (admission, _) = reg.admit(hello, at(T0 + 5)).unwrap();
        reg.join(admission, ConnId(2), tx);

        let hosts = reg.hosts();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].host.spec.hostname, "renamed");
        assert_eq!(hosts[0].host.last_seen, T0 + 5);
        assert_eq!(hosts[0].host.status, HostStatus::Idle);
    }

    #[test]
    fn agent_reports_drive_paused_and_idle() {
        let mut reg = Registry::default();
        let (agent, result) = connect(&mut reg, 1, alice(), host_id(1), true, T0);
        result.unwrap();
        assert_eq!(status(&reg, host_id(1)), HostStatus::Paused);

        let effects = reg.paused_changed(agent.conn, false);
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);
        assert!(
            matches!(&effects.events[..], [BrowserEvent::HostUpserted { host }] if host.status == HostStatus::Idle)
        );

        reg.paused_changed(agent.conn, true);
        assert_eq!(status(&reg, host_id(1)), HostStatus::Paused);
        assert_eq!(reg.paused_changed(agent.conn, true), Effects::default());
    }

    #[test]
    fn socket_close_takes_the_host_offline_and_keeps_it_listed() {
        let mut reg = Registry::default();
        let (agent, result) = connect(&mut reg, 1, alice(), host_id(1), true, T0);
        result.unwrap();

        let effects = reg.disconnected(agent.conn);

        assert_eq!(status(&reg, host_id(1)), HostStatus::Offline);
        assert!(
            matches!(&effects.events[..], [BrowserEvent::HostUpserted { host }] if host.status == HostStatus::Offline)
        );
        assert_eq!(reg.paused_changed(agent.conn, false), Effects::default());
        assert_eq!(status(&reg, host_id(1)), HostStatus::Offline);
    }

    #[test]
    fn duplicate_live_connection_is_refused_without_disturbing_active_agent() {
        let mut reg = Registry::default();
        let (mut active, res) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        res.unwrap();
        active.received();

        let (mut duplicate, res) = connect(&mut reg, 2, alice(), host_id(1), true, T0 + 1);
        assert_eq!(res, Err(HelloError::AlreadyConnected));
        assert!(duplicate.socket_closed());
        assert!(!active.socket_closed());

        assert_eq!(
            reg.telemetry(duplicate.conn, sample(T0 + 2, 99.0, 99, vec![]), at(T0 + 2)),
            Effects::default()
        );
        assert_eq!(reg.disconnected(duplicate.conn), Effects::default());
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);
        assert!(reg.hosts()[0].recent.is_empty());

        let effects = reg.telemetry(active.conn, sample(T0 + 3, 25.0, 42, vec![]), at(T0 + 3));
        assert_eq!(effects.events.len(), 1);
        assert_eq!(reg.hosts()[0].recent.len(), 1);
    }

    #[test]
    fn agent_can_reconnect_after_silence_timeout() {
        let mut reg = Registry::default();
        let (mut first, res) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        res.unwrap();
        reg.tick(at(T0 + OFFLINE_AFTER_MS));
        assert!(first.socket_closed());
        assert_eq!(status(&reg, host_id(1)), HostStatus::Offline);

        let (mut second, res) = connect(
            &mut reg,
            2,
            alice(),
            host_id(1),
            false,
            T0 + OFFLINE_AFTER_MS + 1,
        );
        res.unwrap();
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);
        assert_eq!(
            second.received(),
            vec![CoordinatorMessage::Welcome { owner: alice() }]
        );
    }

    #[test]
    fn silence_for_ten_seconds_takes_the_host_offline_and_closes_its_socket() {
        let mut reg = Registry::default();
        let (mut agent, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        reg.telemetry(
            agent.conn,
            sample(T0 + 1_000, 1.0, 1, vec![]),
            at(T0 + 1_000),
        );

        assert_eq!(reg.tick(at(T0 + 10_999)), Effects::default());
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);

        let effects = reg.tick(at(T0 + 11_000));
        assert_eq!(status(&reg, host_id(1)), HostStatus::Offline);
        assert!(
            matches!(&effects.events[..], [BrowserEvent::HostUpserted { host }] if host.status == HostStatus::Offline)
        );
        assert!(agent.socket_closed());
    }

    #[test]
    fn going_offline_writes_the_open_minute() {
        let mut reg = Registry::default();
        let (agent, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        reg.telemetry(
            agent.conn,
            sample(T0 + 1_000, 40.0, 7, vec![]),
            at(T0 + 1_000),
        );

        let effects = reg.disconnected(agent.conn);

        let rollups: Vec<_> = effects
            .writes
            .into_iter()
            .filter_map(|w| match w {
                Write::Rollup(id, fold) => {
                    let r = fold.close();
                    Some((id, r.minute, r.cpu_util_avg))
                }
                _ => None,
            })
            .collect();
        assert_eq!(rollups, vec![(host_id(1), T0, 40.0)]);
    }

    #[test]
    fn telemetry_is_broadcast_kept_for_120_samples_and_rolled_up_per_minute() {
        let mut reg = Registry::default();
        let (agent, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        let mut rollups = vec![];
        let mut events = 0;
        for s in 0..150 {
            let when = T0 + s * 1_000;
            let effects = reg.telemetry(agent.conn, sample(when, 10.0, s as u64, vec![]), at(when));
            events += effects.events.iter().filter(|e| matches!(e, BrowserEvent::HostTelemetry { host_id: h, .. } if *h == host_id(1))).count();
            rollups.extend(effects.writes.into_iter().filter_map(|w| match w {
                Write::Rollup(_, fold) => Some(fold.close()),
                _ => None,
            }));
        }

        assert_eq!(events, 150);
        let recent = &reg.hosts()[0].recent;
        assert_eq!(recent.len(), 120);
        assert_eq!(
            (recent[0].ram_used_bytes, recent[119].ram_used_bytes),
            (30, 149)
        );
        assert_eq!(
            rollups
                .iter()
                .map(|r| (r.minute, r.ram_used_max))
                .collect::<Vec<_>>(),
            vec![(T0, 59), (T0 + 60_000, 119)]
        );
    }

    #[test]
    fn only_the_owner_can_pause_and_the_agent_decides_the_status() {
        let mut reg = Registry::default();
        let (mut agent, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        agent.received();

        assert_eq!(
            reg.request_pause(host_id(1), &bob(), true),
            Err(HostRequestError::NotOwner)
        );
        assert_eq!(agent.received(), vec![]);

        assert_eq!(reg.request_pause(host_id(1), &alice(), true), Ok(()));
        assert_eq!(
            agent.received(),
            vec![CoordinatorMessage::SetPaused { paused: true }]
        );
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);

        reg.paused_changed(agent.conn, true);
        assert_eq!(status(&reg, host_id(1)), HostStatus::Paused);
    }

    #[test]
    fn engine_lists_from_the_agent_update_and_store_the_host() {
        let mut reg = Registry::default();
        let (agent, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        let engines = vec![protocol::EngineInstall {
            engine: Engine::Blender,
            version: "4.5.3".into(),
            path: "/opt/blender/blender".into(),
            source: protocol::EngineSource::Custom,
        }];

        let effects = reg.engines_changed(agent.conn, engines.clone());
        let host = reg.hosts()[0].host.clone();
        assert_eq!(host.spec.engines, engines);
        assert_eq!(
            effects.events,
            [BrowserEvent::HostUpserted { host: host.clone() }]
        );
        assert_eq!(effects.writes, [Write::Host(host)]);
        assert!(effects.reschedule);
    }

    #[test]
    fn pausing_an_unknown_or_offline_host_fails() {
        let mut reg = Registry::default();
        let (agent, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        reg.disconnected(agent.conn);

        assert_eq!(
            reg.request_pause(host_id(1), &alice(), true),
            Err(HostRequestError::Offline)
        );
        assert_eq!(
            reg.request_pause(host_id(2), &alice(), true),
            Err(HostRequestError::UnknownHost)
        );
    }

    #[test]
    fn loaded_hosts_start_offline_until_their_agent_returns() {
        let stored = Host {
            id: host_id(1),
            owner: alice(),
            spec: spec("box"),
            status: HostStatus::Idle,
            last_seen: T0,
            update: Default::default(),
        };
        let mut reg = Registry::load(vec![stored]);
        assert_eq!(status(&reg, host_id(1)), HostStatus::Offline);
        assert_eq!(reg.hosts()[0].host.last_seen, T0);

        assert_eq!(
            connect(&mut reg, 1, bob(), host_id(1), false, T0 + 1).1,
            Err(HelloError::OwnedBy(alice()))
        );
        connect(&mut reg, 2, alice(), host_id(1), false, T0 + 1)
            .1
            .unwrap();
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);
    }

    #[test]
    fn hello_replaces_a_session_silent_for_the_timeout_and_refuses_a_live_one() {
        let mut reg = Registry::default();
        let (mut dead, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        reg.telemetry(
            dead.conn,
            sample(T0 + 1_000, 30.0, 5, vec![]),
            at(T0 + 1_000),
        );

        let (_, early) = connect(&mut reg, 2, alice(), host_id(1), false, T0 + 10_999);
        assert_eq!(early.unwrap_err(), HelloError::AlreadyConnected);

        let (mut fresh, result) = connect(&mut reg, 3, alice(), host_id(1), false, T0 + 11_000);
        let effects = result.unwrap();
        assert!(dead.socket_closed());
        assert_eq!(
            fresh.received(),
            vec![CoordinatorMessage::Welcome { owner: alice() }]
        );
        let flushed: Vec<_> = effects
            .writes
            .into_iter()
            .filter_map(|w| match w {
                Write::Rollup(_, fold) => Some(fold.close().cpu_util_avg),
                _ => None,
            })
            .collect();
        assert_eq!(flushed, vec![30.0], "the dead session's minute is kept");
        assert_eq!(
            reg.telemetry(
                dead.conn,
                sample(T0 + 11_500, 1.0, 1, vec![]),
                at(T0 + 11_500)
            ),
            Effects::default()
        );
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);
    }

    #[test]
    fn the_silence_timeout_follows_the_monotonic_clock_not_the_wall_clock() {
        let mut reg = Registry::default();
        let (mut agent, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        let wall_jumped = Now {
            wall: T0 + 3_600_000,
            mono: T0 + 1_000,
        };

        assert_eq!(reg.tick(wall_jumped), Effects::default());
        assert!(!agent.socket_closed());
        assert_eq!(status(&reg, host_id(1)), HostStatus::Idle);
    }

    #[test]
    fn pause_requests_to_an_agent_that_is_not_reading_are_refused_once_its_queue_is_full() {
        let mut reg = Registry::default();
        let (mut agent, _) = connect(&mut reg, 1, alice(), host_id(1), false, T0);
        agent.received();

        for n in 0..AGENT_QUEUE {
            assert_eq!(reg.request_pause(host_id(1), &alice(), n % 2 == 0), Ok(()));
        }
        assert_eq!(
            reg.request_pause(host_id(1), &alice(), true),
            Err(HostRequestError::AgentBusy)
        );

        assert_eq!(agent.received().len(), AGENT_QUEUE);
    }

    #[test]
    fn telemetry_for_a_gpu_the_spec_does_not_list_is_dropped() {
        let mut reg = Registry::default();
        let mut with_gpu = spec("box");
        with_gpu.gpus = vec![GpuSpec {
            index: 0,
            uuid: "GPU-0".into(),
            name: "card".into(),
            vendor: GpuVendor::Nvidia,
            vram_bytes: 16,
            driver_version: "1".into(),
            cuda_version: None,
            power_limit_w: None,
        }];
        let hello = Hello {
            owner: alice(),
            host_id: host_id(1),
            spec: with_gpu,
            paused: false,
            peer_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
        };
        let (tx, _rx) = channel(AGENT_QUEUE);
        let (admission, _) = reg.admit(hello, at(T0)).unwrap();
        reg.join(admission, ConnId(1), tx);
        let gpus = vec![gpu(0, 50.0, 1, 40.0, None), gpu(7, 99.0, 9, 90.0, None)];

        let effects = reg.telemetry(ConnId(1), sample(T0 + 1_000, 1.0, 1, gpus), at(T0 + 1_000));
        let flushed = reg.disconnected(ConnId(1));

        let indices =
            |gpus: &[protocol::GpuTelemetry]| gpus.iter().map(|g| g.index).collect::<Vec<_>>();
        assert!(
            matches!(&effects.events[..], [BrowserEvent::HostTelemetry { sample, .. }] if indices(&sample.gpus) == [0])
        );
        assert_eq!(indices(&reg.hosts()[0].recent[0].gpus), [0]);
        let rolled_up: Vec<u32> = flushed
            .writes
            .into_iter()
            .filter_map(|w| match w {
                Write::Rollup(_, fold) => Some(fold.close().gpus),
                _ => None,
            })
            .flatten()
            .map(|g| g.index)
            .collect();
        assert_eq!(rolled_up, [0]);
    }

    fn agent_build(target: &str, sha256: &str) -> AgentBuild {
        AgentBuild {
            target: target.into(),
            os: protocol::AgentOs::Linux,
            arch: protocol::AgentArch::X86_64,
            size_bytes: 1,
            sha256: sha256.into(),
        }
    }

    const LINUX: &str = "x86_64-unknown-linux-gnu";

    /// A build's SHA-256, whether it updates itself, and the builds it rolled back.
    type Running<'a> = Option<(&'a str, bool, &'a [&'a str])>;

    /// Says hello as an agent running `build` of `LINUX`, or one too old to say.
    fn connect_running(reg: &mut Registry, conn: u64, build: Running) -> Agent {
        let (tx, rx) = channel(AGENT_QUEUE);
        let mut spec = spec("box");
        spec.build = build.map(|(sha256, auto_update, rejected)| protocol::RunningBuild {
            target: LINUX.into(),
            sha256: sha256.into(),
            auto_update,
            rejected: rejected.iter().map(|s| s.to_string()).collect(),
        });
        let hello = Hello {
            owner: alice(),
            host_id: host_id(1),
            spec,
            paused: false,
            peer_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
        };
        let (admission, _) = reg.admit(hello, at(T0)).unwrap();
        reg.join(admission, ConnId(conn), tx);
        Agent {
            conn: ConnId(conn),
            rx,
        }
    }

    fn update(reg: &Registry) -> AgentUpdate {
        reg.hosts()[0].host.update
    }

    fn offers(agent: &mut Agent) -> Vec<String> {
        agent
            .received()
            .into_iter()
            .filter_map(|m| match m {
                CoordinatorMessage::UpdateAvailable { build } => Some(build.sha256),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_agent_hears_about_a_different_build_once_per_session_and_on_each_change() {
        let mut reg = Registry::default();
        reg.set_agent_builds(vec![agent_build(LINUX, "v1")]);
        let mut agent = connect_running(&mut reg, 1, Some(("v1", true, &[])));
        assert_eq!(offers(&mut agent), Vec::<String>::new());
        assert_eq!(update(&reg), AgentUpdate::Current);

        let effects = reg.set_agent_builds(vec![agent_build(LINUX, "v2")]);
        assert_eq!(offers(&mut agent), ["v2"]);
        assert_eq!(update(&reg), AgentUpdate::Pending);
        assert!(matches!(
            &effects.events[..],
            [BrowserEvent::HostUpserted { host }] if host.update == AgentUpdate::Pending
        ));

        assert_eq!(
            reg.set_agent_builds(vec![agent_build(LINUX, "v2")]),
            Effects::default()
        );
        reg.set_agent_builds(vec![
            agent_build(LINUX, "v3"),
            agent_build("aarch64-apple-darwin", "mac"),
        ]);
        assert_eq!(
            offers(&mut agent),
            ["v3"],
            "a newer build replaces the offer"
        );

        reg.disconnected(agent.conn);
        let mut again = connect_running(&mut reg, 2, Some(("v1", true, &[])));
        assert_eq!(
            offers(&mut again),
            ["v3"],
            "offered again on the next hello"
        );
    }

    #[test]
    fn an_updating_agent_shows_as_updating_until_it_returns() {
        let mut reg = Registry::default();
        reg.set_agent_builds(vec![agent_build(LINUX, "v2")]);
        let agent = connect_running(&mut reg, 1, Some(("v1", true, &[])));

        let effects = reg.agent_updating(agent.conn, "v2".into());
        assert_eq!(update(&reg), AgentUpdate::Updating);
        assert_eq!(effects.events.len(), 1);
        reg.disconnected(agent.conn);
        assert_eq!(update(&reg), AgentUpdate::Updating);

        connect_running(&mut reg, 2, Some(("v2", true, &[])));
        assert_eq!(update(&reg), AgentUpdate::Current);
    }

    #[test]
    fn rolled_back_opted_out_and_old_agents_are_not_offered_a_build() {
        let mut reg = Registry::default();
        reg.set_agent_builds(vec![agent_build(LINUX, "v2")]);
        let cases: [(Running, AgentUpdate); 3] = [
            (Some(("v1", true, &["v2"])), AgentUpdate::Failed),
            (Some(("v1", false, &[])), AgentUpdate::Manual),
            (None, AgentUpdate::Unknown),
        ];
        for (conn, (build, expected)) in (1..).zip(cases) {
            let mut agent = connect_running(&mut reg, conn, build);
            assert_eq!(update(&reg), expected);
            assert_eq!(offers(&mut agent), Vec::<String>::new(), "{expected:?}");
            reg.disconnected(agent.conn);
        }
    }
}

#[cfg(test)]
#[path = "registry_job_tests.rs"]
pub(crate) mod job_tests;
