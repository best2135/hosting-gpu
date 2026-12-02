//! Files the agent keeps between runs: its `host_id` and the `paused` flag.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::Context;
use protocol::HostId;
use uuid::Uuid;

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

    /// The id stored in `host_id`, created on first use.
    pub fn host_id(&self) -> anyhow::Result<HostId> {
        let path = self.0.join("host_id");
        match fs::read_to_string(&path) {
            Ok(text) => {
                let id = text
                    .trim()
                    .parse()
                    .with_context(|| format!("{} does not hold a UUID", path.display()))?;
                Ok(HostId(id))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let id = Uuid::new_v4();
                write_atomically(&path, &format!("{id}\n"))?;
                Ok(HostId(id))
            }
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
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
            fs::remove_file(&path)
        };
        match result {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other.with_context(|| format!("updating {}", path.display())),
        }
    }
}

fn write_atomically(path: &Path, contents: &str) -> anyhow::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, contents).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("renaming {} into place", tmp.display()))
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
}
