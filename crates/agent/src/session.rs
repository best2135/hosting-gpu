//! The connection to the coordinator: hello, then telemetry every second.

use std::{convert::Infallible, time::Duration};

use anyhow::Context;
use futures_util::{SinkExt, StreamExt};
use protocol::{
    AgentMessage, CoordinatorMessage, EngineInstall, HostId, MAX_MESSAGE_BYTES, UserLogin,
};
use tokio::time::{Instant, timeout};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{self, Message, protocol::WebSocketConfig},
};
use tracing::{info, warn};

use crate::{hardware::Hardware, state::StateDir};

const MIN_BACKOFF: Duration = Duration::from_secs(1);
/// The coordinator refuses a second session until the old one has been silent
/// for 10 s, so retrying every 2 s lands within about 12 s of its last sample.
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WELCOME_TIMEOUT: Duration = Duration::from_secs(5);
/// The coordinator answers the ping sent every second, so this much silence
/// means the connection is gone even if writes still succeed.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(5);

pub async fn run(url: String, state: StateDir, engines: Vec<EngineInstall>) -> anyhow::Result<()> {
    let host_id = state.host_id()?;
    let mut hardware = Hardware::new()?;
    info!(host = %host_id.0, "agent starting");
    let mut backoff = MIN_BACKOFF;
    loop {
        let Err(e) = connect(&url, host_id, &state, &engines, &mut hardware, &mut backoff).await;
        warn!("connection to {url}: {e:#}");
        info!("reconnecting in {backoff:?}");
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// One session, until it fails.
async fn connect(
    url: &str,
    host_id: HostId,
    state: &StateDir,
    engines: &[EngineInstall],
    hardware: &mut Hardware,
    backoff: &mut Duration,
) -> anyhow::Result<Infallible> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let (mut socket, _) = timeout(
        CONNECT_TIMEOUT,
        connect_async_with_config(url, Some(config), false),
    )
    .await
    .context("timed out connecting")??;
    let mut reported_paused = state.is_paused();
    send(
        &mut socket,
        &AgentMessage::Hello {
            host_id,
            spec: hardware.spec(engines),
            paused: reported_paused,
        },
    )
    .await?;
    let owner = timeout(WELCOME_TIMEOUT, welcome(&mut socket))
        .await
        .context("timed out waiting for welcome")??;
    info!(owner = owner.0, "registered with coordinator");
    *backoff = MIN_BACKOFF;

    let mut last_heard = Instant::now();
    let mut tick = tokio::time::interval_at(
        Instant::now() + Duration::from_secs(1),
        Duration::from_secs(1),
    );
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                anyhow::ensure!(
                    last_heard.elapsed() < SILENCE_TIMEOUT,
                    "coordinator stopped answering"
                );
                // A stalled write would otherwise hold the loop here past the
                // silence deadline, so the whole tick shares that deadline.
                timeout(SILENCE_TIMEOUT, async {
                    sync_paused(&mut socket, state, &mut reported_paused).await?;
                    send(&mut socket, &AgentMessage::Telemetry { sample: hardware.sample() }).await?;
                    socket.send(Message::Ping(Default::default())).await?;
                    anyhow::Ok(())
                })
                .await
                .context("coordinator stopped reading")??;
            }
            frame = socket.next() => {
                last_heard = Instant::now();
                match parse(frame)? {
                    Some(CoordinatorMessage::SetPaused { paused }) => {
                        info!(paused, "coordinator asked to change pause");
                        state.set_paused(paused)?;
                        sync_paused(&mut socket, state, &mut reported_paused).await?;
                    }
                    Some(CoordinatorMessage::Welcome { .. }) => warn!("ignoring a second welcome"),
                    Some(other @ (CoordinatorMessage::AssignTask { .. } | CoordinatorMessage::CancelTask { .. })) => {
                        warn!("this agent does not run tasks yet; ignoring {other:?}")
                    }
                    None => {}
                }
            }
        }
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Waits for the coordinator to accept the hello.
async fn welcome(socket: &mut Socket) -> anyhow::Result<UserLogin> {
    loop {
        match parse(socket.next().await)? {
            Some(CoordinatorMessage::Welcome { owner }) => return Ok(owner),
            Some(other) => warn!("ignoring {other:?} before welcome"),
            None => {}
        }
    }
}

