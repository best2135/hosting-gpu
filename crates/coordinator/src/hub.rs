//! The one task that owns the `Registry`. Handlers reach it through `Hub`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use protocol::{BrowserEvent, HostId, HostWithRecent, Telemetry, UnixMs, UserLogin};
use tokio::sync::{broadcast, mpsc, oneshot};
use tracing::{error, info};

use crate::{
    registry::{AgentTx, ConnId, Effects, Hello, HelloError, PauseError, Registry},
    rollup::MINUTE_MS,
    store::Store,
};

const ROLLUP_RETENTION_MS: UnixMs = 7 * 24 * 60 * MINUTE_MS;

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

    async fn send(&self, command: Command) {
        self.commands
            .send(command)
            .await
            .expect("registry task stopped");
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

    /// A `Snapshot` and a receiver for every event after it.
    pub async fn subscribe(&self) -> (BrowserEvent, broadcast::Receiver<BrowserEvent>) {
        self.ask(|reply| Command::Subscribe { reply }).await
    }
}

async fn run(mut registry: Registry, store: Store, mut commands: mpsc::Receiver<Command>) {
    let (events, _) = broadcast::channel(256);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut prune = tokio::time::interval(Duration::from_secs(3600));
    loop {
        let effects = tokio::select! {
            command = commands.recv() => match command {
                Some(command) => handle(&mut registry, &events, command),
                None => break,
            },
            _ = tick.tick() => registry.tick(now_ms()),
            _ = prune.tick() => {
                match store.prune_rollups(now_ms() - ROLLUP_RETENTION_MS).await {
                    Ok(n) => info!(rows = n, "pruned rollups older than 7 days"),
                    Err(e) => error!("pruning rollups: {e:#}"),
                }
                Effects::default()
            }
        };
        for write in &effects.writes {
            if let Err(e) = store.apply(write).await {
                error!("writing {write:?}: {e:#}");
            }
        }
        for event in effects.events {
            let _ = events.send(event);
        }
    }
}

fn handle(
    registry: &mut Registry,
    events: &broadcast::Sender<BrowserEvent>,
    command: Command,
) -> Effects {
    match command {
        Command::Hello {
            conn,
            hello,
            agent,
            reply,
        } => match registry.hello(conn, hello, agent, now_ms()) {
            Ok(effects) => {
                let _ = reply.send(Ok(()));
                effects
            }
            Err(e) => {
                let _ = reply.send(Err(e));
                Effects::default()
            }
        },
        Command::Telemetry { conn, sample } => registry.telemetry(conn, sample, now_ms()),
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
    }
}
