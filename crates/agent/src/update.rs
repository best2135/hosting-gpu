//! Self-update. When the coordinator serves a different build for this
//! target, the agent downloads it beside its binary, checks the SHA-256 and
//! that the new binary starts and reaches the coordinator, then swaps it in
//! once no task runs and restarts into it. The new build is on trial until it
//! is welcomed by the coordinator: if it is not within `TRIAL_DEADLINE`, or
//! it fails to start `TRIAL_STARTS` times, the old binary comes back and the
//! new build is never tried again.

use std::{ffi::OsString, time::Duration};

use anyhow::Context;
use protocol::{AgentBuild, RunningBuild};
use selfupdate::Install;
use tokio::{task::JoinHandle, time::Instant};
use tracing::{info, warn};

#[cfg(test)]
use crate::state::UpdateRecord;
use crate::state::{StateDir, Trial};

/// A build that failed to download or check is tried again after this long.
const RETRY_AFTER: Duration = Duration::from_secs(30 * 60);
/// A new build that has not been welcomed by the coordinator this long after
/// it started is rolled back.
pub const TRIAL_DEADLINE: Duration = Duration::from_secs(5 * 60);
/// A new build that starts this many times without being welcomed is rolled back.
const TRIAL_STARTS: u32 = 3;
/// How long the new binary's `self-test` may take, including GPU probing.
const SELF_TEST_LIMIT: Duration = Duration::from_secs(90);
const REJECTED_KEPT: usize = 8;
/// install.ps1's launcher starts the agent again when it exits with this code.
#[cfg(windows)]
const RESTART_EXIT_CODE: i32 = 75;
/// Set by install.ps1's launcher, which restarts the agent on `RESTART_EXIT_CODE`.
#[cfg(windows)]
const SUPERVISED_ENV: &str = "HOSTING_GPU_AGENT_SUPERVISED";

/// Where the agent is in taking up a build the coordinator offered.
#[derive(Debug)]
enum Stage {
    Idle,
    /// Downloading, verifying and self-testing `<exe>.new`.
    Preparing {
        sha256: String,
        task: JoinHandle<anyhow::Result<()>>,
    },
    /// `<exe>.new` is verified and waits for the host to be idle.
    Ready {
        sha256: String,
    },
    /// Preparing this build failed; it is not tried again until `RETRY_AFTER`.
    Failed {
        sha256: String,
        at: Instant,
    },
}

pub struct Updater {
    install: Install,
    running: String,
    enabled: bool,
    rejected: Vec<String>,
    coordinator_ws: String,
    coordinator_http: String,
    client: reqwest::Client,
    stage: Stage,
    /// The arguments this process started with, for restarting into a new build.
    args: Vec<OsString>,
    /// The trial this build is on, and when this start of it began.
    trial: Option<(Trial, Instant)>,
}

impl Updater {
    /// Settles what the last update left: counts a start of a build on trial,
    /// or rolls back one that keeps failing (and then does not return).
    pub fn start(
        state: &StateDir,
        enabled: bool,
        coordinator_ws: &str,
        args: Vec<OsString>,
    ) -> anyhow::Result<Self> {
        let install = Install::current().context("locating the agent binary")?;
        let running = selfupdate::sha256_file(install.exe()).context("hashing the agent binary")?;
        let enabled = if !enabled {
            info!("self-update is off");
            false
        } else if install.is_cargo_build() {
            info!("self-update is off for a binary in a cargo target directory");
            false
        } else {
            true
        };
        let trial = match boot(state, &install, &running) {
            Boot::Normal => None,
            Boot::Trial(trial) => Some((trial, Instant::now())),
            Boot::RollBack(trial) => match roll_back(state, &install, &trial) {
                Ok(()) => return Err(relaunch(&install, &args)),
                Err(e) => {
                    warn!("keeping the new agent build: {e:#}");
                    None
                }
            },
        };
        let mut updater = Updater::new(install, running, enabled, rejected(state), coordinator_ws)?;
        updater.args = args;
        updater.trial = trial;
        Ok(updater)
    }

