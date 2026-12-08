//! Replacing a program's own binary with a build downloaded from the
//! coordinator. The download is checked against the SHA-256 the coordinator
//! lists, and the binary it replaces is kept beside it until the caller knows
//! the new one works.

use std::{
    ffi::OsStr,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// The Rust target triple this binary was built for, as the coordinator names builds.
pub const TARGET: &str = env!("SELFUPDATE_TARGET");

/// Lowercase hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hex::encode(digest.finalize()));
        }
        digest.update(&buf[..n]);
    }
}

/// How the OS treats the file of a running program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Unix: a file can be renamed over the running binary.
    Unix,
    /// Windows: a running .exe can be renamed but not replaced or deleted.
    Windows,
}

impl Platform {
    pub const CURRENT: Platform = if cfg!(windows) {
        Platform::Windows
    } else {
        Platform::Unix
    };
}

/// An installed binary and the files an update keeps beside it:
/// `<exe>.new` while downloading, `<exe>.old` for the binary it replaced,
/// and on Windows `<exe>.bad` for a rolled-back binary that may still be running.
#[derive(Debug, Clone)]
pub struct Install {
    exe: PathBuf,
    platform: Platform,
}

impl Install {
    pub fn new(exe: PathBuf, platform: Platform) -> Self {
        Install { exe, platform }
    }

