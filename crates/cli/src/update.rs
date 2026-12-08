//! Self-update. Each start checks the CLI build the coordinator serves for
//! this target and, when it differs from this binary, downloads it, checks
//! its SHA-256 and that it runs, and puts it in place of this binary. The
//! running process carries on unchanged, so an MCP session over stdio is
//! never interrupted: the new build runs from the next start.

use std::{path::PathBuf, time::Duration};

use anyhow::Context;
use protocol::AgentBuild;
use selfupdate::Install;

use crate::client::CoordinatorClient;

/// Set to anything but `0` to keep this binary.
pub const NO_AUTO_UPDATE_ENV: &str = "HOSTING_GPU_NO_AUTO_UPDATE";
const CHECK_LIMIT: Duration = Duration::from_secs(5);
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(5 * 60);
const RUN_CHECK_LIMIT: Duration = Duration::from_secs(20);

/// What to do about the builds the coordinator serves.
#[derive(Debug, PartialEq)]
enum Plan<'a> {
    /// The coordinator serves no CLI build for this target.
    NoBuild,
    UpToDate,
    Replace(&'a AgentBuild),
}

fn plan<'a>(builds: &'a [AgentBuild], target: &str, running_sha256: &str) -> Plan<'a> {
    match protocol::replacement_for(builds, target) {
        None => Plan::NoBuild,
        Some(b) if b.sha256 == running_sha256 => Plan::UpToDate,
        Some(b) => Plan::Replace(b),
    }
}

fn opted_out(value: Option<&str>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

/// Replaces this binary with the build the coordinator serves, if it differs.
/// Returns the new build's SHA-256 when it did. Never touches a binary in a
/// cargo target directory, or when `HOSTING_GPU_NO_AUTO_UPDATE` is set.
pub async fn run(client: &CoordinatorClient) -> anyhow::Result<Option<String>> {
    if opted_out(std::env::var(NO_AUTO_UPDATE_ENV).ok().as_deref()) {
        return Ok(None);
    }
    let install = Install::current().context("locating this binary")?;
    if install.is_cargo_build() {
        return Ok(None);
    }
    // A swap on Windows leaves the replaced binary, still running, beside it.
    install.clean();
    let running = selfupdate::sha256_file(install.exe())?;
    let builds = tokio::time::timeout(CHECK_LIMIT, client.cli_builds())
        .await
        .context("timed out asking the coordinator for CLI builds")??;
    let Plan::Replace(build) = plan(&builds, selfupdate::TARGET, &running) else {
        return Ok(None);
    };
    let url = format!("{}/download/cli/{}", client.base_url(), build.target);
    tokio::time::timeout(
        DOWNLOAD_LIMIT,
        install.download(client.http(), &url, &build.sha256),
    )
    .await
    .context("timed out downloading the new CLI build")??;
    let checked = selfupdate::check_runs(&install.staged(), ["--version"], RUN_CHECK_LIMIT).await;
    if let Err(e) = checked {
        install.clean();
        return Err(e.context("the new CLI build does not run"));
    }
    install.swap().context("replacing the CLI binary")?;
    // Nothing rolls back to it. On Windows it is this process's file, so it
    // stays until the next start.
    install.clean();
    refresh_skills(client).await;
    Ok(Some(build.sha256.clone()))
}

/// Replaces the `hosting-gpu` skill wherever install-mcp put it, so a change
/// to the skill reaches agents with the build that goes with it.
async fn refresh_skills(client: &CoordinatorClient) {
    let installed: Vec<PathBuf> = skill_paths().into_iter().filter(|p| p.is_file()).collect();
    if installed.is_empty() {
        return;
    }
    let url = format!("{}/download/hosting-gpu-skill.md", client.base_url());
    let skill = match client.http().get(&url).send().await {
        Ok(resp) if resp.status().is_success() => resp.bytes().await.ok(),
        _ => None,
    };
    let Some(skill) = skill else {
        eprintln!("hosting-gpu: couldn't download the skill from {url}");
        return;
    };
    for path in installed {
        if let Err(e) = std::fs::write(&path, &skill) {
            eprintln!("hosting-gpu: couldn't update {}: {e}", path.display());
        }
    }
}

/// Where install-mcp.sh and install-mcp.ps1 put the skill.
fn skill_paths() -> Vec<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let Some(home) = home.map(PathBuf::from) else {
        return Vec::new();
    };
    [".agents", ".claude", ".codex", ".gemini/config"]
        .into_iter()
        .map(|dir| home.join(dir).join("skills/hosting-gpu/SKILL.md"))
        .collect()
}

/// Says what an update did on stderr, which MCP clients log and never parse.
pub fn report(result: anyhow::Result<Option<String>>) {
    match result {
        Ok(Some(sha256)) => eprintln!(
            "hosting-gpu: updated to build {}; it runs from the next start",
            &sha256[..12.min(sha256.len())]
        ),
        Ok(None) => {}
        Err(e) => eprintln!("hosting-gpu: not updated: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use axum::{Json, Router, routing::get};
    use protocol::{AgentArch, AgentOs};

    use super::*;

    fn build(target: &str, sha256: &str) -> AgentBuild {
        AgentBuild {
            target: target.into(),
            os: AgentOs::Linux,
            arch: AgentArch::X86_64,
            size_bytes: 1,
            sha256: sha256.into(),
        }
    }

    #[test]
    fn only_a_different_build_for_this_target_replaces_the_binary() {
        let builds = [
            build("x86_64-unknown-linux-gnu", "aa"),
            build("x86_64-pc-windows-gnu", "bb"),
        ];
        assert_eq!(
            plan(&builds, "x86_64-unknown-linux-gnu", "aa"),
            Plan::UpToDate
        );
        assert_eq!(
            plan(&builds, "x86_64-pc-windows-msvc", "aa"),
            Plan::Replace(&builds[1]),
            "an MSVC binary takes the GNU build when it is the only one"
        );
        assert_eq!(plan(&builds, "aarch64-apple-darwin", "aa"), Plan::NoBuild);
        assert_eq!(plan(&[], "x86_64-unknown-linux-gnu", "aa"), Plan::NoBuild);
    }

    #[test]
    fn any_value_but_zero_or_empty_opts_out() {
        for (value, out) in [
            (None, false),
            (Some(""), false),
            (Some("0"), false),
            (Some("1"), true),
            (Some("true"), true),
        ] {
            assert_eq!(opted_out(value), out, "{value:?}");
        }
    }

    #[tokio::test]
    async fn the_build_list_is_read_from_the_coordinator() {
        let app = Router::new().route(
            "/api/cli/builds",
            get(|| async { Json(vec![build("x86_64-unknown-linux-gnu", "cc")]) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = CoordinatorClient::new(format!("http://{addr}")).unwrap();
        let builds = client.cli_builds().await.unwrap();
        assert_eq!(builds, [build("x86_64-unknown-linux-gnu", "cc")]);
    }
}
