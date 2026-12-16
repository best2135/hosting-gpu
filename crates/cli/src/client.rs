//! HTTP client, input blob upload, and output artifact download for the `hosting-gpu` coordinator.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, bail};
use protocol::{
    AgentBuild, AgentInbox, BlobHash, BlobList, ChatMessage, CreateJob, CreateService, EnvVar,
    HostId, HostWithRecent, InputFile, Job, JobDetail, JobId, JobSpec, JobStatus, Me, Service,
    ServiceId, SessionRuntime, TaskId,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

pub const DEFAULT_COORDINATOR_URL: &str = "http://127.0.0.1:7420";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HASH_BUF_BYTES: usize = 64 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Default container image and port when `runtime` is not `Custom`.
pub fn session_defaults(
    runtime: SessionRuntime,
    image: Option<&str>,
    port: Option<u16>,
) -> anyhow::Result<(String, u16)> {
    let default_pair = match runtime {
        SessionRuntime::Jupyter => (
            Some("quay.io/jupyter/pytorch-notebook:cuda12-latest"),
            Some(8888),
        ),
        SessionRuntime::ComfyUi => (Some("comfyanonymous/comfyui:latest"), Some(8188)),
        SessionRuntime::Vllm => (Some("vllm/vllm-openai:latest"), Some(8000)),
        SessionRuntime::Custom => (None, None),
    };
    let resolved_image = image
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(default_pair.0)
        .map(ToOwned::to_owned)
        .context("`image` is required for custom interactive sessions")?;
    let resolved_port = port
        .or(default_pair.1)
        .context("`port` is required for custom interactive sessions")?;
    if resolved_port == 0 {
        bail!("session `port` must be between 1 and 65535");
    }
    Ok((resolved_image, resolved_port))
}

/// Resolves coordinator base URL in precedence order:
/// explicit argument > `HOSTING_GPU_URL` > `~/.config/hosting-gpu/coordinator-url` > loopback default.
pub fn resolve_coordinator_url(explicit: Option<&str>) -> String {
    let env_url = std::env::var("HOSTING_GPU_URL").ok();
    // Windows sets USERPROFILE, where the PowerShell installer saves the config, and shells
    // such as Git Bash add a HOME that can point somewhere else.
    let home_dirs: Vec<PathBuf> = ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect();
    resolve_coordinator_url_with(explicit, env_url.as_deref(), &home_dirs)
}

pub(crate) fn resolve_coordinator_url_with(
    explicit: Option<&str>,
    env_url: Option<&str>,
    home_dirs: &[PathBuf],
) -> String {
    if let Some(url) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return url.trim_end_matches('/').to_string();
    }
    if let Some(url) = env_url.map(str::trim).filter(|s| !s.is_empty()) {
        return url.trim_end_matches('/').to_string();
    }
    for home in home_dirs {
        let cfg = home.join(".config/hosting-gpu/coordinator-url");
        if let Ok(contents) = std::fs::read_to_string(cfg)
            && let Some(line) = contents.lines().map(str::trim).find(|s| !s.is_empty())
        {
            return line.trim_end_matches('/').to_string();
        }
    }
    DEFAULT_COORDINATOR_URL.to_string()
}

/// Parses `KEY=VALUE` into `EnvVar`, rejecting empty keys or embedded NULs.
pub fn parse_env_var(raw: &str) -> anyhow::Result<EnvVar> {
    let (key, value) = raw
        .split_once('=')
        .with_context(|| format!("expected KEY=VALUE, got {raw:?}"))?;
    let key = key.trim();
    if key.is_empty() || key.contains('\0') || value.contains('\0') {
        bail!("invalid environment variable entry {raw:?}");
    }
    Ok(EnvVar {
        key: key.to_string(),
        value: value.to_string(),
    })
}

/// Converts optional GiB value into integer bytes (`0` when omitted).
pub fn vram_gb_to_bytes(gb: Option<f64>) -> anyhow::Result<u64> {
    let Some(gb) = gb else {
        return Ok(0);
    };
    if !gb.is_finite() || gb < 0.0 {
        bail!("min_vram_gb must be a non-negative finite number");
    }
    Ok((gb * 1024.0 * 1024.0 * 1024.0).round() as u64)
}

