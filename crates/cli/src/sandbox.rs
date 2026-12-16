//! Sandboxes from the CLI side: the coordinator calls, the tar archives that
//! carry files in and out, and the MCP tools that wrap them.

use std::{
    io::Read,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, bail};
use protocol::{BlobHash, OpenSandbox, Sandbox, SandboxId, SandboxList, SandboxOp, SandboxReply};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::client::CoordinatorClient;

const DEFAULT_READ_BYTES: usize = 100 * 1024;

impl CoordinatorClient {
    pub async fn list_sandboxes(&self) -> anyhow::Result<SandboxList> {
        let resp = self
            .http()
            .get(format!("{}/api/sandboxes", self.base_url()))
            .send()
            .await
            .context("requesting /api/sandboxes")?;
        self.ensure_ok(resp, "GET /api/sandboxes")
            .await?
            .json()
            .await
            .context("decoding sandboxes")
    }

    pub async fn open_sandbox(&self, request: &OpenSandbox) -> anyhow::Result<Sandbox> {
        let resp = self
            .http()
            .post(format!("{}/api/sandboxes", self.base_url()))
            .json(request)
            .send()
            .await
            .context("opening sandbox")?;
        self.ensure_ok(resp, "opening sandbox")
            .await?
            .json()
            .await
            .context("decoding Sandbox")
    }

    pub async fn close_sandbox(&self, id: SandboxId) -> anyhow::Result<Value> {
        let resp = self
            .http()
            .delete(format!("{}/api/sandboxes/{}", self.base_url(), id.0))
            .send()
            .await
            .context("closing sandbox")?;
        self.ensure_ok(resp, "closing sandbox")
            .await?
            .json()
            .await
            .context("decoding close result")
    }

    pub async fn sandbox_op(&self, id: SandboxId, op: &SandboxOp) -> anyhow::Result<SandboxReply> {
        let resp = self
            .http()
            .post(format!("{}/api/sandboxes/{}/op", self.base_url(), id.0))
            .json(op)
            .send()
            .await
            .context("sending sandbox op")?;
        self.ensure_ok(resp, "sandbox op")
            .await?
            .json()
            .await
            .context("decoding sandbox reply")
    }