    pub fn new(
        install: Install,
        running: String,
        enabled: bool,
        rejected: Vec<String>,
        coordinator_ws: &str,
    ) -> anyhow::Result<Self> {
        Ok(Updater {
            install,
            running,
            enabled,
            rejected,
            coordinator_ws: coordinator_ws.into(),
            coordinator_http: crate::blobs::coordinator_http_base(coordinator_ws)?,
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(15 * 60))
                .build()?,
            stage: Stage::Idle,
            args: Vec::new(),
            trial: None,
        })
    }

    /// The coordinator welcomed this build, so a trial of it has passed.
    pub fn welcomed(&mut self, state: &StateDir) {
        if self.trial.take().is_some() {
            confirm(state, &self.install);
        }
    }

    /// This build is on trial and has not been welcomed within `TRIAL_DEADLINE`.
    pub fn trial_expired(&self) -> bool {
        self.trial
            .as_ref()
            .is_some_and(|(_, started)| started.elapsed() >= TRIAL_DEADLINE)
    }

    /// Rolls back the build on trial and restarts into the old one. Returns
    /// only on failure, and then this build keeps running.
    pub fn roll_back(&mut self, state: &StateDir) -> anyhow::Error {
        let Some((trial, _)) = self.trial.take() else {
            return anyhow::anyhow!("no update on trial");
        };
        match roll_back(state, &self.install, &trial) {
            Ok(()) => relaunch(&self.install, &self.args),
            Err(e) => e,
        }
    }

    /// Restarts into the binary at this agent's path. Returns only on failure.
    pub fn restart(&self) -> anyhow::Error {
        relaunch(&self.install, &self.args)
    }

    /// What `Hello` reports about this binary.
    pub fn running_build(&self) -> RunningBuild {
        RunningBuild {
            target: selfupdate::TARGET.into(),
            sha256: self.running.clone(),
            auto_update: self.enabled,
            rejected: self.rejected.clone(),
        }
    }

    /// Starts preparing `build` unless it is this binary, was rolled back,
    /// recently failed, or is already being prepared.
    pub fn offer(&mut self, build: &AgentBuild) {
        if !self.enabled || !protocol::can_replace(&build.target, selfupdate::TARGET) {
            return;
        }
        let sha = build.sha256.as_str();
        if sha == self.running || self.rejected.iter().any(|r| r == sha) {
            return;
        }
        match &self.stage {
            Stage::Preparing { sha256, .. } | Stage::Ready { sha256 } if sha256 == sha => return,
            Stage::Failed { sha256, at } if sha256 == sha && at.elapsed() < RETRY_AFTER => return,
            Stage::Preparing { task, .. } => task.abort(),
            _ => {}
        }
        info!(
            sha256 = sha,
            "the coordinator serves a new agent build; fetching it"
        );
        let install = self.install.clone();
        let client = self.client.clone();
        let url = format!("{}/download/agent/{}", self.coordinator_http, build.target);
        let sha256 = build.sha256.clone();
        let coordinator = self.coordinator_ws.clone();
        let task = tokio::spawn(async move {
            install.download(&client, &url, &sha256).await?;
            // The new binary must start, probe this host and reach the
            // coordinator before it replaces the working one. Every later
            // build has to keep accepting this command line.
            let args = [
                OsString::from("self-test"),
                "--coordinator".into(),
                coordinator.into(),
            ];
            selfupdate::check_runs(&install.staged(), args, SELF_TEST_LIMIT)
                .await
                .context("the new build failed its self-test")
        });
        self.stage = Stage::Preparing {
            sha256: build.sha256.clone(),
            task,
        };
    }

    /// Waits until the build being prepared is ready or has failed; never
    /// returns while nothing is being prepared. Safe to cancel.
    pub async fn settle(&mut self) {
        let Stage::Preparing { sha256, task } = &mut self.stage else {
            return std::future::pending().await;
        };
        let result = task.await.unwrap_or_else(|e| Err(e.into()));
        let sha256 = std::mem::take(sha256);
        self.stage = match result {
            Ok(()) => {
                info!(
                    sha256,
                    "new agent build verified; switching once no task runs"
                );
                Stage::Ready { sha256 }
            }
            Err(e) => {
                warn!(sha256, "not updating the agent: {e:#}");
                self.install.clean_leftovers();
                Stage::Failed {
                    sha256,
                    at: Instant::now(),
                }
            }
        };
    }

    /// The verified build to switch to, once the host is `idle`.
    pub fn ready(&self, idle: bool) -> Option<&str> {
        match &self.stage {
            Stage::Ready { sha256 } if idle => Some(sha256),
            _ => None,
        }
    }

    /// Swaps the ready build in and puts it on trial. The caller then
    /// restarts into it with `relaunch`.
    pub fn apply(&mut self, state: &StateDir) -> anyhow::Result<()> {
        let Stage::Ready { sha256 } = &self.stage else {
            anyhow::bail!("no verified build to switch to");
        };
        let sha256 = sha256.clone();
        let mut record = state.update_record();
        // The trial is recorded first: a crash before the swap leaves a trial
        // for a build that is not running, which the next start discards.
        record.trial = Some(Trial {
            from: self.running.clone(),
            to: sha256.clone(),
            starts: 0,
        });
        let swapped = state
            .save_update_record(&record)
            .and_then(|()| self.install.swap().context("swapping in the new build"));
        if let Err(e) = swapped {
            record.trial = None;
            let _ = state.save_update_record(&record);
            self.install.clean_leftovers();
            self.stage = Stage::Failed {
                sha256,
                at: Instant::now(),
            };
            return Err(e);
        }
        info!(
            from = self.running,
            to = sha256,
            "switched agent build; restarting"
        );
        Ok(())
    }
}

