mod blobs;
mod engines;
mod hardware;
mod inbox;
mod runner;
mod sandboxes;
mod services;
mod session;
mod shell;
mod state;
mod update;

use std::{ffi::OsString, path::PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use protocol::{Engine, EngineInstall, EngineSource};

use crate::{blobs::BlobStore, state::StateDir};

/// Reports this machine's hardware to a hosting-gpu coordinator.
#[derive(Parser)]
struct Args {
    /// Where the agent keeps `host_id`, the `paused` flag and task work dirs.
    /// Defaults to ~/.local/state/hosting-gpu-agent, or %LOCALAPPDATA%\hosting-gpu\state on Windows.
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,
    /// Where the agent caches downloaded input blobs.
    /// Defaults to ~/.cache/hosting-gpu-agent, or %LOCALAPPDATA%\hosting-gpu\cache on Windows.
    #[arg(long, global = true)]
    cache_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Connect to the coordinator and report until stopped.
    Run {
        /// Agent WebSocket URL, such as ws://coordinator:7420/api/agent.
        #[arg(long)]
        coordinator: String,
        /// An installed engine, as `unreal=5.4=/path` or `unity=6000.0.1f1=/path`. Repeatable.
        #[arg(long = "engine", value_parser = parse_engine)]
        engines: Vec<EngineInstall>,
        /// Keep this binary instead of switching to the build the coordinator serves.
        #[arg(long, env = "HOSTING_GPU_NO_AUTO_UPDATE")]
        no_auto_update: bool,
    },
    /// Check that this binary can probe the host and reach the coordinator,
    /// then exit. A running agent runs this on a new build before switching to it,
    /// so every build must keep accepting this command line.
    SelfTest {
        #[arg(long)]
        coordinator: String,
    },
    /// Stop offering this host. Takes effect within a second.
    Pause,
    /// Offer this host again.
    Resume,
}

fn parse_engine(arg: &str) -> Result<EngineInstall, String> {
    let mut parts = arg.splitn(3, '=');
    let (Some(engine), Some(version), Some(path)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err("expected ENGINE=VERSION=PATH".into());
    };
    let engine = match engine {
        "unreal" => Engine::Unreal,
        "unity" => Engine::Unity,
        "blender" => Engine::Blender,
        other => {
            return Err(format!(
                "unknown engine {other:?}; expected unreal, unity or blender"
            ));
        }
    };
    if version.is_empty() || path.is_empty() {
        return Err("expected ENGINE=VERSION=PATH".into());
    }
    Ok(EngineInstall {
        engine,
        version: version.into(),
        path: path.into(),
        source: EngineSource::Flag,
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let argv: Vec<OsString> = std::env::args_os().skip(1).collect();
    let args = Args::parse();
    if let Cmd::SelfTest { coordinator } = &args.command {
        return session::self_test(coordinator).await;
    }
    let dir = match args.state_dir {
        Some(dir) => dir,
        None => StateDir::default_path()?,
    };
    let state = StateDir::new(dir).context("opening state dir")?;
    match args.command {
        Cmd::Run {
            coordinator,
            engines,
            no_auto_update,
        } => {
            let cache_dir = match args.cache_dir {
                Some(dir) => dir,
                None => BlobStore::default_cache_dir()?,
            };
            let updater = update::Updater::start(&state, !no_auto_update, &coordinator, argv)?;
            session::run(coordinator, state, cache_dir, engines, updater).await
        }
        Cmd::SelfTest { .. } => unreachable!("handled before opening the state dir"),
        Cmd::Pause => state.set_paused(true),
        Cmd::Resume => state.set_paused(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_engine_accepts_valid_specs_and_rejects_malformed() {
        assert_eq!(
            parse_engine("unreal=5.4=/opt/ue5").unwrap(),
            EngineInstall {
                engine: Engine::Unreal,
                version: "5.4".into(),
                path: "/opt/ue5".into(),
                source: EngineSource::Flag,
            }
        );
        assert!(parse_engine("godot=4.3=/usr/bin/godot").is_err());
        assert!(parse_engine("unreal=5.4=").is_err());
        assert!(parse_engine("unreal==/opt/ue5").is_err());
    }
}