    /// The running program. Read this before any swap: on Linux the path of a
    /// replaced binary gains a ` (deleted)` suffix.
    pub fn current() -> io::Result<Self> {
        Ok(Install::new(std::env::current_exe()?, Platform::CURRENT))
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    fn sibling(&self, suffix: &str) -> PathBuf {
        let mut name = self.exe.file_name().unwrap_or(OsStr::new("")).to_owned();
        name.push(suffix);
        self.exe.with_file_name(name)
    }

    /// Where a download waits until it is verified and swapped in.
    pub fn staged(&self) -> PathBuf {
        self.sibling(".new")
    }

    /// The binary the last swap replaced.
    pub fn previous(&self) -> PathBuf {
        self.sibling(".old")
    }

    fn discarded(&self) -> PathBuf {
        self.sibling(".bad")
    }

    /// A binary in a cargo target directory, which a developer rebuilds
    /// rather than updates; cargo would not relink a binary replaced there.
    pub fn is_cargo_build(&self) -> bool {
        self.exe
            .ancestors()
            .any(|dir| dir.join("CACHEDIR.TAG").is_file())
    }

    pub fn has_previous(&self) -> bool {
        self.previous().is_file()
    }

    /// Downloads `url` and puts it at `staged()` only if its SHA-256 is
    /// `sha256`. Each process downloads to a file of its own, so `staged()`
    /// always holds a whole, verified binary even when several update at once.
    pub async fn download(
        &self,
        client: &reqwest::Client,
        url: &str,
        sha256: &str,
    ) -> anyhow::Result<()> {
        let part = self.sibling(&format!(".{}.part", std::process::id()));
        let mut result = download_to(client, url, &part, sha256).await;
        if result.is_ok() {
            result = tokio::fs::rename(&part, self.staged())
                .await
                .context("moving the download into place");
        }
        if result.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        result
    }

    /// Puts the staged binary at `exe()` and keeps the replaced one at
    /// `previous()`. On error the installed binary is unchanged.
    pub fn swap(&self) -> io::Result<()> {
        let (exe, staged, previous) = (&self.exe, self.staged(), self.previous());
        match self.platform {
            Platform::Unix => {
                // Copy, so a binary is at `exe` at every instant.
                std::fs::copy(exe, &previous)?;
                std::fs::rename(&staged, exe)
            }
            Platform::Windows => {
                remove_if_present(&previous)?;
                std::fs::rename(exe, &previous)?;
                std::fs::rename(&staged, exe).inspect_err(|_| {
                    let _ = std::fs::rename(&previous, exe);
                })
            }
        }
    }

    /// Puts the binary from before the last swap back at `exe()`.
    pub fn restore(&self) -> io::Result<()> {
        let (exe, previous) = (&self.exe, self.previous());
        if !previous.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no previous binary at {}", previous.display()),
            ));
        }
        match self.platform {
            Platform::Unix => std::fs::rename(&previous, exe),
            Platform::Windows => {
                // The binary being rolled back may be the one running.
                let discarded = self.discarded();
                remove_if_present(&discarded)?;
                std::fs::rename(exe, &discarded)?;
                std::fs::rename(&previous, exe).inspect_err(|_| {
                    let _ = std::fs::rename(&discarded, exe);
                })
            }
        }
    }

    /// Removes what earlier updates left beside the binary, including
    /// downloads a process stopped in the middle of. A file Windows still
    /// holds open stays until the next call.
    pub fn clean(&self) {
        for path in [self.staged(), self.previous(), self.discarded()] {
            let _ = std::fs::remove_file(path);
        }
        let (Some(dir), Some(name)) = (self.exe.parent(), self.exe.file_name()) else {
            return;
        };
        let prefix = format!("{}.", name.to_string_lossy());
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            if file.starts_with(&prefix) && file.ends_with(".part") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Removes the download and any rolled-back binary, keeping `previous()`.
    pub fn clean_leftovers(&self) {
        for path in [self.staged(), self.discarded()] {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

async fn download_to(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    sha256: &str,
) -> anyhow::Result<()> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("downloading {url}"))?;
    let mut file = tokio::fs::File::create(path)
        .await
        .with_context(|| format!("creating {}", path.display()))?;
    let mut digest = Sha256::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .with_context(|| format!("downloading {url}"))?
    {
        digest.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.sync_all().await?;
    drop(file);
    let actual = hex::encode(digest.finalize());
    if actual != sha256 {
        bail!("{url} has SHA-256 {actual}, expected {sha256}; the build may have just changed");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).await?;
    }
    Ok(())
}

/// Runs `program` with `args` and fails unless it exits 0 within `limit`.
/// Its output is discarded unless it fails.
pub async fn check_runs<I, S>(program: &Path, args: I, limit: Duration) -> anyhow::Result<()>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut attempts = 0;
    let child = loop {
        match command.spawn() {
            // A process forked elsewhere in this program while the download
            // was open for writing holds it until that process execs.
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy && attempts < 20 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            spawned => break spawned.with_context(|| format!("starting {}", program.display()))?,
        }
    };
    let output = tokio::time::timeout(limit, child.wait_with_output())
        .await
        .with_context(|| format!("{} did not finish within {limit:?}", program.display()))??;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<_> = stderr.lines().rev().take(5).collect();
        let tail: Vec<_> = tail.into_iter().rev().collect();
        bail!(
            "{} exited with {}: {}",
            program.display(),
            output.status,
            tail.join(" | ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(dir: &Path, platform: Platform) -> Install {
        let exe = dir.join("hosting-gpu-agent");
        std::fs::write(&exe, b"v1").unwrap();
        Install::new(exe, platform)
    }

    fn read(path: impl AsRef<Path>) -> Vec<u8> {
        std::fs::read(path).unwrap()
    }

    #[test]
    fn swap_then_restore_returns_the_original_binary_on_both_platforms() {
        for platform in [Platform::Unix, Platform::Windows] {
            let dir = tempfile::tempdir().unwrap();
            let install = install(dir.path(), platform);
            std::fs::write(install.staged(), b"v2").unwrap();

            install.swap().unwrap();
            assert_eq!(read(install.exe()), b"v2", "{platform:?}");
            assert_eq!(read(install.previous()), b"v1", "{platform:?}");
            assert!(!install.staged().exists(), "{platform:?}");

            install.restore().unwrap();
            assert_eq!(read(install.exe()), b"v1", "{platform:?}");
            assert!(!install.has_previous(), "{platform:?}");

            std::fs::write(dir.path().join("hosting-gpu-agent.4242.part"), b"half").unwrap();
            std::fs::write(dir.path().join("other.part"), b"not ours").unwrap();
            install.clean();
            std::fs::remove_file(dir.path().join("other.part")).unwrap();
            let left: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(left, ["hosting-gpu-agent"], "{platform:?}");
        }
    }

    #[test]
    fn a_failed_swap_leaves_the_installed_binary_in_place() {
        for platform in [Platform::Unix, Platform::Windows] {
            let dir = tempfile::tempdir().unwrap();
            let install = install(dir.path(), platform);
            // Nothing staged, so the second step fails.
            assert!(install.swap().is_err(), "{platform:?}");
            assert_eq!(read(install.exe()), b"v1", "{platform:?}");
        }
    }

    #[test]
    fn restore_without_a_previous_binary_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let install = install(dir.path(), Platform::Windows);
        let err = install.restore().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(read(install.exe()), b"v1");
    }

    #[test]
    fn a_second_swap_replaces_the_kept_previous_binary() {
        for platform in [Platform::Unix, Platform::Windows] {
            let dir = tempfile::tempdir().unwrap();
            let install = install(dir.path(), platform);
            std::fs::write(install.staged(), b"v2").unwrap();
            install.swap().unwrap();
            std::fs::write(install.staged(), b"v3").unwrap();
            install.swap().unwrap();
            assert_eq!(read(install.exe()), b"v3", "{platform:?}");
            assert_eq!(read(install.previous()), b"v2", "{platform:?}");
        }
    }

    #[test]
    fn windows_sibling_names_keep_the_exe_extension_in_front() {
        let install = Install::new(
            PathBuf::from("C:/x/hosting-gpu-agent.exe"),
            Platform::Windows,
        );
        assert_eq!(
            install.previous(),
            PathBuf::from("C:/x/hosting-gpu-agent.exe.old")
        );
    }

    async fn serve(body: &'static [u8]) -> String {
        let app =
            axum::Router::new().route("/bin", axum::routing::get(move || async move { body }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}/bin")
    }

    #[tokio::test]
    async fn download_keeps_only_a_binary_with_the_listed_hash() {
        let url = serve(b"new build").await;
        let dir = tempfile::tempdir().unwrap();
        let install = install(dir.path(), Platform::CURRENT);
        let client = reqwest::Client::new();
        let good = hex::encode(Sha256::digest(b"new build"));

        let err = install
            .download(&client, &url, &"0".repeat(64))
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("expected 000"), "{err:#}");
        assert!(!install.staged().exists());

        install.download(&client, &url, &good).await.unwrap();
        assert_eq!(read(install.staged()), b"new build");
        assert_eq!(sha256_file(&install.staged()).unwrap(), good);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(install.staged())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn check_runs_reports_failure_and_timeout() {
        let sh = Path::new("/bin/sh");
        check_runs(sh, ["-c", "exit 0"], Duration::from_secs(5))
            .await
            .unwrap();
        let failed = check_runs(
            sh,
            ["-c", "echo broken >&2; exit 3"],
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(format!("{failed:#}").contains("broken"), "{failed:#}");
        let slow = check_runs(sh, ["-c", "sleep 5"], Duration::from_millis(200)).await;
        assert!(format!("{:#}", slow.unwrap_err()).contains("did not finish"));
    }
}
