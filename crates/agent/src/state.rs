//! Files the agent keeps between runs: its `host_id` and the `paused` flag.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::Context;
use protocol::{HostId, TaskId};
use uuid::Uuid;

#[derive(Clone)]
pub struct StateDir(PathBuf);

impl StateDir {
    pub fn new(dir: PathBuf) -> anyhow::Result<Self> {
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(StateDir(dir))
    }

    pub fn default_path() -> anyhow::Result<PathBuf> {
        let home = std::env::var_os("HOME").context("HOME is not set; pass --state-dir")?;
        Ok(PathBuf::from(home).join(".local/state/hosting-gpu-agent"))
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

    fn state_files(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}
