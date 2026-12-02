//! The one task that owns the `Registry`. Handlers reach it through `Hub`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use protocol::{BrowserEvent, HostId, HostWithRecent, Telemetry, UnixMs, UserLogin};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    time::Instant,
};
use tracing::{error, info};

use crate::{
    registry::{
        AgentTx, ConnId, Effects, Hello, HelloError, MonoMs, Now, PauseError, Registry, Write,
    },
    rollup::MINUTE_MS,
    store::Store,
};

const ROLLUP_RETENTION_MS: UnixMs = 7 * 24 * 60 * MINUTE_MS;

/// Reads both clocks. `mono` counts from the hub's start on tokio's clock.
#[derive(Clone, Copy)]
struct Clock(Instant);

impl Clock {
    fn now(self) -> Now {
        Now {
            wall: now_ms(),
            mono: self.0.elapsed().as_millis() as MonoMs,
        }
    }
}

pub fn now_ms() -> UnixMs {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before 1970")
        .as_millis() as UnixMs
}

#[allow(clippy::large_enum_variant)]
enum Command {
    Hello {
        conn: ConnId,
        hello: Hello,
        agent: AgentTx,
        reply: oneshot::Sender<Result<(), HelloError>>,
    },
    Telemetry {
        conn: ConnId,
        sample: Telemetry,
    },
    PausedChanged {
        conn: ConnId,
        paused: bool,
    },
    Disconnected {
        conn: ConnId,
    },
    Hosts {
        reply: oneshot::Sender<Vec<HostWithRecent>>,
    },
    Pause {
        host_id: HostId,
        caller: UserLogin,
        paused: bool,
        reply: oneshot::Sender<Result<(), PauseError>>,
    },
    Subscribe {
        reply: oneshot::Sender<(BrowserEvent, broadcast::Receiver<BrowserEvent>)>,
    },
    Shutdown {
        reply: oneshot::Sender<bool>,
    },
}

#[derive(Clone)]
pub struct Hub {
    commands: mpsc::Sender<Command>,
    next_conn: Arc<AtomicU64>,
    pub store: Store,
}

impl Hub {
    pub async fn start(store: Store) -> anyhow::Result<Hub> {
        let registry = Registry::load(store.hosts().await?);
        let (commands, rx) = mpsc::channel(1024);
        tokio::spawn(run(registry, store.clone(), rx));
        Ok(Hub {
            commands,
            next_conn: Arc::new(AtomicU64::new(1)),
            store,
        })
    }

    pub fn new_conn(&self) -> ConnId {
        ConnId(self.next_conn.fetch_add(1, Ordering::Relaxed))
    }

    async fn ask<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> T {
        let (reply, answer) = oneshot::channel();
        self.send(command(reply)).await;
        answer.await.expect("registry task stopped")
    }

    /// After `shutdown` the registry is gone, and a report sent to it is moot.
    async fn send(&self, command: Command) {
        let _ = self.commands.send(command).await;
    }

    pub async fn hello(
        &self,
        conn: ConnId,
        hello: Hello,
        agent: AgentTx,
    ) -> Result<(), HelloError> {
        self.ask(|reply| Command::Hello {
            conn,
            hello,
            agent,
            reply,
        })
        .await
    }

    pub async fn telemetry(&self, conn: ConnId, sample: Telemetry) {
        self.send(Command::Telemetry { conn, sample }).await
    }

    pub async fn paused_changed(&self, conn: ConnId, paused: bool) {
        self.send(Command::PausedChanged { conn, paused }).await
    }

    pub async fn disconnected(&self, conn: ConnId) {
        self.send(Command::Disconnected { conn }).await
    }

    pub async fn hosts(&self) -> Vec<HostWithRecent> {
        self.ask(|reply| Command::Hosts { reply }).await
    }

    pub async fn pause(
        &self,
        host_id: HostId,
        caller: UserLogin,
        paused: bool,
    ) -> Result<(), PauseError> {
        self.ask(|reply| Command::Pause {
            host_id,
            caller,
            paused,
            reply,
        })
        .await
    }

    /// Writes every open minute and `last_seen`, closes agent sockets, and
    /// stops the registry.
    /// Writes open minutes and `last_seen`. False if any write failed.
    pub async fn shutdown(&self) -> bool {
        self.ask(|reply| Command::Shutdown { reply }).await
    }

    /// A `Snapshot` and a receiver for every event after it.
    pub async fn subscribe(&self) -> (BrowserEvent, broadcast::Receiver<BrowserEvent>) {
        self.ask(|reply| Command::Subscribe { reply }).await
    }
}

