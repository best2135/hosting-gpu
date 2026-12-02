mod api;
mod files;
mod hub;
mod identity;
mod jobs;
mod registry;
mod rollup;
mod session_proxy;
mod store;

#[cfg(test)]
mod phase4_tests;

use std::{net::SocketAddr, path::PathBuf};

use anyhow::Context;
use axum::{Router, middleware};
use clap::Parser;
use protocol::UserLogin;
use tokio::signal::unix::{SignalKind, signal};
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};
use tracing::info;

use crate::{hub::Hub, identity::Identity, store::Store};

const DEFAULT_PORT: u16 = 7420;

/// Host registry and API for the hosting-gpu render farm.
#[derive(Parser)]
struct Args {
    /// Address to listen on. Defaults to this machine's Tailscale IPv4 on port 7420.
    #[arg(long)]
    listen: Option<SocketAddr>,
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
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();
    let args = Args::parse();
    let listen = match args.listen {
        Some(addr) => addr,
        None => SocketAddr::new(tailscale_ipv4().await?, DEFAULT_PORT),
    };

    let store = Store::open(&args.db).await?;
    let files = files::Files::new(args.data_dir);
    let identity = Identity::new(args.dev_user.map(UserLogin), store.clone());
    let hub = Hub::start(store, files.clone()).await?;

    let origins = api::AllowedOrigins(args.allow_origins.into());
    let mut app = authenticated_routes(hub.clone(), origins, files, identity)?;
    if args.web_dir.is_dir() {
        let index = args.web_dir.join("index.html");
        app = app.fallback_service(ServeDir::new(&args.web_dir).fallback(ServeFile::new(index)));
        info!(dir = %args.web_dir.display(), "serving web app");
    }
    let app = app.layer(TraceLayer::new_for_http());

    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("binding {listen}"))?;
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
        hub.shutdown().await,
        "could not persist coordinator state on shutdown"
    );
    info!("coordinator state written");
    Ok(())
}

fn authenticated_routes(
    hub: Hub,
    origins: api::AllowedOrigins,
    files: files::Files,
    identity: Identity,
) -> reqwest::Result<Router> {
    Ok(Router::new()
        .nest("/api", api::routes(hub.clone(), origins, files))
        .merge(session_proxy::routes(hub)?)
        .layer(middleware::from_fn_with_state(
            identity,
            identity::require_caller,
        )))
}

async fn tailscale_ipv4() -> anyhow::Result<std::net::IpAddr> {
    let out = tokio::process::Command::new("tailscale")
        .args(["ip", "-4"])
        .output()
        .await
        .context("running `tailscale ip -4`; pass --listen to skip it")?;
    anyhow::ensure!(
        out.status.success(),
        "`tailscale ip -4` failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let text = String::from_utf8(out.stdout)?;
    let first = text
        .lines()
        .next()
        .context("`tailscale ip -4` printed nothing")?;
    first
        .trim()
        .parse()
        .with_context(|| format!("parsing tailscale IP {first:?}"))
}
