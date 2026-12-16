mod agent_dist;
mod api;
mod chat;
mod files;
mod hub;
mod identity;
mod inbox;
mod jobs;
mod registry;
mod rollup;
mod sandboxes;
mod services;
mod session_proxy;
mod store;
mod tailnet;

#[cfg(test)]
mod phase4_tests;
#[cfg(test)]
mod sandbox_tests;
#[cfg(test)]
mod service_tests;

use std::{net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::Context;
use axum::{Router, middleware};
use clap::Parser;
use protocol::{CoordinatorInfo, UserLogin};
use tokio::signal::unix::{SignalKind, signal};
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};
use tracing::{info, warn};

use crate::{hub::Hub, identity::Identity, store::Store};

const DEFAULT_PORT: u16 = 7420;

/// Host registry and API for the hosting-gpu render farm.
#[derive(Parser)]
struct Args {
    /// Address to listen on. Defaults to this machine's Tailscale IPv4 on port 7420.
    #[arg(long)]
    listen: Option<SocketAddr>,
    /// Hours a sandbox may go unused before the coordinator closes it,
    /// deleting its container and volume.
    #[arg(long, env = "HOSTING_GPU_SANDBOX_IDLE_HOURS", default_value_t = 24.0)]
    sandbox_idle_hours: f64,
    /// SQLite database file.
    #[arg(long, default_value = "./hosting-gpu.db")]
    db: String,
    /// Directory for input blobs, output blobs, and task logs.
    #[arg(long, default_value = "./hosting-gpu-data")]
    data_dir: PathBuf,
    /// Login to use for loopback callers that Tailscale cannot identify.
    #[arg(long)]
    dev_user: Option<String>,
    /// Another browser origin allowed to open the event socket, such as the Vite
    /// dev server at http://localhost:5173. Repeatable.
    #[arg(long = "allow-origin")]
    allow_origins: Vec<String>,
    /// Built web app to serve, if the directory exists.
    #[arg(long, default_value = "web/dist")]
    web_dir: PathBuf,
    /// Agent binaries offered at /install.sh and /install.ps1, laid out as
    /// `<target-triple>/hosting-gpu-agent[.exe]`, and the Android app at
    /// `android/hosting-gpu.apk`. See scripts/fetch-agent-builds.sh.
    #[arg(long, default_value = "./agent-dist")]
    agent_dir: PathBuf,
    /// T3 Code CLI executable for the chat bot.
    #[arg(long, default_value = "t3")]
    t3_bin: PathBuf,
    /// Repository registered as a T3 Code project, where the chat bot works.
    #[arg(long, default_value = ".")]
    improve_project: PathBuf,
    /// T3 provider instance to use if the project has no default model.
    #[arg(long, requires = "improve_model")]
    improve_provider: Option<String>,
    /// T3 model slug to use with --improve-provider.
    #[arg(long, requires = "improve_provider")]
    improve_model: Option<String>,
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let result = runtime.block_on(run());
    // Blocking filesystem work can outlive the server and the registry.
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

async fn run() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();
    let args = Args::parse();
    let (listen, tailnet) = match args.listen {
        Some(addr) if addr.ip().is_loopback() => (addr, CoordinatorInfo::default()),
        Some(addr) => {
            let tailnet = tailnet::self_info().await.unwrap_or_else(|e| {
                warn!("{e:#}; invite links will use the browser's address");
                CoordinatorInfo::default()
            });
            (addr, tailnet)
        }
        None => {
            let tailnet = tailnet::self_info().await?;
            let ip = tailnet
                .tailscale_ipv4
                .as_deref()
                .context("Tailscale has no IPv4 for this machine; pass --listen")?
                .parse()?;
            (SocketAddr::new(ip, DEFAULT_PORT), tailnet)
        }
    };

    let store = Store::open(&args.db).await?;
    let files = files::Files::new(args.data_dir);
    let identity = Identity::new(args.dev_user.map(UserLogin), store.clone());
    let deliveries = std::sync::Arc::new(tokio::sync::Notify::new());
    let chat = chat::Chat::routes(
        store.clone(),
        args.t3_bin,
        args.improve_project,
        args.improve_provider.zip(args.improve_model),
        deliveries.clone(),
    );
    anyhow::ensure!(
        args.sandbox_idle_hours.is_finite() && args.sandbox_idle_hours > 0.0,
        "--sandbox-idle-hours must be positive"
    );
    let sandbox_idle = Duration::from_secs_f64(args.sandbox_idle_hours * 3600.0);
    let hub = Hub::start_with(store.clone(), files.clone(), sandbox_idle).await?;
    inbox::spawn(store, hub.clone(), deliveries, inbox::PACE);

    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("binding {listen}"))?;
    let listen = listener.local_addr()?;
    let origins = api::AllowedOrigins(args.allow_origins.into());
    let web_api = api::routes(hub.clone(), origins, files, tailnet.clone()).merge(chat);
    let dist = agent_dist::AgentDist::new(args.agent_dir);
    tokio::spawn(offer_agent_builds(dist.clone(), hub.clone()));
    let mut app =
        authenticated_routes(hub.clone(), web_api, tailnet, identity, dist, listen.port())?;
    if args.web_dir.is_dir() {
        let index = args.web_dir.join("index.html");
        app = app.fallback_service(ServeDir::new(&args.web_dir).fallback(ServeFile::new(index)));
        info!(dir = %args.web_dir.display(), "serving web app");
    }
    let app = app.layer(TraceLayer::new_for_http());

    info!(%listen, db = args.db, "coordinator listening");
    let mut sigterm = signal(SignalKind::terminate())?;
    // Open WebSockets never finish on their own, so stopping drops the server
    // instead of waiting for connections to drain.
    tokio::select! {
        served = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        ) => served?,
        _ = tokio::signal::ctrl_c() => info!("SIGINT, stopping"),
        _ = sigterm.recv() => info!("SIGTERM, stopping"),
        _ = hub.stopped() => anyhow::bail!("registry stopped unexpectedly"),
    }
    anyhow::ensure!(
        tokio::time::timeout(Duration::from_secs(3), hub.shutdown())
            .await
            .context("timed out persisting coordinator state on shutdown")?,
        "could not persist coordinator state on shutdown"
    );
    info!("coordinator state written");
    Ok(())
}

/// Tells the hub which agent builds are served, so agents hear about a new
/// one within seconds of it being copied into `--agent-dir`.
async fn offer_agent_builds(dist: agent_dist::AgentDist, hub: Hub) {
    let mut scan = tokio::time::interval(Duration::from_secs(10));
    loop {
        scan.tick().await;
        match dist.builds(agent_dist::Tool::Agent).await {
            Ok(builds) => hub.agent_builds(builds).await,
            Err(e) => warn!("scanning agent builds: {e}"),
        }
    }
}

fn authenticated_routes(
    hub: Hub,
    web_api: Router,
    tailnet: CoordinatorInfo,
    identity: Identity,
    dist: agent_dist::AgentDist,
    port: u16,
) -> reqwest::Result<Router> {
    Ok(Router::new()
        .nest("/api", web_api)
        .merge(agent_dist::routes(dist, tailnet, port))
        .merge(session_proxy::routes(hub)?)
        .layer(middleware::from_fn_with_state(
            identity,
            identity::require_caller,
        )))
}
