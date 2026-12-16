//! Files the agent keeps between runs: its `host_id`, the `paused` flag, the
//! engines its owner added, and per-user session workspaces.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::Context;
use protocol::{Engine, HostId, ServiceAssignment, ServiceId, TaskId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// An engine the owner added from the dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedEngine {
    pub engine: Engine,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Clone)]
pub struct StateDir(PathBuf);

impl StateDir {
    pub fn new(dir: PathBuf) -> anyhow::Result<Self> {
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(StateDir(dir))
    }

    pub fn default_path() -> anyhow::Result<PathBuf> {
        user_dir(
            ".local/state/hosting-gpu-agent",
            r"hosting-gpu\state",
            "--state-dir",
        )
    }

    /// The id stored in `host_id`, created on first use. Agents that start
    /// together on an empty dir all end up with the first one written.
    pub fn host_id(&self) -> anyhow::Result<HostId> {
        let path = self.0.join("host_id");
        let text = match fs::read_to_string(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                create_once(&path, &format!("{}\n", Uuid::new_v4()))?;
                fs::read_to_string(&path)
            }
            read => read,
        }
        .with_context(|| format!("reading {}", path.display()))?;
        let id = text
            .trim()
            .parse()
            .with_context(|| format!("{} does not hold a UUID", path.display()))?;
        Ok(HostId(id))
    }

    pub fn work_dir(&self, task_id: TaskId, attempt: u32) -> PathBuf {
        self.0
            .join("work")
            .join(format!("{}-{attempt}", task_id.0))
    }

    /// Persistent `/workspace` for `owner`'s interactive sessions on this host.
    pub fn workspace_dir(&self, owner: &str) -> PathBuf {
        self.0.join("workspaces").join(sanitize_owner(owner))
    }

    /// The T3 Code project folder of the owner's inbox thread.
    pub fn inbox_dir(&self) -> PathBuf {
        self.0.join("inbox")
    }

    /// The inbox thread's id and how far it got, kept outside the project
    /// folder so the inbox agent does not trip over it.
    pub fn inbox_file(&self) -> PathBuf {
        self.0.join("inbox.json")
    }

    fn paused_path(&self) -> PathBuf {
        self.0.join("paused")
    }

    pub fn is_paused(&self) -> bool {
        self.paused_path().exists()
    }

    pub fn set_paused(&self, paused: bool) -> anyhow::Result<()> {
        let path = self.paused_path();
        let result = if paused {
            fs::write(&path, b"")
        } else {
            match fs::remove_file(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                removed => removed,
            }
        };
        result.with_context(|| format!("updating {}", path.display()))
    }

    /// Files staged for one revision of a service, mounted at `/work`.
    pub fn service_files(&self, id: ServiceId, revision: u32) -> PathBuf {
        self.service_dir(id).join(format!("r{revision}"))
    }

    pub fn service_dir(&self, id: ServiceId) -> PathBuf {
        self.0.join("services").join(id.0.to_string())
    }

    fn services_path(&self) -> PathBuf {
        self.0.join("services.json")
    }

    /// The last service set the coordinator sent, or `None` if it never sent one.
    pub fn saved_services(&self) -> anyhow::Result<Option<Vec<ServiceAssignment>>> {
        let path = self.services_path();
        match fs::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            read => serde_json::from_slice(&read?)
                .map(Some)
                .with_context(|| format!("{} is not a service list", path.display())),
        }
        .with_context(|| format!("reading {}", path.display()))
    }

    /// Replaces `services.json` whole, like `save_engines`.
    pub fn save_services(&self, services: &[ServiceAssignment]) -> anyhow::Result<()> {
        let path = self.services_path();
        let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4()));
        fs::write(&tmp, serde_json::to_vec_pretty(services)?)
            .with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, &path).with_context(|| format!("replacing {}", path.display()))
    }

    fn engines_path(&self) -> PathBuf {
        self.0.join("engines.json")
    }

    pub fn saved_engines(&self) -> anyhow::Result<Vec<SavedEngine>> {
        let path = self.engines_path();
        match fs::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            read => serde_json::from_slice(&read?)
                .with_context(|| format!("{} is not an engine list", path.display())),
        }
        .with_context(|| format!("reading {}", path.display()))
    }

    /// Replaces `engines.json` whole, so a crash leaves the old list or the new one.
    pub fn save_engines(&self, engines: &[SavedEngine]) -> anyhow::Result<()> {
        replace_json(&self.engines_path(), engines)
    }

    fn update_path(&self) -> PathBuf {
        self.0.join("update.json")
    }

    /// What self-update remembers. A missing or unreadable file reads as empty.
    pub fn update_record(&self) -> UpdateRecord {
        fs::read(self.update_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save_update_record(&self, record: &UpdateRecord) -> anyhow::Result<()> {
        replace_json(&self.update_path(), record)
    }
}

/// Self-update's memory across restarts, in `update.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateRecord {
    /// Set while a freshly swapped-in build has not yet reached the coordinator.
    #[serde(default)]
    pub trial: Option<Trial>,
    /// Builds that were rolled back, by SHA-256, newest last.
    #[serde(default)]
    pub rejected: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    /// The build that was replaced, kept beside the binary as `<exe>.old`.
    pub from: String,
    /// The build on trial.
    pub to: String,
    /// How many times the build on trial has started.
    pub starts: u32,
}