async fn run(mut registry: Registry, store: Store, mut commands: mpsc::Receiver<Command>) {
    let clock = Clock(Instant::now());
    let (events, _) = broadcast::channel(256);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut prune = tokio::time::interval(Duration::from_secs(3600));
    loop {
        let effects = tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Shutdown { reply }) => {
                    let saved = apply(&store, &registry.shutdown().writes).await;
                    let _ = reply.send(saved);
                    break;
                }
                Some(command) => handle(&mut registry, &store, &events, clock.now(), command).await,
                None => break,
            },
            _ = tick.tick() => registry.tick(clock.now()),
            _ = prune.tick() => {
                match store.prune_rollups(now_ms() - ROLLUP_RETENTION_MS).await {
                    Ok(n) => info!(rows = n, "pruned rollups older than 7 days"),
                    Err(e) => error!("pruning rollups: {e:#}"),
                }
                Effects::default()
            }
        };
        apply(&store, &effects.writes).await;
        for event in effects.events {
            let _ = events.send(event);
        }
    }
}

/// Applies every write, logging failures. True if all of them landed.
async fn apply(store: &Store, writes: &[Write]) -> bool {
    let mut all = true;
    for write in writes {
        if let Err(e) = store.apply(write).await {
            error!("writing {write:?}: {e:#}");
            all = false;
        }
    }
    all
}

/// Stores the host before it goes online, so nothing hears of a host whose
/// ownership is not on disk.
async fn hello_command(
    registry: &mut Registry,
    store: &Store,
    conn: ConnId,
    hello: Hello,
    agent: AgentTx,
    now: Now,
) -> (Result<(), HelloError>, Effects) {
    let (admission, mut effects) = match registry.admit(hello, now) {
        Ok(admitted) => admitted,
        Err(e) => return (Err(e), Effects::default()),
    };
    // A dead session this hello replaced is written first, so its last_seen
    // never lands after the new one's.
    apply(store, &std::mem::take(&mut effects.writes)).await;
    let host = admission.host().clone();
    if let Err(e) = store.apply(&Write::Host(host)).await {
        error!("storing host on hello: {e:#}");
        return (Err(HelloError::NotStored), effects);
    }
    effects.events.push(registry.join(admission, conn, agent));
    (Ok(()), effects)
}

async fn handle(
    registry: &mut Registry,
    store: &Store,
    events: &broadcast::Sender<BrowserEvent>,
    now: Now,
    command: Command,
) -> Effects {
    match command {
        Command::Hello {
            conn,
            hello,
            agent,
            reply,
        } => {
            let (result, effects) = hello_command(registry, store, conn, hello, agent, now).await;
            let _ = reply.send(result);
            effects
        }
        Command::Telemetry { conn, sample } => registry.telemetry(conn, sample, now),
        Command::PausedChanged { conn, paused } => registry.paused_changed(conn, paused),
        Command::Disconnected { conn } => registry.disconnected(conn),
        Command::Hosts { reply } => {
            let _ = reply.send(registry.hosts());
            Effects::default()
        }
        Command::Pause {
            host_id,
            caller,
            paused,
            reply,
        } => {
            let _ = reply.send(registry.request_pause(host_id, &caller, paused));
            Effects::default()
        }
        Command::Subscribe { reply } => {
            let _ = reply.send((registry.snapshot(), events.subscribe()));
            Effects::default()
        }
        Command::Shutdown { .. } => unreachable!("run handles shutdown"),
    }
}

#[cfg(test)]
mod tests {
    use protocol::{CoordinatorMessage, Host, HostStatus};
    use tokio::sync::mpsc::{Receiver, channel};

    use super::*;
    use crate::{
        registry::{
            AGENT_QUEUE, Write,
            tests::{alice, bob, host_id, spec},
        },
        rollup::tests::sample,
    };

    /// A hub over a fresh database file, and that file's URL.
    async fn start(name: &str) -> (Hub, String) {
        let path =
            std::env::temp_dir().join(format!("hosting-gpu-hub-{name}-{}.db", std::process::id()));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
        let url = format!("sqlite://{}", path.display());
        let hub = Hub::start(Store::open(&url).await.unwrap()).await.unwrap();
        (hub, url)
    }

    async fn hello(
        hub: &Hub,
        owner: UserLogin,
        id: HostId,
    ) -> (
        ConnId,
        Receiver<protocol::CoordinatorMessage>,
        Result<(), HelloError>,
    ) {
        let conn = hub.new_conn();
        let (tx, rx) = channel(AGENT_QUEUE);
        let hello = Hello {
            owner,
            host_id: id,
            spec: spec("box"),
            paused: false,
        };
        let result = hub.hello(conn, hello, tx).await;
        (conn, rx, result)
    }