/// The coordinator message in `frame`, `None` for control and malformed
/// frames, or an error once the socket ends.
fn parse(
    frame: Option<Result<Message, tungstenite::Error>>,
) -> anyhow::Result<Option<CoordinatorMessage>> {
    let text = match frame {
        Some(Ok(Message::Text(text))) => text,
        Some(Ok(Message::Close(frame))) => {
            let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
            anyhow::bail!("coordinator closed the connection: {reason}");
        }
        Some(Ok(_)) => return Ok(None),
        Some(Err(e)) => return Err(e.into()),
        None => anyhow::bail!("coordinator closed the connection"),
    };
    match serde_json::from_str(&text) {
        Ok(msg) => Ok(Some(msg)),
        Err(e) => {
            warn!("malformed coordinator message: {e}");
            Ok(None)
        }
    }
}

/// Tells the coordinator when the `paused` file appeared or went away.
async fn sync_paused(
    socket: &mut Socket,
    state: &StateDir,
    reported: &mut bool,
) -> anyhow::Result<()> {
    let paused = state.is_paused();
    if paused != *reported {
        send(socket, &AgentMessage::PausedChanged { paused }).await?;
        *reported = paused;
        info!(paused, "pause state changed");
    }
    Ok(())
}

async fn send(socket: &mut Socket, msg: &AgentMessage) -> anyhow::Result<()> {
    socket
        .send(Message::Text(serde_json::to_string(msg)?.into()))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    /// How a fake coordinator treats the agent after accepting its socket.
    #[derive(Clone, Copy)]
    enum Coordinator {
        /// Accepts TCP but never answers the WebSocket handshake.
        NeverUpgrades,
        /// Reads the hello and never answers it.
        NeverWelcomes,
        /// Welcomes the agent, then stops reading, so pings go unanswered.
        GoesSilent,
        /// Welcomes the agent, then sends a message over the size cap.
        SendsOversized,
    }

    /// Runs one agent session against `coordinator` and returns how it ended,
    /// or `None` if it was still connected after `limit`.
    async fn session_against(coordinator: Coordinator, limit: Duration) -> Option<anyhow::Error> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/api/agent", listener.local_addr().unwrap());
        tokio::spawn(async move {
            if let Coordinator::NeverUpgrades = coordinator {
                return std::future::pending::<()>().await;
            }
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            ws.next().await;
            if let Coordinator::GoesSilent | Coordinator::SendsOversized = coordinator {
                let welcome = CoordinatorMessage::Welcome {
                    owner: UserLogin("alice@github".into()),
                };
                let text = serde_json::to_string(&welcome).unwrap();
                ws.send(Message::Text(text.into())).await.unwrap();
            }
            if let Coordinator::SendsOversized = coordinator {
                let oversized = "x".repeat(MAX_MESSAGE_BYTES + 1);
                ws.send(Message::Text(oversized.into())).await.unwrap();
            }
            std::future::pending::<()>().await;
        });
        let dir = std::env::temp_dir().join(format!("hosting-gpu-session-{}", std::process::id()));
        let state = StateDir::new(dir).unwrap();
        let mut hardware = Hardware::new().unwrap();
        let mut backoff = MIN_BACKOFF;
        let session = connect(
            &url,
            HostId(Default::default()),
            &state,
            &[],
            &mut hardware,
            &mut backoff,
        );
        timeout(limit, session).await.ok().map(|Err(e)| e)
    }

    #[tokio::test]
    async fn a_coordinator_that_never_completes_the_handshake_is_given_up_on() {
        let ended = session_against(Coordinator::NeverUpgrades, Duration::from_secs(8)).await;
        assert!(ended.is_some(), "still connecting after 8 s");
    }

    #[tokio::test]
    async fn a_coordinator_that_never_welcomes_is_given_up_on() {
        let ended = session_against(Coordinator::NeverWelcomes, Duration::from_secs(8)).await;
        assert!(ended.is_some(), "still waiting for welcome after 8 s");
    }

    #[tokio::test]
    async fn a_coordinator_that_stops_answering_pings_is_given_up_on() {
        let ended = session_against(Coordinator::GoesSilent, Duration::from_secs(9)).await;
        let error = ended.expect("still connected after 9 s");
        assert_eq!(error.to_string(), "coordinator stopped answering");
    }

    #[tokio::test]
    async fn a_message_over_the_cap_ends_the_session() {
        let ended = session_against(Coordinator::SendsOversized, Duration::from_secs(3)).await;
        assert!(
            ended.is_some(),
            "still connected after an oversized message"
        );
    }
}