/// Replaces `path` whole, so a crash leaves the old contents or the new.
fn replace_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4()));
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)
        .with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
}

/// `unix` under `$HOME`, or `windows` under `%LOCALAPPDATA%` on Windows.
pub fn user_dir(unix: &str, windows: &str, flag: &str) -> anyhow::Result<PathBuf> {
    let (var, rel) = if cfg!(windows) {
        ("LOCALAPPDATA", windows)
    } else {
        ("HOME", unix)
    };
    let base = std::env::var_os(var).with_context(|| format!("{var} is not set; pass {flag}"))?;
    Ok(PathBuf::from(base).join(rel))
}

/// A single path component made of `[A-Za-z0-9._-]`. Never empty, `.` or `..`.
pub fn sanitize_owner(owner: &str) -> String {
    let clean: String = owner
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.chars().all(|c| c == '.') {
        return "_unknown".into();
    }
    clean
}

/// Puts a complete file with `contents` at `path` unless one is already there.
/// A hard link, unlike a rename, never replaces an existing file.
fn create_once(path: &Path, contents: &str) -> anyhow::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4()));
    fs::write(&tmp, contents).with_context(|| format!("writing {}", tmp.display()))?;
    let linked = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match linked {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        linked => linked.with_context(|| format!("linking {} into place", tmp.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hosting-gpu-agent-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn host_id_is_created_once_and_kept() {
        let dir = temp_dir("host-id");
        let first = StateDir::new(dir.clone()).unwrap().host_id().unwrap();
        let second = StateDir::new(dir.clone()).unwrap().host_id().unwrap();
        assert_eq!(first, second);
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            1,
            "no temp file left behind"
        );
    }

    #[test]
    fn pause_and_resume_are_idempotent() {
        let state = StateDir::new(temp_dir("pause")).unwrap();
        assert!(!state.is_paused());
        state.set_paused(true).unwrap();
        state.set_paused(true).unwrap();
        assert!(state.is_paused());
        state.set_paused(false).unwrap();
        state.set_paused(false).unwrap();
        assert!(!state.is_paused());
    }

    #[test]
    fn saved_engines_survive_a_new_state_dir_handle() {
        let dir = temp_dir("engines");
        let state = StateDir::new(dir.clone()).unwrap();
        assert_eq!(state.saved_engines().unwrap(), []);
        let engines = vec![SavedEngine {
            engine: Engine::Unity,
            path: r"D:\Unity\6000.0.1f1\Editor\Unity.exe".into(),
            version: Some("6000.0.1f2".into()),
        }];
        state.save_engines(&engines).unwrap();

        let reopened = StateDir::new(dir.clone()).unwrap();
        assert_eq!(reopened.saved_engines().unwrap(), engines);
        assert_eq!(
            state_files(&dir),
            ["engines.json"],
            "no temp file left behind"
        );

        fs::write(
            dir.join("engines.json"),
            r#"[{"engine":"unity","path":"/opt/unity/Editor/Unity"}]"#,
        )
        .unwrap();
        assert_eq!(reopened.saved_engines().unwrap()[0].version, None);

        fs::write(dir.join("engines.json"), "not json").unwrap();
        assert!(reopened.saved_engines().is_err());
    }

    #[test]
    fn agents_starting_together_on_an_empty_dir_agree_on_one_id() {
        for round in 0..20 {
            let dir = temp_dir(&format!("race-{round}"));
            let barrier = std::sync::Barrier::new(8);
            let ids: Vec<HostId> = std::thread::scope(|scope| {
                let agents: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            let state = StateDir::new(dir.clone()).unwrap();
                            barrier.wait();
                            state.host_id().unwrap()
                        })
                    })
                    .collect();
                agents.into_iter().map(|a| a.join().unwrap()).collect()
            });

            assert!(ids.iter().all(|id| *id == ids[0]), "round {round}: {ids:?}");
            assert_eq!(state_files(&dir), ["host_id"], "no temp file left behind");
        }
    }

    #[test]
    fn pause_reports_a_missing_state_dir_and_resume_does_not_care() {
        let dir = temp_dir("pause-missing");
        let state = StateDir::new(dir.clone()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert!(state.set_paused(true).is_err());
        assert!(state.set_paused(false).is_ok());
    }

    #[test]
    fn owner_logins_become_one_safe_path_component() {
        assert_eq!(sanitize_owner("alice@github"), "alice_github");
        assert_eq!(sanitize_owner("bob.smith-2_x"), "bob.smith-2_x");
        assert_eq!(sanitize_owner("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(sanitize_owner("a b/c\\d\0"), "a_b_c_d_");
        assert_eq!(sanitize_owner("zoë"), "zo_");
        assert_eq!(sanitize_owner(""), "_unknown");
        assert_eq!(sanitize_owner("."), "_unknown");
        assert_eq!(sanitize_owner(".."), "_unknown");

        let state = StateDir::new(temp_dir("workspace")).unwrap();
        let dir = state.workspace_dir("../alice@github");
        assert_eq!(dir, state.0.join("workspaces").join(".._alice_github"));
    }

    fn state_files(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}