    #[tokio::test]
    async fn hello_for_a_host_stored_under_another_owner_is_refused() {
        let (hub, _) = start("stored-owner").await;
        let bobs = Host {
            id: host_id(1),
            owner: bob(),
            spec: spec("bobs-box"),
            status: HostStatus::Idle,
            last_seen: 1,
        };
        hub.store.apply(&Write::Host(bobs)).await.unwrap();

        let (_, mut agent, result) = hello(&hub, alice(), host_id(1)).await;

        assert!(result.is_err());
        assert_eq!(agent.recv().await, None, "no Welcome, socket dropped");
        assert!(hub.hosts().await.is_empty());
        let stored = hub.store.hosts().await.unwrap();
        assert_eq!(
            (stored[0].owner.clone(), stored[0].spec.hostname.as_str()),
            (bob(), "bobs-box")
        );
    }

    #[tokio::test]
    async fn hello_that_cannot_be_stored_is_refused_before_anyone_hears_of_it() {
        let (hub, url) = start("store-fails").await;
        let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
        sqlx::query("ALTER TABLE hosts RENAME TO hosts_gone")
            .execute(&pool)
            .await
            .unwrap();
        let (_, mut browser) = hub.subscribe().await;

        let (_, mut agent, result) = hello(&hub, alice(), host_id(1)).await;

        assert!(result.is_err());
        assert_eq!(agent.recv().await, None, "no Welcome, socket dropped");
        assert!(hub.hosts().await.is_empty());
        assert!(browser.try_recv().is_err(), "no browser event");
    }

    #[tokio::test]
    async fn first_hello_is_stored_before_the_agent_is_welcomed() {
        let (hub, _) = start("stored-first").await;

        let (_, mut agent, result) = hello(&hub, alice(), host_id(1)).await;

        assert_eq!(result, Ok(()));
        assert_eq!(
            agent.recv().await,
            Some(CoordinatorMessage::Welcome { owner: alice() })
        );
        let stored = hub.store.hosts().await.unwrap();
        assert_eq!(
            (stored[0].id, stored[0].owner.clone()),
            (host_id(1), alice())
        );
    }

    #[tokio::test]
    async fn reconnecting_within_a_minute_keeps_the_whole_minute_of_history() {
        let (hub, _) = start("same-minute").await;
        // A recent minute, so the startup prune of old rollups leaves it alone.
        let minute = crate::rollup::minute_of(now_ms());
        let samples = [(80.0, 100), (50.0, 40), (20.0, 10)];
        for (n, (cpu, ram)) in samples.into_iter().enumerate() {
            let (conn, _agent, result) = hello(&hub, alice(), host_id(1)).await;
            result.unwrap();
            let at = minute + 1_000 * n as i64;
            hub.telemetry(conn, sample(at, cpu, ram, vec![])).await;
            hub.disconnected(conn).await;
        }
        hub.hosts().await;

        let history = hub.store.history(host_id(1), 0).await.unwrap();
        assert_eq!(
            history
                .iter()
                .map(|r| (r.minute, r.cpu_util_avg, r.ram_used_max))
                .collect::<Vec<_>>(),
            vec![(minute, 50.0, 100)]
        );
    }

    #[tokio::test]
    async fn shutdown_writes_the_open_minute_and_last_seen() {
        let (hub, url) = start("shutdown").await;
        let (conn, mut agent, result) = hello(&hub, alice(), host_id(1)).await;
        result.unwrap();
        let welcomed_at = hub.store.hosts().await.unwrap()[0].last_seen;
        tokio::time::sleep(Duration::from_millis(20)).await;
        let minute = crate::rollup::minute_of(now_ms());
        hub.telemetry(conn, sample(minute, 42.0, 7, vec![])).await;

        assert!(hub.shutdown().await);

        let reopened = Store::open(&url).await.unwrap();
        assert!(reopened.hosts().await.unwrap()[0].last_seen > welcomed_at);
        let history = reopened.history(host_id(1), 0).await.unwrap();
        assert_eq!(
            history
                .iter()
                .map(|r| (r.minute, r.cpu_util_avg))
                .collect::<Vec<_>>(),
            vec![(minute, 42.0)]
        );
        agent.recv().await;
        assert_eq!(agent.recv().await, None, "agent socket closed");
    }
}