/// Checks whether `rel` is a safe relative POSIX path with no traversal or leading `/`.
pub fn is_safe_rel_path(rel: &str) -> bool {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.starts_with("//")
    {
        return false;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return false;
    }
    !parts[0].contains(':')
}

/// One downloaded job artifact written under a local output directory.
#[derive(Debug, Clone, Serialize)]
pub struct DownloadedArtifact {
    pub rel_path: String,
    pub local_path: PathBuf,
    pub size_bytes: u64,
}

/// Combined outcome returned by job/session submission helpers when waiting or downloading.
#[derive(Debug, Clone, Serialize)]
pub struct SubmitOutcome {
    pub job: Job,
    pub dashboard_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<JobDetail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_url: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub downloaded: Vec<DownloadedArtifact>,
}

/// Blocking behavior after submitting a job.
#[derive(Debug, Clone, Default)]
pub struct WaitOptions {
    pub wait_completion: bool,
    pub wait_session_ready: bool,
    pub timeout_secs: Option<u64>,
    pub download_to: Option<PathBuf>,
}

#[derive(Clone)]
pub struct CoordinatorClient {
    base_url: String,
    http: reqwest::Client,
}

impl CoordinatorClient {
    pub fn new(base_url: impl Into<String>) -> anyhow::Result<Self> {
        let base_url = base_url.into().trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            bail!("coordinator URL cannot be empty");
        }
        let http = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .context("building HTTP client")?;
        Ok(Self { base_url, http })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn full_url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            return path.to_string();
        }
        if path.starts_with('/') {
            format!("{}{}", self.base_url, path)
        } else {
            format!("{}/{}", self.base_url, path)
        }
    }

    pub(crate) async fn ensure_ok(
        &self,
        resp: reqwest::Response,
        ctx: &str,
    ) -> anyhow::Result<reqwest::Response> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let body = resp.text().await.unwrap_or_default();
        let detail = body.trim();
        if detail.is_empty() {
            bail!("{ctx} failed with HTTP {}", status.as_u16());
        } else {
            bail!("{ctx} failed with HTTP {}: {detail}", status.as_u16());
        }
    }

    pub async fn me(&self) -> anyhow::Result<Me> {
        let resp = self
            .http
            .get(format!("{}/api/me", self.base_url))
            .send()
            .await
            .context("requesting /api/me")?;
        self.ensure_ok(resp, "GET /api/me")
            .await?
            .json()
            .await
            .context("decoding /api/me response")
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// The CLI builds the coordinator serves, from `GET /api/cli/builds`.
    pub async fn cli_builds(&self) -> anyhow::Result<Vec<AgentBuild>> {
        let resp = self
            .http
            .get(format!("{}/api/cli/builds", self.base_url))
            .send()
            .await
            .context("requesting /api/cli/builds")?;
        self.ensure_ok(resp, "GET /api/cli/builds")
            .await?
            .json()
            .await
            .context("decoding /api/cli/builds response")
    }

    pub async fn hosts(&self) -> anyhow::Result<Vec<HostWithRecent>> {
        let resp = self
            .http
            .get(format!("{}/api/hosts", self.base_url))
            .send()
            .await
            .context("requesting /api/hosts")?;
        self.ensure_ok(resp, "GET /api/hosts")
            .await?
            .json()
            .await
            .context("decoding /api/hosts response")
    }

    /// Posts `text` as the caller's agent, to member `to` or the whole chat.
    /// The coordinator takes the sender from the caller's tailnet identity.
    pub async fn send_message(
        &self,
        to: Option<&str>,
        text: &str,
        reply_to: Option<i64>,
    ) -> anyhow::Result<ChatMessage> {
        let resp = self
            .http
            .post(format!("{}/api/messages", self.base_url))
            .json(&serde_json::json!({ "to": to, "text": text, "reply_to": reply_to }))
            .send()
            .await
            .context("posting to /api/messages")?;
        self.ensure_ok(resp, "POST /api/messages")
            .await?
            .json()
            .await
            .context("decoding the sent message")
    }

    /// Messages to the caller or the whole chat after `after`, waiting up to
    /// `wait_secs` for one when there are none yet.
    pub async fn read_messages(
        &self,
        after: Option<i64>,
        wait_secs: u64,
    ) -> anyhow::Result<AgentInbox> {
        let mut url = format!("{}/api/messages?wait={wait_secs}", self.base_url);
        if let Some(after) = after {
            url.push_str(&format!("&after={after}"));
        }
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .context("requesting /api/messages")?;
        self.ensure_ok(resp, "GET /api/messages")
            .await?
            .json()
            .await
            .context("decoding /api/messages response")
    }

    pub async fn set_host_paused(&self, host_id: HostId, paused: bool) -> anyhow::Result<()> {
        let resp = self
            .http
            .post(format!("{}/api/hosts/{}/pause", self.base_url, host_id.0))
            .json(&serde_json::json!({ "paused": paused }))
            .send()
            .await
            .with_context(|| format!("setting paused={paused} on host {}", host_id.0))?;
        self.ensure_ok(resp, "POST /api/hosts/{id}/pause").await?;
        Ok(())
    }

    pub async fn list_jobs(&self) -> anyhow::Result<Vec<Job>> {
        let resp = self
            .http
            .get(format!("{}/api/jobs", self.base_url))
            .send()
            .await
            .context("requesting /api/jobs")?;
        self.ensure_ok(resp, "GET /api/jobs")
            .await?
            .json()
            .await
            .context("decoding /api/jobs response")
    }

    pub async fn get_job(&self, job_id: JobId) -> anyhow::Result<JobDetail> {
        let resp = self
            .http
            .get(format!("{}/api/jobs/{}", self.base_url, job_id.0))
            .send()
            .await
            .with_context(|| format!("requesting job {}", job_id.0))?;
        self.ensure_ok(resp, "GET /api/jobs/{id}")
            .await?
            .json()
            .await
            .context("decoding /api/jobs/{id} response")
    }

    pub async fn cancel_job(&self, job_id: JobId) -> anyhow::Result<()> {
        let resp = self
            .http
            .post(format!("{}/api/jobs/{}/cancel", self.base_url, job_id.0))
            .send()
            .await
            .with_context(|| format!("cancelling job {}", job_id.0))?;
        self.ensure_ok(resp, "POST /api/jobs/{id}/cancel").await?;
        Ok(())
    }

    pub async fn task_logs(&self, task_id: TaskId) -> anyhow::Result<String> {
        let resp = self
            .http
            .get(format!("{}/api/tasks/{}/log", self.base_url, task_id.0))
            .send()
            .await
            .with_context(|| format!("fetching logs for task {}", task_id.0))?;
        self.ensure_ok(resp, "GET /api/tasks/{id}/log")
            .await?
            .text()
            .await
            .context("reading task log body")
    }

    pub async fn create_job(&self, request: &CreateJob) -> anyhow::Result<Job> {
        let resp = self
            .http
            .post(format!("{}/api/jobs", self.base_url))
            .json(request)
            .send()
            .await
            .context("submitting job")?;
        self.ensure_ok(resp, "POST /api/jobs")
            .await?
            .json()
            .await
            .context("decoding created Job")
    }

    pub async fn list_services(&self) -> anyhow::Result<Vec<Service>> {
        let resp = self
            .http
            .get(format!("{}/api/services", self.base_url))
            .send()
            .await
            .context("requesting /api/services")?;
        self.ensure_ok(resp, "GET /api/services")
            .await?
            .json()
            .await
            .context("decoding /api/services response")
    }

    /// Creates a service, or redeploys `existing` with this request.
    pub async fn put_service(
        &self,
        existing: Option<ServiceId>,
        request: &CreateService,
    ) -> anyhow::Result<Service> {
        let builder = match existing {
            Some(id) => self
                .http
                .put(format!("{}/api/services/{}", self.base_url, id.0)),
            None => self.http.post(format!("{}/api/services", self.base_url)),
        };
        let resp = builder
            .json(request)
            .send()
            .await
            .context("submitting service")?;
        self.ensure_ok(resp, "saving service")
            .await?
            .json()
            .await
            .context("decoding Service")
    }

    /// `start`, `stop` or `restart`.
    pub async fn service_action(&self, id: ServiceId, action: &str) -> anyhow::Result<Service> {
        let resp = self
            .http
            .post(format!("{}/api/services/{}/{action}", self.base_url, id.0))
            .send()
            .await
            .with_context(|| format!("{action} service {}", id.0))?;
        self.ensure_ok(resp, "POST /api/services/{id}/{action}")
            .await?
            .json()
            .await
            .context("decoding Service")
    }

    pub async fn delete_service(&self, id: ServiceId) -> anyhow::Result<()> {
        let resp = self
            .http
            .delete(format!("{}/api/services/{}", self.base_url, id.0))
            .send()
            .await
            .with_context(|| format!("deleting service {}", id.0))?;
        self.ensure_ok(resp, "DELETE /api/services/{id}").await?;
        Ok(())
    }

    pub async fn service_logs(&self, id: ServiceId, tail: usize) -> anyhow::Result<String> {
        let resp = self
            .http
            .get(format!(
                "{}/api/services/{}/logs?tail={tail}",
                self.base_url, id.0
            ))
            .send()
            .await
            .with_context(|| format!("fetching logs for service {}", id.0))?;
        self.ensure_ok(resp, "GET /api/services/{id}/logs")
            .await?
            .text()
            .await
            .context("reading service log body")
    }

    /// Walks local file/directory paths, deduplicates SHA-256 hashes, queries `/api/blobs/missing`,
    /// and uploads only missing blobs via `PUT /api/blobs/{hash}`.
    pub async fn upload_inputs(&self, paths: &[PathBuf]) -> anyhow::Result<Vec<InputFile>> {
        let entries = collect_input_entries(paths)?;
        self.upload_mapped_inputs(&entries).await
    }

    /// Uploads explicit `(local_path, rel_path)` pairs using SHA-256 deduplication.
    pub async fn upload_mapped_inputs(
        &self,
        entries: &[(PathBuf, String)],
    ) -> anyhow::Result<Vec<InputFile>> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }

        let mut seen_rel = HashSet::new();
        let mut by_hash: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut inputs = Vec::with_capacity(entries.len());

        for (local_path, rel_path) in entries {
            if !is_safe_rel_path(rel_path) {
                bail!("unsafe input rel_path {rel_path:?}");
            }
            if !seen_rel.insert(rel_path.clone()) {
                bail!("duplicate input relative path {rel_path:?}");
            }
            let (hash, size_bytes) = hash_file(local_path).await?;
            by_hash
                .entry(hash.0.clone())
                .or_insert_with(|| local_path.clone());
            inputs.push(InputFile {
                rel_path: rel_path.clone(),
                hash,
                size_bytes,
            });
        }

        let candidate_hashes: Vec<BlobHash> = by_hash.keys().cloned().map(BlobHash).collect();
        let resp = self
            .http
            .post(format!("{}/api/blobs/missing", self.base_url))
            .json(&BlobList {
                hashes: candidate_hashes,
            })
            .send()
            .await
            .context("querying /api/blobs/missing")?;
        let missing: BlobList = self
            .ensure_ok(resp, "POST /api/blobs/missing")
            .await?
            .json()
            .await
            .context("decoding missing blobs response")?;

        let mut uploaded = HashSet::new();
        for hash in missing.hashes {
            if !uploaded.insert(hash.0.clone()) {
                continue;
            }
            let path = by_hash
                .get(&hash.0)
                .with_context(|| format!("coordinator requested unknown hash {}", hash.0))?;
            let file = tokio::fs::File::open(path)
                .await
                .with_context(|| format!("opening {} for upload", path.display()))?;
            let put_resp = self
                .http
                .put(format!("{}/api/blobs/{}", self.base_url, hash.0))
                .body(reqwest::Body::from(file))
                .send()
                .await
                .with_context(|| format!("uploading blob {}", hash.0))?;
            self.ensure_ok(put_resp, "PUT /api/blobs/{hash}").await?;
        }

        Ok(inputs)
    }

    pub async fn wait_job(
        &self,
        job_id: JobId,
        poll_interval: Duration,
        timeout: Option<Duration>,
    ) -> anyhow::Result<JobDetail> {
        let start = Instant::now();
        loop {
            let detail = self.get_job(job_id).await?;
            if is_terminal_job_status(detail.job.status) {
                return Ok(detail);
            }
            if timeout.is_some_and(|limit| start.elapsed() >= limit) {
                bail!("timed out waiting for job {} to finish", job_id.0);
            }
            tokio::time::sleep(poll_interval).await;
        }
    }

    /// The swarm URL once any replica is ready, or the single session's URL.
    pub fn session_url(&self, detail: &JobDetail) -> Option<String> {
        let ready = detail
            .tasks
            .iter()
            .find_map(|t| t.endpoint_url.as_deref())?;
        Some(self.full_url(detail.job.swarm_path().as_deref().unwrap_or(ready)))
    }

    pub async fn wait_session_ready(
        &self,
        job_id: JobId,
        poll_interval: Duration,
        timeout: Option<Duration>,
    ) -> anyhow::Result<JobDetail> {
        let start = Instant::now();
        loop {
            let detail = self.get_job(job_id).await?;
            let has_endpoint = detail.tasks.iter().any(|t| t.endpoint_url.is_some());
            if has_endpoint || is_terminal_job_status(detail.job.status) {
                return Ok(detail);
            }
            if timeout.is_some_and(|limit| start.elapsed() >= limit) {
                return Ok(detail);
            }
            tokio::time::sleep(poll_interval).await;
        }
    }

    pub async fn download_outputs(
        &self,
        detail: &JobDetail,
        out_dir: &Path,
    ) -> anyhow::Result<Vec<DownloadedArtifact>> {
        tokio::fs::create_dir_all(out_dir)
            .await
            .with_context(|| format!("creating {}", out_dir.display()))?;
        let mut results = Vec::with_capacity(detail.artifacts.len());
        for artifact in &detail.artifacts {
            if !is_safe_rel_path(&artifact.rel_path) {
                bail!("refusing unsafe artifact rel_path {:?}", artifact.rel_path);
            }
            let dest = out_dir.join(&artifact.rel_path);
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
            let resp = self
                .http
                .get(format!("{}/api/blobs/{}", self.base_url, artifact.hash.0))
                .send()
                .await
                .with_context(|| format!("downloading artifact {}", artifact.rel_path))?;
            let bytes = self
                .ensure_ok(resp, "GET /api/blobs/{hash}")
                .await?
                .bytes()
                .await
                .context("reading artifact body")?;
            tokio::fs::write(&dest, &bytes)
                .await
                .with_context(|| format!("writing {}", dest.display()))?;
            results.push(DownloadedArtifact {
                rel_path: artifact.rel_path.clone(),
                local_path: dest,
                size_bytes: bytes.len() as u64,
            });
        }
        Ok(results)
    }

    pub async fn submit_and_optionally_wait(
        &self,
        name: String,
        spec: JobSpec,
        input_paths: &[PathBuf],
        target_hosts: Vec<HostId>,
        tasks_per_gpu: u32,
        options: WaitOptions,
    ) -> anyhow::Result<SubmitOutcome> {
        // Reject what the coordinator would refuse before uploading a whole project.
        anyhow::ensure!(
            (1..=8).contains(&tasks_per_gpu),
            "tasks_per_gpu must be between 1 and 8"
        );
        if let JobSpec::Unity { task_count, .. } = &spec {
            anyhow::ensure!(
                (1..=256).contains(task_count),
                "task_count must be between 1 and 256"
            );
        }
        let inputs = self.upload_inputs(input_paths).await?;
        let job = self
            .create_job(&CreateJob {
                tasks_per_gpu,
                name,
                spec,
                inputs,
                target_hosts,
            })
            .await?;

        let dashboard_url = self.full_url(&format!("/jobs/{}", job.id.0));
        let timeout = options.timeout_secs.map(Duration::from_secs);

        let detail = if options.wait_completion {
            Some(self.wait_job(job.id, POLL_INTERVAL, timeout).await?)
        } else if options.wait_session_ready {
            Some(
                self.wait_session_ready(job.id, POLL_INTERVAL, timeout)
                    .await?,
            )
        } else {
            None
        };

        let effective_job = detail
            .as_ref()
            .map_or_else(|| job.clone(), |d| d.job.clone());
        let session_url = detail.as_ref().and_then(|d| self.session_url(d));

        let downloaded = match (detail.as_ref(), options.download_to.as_deref()) {
            (Some(d), Some(dir)) => self.download_outputs(d, dir).await?,
            _ => Vec::new(),
        };

        Ok(SubmitOutcome {
            job: effective_job,
            dashboard_url,
            detail,
            session_url,
            downloaded,
        })
    }
}