/// How this start relates to the last update.
#[derive(Debug, PartialEq)]
pub enum Boot {
    /// No update is on trial.
    Normal,
    /// This build is on trial until the coordinator welcomes it.
    Trial(Trial),
    /// This build has failed its trial and must be rolled back.
    RollBack(Trial),
}

/// Counts this start against a trial of `running`, and clears what an
/// earlier, finished update left behind.
pub fn boot(state: &StateDir, install: &Install, running: &str) -> Boot {
    let mut record = state.update_record();
    let Some(mut trial) = record.trial.take() else {
        install.clean();
        return Boot::Normal;
    };
    if trial.to != running {
        // Installed by hand, or the swap never happened.
        warn!(
            trial.to,
            "discarding an update trial for a build that is not running"
        );
        let _ = state.save_update_record(&record);
        install.clean();
        return Boot::Normal;
    }
    trial.starts += 1;
    if trial.starts > TRIAL_STARTS {
        return Boot::RollBack(trial);
    }
    record.trial = Some(trial.clone());
    if let Err(e) = state.save_update_record(&record) {
        warn!("recording an update trial start: {e:#}");
    }
    install.clean_leftovers();
    Boot::Trial(trial)
}

/// The build on trial reached the coordinator, so it stays.
pub fn confirm(state: &StateDir, install: &Install) {
    let mut record = state.update_record();
    if let Some(trial) = record.trial.take() {
        info!(
            from = trial.from,
            to = trial.to,
            "new agent build confirmed"
        );
        if let Err(e) = state.save_update_record(&record) {
            warn!("clearing the update trial: {e:#}");
        }
    }
    install.clean();
}

/// Puts the build from before `trial` back and never offers to take
/// `trial.to` again. The caller then restarts with `relaunch`.
pub fn roll_back(state: &StateDir, install: &Install, trial: &Trial) -> anyhow::Result<()> {
    warn!(
        from = trial.to,
        to = trial.from,
        "the new agent build never reached the coordinator; rolling back"
    );
    let mut record = state.update_record();
    record.trial = None;
    record.rejected.retain(|sha| *sha != trial.to);
    record.rejected.push(trial.to.clone());
    let excess = record.rejected.len().saturating_sub(REJECTED_KEPT);
    record.rejected.drain(..excess);
    // The record goes first: if the restore fails, this build keeps running
    // rather than being rolled back on every start.
    state.save_update_record(&record)?;
    install
        .restore()
        .context("restoring the previous agent binary")
}

pub fn rejected(state: &StateDir) -> Vec<String> {
    state.update_record().rejected
}