    /// Uploads `tar` as a blob and extracts it into `dest_dir` in the sandbox.
    async fn send_tar(&self, id: SandboxId, tar: &Path, dest_dir: &str) -> anyhow::Result<()> {
        let inputs = self
            .upload_mapped_inputs(&[(tar.to_path_buf(), "upload.tar".into())])
            .await?;
        let blob = inputs.into_iter().next().context("uploaded tar")?.hash;
        match self
            .sandbox_op(
                id,
                &SandboxOp::Upload {
                    blob,
                    dest_dir: dest_dir.to_owned(),
                },
            )
            .await?
        {
            SandboxReply::Uploaded => Ok(()),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// A tar of `path` in the sandbox.
    async fn fetch_tar(&self, id: SandboxId, path: &str) -> anyhow::Result<Vec<u8>> {
        let blob = match self
            .sandbox_op(id, &SandboxOp::Download { path: path.into() })
            .await?
        {
            SandboxReply::Downloaded { blob, .. } => blob,
            other => bail!("unexpected reply {other:?}"),
        };
        self.blob(&blob).await
    }

    async fn blob(&self, hash: &BlobHash) -> anyhow::Result<Vec<u8>> {
        let resp = self
            .http()
            .get(format!("{}/api/blobs/{}", self.base_url(), hash.0))
            .send()
            .await
            .context("downloading blob")?;
        Ok(self
            .ensure_ok(resp, "GET /api/blobs/{hash}")
            .await?
            .bytes()
            .await
            .context("reading blob")?
            .to_vec())
    }
}

/// A temporary file removed when dropped.
struct TempTar(PathBuf);

impl TempTar {
    fn new() -> Self {
        TempTar(std::env::temp_dir().join(format!("hosting-gpu-{}.tar", Uuid::new_v4())))
    }
}

impl Drop for TempTar {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A tar holding `local` (a file or a folder) under its own name.
fn pack(local: &Path, tar: &Path) -> anyhow::Result<()> {
    let name = local
        .file_name()
        .with_context(|| format!("{} has no file name", local.display()))?;
    let file = std::fs::File::create(tar).with_context(|| format!("creating {}", tar.display()))?;
    let mut builder = tar::Builder::new(file);
    builder.follow_symlinks(false);
    let meta = std::fs::metadata(local).with_context(|| format!("reading {}", local.display()))?;
    if meta.is_dir() {
        builder.append_dir_all(name, local)?;
    } else {
        builder.append_path_with_name(local, name)?;
    }
    builder.into_inner()?;
    Ok(())
}

fn pack_bytes(name: &str, content: &[u8], tar: &Path) -> anyhow::Result<()> {
    let file = std::fs::File::create(tar).with_context(|| format!("creating {}", tar.display()))?;
    let mut builder = tar::Builder::new(file);
    let mut header = tar::Header::new_gnu();
    header.set_size(content.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder.append_data(&mut header, name, content)?;
    builder.into_inner()?;
    Ok(())
}

/// Extracts regular files and folders into `dest`. Links are skipped, so an
/// archive from a sandbox cannot point a later file outside `dest`.
fn unpack(tar: &[u8], dest: &Path) -> anyhow::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
    let mut archive = tar::Archive::new(tar);
    let mut written = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            continue;
        }
        let path = entry.path()?.into_owned();
        if entry.unpack_in(dest)? && kind.is_file() {
            written.push(dest.join(path));
        }
    }
    Ok(written)
}

/// The first regular file in a tar, cut to `max` bytes.
fn first_file(tar: &[u8], max: usize) -> anyhow::Result<(String, u64, bool)> {
    let mut archive = tar::Archive::new(tar);
    for entry in archive.entries()? {
        let entry = entry?;
        if entry.header().entry_type().is_file() {
            let size = entry.header().size()?;
            let mut bytes = Vec::new();
            entry.take(max as u64).read_to_end(&mut bytes)?;
            let cut = (bytes.len() as u64) < size;
            return Ok((String::from_utf8_lossy(&bytes).into_owned(), size, cut));
        }
    }
    bail!("not a regular file; use sandbox_download for folders")
}

fn split_path(path: &str) -> anyhow::Result<(&str, &str)> {
    let path = path.trim_end_matches('/');
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    if name.is_empty() || name == "." || name == ".." {
        bail!("path must name a file");
    }
    let dir = if dir.is_empty() && path.starts_with('/') {
        "/"
    } else if dir.is_empty() {
        "."
    } else {
        dir
    };
    Ok((dir, name))
}

fn parse_id(raw: &str) -> anyhow::Result<SandboxId> {
    Ok(SandboxId(
        Uuid::from_str(raw.trim()).with_context(|| format!("invalid sandbox_id {raw:?}"))?,
    ))
}

#[derive(Deserialize)]
struct Target {
    sandbox_id: String,
}

/// Runs a sandbox MCP tool, or `None` when `name` is not one.
pub async fn call_tool(
    client: &CoordinatorClient,
    name: &str,
    args: Value,
    resolve_host: impl AsyncFnOnce(&str) -> anyhow::Result<protocol::HostId>,
) -> Option<anyhow::Result<Value>> {
    let result = match name {
        "open_sandbox" => open(client, args, resolve_host).await,
        "list_sandboxes" => list(client).await,
        "close_sandbox" => close(client, args).await,
        "sandbox_exec" => exec(client, args).await,
        "sandbox_job_output" => job_output(client, args).await,
        "sandbox_read_file" => read_file(client, args).await,
        "sandbox_write_file" => write_file(client, args).await,
        "sandbox_upload" => upload(client, args).await,
        "sandbox_download" => download(client, args).await,
        _ => return None,
    };
    Some(result)
}

async fn open(
    client: &CoordinatorClient,
    args: Value,
    resolve_host: impl AsyncFnOnce(&str) -> anyhow::Result<protocol::HostId>,
) -> anyhow::Result<Value> {
    #[derive(Deserialize)]
    struct Args {
        host: String,
        name: Option<String>,
        image: Option<String>,
        #[serde(default)]
        gpu: bool,
        memory_gb: Option<f64>,
        cpus: Option<u32>,
    }
    let a: Args = serde_json::from_value(args)?;
    let request = OpenSandbox {
        host: resolve_host(&a.host).await?,
        name: a.name,
        image: a.image,
        use_gpu: a.gpu,
        memory_gb: a.memory_gb,
        cpus: a.cpus,
    };
    let sandbox = client.open_sandbox(&request).await?;
    Ok(json!({ "sandbox_id": sandbox.id, "sandbox": sandbox, "workdir": "/workspace" }))
}

async fn list(client: &CoordinatorClient) -> anyhow::Result<Value> {
    let list = client.list_sandboxes().await?;
    Ok(json!({
        "count": list.sandboxes.len(),
        "sandboxes": list.sandboxes,
        "disabled_hosts": list.disabled_hosts,
    }))
}

async fn close(client: &CoordinatorClient, args: Value) -> anyhow::Result<Value> {
    let a: Target = serde_json::from_value(args)?;
    let id = parse_id(&a.sandbox_id)?;
    let mut result = client.close_sandbox(id).await?;
    result["sandbox_id"] = json!(id);
    Ok(result)
}

async fn exec(client: &CoordinatorClient, args: Value) -> anyhow::Result<Value> {
    #[derive(Deserialize)]
    struct Args {
        sandbox_id: String,
        command: String,
        timeout_secs: Option<u32>,
        workdir: Option<String>,
        #[serde(default)]
        background: bool,
    }
    let a: Args = serde_json::from_value(args)?;
    let op = SandboxOp::Exec {
        command: a.command,
        workdir: a.workdir,
        timeout_secs: a.timeout_secs,
        background: a.background,
    };
    match client.sandbox_op(parse_id(&a.sandbox_id)?, &op).await? {
        SandboxReply::Exec(output) => Ok(serde_json::to_value(output)?),
        SandboxReply::Started { job_id } => Ok(json!({
            "job_id": job_id,
            "note": "Running in the background. Read its exit code and output with sandbox_job_output.",
        })),
        other => bail!("unexpected reply {other:?}"),
    }
}

async fn job_output(client: &CoordinatorClient, args: Value) -> anyhow::Result<Value> {
    #[derive(Deserialize)]
    struct Args {
        sandbox_id: String,
        job_id: String,
        tail_bytes: Option<u32>,
    }
    let a: Args = serde_json::from_value(args)?;
    let op = SandboxOp::JobOutput {
        job_id: a.job_id,
        tail_bytes: a.tail_bytes,
    };
    match client.sandbox_op(parse_id(&a.sandbox_id)?, &op).await? {
        SandboxReply::Job(job) => Ok(json!({
            "running": job.exit_code.is_none(),
            "exit_code": job.exit_code,
            "output": job.output,
            "output_bytes": job.output_bytes,
            "truncated": job.truncated,
        })),
        other => bail!("unexpected reply {other:?}"),
    }
}

async fn read_file(client: &CoordinatorClient, args: Value) -> anyhow::Result<Value> {
    #[derive(Deserialize)]
    struct Args {
        sandbox_id: String,
        path: String,
        max_bytes: Option<usize>,
    }
    let a: Args = serde_json::from_value(args)?;
    let tar = client.fetch_tar(parse_id(&a.sandbox_id)?, &a.path).await?;
    let (content, size, cut) = first_file(&tar, a.max_bytes.unwrap_or(DEFAULT_READ_BYTES))?;
    Ok(json!({
        "path": a.path,
        "size_bytes": size,
        "content": content,
        "truncated": cut.then(|| format!("showing the first {} bytes; use sandbox_download for the whole file", content.len())),
    }))
}

async fn write_file(client: &CoordinatorClient, args: Value) -> anyhow::Result<Value> {
    #[derive(Deserialize)]
    struct Args {
        sandbox_id: String,
        path: String,
        content: String,
    }
    let a: Args = serde_json::from_value(args)?;
    let (dir, name) = split_path(&a.path)?;
    let tar = TempTar::new();
    pack_bytes(name, a.content.as_bytes(), &tar.0)?;
    client
        .send_tar(parse_id(&a.sandbox_id)?, &tar.0, dir)
        .await?;
    Ok(json!({ "path": a.path, "size_bytes": a.content.len() }))
}

async fn upload(client: &CoordinatorClient, args: Value) -> anyhow::Result<Value> {
    #[derive(Deserialize)]
    struct Args {
        sandbox_id: String,
        local_path: PathBuf,
        dest_dir: String,
    }
    let a: Args = serde_json::from_value(args)?;
    let tar = TempTar::new();
    pack(&a.local_path, &tar.0)?;
    let size = std::fs::metadata(&tar.0)?.len();
    client
        .send_tar(parse_id(&a.sandbox_id)?, &tar.0, &a.dest_dir)
        .await?;
    let name = a
        .local_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    Ok(json!({
        "uploaded": a.local_path,
        "to": format!("{}/{}", a.dest_dir.trim_end_matches('/'), name.unwrap_or_default()),
        "archive_bytes": size,
    }))
}

async fn download(client: &CoordinatorClient, args: Value) -> anyhow::Result<Value> {
    #[derive(Deserialize)]
    struct Args {
        sandbox_id: String,
        path: String,
        local_dir: PathBuf,
    }
    let a: Args = serde_json::from_value(args)?;
    let tar = client.fetch_tar(parse_id(&a.sandbox_id)?, &a.path).await?;
    let files = unpack(&tar, &a.local_dir)?;
    Ok(json!({
        "local_dir": a.local_dir,
        "count": files.len(),
        "files": files.iter().take(200).collect::<Vec<_>>(),
    }))
}

pub fn tool_definitions() -> Vec<Value> {
    let id = json!({ "type": "string", "description": "From open_sandbox or list_sandboxes." });
    vec![
        json!({
            "name": "open_sandbox",
            "description": "Open your own isolated Docker sandbox on another member's host, to work directly on their machine. It is a long-lived Linux container (default image ubuntu:24.04, root inside, internet access, `/workspace` volume) with its own memory and CPU limits, no access to the host's files, LAN or tailnet, and a GPU only with `gpu: true`. Only you and the host's owner can use or close it. It lives until close_sandbox, or until nobody uses it for the coordinator's idle limit (24 h by default). Open several to work in parallel. For games, see the hosting-gpu skill's sandbox games recipe.",
            "inputSchema": {
                "type": "object",
                "required": ["host"],
                "properties": {
                    "host": { "type": "string", "description": "Host id or hostname from list_hosts. The host needs Docker." },
                    "name": { "type": "string" },
                    "image": { "type": "string", "description": "Docker image. Default ubuntu:24.04." },
                    "gpu": { "type": "boolean", "default": false, "description": "Pass the host's NVIDIA GPUs through (needs `docker_gpu`)." },
                    "memory_gb": { "type": "number", "description": "Memory limit, default 8. Refused when the host has less free." },
                    "cpus": { "type": "integer", "description": "CPU limit, default 4." }
                }
            }
        }),
        json!({
            "name": "list_sandboxes",
            "description": "List your sandboxes and those on hosts you own, with their host, image, limits, and when each expires unless used.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "close_sandbox",
            "description": "Close a sandbox: deletes its container and its /workspace volume. Download anything you need first.",
            "inputSchema": { "type": "object", "required": ["sandbox_id"], "properties": { "sandbox_id": id } }
        }),
        json!({
            "name": "sandbox_exec",
            "description": "Run `sh -c command` in a sandbox (working directory /workspace) and return exit_code, stdout and stderr, each capped to its last 96 KiB with a `truncated` note. Foreground commands are killed after timeout_secs (default 600, max 3600). For longer work pass background: true and poll sandbox_job_output.",
            "inputSchema": {
                "type": "object",
                "required": ["sandbox_id", "command"],
                "properties": {
                    "sandbox_id": id,
                    "command": { "type": "string" },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600 },
                    "workdir": { "type": "string", "description": "Absolute, or relative to /workspace." },
                    "background": { "type": "boolean", "default": false }
                }
            }
        }),
        json!({
            "name": "sandbox_job_output",
            "description": "Whether a background sandbox_exec finished (`running`, `exit_code`) and the end of its merged stdout/stderr.",
            "inputSchema": {
                "type": "object",
                "required": ["sandbox_id", "job_id"],
                "properties": {
                    "sandbox_id": id,
                    "job_id": { "type": "string" },
                    "tail_bytes": { "type": "integer", "description": "Default 65536." }
                }
            }
        }),
        json!({
            "name": "sandbox_read_file",
            "description": "Read a text file from a sandbox (first 100 KiB by default).",
            "inputSchema": {
                "type": "object",
                "required": ["sandbox_id", "path"],
                "properties": {
                    "sandbox_id": id,
                    "path": { "type": "string", "description": "Absolute, or relative to /workspace." },
                    "max_bytes": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "sandbox_write_file",
            "description": "Write text to a file in a sandbox, making its folder if needed and replacing the file.",
            "inputSchema": {
                "type": "object",
                "required": ["sandbox_id", "path", "content"],
                "properties": {
                    "sandbox_id": id,
                    "path": { "type": "string", "description": "Absolute, or relative to /workspace." },
                    "content": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "sandbox_upload",
            "description": "Copy a local file or folder into a sandbox folder; it lands as dest_dir/<its name>.",
            "inputSchema": {
                "type": "object",
                "required": ["sandbox_id", "local_path", "dest_dir"],
                "properties": {
                    "sandbox_id": id,
                    "local_path": { "type": "string" },
                    "dest_dir": { "type": "string", "description": "Absolute, or relative to /workspace. Made if missing." }
                }
            }
        }),
        json!({
            "name": "sandbox_download",
            "description": "Copy a file or folder out of a sandbox into a local folder (up to 8 GiB). Links are skipped.",
            "inputSchema": {
                "type": "object",
                "required": ["sandbox_id", "path", "local_dir"],
                "properties": {
                    "sandbox_id": id,
                    "path": { "type": "string", "description": "Absolute, or relative to /workspace." },
                    "local_dir": { "type": "string" }
                }
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_files_split_into_folder_and_name() {
        assert_eq!(
            split_path("/workspace/a/b.txt").unwrap(),
            ("/workspace/a", "b.txt")
        );
        assert_eq!(split_path("notes.md").unwrap(), (".", "notes.md"));
        assert_eq!(split_path("/x").unwrap(), ("/", "x"));
        assert!(split_path("/a/..").is_err());
    }

    #[test]
    fn archives_round_trip_and_links_never_land_outside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("game");
        std::fs::create_dir_all(src.join("Data")).unwrap();
        std::fs::write(src.join("Data/level.bin"), b"level").unwrap();
        std::fs::write(src.join("Game.exe"), b"MZ").unwrap();
        let tar = dir.path().join("a.tar");
        pack(&src, &tar).unwrap();
        let out = dir.path().join("out");
        let files = unpack(&std::fs::read(&tar).unwrap(), &out).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(
            std::fs::read(out.join("game/Data/level.bin")).unwrap(),
            b"level"
        );

        let mut builder = tar::Builder::new(Vec::new());
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        builder.append_link(&mut link, "escape", "/etc").unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "escape/owned", &b"x"[..])
            .unwrap();
        let evil = builder.into_inner().unwrap();
        let out = dir.path().join("evil");
        unpack(&evil, &out).unwrap();
        let escape = std::fs::symlink_metadata(out.join("escape")).unwrap();
        assert!(!escape.file_type().is_symlink(), "the link was skipped");
        assert!(out.join("escape/owned").is_file(), "the file stayed inside");

        let one = dir.path().join("one.tar");
        pack_bytes("hello.txt", b"hello world", &one).unwrap();
        let (text, size, cut) = first_file(&std::fs::read(&one).unwrap(), 5).unwrap();
        assert_eq!((text.as_str(), size, cut), ("hello", 11, true));
    }
}