pub fn is_terminal_job_status(status: JobStatus) -> bool {
    matches!(
        status,
        JobStatus::Succeeded | JobStatus::Failed | JobStatus::Cancelled
    )
}

pub fn collect_input_entries(paths: &[PathBuf]) -> anyhow::Result<Vec<(PathBuf, String)>> {
    let mut out = Vec::new();
    for path in paths {
        let meta = std::fs::metadata(path)
            .with_context(|| format!("inspecting input path {}", path.display()))?;
        if meta.is_file() {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .with_context(|| format!("non-UTF-8 file name {}", path.display()))?;
            out.push((path.clone(), name.to_string()));
        } else if meta.is_dir() {
            let prefix = path
                .file_name()
                .and_then(|s| s.to_str())
                .map(ToOwned::to_owned);
            walk_dir_entries(path, path, prefix.as_deref(), &mut out)?;
        } else {
            bail!("input path {} is neither a file nor directory", path.display());
        }
    }
    Ok(out)
}

fn walk_dir_entries(
    root: &Path,
    current: &Path,
    prefix: Option<&str>,
    out: &mut Vec<(PathBuf, String)>,
) -> anyhow::Result<()> {
    let mut children: Vec<PathBuf> = std::fs::read_dir(current)
        .with_context(|| format!("reading directory {}", current.display()))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?;
    children.sort();

    for child in children {
        let meta = std::fs::symlink_metadata(&child)
            .with_context(|| format!("stat {}", child.display()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_dir_entries(root, &child, prefix, out)?;
        } else if meta.is_file() {
            let rel = child
                .strip_prefix(root)
                .context("computing relative path inside input directory")?;
            let rel_str = rel
                .to_str()
                .with_context(|| format!("non-UTF-8 relative path {}", rel.display()))?
                .replace('\\', "/");
            let full_rel = match prefix {
                Some(p) if !p.is_empty() => format!("{p}/{rel_str}"),
                _ => rel_str,
            };
            out.push((child, full_rel));
        }
    }
    Ok(())
}

async fn hash_file(path: &Path) -> anyhow::Result<(BlobHash, u64)> {
    let mut file = tokio::fs::File::open(path)
        .await
        .with_context(|| format!("opening {} for hashing", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((BlobHash(hex::encode(hasher.finalize())), total))
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Json, Router,
        body::Bytes,
        extract::{Path as AxumPath, State},
        http::StatusCode,
        routing::{get, post},
    };
    use protocol::{Artifact, CyclesDevice, OutputFile, Task, TaskPayload, TaskStatus, UserLogin};
    use tokio::sync::Mutex;
    use uuid::Uuid;

    use super::*;

    #[test]
    fn resolves_coordinator_url_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_dir = tmp.path().join(".config/hosting-gpu");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        std::fs::write(cfg_dir.join("coordinator-url"), "http://100.64.0.9:7420/\n").unwrap();

        assert_eq!(
            resolve_coordinator_url_with(
                Some("http://custom:9000/"),
                Some("http://env:8080"),
                &[tmp.path().to_path_buf()]
            ),
            "http://custom:9000"
        );
        assert_eq!(
            resolve_coordinator_url_with(
                None,
                Some("http://env:8080/"),
                &[tmp.path().to_path_buf()]
            ),
            "http://env:8080"
        );
        assert_eq!(
            resolve_coordinator_url_with(None, None, &[tmp.path().to_path_buf()]),
            "http://100.64.0.9:7420"
        );
        assert_eq!(
            resolve_coordinator_url_with(None, None, &[]),
            DEFAULT_COORDINATOR_URL
        );
    }

    #[test]
    fn reads_the_coordinator_url_from_home_then_userprofile() {
        let write_config = |url: Option<&str>| {
            let dir = tempfile::tempdir().unwrap();
            if let Some(url) = url {
                let cfg_dir = dir.path().join(".config/hosting-gpu");
                std::fs::create_dir_all(&cfg_dir).unwrap();
                std::fs::write(cfg_dir.join("coordinator-url"), url).unwrap();
            }
            dir
        };
        let git_bash_home = write_config(None);
        let user_profile = write_config(Some("http://100.64.0.9:7420\n"));
        let other_home = write_config(Some("http://100.64.0.1:7420\n"));

        assert_eq!(
            resolve_coordinator_url_with(
                None,
                None,
                &[git_bash_home.path().into(), user_profile.path().into()]
            ),
            "http://100.64.0.9:7420"
        );
        assert_eq!(
            resolve_coordinator_url_with(
                None,
                None,
                &[other_home.path().into(), user_profile.path().into()]
            ),
            "http://100.64.0.1:7420"
        );
    }

    #[test]
    fn validates_safe_paths_and_env_vars() {
        assert!(is_safe_rel_path("scene.blend"));
        assert!(is_safe_rel_path("assets/sub/tex.png"));
        assert!(!is_safe_rel_path(""));
        assert!(!is_safe_rel_path("/abs/path"));
        assert!(!is_safe_rel_path("../escape.txt"));
        assert!(!is_safe_rel_path("a/../escape.txt"));
        assert!(!is_safe_rel_path("a\\b"));

        let ev = parse_env_var("CUDA_LAUNCH_BLOCKING=1").unwrap();
        assert_eq!(ev.key, "CUDA_LAUNCH_BLOCKING");
        assert_eq!(ev.value, "1");
        assert!(parse_env_var("NO_EQUALS").is_err());
        assert!(parse_env_var("=empty_key").is_err());
    }

    #[test]
    fn resolves_session_defaults_and_rejects_missing_custom_fields() {
        assert_eq!(
            session_defaults(SessionRuntime::Jupyter, None, None).unwrap(),
            (
                "quay.io/jupyter/pytorch-notebook:cuda12-latest".to_string(),
                8888
            )
        );
        assert_eq!(
            session_defaults(SessionRuntime::Vllm, Some("my/vllm:1"), Some(9000)).unwrap(),
            ("my/vllm:1".to_string(), 9000)
        );
        assert!(session_defaults(SessionRuntime::Custom, None, Some(8080)).is_err());
        assert!(session_defaults(SessionRuntime::Custom, Some("alpine:3.20"), None).is_err());
    }

    #[derive(Default)]
    struct MockServer {
        blobs: Mutex<BTreeMap<String, Vec<u8>>>,
        put_calls: AtomicUsize,
    }

    #[tokio::test]
    async fn deduplicated_upload_and_safe_download_round_trip() {
        let state = Arc::new(MockServer::default());
        let preseeded = b"already-cached".to_vec();
        let preseed_hash = hex::encode(Sha256::digest(&preseeded));
        state
            .blobs
            .lock()
            .await
            .insert(preseed_hash.clone(), preseeded.clone());

        let app = Router::new()
            .route(
                "/api/blobs/missing",
                post(
                    |State(st): State<Arc<MockServer>>, Json(list): Json<BlobList>| async move {
                        let blobs = st.blobs.lock().await;
                        let missing = list
                            .hashes
                            .into_iter()
                            .filter(|h| !blobs.contains_key(&h.0))
                            .collect();
                        Json(BlobList { hashes: missing })
                    },
                ),
            )
            .route(
                "/api/blobs/{hash}",
                get(
                    |State(st): State<Arc<MockServer>>, AxumPath(hash): AxumPath<String>| async move {
                        match st.blobs.lock().await.get(&hash) {
                            Some(bytes) => (StatusCode::OK, bytes.clone()),
                            None => (StatusCode::NOT_FOUND, Vec::new()),
                        }
                    },
                )
                .put(
                    |State(st): State<Arc<MockServer>>,
                     AxumPath(hash): AxumPath<String>,
                     body: Bytes| async move {
                        st.put_calls.fetch_add(1, Ordering::Relaxed);
                        st.blobs.lock().await.insert(hash, body.to_vec());
                        StatusCode::CREATED
                    },
                ),
            )
            .with_state(state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let src_dir = tempfile::tempdir().unwrap();
        let cached_file = src_dir.path().join("cached.txt");
        let fresh_dir = src_dir.path().join("nested");
        std::fs::create_dir_all(&fresh_dir).unwrap();
        let fresh_file = fresh_dir.join("weights.bin");
        std::fs::write(&cached_file, &preseeded).unwrap();
        std::fs::write(&fresh_file, b"new-blob-bytes").unwrap();

        let client = CoordinatorClient::new(format!("http://{addr}")).unwrap();
        let uploaded = client
            .upload_inputs(&[cached_file, fresh_dir])
            .await
            .unwrap();
        assert_eq!(uploaded.len(), 2);
        assert_eq!(uploaded[0].rel_path, "cached.txt");
        assert_eq!(uploaded[1].rel_path, "nested/weights.bin");
        assert_eq!(state.put_calls.load(Ordering::Relaxed), 1);

        let task_id = TaskId(Uuid::new_v4());
        let job_id = JobId(Uuid::new_v4());
        let fresh_hash = BlobHash(hex::encode(Sha256::digest(b"new-blob-bytes")));
        let detail = JobDetail {
            job: Job {
                tasks_per_gpu: 1,
                id: job_id,
                name: "test".into(),
                submitter: UserLogin("u@local".into()),
                spec: JobSpec::Blender {
                    blend_file: "scene.blend".into(),
                    scene: None,
                    frames: "1".into(),
                    chunk_size: 1,
                    format: "PNG".into(),
                    device: CyclesDevice::Auto,
                    render_engine: None,
                    samples: None,
                    resolution: None,
                    python_script: None,
                    encode_video: false,
                    video_fps: None,
                    video_crf: None,
                },
                target_hosts: vec![],
                status: JobStatus::Succeeded,
                tasks_total: 1,
                tasks_succeeded: 1,
                frames_total: 1,
                frames_done: 1,
                error: None,
                created_at: 0,
                finished_at: Some(10),
            },
            tasks: vec![Task {
                id: task_id,
                job_id,
                index: 0,
                payload: TaskPayload::Blender {
                    blend_file: "scene.blend".into(),
                    scene: None,
                    frames: vec![1],
                    format: "PNG".into(),
                    device: CyclesDevice::Auto,
                    render_engine: None,
                    samples: None,
                    resolution: None,
                    python_script: None,
                },
                status: TaskStatus::Succeeded,
                attempt: 1,
                max_attempts: 3,
                host: None,
                gpu_index: None,
                frames_done: 1,
                frame_progress: None,
                failed_on: vec![],
                error: None,
                started_at: Some(1),
                finished_at: Some(10),
                endpoint_url: None,
                reclaim_deadline_at: None,
            }],
            artifacts: vec![Artifact {
                task_id,
                rel_path: "out/result.bin".into(),
                frame: None,
                hash: fresh_hash,
                size_bytes: 14,
            }],
        };

        let out_dir = tempfile::tempdir().unwrap();
        let saved = client
            .download_outputs(&detail, out_dir.path())
            .await
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            std::fs::read(&saved[0].local_path).unwrap(),
            b"new-blob-bytes"
        );
    }

    #[test]
    fn output_file_type_check_keeps_protocol_aligned() {
        let _ = OutputFile {
            rel_path: "out/a.png".into(),
            frame: Some(1),
            hash: BlobHash("0".repeat(64)),
            size_bytes: 1,
        };
    }
}