/// Starts `install`'s binary with `args` in place of this process. Returns
/// only on failure.
pub fn relaunch(install: &Install, args: &[OsString]) -> anyhow::Error {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // The same process continues as the new binary, so systemd, launchd
        // or a terminal keeps tracking it.
        let e = std::process::Command::new(install.exe()).args(args).exec();
        anyhow::Error::new(e).context(format!("restarting as {}", install.exe().display()))
    }
    #[cfg(windows)]
    {
        if std::env::var_os(SUPERVISED_ENV).is_some() {
            std::process::exit(RESTART_EXIT_CODE);
        }
        match spawn_detached(install, args) {
            Ok(()) => std::process::exit(0),
            Err(e) => e.context(format!("restarting as {}", install.exe().display())),
        }
    }
}

/// Starts the agent on its own, with output appended to `agent.log` beside
/// it, for an agent started without install.ps1's launcher.
#[cfg(windows)]
fn spawn_detached(install: &Install, args: &[OsString]) -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(install.exe().with_file_name("agent.log"))?;
    std::process::Command::new(install.exe())
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use protocol::{AgentArch, AgentOs};
    use selfupdate::Platform;

    use super::*;

    fn temp_state() -> (tempfile::TempDir, StateDir, Install) {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::new(dir.path().join("state")).unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("hosting-gpu-agent");
        std::fs::write(&exe, b"old build").unwrap();
        (dir, state, Install::new(exe, Platform::CURRENT))
    }

    fn build(sha256: &str) -> AgentBuild {
        AgentBuild {
            target: selfupdate::TARGET.into(),
            os: AgentOs::Linux,
            arch: AgentArch::X86_64,
            size_bytes: 1,
            sha256: sha256.into(),
        }
    }

    fn updater(install: &Install, url: &str, enabled: bool, rejected: &[&str]) -> Updater {
        Updater::new(
            install.clone(),
            "running".into(),
            enabled,
            rejected.iter().map(|s| s.to_string()).collect(),
            url,
        )
        .unwrap()
    }

    fn preparing(updater: &Updater) -> Option<&str> {
        match &updater.stage {
            Stage::Preparing { sha256, .. } => Some(sha256),
            _ => None,
        }
    }

    /// Serves `body` as every build, on a port the agent treats as its coordinator.
    #[cfg(unix)]
    async fn coordinator(body: &'static [u8]) -> String {
        let app = axum::Router::new().route(
            "/download/agent/{target}",
            axum::routing::get(move || async move { body }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("ws://{addr}/api/agent")
    }

    #[cfg(unix)]
    fn sha(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(bytes))
    }

    #[tokio::test]
    async fn offers_of_the_running_a_rejected_or_another_targets_build_are_ignored() {
        let (_dir, _state, install) = temp_state();
        let mut on = updater(&install, "ws://127.0.0.1:9/api/agent", true, &["bad"]);
        on.offer(&build("running"));
        on.offer(&build("bad"));
        let mut other = build("new");
        other.target = "riscv64gc-unknown-linux-gnu".into();
        on.offer(&other);
        assert_eq!(preparing(&on), None);
        on.offer(&build("new"));
        assert_eq!(preparing(&on), Some("new"));

        let mut off = updater(&install, "ws://127.0.0.1:9/api/agent", false, &[]);
        off.offer(&build("new"));
        assert_eq!(preparing(&off), None);
        assert!(!off.running_build().auto_update);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_verified_build_waits_for_idle_and_a_failed_one_is_not_retried_at_once() {
        let good: &[u8] = b"#!/bin/sh\n[ \"$1\" = self-test ] || exit 9\n";
        let url = coordinator(good).await;
        let (_dir, _state, install) = temp_state();
        let mut updater = updater(&install, &url, true, &[]);

        // The served bytes don't match this hash, so the download is refused.
        updater.offer(&build("0000"));
        updater.settle().await;
        assert!(matches!(updater.stage, Stage::Failed { .. }));
        assert!(!install.staged().exists());
        updater.offer(&build("0000"));
        assert_eq!(preparing(&updater), None, "not retried within RETRY_AFTER");

        let sha = sha(good);
        updater.offer(&build(&sha));
        assert_eq!(preparing(&updater), Some(sha.as_str()));
        updater.offer(&build(&sha));
        updater.settle().await;
        assert_eq!(updater.ready(false), None, "a task still runs");
        assert_eq!(updater.ready(true), Some(sha.as_str()));
        assert_eq!(std::fs::read(install.staged()).unwrap(), good);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_build_that_fails_its_self_test_is_never_swapped_in() {
        let broken: &[u8] = b"#!/bin/sh\necho 'panicked at startup' >&2\nexit 101\n";
        let url = coordinator(broken).await;
        let (_dir, _state, install) = temp_state();
        let mut updater = updater(&install, &url, true, &[]);
        updater.offer(&build(&sha(broken)));
        updater.settle().await;
        assert!(matches!(updater.stage, Stage::Failed { .. }));
        assert_eq!(updater.ready(true), None);
        assert!(!install.staged().exists());
        assert_eq!(std::fs::read(install.exe()).unwrap(), b"old build");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn apply_swaps_and_starts_a_trial_that_a_welcome_confirms() {
        let good: &[u8] = b"#!/bin/sh\nexit 0\n";
        let url = coordinator(good).await;
        let (_dir, state, install) = temp_state();
        let mut updater = updater(&install, &url, true, &[]);
        let sha = sha(good);
        updater.offer(&build(&sha));
        updater.settle().await;
        updater.apply(&state).unwrap();
        assert_eq!(std::fs::read(install.exe()).unwrap(), good);
        assert!(install.has_previous());

        // The new binary starts.
        let Boot::Trial(trial) = boot(&state, &install, &sha) else {
            panic!("expected a trial");
        };
        assert_eq!((trial.from.as_str(), trial.starts), ("running", 1));
        confirm(&state, &install);
        assert_eq!(state.update_record(), UpdateRecord::default());
        assert!(!install.has_previous());
        assert_eq!(boot(&state, &install, &sha), Boot::Normal);
    }

    #[test]
    fn a_build_that_keeps_failing_to_start_is_rolled_back_and_rejected() {
        let (_dir, state, install) = temp_state();
        std::fs::write(install.staged(), b"new build").unwrap();
        install.swap().unwrap();
        state
            .save_update_record(&UpdateRecord {
                trial: Some(Trial {
                    from: "old".into(),
                    to: "new".into(),
                    starts: 0,
                }),
                rejected: vec![],
            })
            .unwrap();

        for start in 1..=TRIAL_STARTS {
            let Boot::Trial(trial) = boot(&state, &install, "new") else {
                panic!("start {start} should be a trial");
            };
            assert_eq!(trial.starts, start);
        }
        let Boot::RollBack(trial) = boot(&state, &install, "new") else {
            panic!("expected a rollback");
        };
        roll_back(&state, &install, &trial).unwrap();
        assert_eq!(std::fs::read(install.exe()).unwrap(), b"old build");
        assert_eq!(
            state.update_record(),
            UpdateRecord {
                trial: None,
                rejected: vec!["new".into()],
            }
        );
        assert_eq!(boot(&state, &install, "old"), Boot::Normal);
    }

    #[test]
    fn a_trial_for_a_build_that_is_not_running_is_discarded() {
        let (_dir, state, install) = temp_state();
        std::fs::write(install.previous(), b"stale").unwrap();
        state
            .save_update_record(&UpdateRecord {
                trial: Some(Trial {
                    from: "a".into(),
                    to: "b".into(),
                    starts: 1,
                }),
                rejected: vec!["x".into()],
            })
            .unwrap();
        assert_eq!(boot(&state, &install, "reinstalled"), Boot::Normal);
        assert_eq!(state.update_record().trial, None);
        assert_eq!(state.update_record().rejected, ["x"]);
        assert!(!install.has_previous());
    }

    #[test]
    fn rejected_builds_are_capped_and_deduplicated() {
        let (_dir, state, install) = temp_state();
        for i in 0..REJECTED_KEPT + 2 {
            std::fs::write(install.previous(), b"old build").unwrap();
            let trial = Trial {
                from: "old".into(),
                to: format!("b{}", i % (REJECTED_KEPT + 1)),
                starts: 4,
            };
            roll_back(&state, &install, &trial).unwrap();
        }
        let rejected = rejected(&state);
        assert_eq!(rejected.len(), REJECTED_KEPT);
        assert_eq!(rejected.last().unwrap(), "b0");
        assert_eq!(
            rejected.iter().filter(|s| *s == "b0").count(),
            1,
            "{rejected:?}"
        );
    }
}
