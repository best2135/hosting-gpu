//! The connection to the coordinator: hello, then telemetry every second.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use protocol::{AgentMessage, CoordinatorMessage, EngineInstall, HostId};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{info, warn};

use crate::{hardware::Hardware, state::StateDir};

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

pub async fn run(url: String, state: StateDir, engines: Vec<EngineInstall>) -> anyhow::Result<()> {
    let host_id = state.host_id()?;
    let mut hardware = Hardware::new()?;
    info!(host = %host_id.0, "agent starting");
    let mut backoff = MIN_BACKOFF;
    loop {
        match connect(&url, host_id, &state, &engines, &mut hardware, &mut backoff).await {
            Ok(()) => warn!("coordinator closed the connection"),
            Err(e) => warn!("connection to {url}: {e:#}"),
        }
        info!("reconnecting in {backoff:?}");
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn connect(
    url: &str,
    host_id: HostId,
    state: &StateDir,
    engines: &[EngineInstall],
    hardware: &mut Hardware,
    backoff: &mut Duration,
) -> anyhow::Result<()> {
    let (mut socket, _) = connect_async(url).await?;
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

    let mut tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(1),
        Duration::from_secs(1),
    );
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                sync_paused(&mut socket, state, &mut reported_paused).await?;
                send(&mut socket, &AgentMessage::Telemetry { sample: hardware.sample() }).await?;
            }
            msg = socket.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(frame))) => {
                        let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                        anyhow::bail!("coordinator closed the connection: {reason}");
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(e.into()),
                    None => return Ok(()),
                };
                match serde_json::from_str::<CoordinatorMessage>(&text) {
                    Ok(CoordinatorMessage::Welcome { owner }) => {
                        info!(owner = owner.0, "registered with coordinator");
                        *backoff = MIN_BACKOFF;
                    }
                    Ok(CoordinatorMessage::SetPaused { paused }) => {
                        info!(paused, "coordinator asked to change pause");
                        state.set_paused(paused)?;
                        sync_paused(&mut socket, state, &mut reported_paused).await?;
                    }
                    Err(e) => warn!("malformed coordinator message: {e}"),
                }
            }
        }
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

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
