//! Agent and CLI binaries from `--agent-dir` and the install scripts that
//! fetch them, so sharing a GPU or adding the MCP server to an AI agent needs
//! neither the repo nor Rust. The Android app is served from there too.

use std::{
    collections::HashMap,
    io,
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header::HOST, uri::Authority},
    response::{IntoResponse, Response},
    routing::get,
};
use protocol::{AgentArch, AgentBuild, AgentOs, AndroidBuild, CoordinatorInfo};
use sha2::{Digest, Sha256};
use tokio::{fs::File, io::AsyncReadExt};
use tracing::error;

use crate::files::file_response;

/// The only targets served, so a request can never name a path of its own.
const TARGETS: &[(&str, AgentOs, AgentArch)] = &[
    (
        "x86_64-unknown-linux-gnu",
        AgentOs::Linux,
        AgentArch::X86_64,
    ),
    (
        "aarch64-unknown-linux-gnu",
        AgentOs::Linux,
        AgentArch::Aarch64,
    ),
    ("aarch64-apple-darwin", AgentOs::Macos, AgentArch::Aarch64),
    ("x86_64-apple-darwin", AgentOs::Macos, AgentArch::X86_64),
    (
        "x86_64-pc-windows-msvc",
        AgentOs::Windows,
        AgentArch::X86_64,
    ),
    ("x86_64-pc-windows-gnu", AgentOs::Windows, AgentArch::X86_64),
];

const INSTALL_SH: &str = include_str!("install/install.sh");
const INSTALL_PS1: &str = include_str!("install/install.ps1");
const INSTALL_MCP_SH: &str = include_str!("install/install-mcp.sh");
const INSTALL_MCP_PS1: &str = include_str!("install/install-mcp.ps1");
const SKILL: &str = include_str!("../../../skills/hosting-gpu/SKILL.md");
const SCRIPT_MIME: &str = "text/plain; charset=utf-8";
/// The Android app, relative to `--agent-dir`.
const APK: &str = "android/hosting-gpu.apk";
/// The APK's `versionCode` as decimal text, written beside it by `scripts/fetch-agent-builds.sh --android`.
const APK_VERSION: &str = "android/hosting-gpu.version";
const APK_NAME: &str = "hosting-gpu.apk";
const APK_MIME: &str = "application/vnd.android.package-archive";

/// A program the coordinator hands out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    /// `hosting-gpu-agent`, which shares a machine's GPUs.
    Agent,
    /// `hosting-gpu`, the CLI and stdio MCP server for submitting work.
    Cli,
}

impl Tool {
    fn binary_name(self, os: AgentOs) -> &'static str {
        match (self, os) {
            (Tool::Agent, AgentOs::Windows) => "hosting-gpu-agent.exe",
            (Tool::Agent, _) => "hosting-gpu-agent",
            (Tool::Cli, AgentOs::Windows) => "hosting-gpu.exe",
            (Tool::Cli, _) => "hosting-gpu",
        }
    }
}

/// `<dir>/<target>/<binary>` for each `Tool`, rescanned on every request so a
/// fresh build shows up without a restart. Hashes are kept until the file changes.
#[derive(Clone)]
pub struct AgentDist {
    dir: Arc<PathBuf>,
    hashes: Arc<Mutex<HashCache>>,
}

type FileStamp = (u64, Option<SystemTime>);
/// SHA-256 by tool and target, with the size and mtime it was computed for.
type HashCache = HashMap<(Tool, &'static str), (FileStamp, String)>;

#[derive(Clone)]
struct DistState {
    dist: AgentDist,
    tailnet: Arc<CoordinatorInfo>,
    port: u16,
}

pub fn routes(dist: AgentDist, tailnet: CoordinatorInfo, port: u16) -> Router {
    Router::new()
        .route("/api/agent/builds", get(agent_builds))
        .route("/api/cli/builds", get(cli_builds))
        .route("/download/agent/{target}", get(download_agent))
        .route("/download/cli/{target}", get(download_cli))
        .route("/api/android/build", get(android_build))
        .route("/download/android/hosting-gpu.apk", get(download_android))
        .route("/download/hosting-gpu-skill.md", get(skill))
        .route("/install.sh", get(install_sh))
        .route("/install.ps1", get(install_ps1))
        .route("/install-mcp.sh", get(install_mcp_sh))
        .route("/install-mcp.ps1", get(install_mcp_ps1))
        .with_state(DistState {
            dist,
            tailnet: Arc::new(tailnet),
            port,
        })
}

impl AgentDist {
    pub fn new(dir: PathBuf) -> Self {
        AgentDist {
            dir: Arc::new(dir),
            hashes: Arc::default(),
        }
    }

    async fn open_build(
        &self,
        tool: Tool,
        target: &str,
        os: AgentOs,
    ) -> io::Result<Option<(File, std::fs::Metadata)>> {
        self.open(&FsPath::new(target).join(tool.binary_name(os)))
            .await
    }

    /// A regular file under the dist directory, or `None` when it is missing.
    async fn open(&self, rel: &FsPath) -> io::Result<Option<(File, std::fs::Metadata)>> {
        let path = self.dir.join(rel);
        // Check the type before opening so a FIFO in the directory can't block a request.
        match tokio::fs::metadata(&path).await {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
        match File::open(path).await {
            Ok(file) => {
                let meta = file.metadata().await?;
                Ok(meta.is_file().then_some((file, meta)))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn builds(&self, tool: Tool) -> io::Result<Vec<AgentBuild>> {
        let mut builds = Vec::new();
        for &(target, os, arch) in TARGETS {
            let Some((file, meta)) = self.open_build(tool, target, os).await? else {
                continue;
            };
            let stamp = (meta.len(), meta.modified().ok());
            let cached = self.hashes.lock().unwrap().get(&(tool, target)).cloned();
            let sha256 = match cached {
                Some((at, sha256)) if at == stamp => sha256,
                _ => {
                    let sha256 = sha256_file(file).await?;
                    self.hashes
                        .lock()
                        .unwrap()
                        .insert((tool, target), (stamp, sha256.clone()));
                    sha256
                }
            };
            builds.push(AgentBuild {
                target: target.into(),
                os,
                arch,
                size_bytes: meta.len(),
                sha256,
            });
        }
        Ok(builds)
    }
}

async fn sha256_file(mut file: File) -> io::Result<String> {
    let mut digest = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            return Ok(hex::encode(digest.finalize()));
        }
        digest.update(&buf[..n]);
    }
}

fn internal(e: io::Error) -> Response {
    error!("agent builds: {e}");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

async fn agent_builds(State(s): State<DistState>) -> Result<Json<Vec<AgentBuild>>, Response> {
    Ok(Json(s.dist.builds(Tool::Agent).await.map_err(internal)?))
}

async fn cli_builds(State(s): State<DistState>) -> Result<Json<Vec<AgentBuild>>, Response> {
    Ok(Json(s.dist.builds(Tool::Cli).await.map_err(internal)?))
}

async fn download_agent(
    State(s): State<DistState>,
    Path(target): Path<String>,
) -> Result<Response, Response> {
    download(s, Tool::Agent, &target).await
}

async fn download_cli(
    State(s): State<DistState>,
    Path(target): Path<String>,
) -> Result<Response, Response> {
    download(s, Tool::Cli, &target).await
}

async fn android_build(State(s): State<DistState>) -> Result<Json<Option<AndroidBuild>>, Response> {
    let apk = s.dist.open(FsPath::new(APK)).await.map_err(internal)?;
    // A missing or unreadable version only turns off forced updates.
    let version_code = tokio::fs::read_to_string(s.dist.dir.join(APK_VERSION))
        .await
        .ok()
        .and_then(|text| text.trim().parse().ok());
    Ok(Json(apk.map(|(_, meta)| {
        AndroidBuild {
            version_code,
            size_bytes: meta.len(),
            modified_at: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64),
        }
    })))
}

async fn download_android(State(s): State<DistState>) -> Result<Response, Response> {
    let (file, _) = s
        .dist
        .open(FsPath::new(APK))
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            (StatusCode::NOT_FOUND, "no Android app on this coordinator").into_response()
        })?;
    file_response(file, APK_MIME, Some(APK_NAME))
        .await
        .map_err(IntoResponse::into_response)
}

async fn download(s: DistState, tool: Tool, target: &str) -> Result<Response, Response> {
    let missing = || (StatusCode::NOT_FOUND, "no build for that target").into_response();
    let &(target, os, _) = TARGETS
        .iter()
        .find(|(triple, _, _)| *triple == target)
        .ok_or_else(missing)?;
    let (file, _) = s
        .dist
        .open_build(tool, target, os)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    file_response(file, "application/octet-stream", Some(tool.binary_name(os)))
        .await
        .map_err(IntoResponse::into_response)
}

/// The `hosting-gpu` skill that teaches AI agents to use the MCP tools.
async fn skill() -> Response {
    ([(axum::http::header::CONTENT_TYPE, SCRIPT_MIME)], SKILL).into_response()
}

async fn install_sh(State(s): State<DistState>, headers: HeaderMap) -> Result<Response, Response> {
    script(s, &headers, Installer::AGENT_SH).await
}

async fn install_ps1(State(s): State<DistState>, headers: HeaderMap) -> Result<Response, Response> {
    script(s, &headers, Installer::AGENT_PS1).await
}

async fn install_mcp_sh(
    State(s): State<DistState>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    script(s, &headers, Installer::MCP_SH).await
}

async fn install_mcp_ps1(
    State(s): State<DistState>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    script(s, &headers, Installer::MCP_PS1).await
}

/// An install script and the binaries whose hashes it carries.
#[derive(Clone, Copy)]
struct Installer {
    template: &'static str,
    tool: Tool,
    windows: bool,
}

impl Installer {
    const AGENT_SH: Self = Installer {
        template: INSTALL_SH,
        tool: Tool::Agent,
        windows: false,
    };
    const AGENT_PS1: Self = Installer {
        template: INSTALL_PS1,
        tool: Tool::Agent,
        windows: true,
    };
    const MCP_SH: Self = Installer {
        template: INSTALL_MCP_SH,
        tool: Tool::Cli,
        windows: false,
    };
    const MCP_PS1: Self = Installer {
        template: INSTALL_MCP_PS1,
        tool: Tool::Cli,
        windows: true,
    };

    /// `case "$target" in` arms that set `sha256`, or entries of a target to
    /// SHA-256 hashtable, for this script's platforms.
    fn render(self, base: &BaseUrl, builds: &[AgentBuild]) -> String {
        let hashes = builds
            .iter()
            .filter(|b| (b.os == AgentOs::Windows) == self.windows)
            .map(|b| match self.windows {
                true => format!("    '{}' = '{}'\n", b.target, b.sha256),
                false => format!("    {}) sha256={} ;;\n", b.target, b.sha256),
            })
            .collect::<String>();
        self.template
            .replace("__BUILDS__", &hashes)
            .replace("__COORDINATOR_HTTP__", &base.http())
            .replace("__AGENT_SOCKET__", &base.agent_socket())
    }
}

async fn script(
    s: DistState,
    headers: &HeaderMap,
    installer: Installer,
) -> Result<Response, Response> {
    let base = BaseUrl::for_request(&s.tailnet, s.port, headers).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "no Host header to build links from",
        )
            .into_response()
    })?;
    let builds = s.dist.builds(installer.tool).await.map_err(internal)?;
    let text = installer.render(&base, &builds);
    Ok(([(axum::http::header::CONTENT_TYPE, SCRIPT_MIME)], text).into_response())
}

/// Where an installed agent reaches this coordinator.
#[derive(Debug, PartialEq)]
struct BaseUrl {
    secure: bool,
    /// `host:port`, or a bare host for the scheme's default port.
    authority: String,
}

impl BaseUrl {
    /// Use the full MagicDNS name when available, with the port from Host.
    /// Fall back to the listening port only when Host is absent.
    /// `X-Forwarded-Proto: https` marks a TLS proxy such as `tailscale serve`.
    fn for_request(tailnet: &CoordinatorInfo, port: u16, headers: &HeaderMap) -> Option<Self> {
        let header = |name| headers.get(name).and_then(|v| v.to_str().ok());
        let valid_chars = |text: &str| {
            text.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
        };
        let host = match headers.get(HOST) {
            Some(value) => {
                let host = value.to_str().ok()?;
                if !valid_chars(host) {
                    return None;
                }
                Some(host.parse::<Authority>().ok()?)
            }
            None => None,
        };
        let authority = match (&tailnet.dns_name, host) {
            (Some(name), Some(host)) => match host.port() {
                Some(port) => format!("{name}:{}", port.as_str()),
                None => name.clone(),
            },
            (Some(name), None) => format!("{name}:{port}"),
            (None, Some(host)) => host.to_string(),
            (None, None) => return None,
        };
        if !valid_chars(&authority) {
            return None;
        }
        authority.parse::<Authority>().ok()?;
        let secure = header("x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https"));
        Some(BaseUrl { secure, authority })
    }

    fn http(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        format!("{scheme}://{}", self.authority)
    }

    fn agent_socket(&self) -> String {
        let scheme = if self.secure { "wss" } else { "ws" };
        format!("{scheme}://{}/api/agent", self.authority)
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        map
    }

    fn build(target: &str, os: AgentOs, sha256: &str) -> AgentBuild {
        AgentBuild {
            target: target.into(),
            os,
            arch: AgentArch::X86_64,
            size_bytes: 1,
            sha256: sha256.into(),
        }
    }

    #[test]
    fn magicdns_replaces_the_hostname_and_preserves_the_host_port() {
        let tailnet = CoordinatorInfo {
            dns_name: Some("renderbox.tail1234.ts.net".into()),
            tailscale_ipv4: Some("100.64.0.7".into()),
        };
        let base = BaseUrl::for_request(&tailnet, 7420, &headers(&[("host", "[::1]:8443")]));
        let base = base.unwrap();
        assert_eq!(base.http(), "http://renderbox.tail1234.ts.net:8443");
        assert_eq!(
            base.agent_socket(),
            "ws://renderbox.tail1234.ts.net:8443/api/agent"
        );

        let without_host = BaseUrl::for_request(&tailnet, 7420, &HeaderMap::new()).unwrap();
        assert_eq!(without_host.http(), "http://renderbox.tail1234.ts.net:7420");
    }

    #[test]
    fn magicdns_uses_default_https_port_when_host_has_no_port() {
        let tailnet = CoordinatorInfo {
            dns_name: Some("renderbox.tail1234.ts.net".into()),
            ..CoordinatorInfo::default()
        };
        let headers = headers(&[("host", "renderbox"), ("x-forwarded-proto", "https")]);
        let base = BaseUrl::for_request(&tailnet, 7420, &headers).unwrap();
        assert_eq!(base.http(), "https://renderbox.tail1234.ts.net");
        assert_eq!(
            base.agent_socket(),
            "wss://renderbox.tail1234.ts.net/api/agent"
        );
    }

    #[test]
    fn host_cannot_supply_a_template_placeholder() {
        let host = headers(&[("host", "__BUILDS__:7420")]);
        assert_eq!(
            BaseUrl::for_request(&CoordinatorInfo::default(), 7420, &host),
            None
        );
    }

    #[test]
    fn without_tailscale_the_host_header_is_used_and_a_tls_proxy_means_wss() {
        let none = CoordinatorInfo::default();
        let plain = BaseUrl::for_request(&none, 7491, &headers(&[("host", "127.0.0.1:7491")]));
        assert_eq!(
            plain.unwrap().agent_socket(),
            "ws://127.0.0.1:7491/api/agent"
        );

        let proxied = BaseUrl::for_request(
            &none,
            7491,
            &headers(&[
                ("host", "renderbox.tail1234.ts.net"),
                ("x-forwarded-proto", "https"),
            ]),
        )
        .unwrap();
        assert_eq!(proxied.http(), "https://renderbox.tail1234.ts.net");
        assert_eq!(
            proxied.agent_socket(),
            "wss://renderbox.tail1234.ts.net/api/agent"
        );

        assert_eq!(BaseUrl::for_request(&none, 7491, &HeaderMap::new()), None);
        let injected = headers(&[("host", "x';rm -rf ~;'")]);
        assert_eq!(BaseUrl::for_request(&none, 7491, &injected), None);
    }

    #[test]
    fn each_script_gets_its_own_platforms_hashes_and_the_coordinator_urls() {
        let base = BaseUrl {
            secure: false,
            authority: "renderbox.tail1234.ts.net:7420".into(),
        };
        let builds = [
            build("x86_64-unknown-linux-gnu", AgentOs::Linux, "aa"),
            build("x86_64-pc-windows-gnu", AgentOs::Windows, "bb"),
        ];

        let sh = Installer::AGENT_SH.render(&base, &builds);
        assert!(sh.contains("coordinator='http://renderbox.tail1234.ts.net:7420'"));
        assert!(sh.contains("agent_socket='ws://renderbox.tail1234.ts.net:7420/api/agent'"));
        assert!(sh.contains("    x86_64-unknown-linux-gnu) sha256=aa ;;\n"));
        assert!(!sh.contains("bb") && !sh.contains("__"));

        let ps1 = Installer::AGENT_PS1.render(&base, &builds);
        assert!(ps1.contains("$Coordinator = 'http://renderbox.tail1234.ts.net:7420'"));
        assert!(ps1.contains("$AgentSocket = 'ws://renderbox.tail1234.ts.net:7420/api/agent'"));
        assert!(ps1.contains("    'x86_64-pc-windows-gnu' = 'bb'\n"));
        assert!(!ps1.contains("= 'aa'") && !ps1.contains("__"));
    }

    #[test]
    fn mcp_installers_carry_cli_hashes_and_the_coordinator_url() {
        let base = BaseUrl {
            secure: false,
            authority: "renderbox.tail1234.ts.net:7420".into(),
        };
        let builds = [
            build("x86_64-unknown-linux-gnu", AgentOs::Linux, "c1c1"),
            build("x86_64-pc-windows-gnu", AgentOs::Windows, "d2d2"),
        ];

        let sh = Installer::MCP_SH.render(&base, &builds);
        assert!(sh.contains("coordinator='http://renderbox.tail1234.ts.net:7420'"));
        assert!(sh.contains("    x86_64-unknown-linux-gnu) sha256=c1c1 ;;\n"));
        assert!(sh.contains("$coordinator/download/cli/$target"));
        assert!(!sh.contains("d2d2") && !sh.contains("__"));

        let ps1 = Installer::MCP_PS1.render(&base, &builds);
        assert!(ps1.contains("$Coordinator = 'http://renderbox.tail1234.ts.net:7420'"));
        assert!(ps1.contains("    'x86_64-pc-windows-gnu' = 'd2d2'\n"));
        assert!(ps1.contains("$Coordinator/download/cli/$target"));
        assert!(!ps1.contains("c1c1") && !ps1.contains("__"));
    }

    #[tokio::test]
    async fn agent_and_cli_builds_are_listed_and_served_separately() {
        let dir = tempfile::tempdir().unwrap();
        let linux = dir.path().join("x86_64-unknown-linux-gnu");
        let windows = dir.path().join("x86_64-pc-windows-gnu");
        std::fs::create_dir_all(&linux).unwrap();
        std::fs::create_dir_all(&windows).unwrap();
        std::fs::write(linux.join("hosting-gpu-agent"), b"agent").unwrap();
        std::fs::write(linux.join("hosting-gpu"), b"cli").unwrap();
        std::fs::write(windows.join("hosting-gpu.exe"), b"cli.exe").unwrap();
        let state = DistState {
            dist: AgentDist::new(dir.path().into()),
            tailnet: Arc::default(),
            port: 7491,
        };

        let targets = |builds: Vec<AgentBuild>| -> Vec<_> {
            builds.into_iter().map(|b| (b.target, b.sha256)).collect()
        };
        assert_eq!(
            targets(state.dist.builds(Tool::Agent).await.unwrap()),
            [(
                "x86_64-unknown-linux-gnu".to_string(),
                hex::encode(Sha256::digest(b"agent"))
            )]
        );
        assert_eq!(
            targets(state.dist.builds(Tool::Cli).await.unwrap()),
            [
                (
                    "x86_64-unknown-linux-gnu".to_string(),
                    hex::encode(Sha256::digest(b"cli"))
                ),
                (
                    "x86_64-pc-windows-gnu".to_string(),
                    hex::encode(Sha256::digest(b"cli.exe"))
                ),
            ]
        );

        let cli = download_cli(State(state.clone()), Path("x86_64-pc-windows-gnu".into()))
            .await
            .unwrap();
        assert_eq!(
            cli.headers()["content-disposition"],
            "attachment; filename*=UTF-8''hosting%2Dgpu%2Eexe"
        );
        let body = axum::body::to_bytes(cli.into_body(), 64).await.unwrap();
        assert_eq!(&body[..], b"cli.exe");
        let missing = download_agent(State(state), Path("x86_64-pc-windows-gnu".into())).await;
        assert_eq!(missing.unwrap_err().status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn only_known_targets_with_a_binary_are_listed_and_hashes_follow_rebuilds() {
        let dir = tempfile::tempdir().unwrap();
        let write = |rel: &str, bytes: &[u8]| {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        write("x86_64-unknown-linux-gnu/hosting-gpu-agent", b"linux");
        write("x86_64-apple-darwin/hosting-gpu-agent", b"intel mac");
        write("x86_64-pc-windows-gnu/hosting-gpu-agent.exe", b"windows");
        write("x86_64-pc-windows-msvc/hosting-gpu-agent", b"wrong name");
        write("riscv64gc-unknown-linux-gnu/hosting-gpu-agent", b"unknown");
        std::fs::create_dir_all(dir.path().join("aarch64-apple-darwin/hosting-gpu-agent")).unwrap();
        let dist = AgentDist::new(dir.path().into());

        let builds = dist.builds(Tool::Agent).await.unwrap();
        let listed: Vec<_> = builds.iter().map(|b| (b.target.as_str(), b.os)).collect();
        assert_eq!(
            listed,
            [
                ("x86_64-unknown-linux-gnu", AgentOs::Linux),
                ("x86_64-apple-darwin", AgentOs::Macos),
                ("x86_64-pc-windows-gnu", AgentOs::Windows),
            ]
        );
        assert_eq!(builds[0].sha256, hex::encode(Sha256::digest(b"linux")));
        assert_eq!(builds[0].size_bytes, 5);

        write("x86_64-unknown-linux-gnu/hosting-gpu-agent", b"linux v2");
        let rebuilt = dist.builds(Tool::Agent).await.unwrap();
        assert_eq!(rebuilt[0].sha256, hex::encode(Sha256::digest(b"linux v2")));
    }

    #[tokio::test]
    async fn downloads_serve_only_listed_targets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("x86_64-unknown-linux-gnu")).unwrap();
        std::fs::write(
            dir.path()
                .join("x86_64-unknown-linux-gnu/hosting-gpu-agent"),
            b"agent",
        )
        .unwrap();
        let state = DistState {
            dist: AgentDist::new(dir.path().into()),
            tailnet: Arc::default(),
            port: 7491,
        };
        let get = |target: &str| download_agent(State(state.clone()), Path(target.into()));

        let ok = get("x86_64-unknown-linux-gnu").await.unwrap();
        assert_eq!(
            ok.headers()["content-disposition"],
            "attachment; filename*=UTF-8''hosting%2Dgpu%2Dagent"
        );
        let body = axum::body::to_bytes(ok.into_body(), 64).await.unwrap();
        assert_eq!(&body[..], b"agent");

        for target in ["aarch64-apple-darwin", "..", "../x86_64-unknown-linux-gnu"] {
            let err = get(target).await.unwrap_err();
            assert_eq!(err.status(), StatusCode::NOT_FOUND, "{target}");
        }
    }

    #[tokio::test]
    async fn the_android_app_is_listed_and_served_only_once_it_is_published() {
        let dir = tempfile::tempdir().unwrap();
        let state = DistState {
            dist: AgentDist::new(dir.path().into()),
            tailnet: Arc::default(),
            port: 7491,
        };

        let Json(absent) = android_build(State(state.clone())).await.unwrap();
        assert_eq!(absent, None);
        let missing = download_android(State(state.clone())).await.unwrap_err();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        std::fs::create_dir_all(dir.path().join("android")).unwrap();
        std::fs::write(dir.path().join("android/hosting-gpu.apk"), b"PK apk").unwrap();
        let Json(listed) = android_build(State(state.clone())).await.unwrap();
        let listed = listed.unwrap();
        assert_eq!(listed.size_bytes, 6);
        assert!(listed.modified_at > 1_700_000_000_000);
        assert_eq!(listed.version_code, None);
        std::fs::write(dir.path().join("android/hosting-gpu.version"), "42\n").unwrap();
        let Json(listed) = android_build(State(state.clone())).await.unwrap();
        assert_eq!(listed.unwrap().version_code, Some(42));

        let apk = download_android(State(state)).await.unwrap();
        assert_eq!(
            apk.headers()["content-type"],
            "application/vnd.android.package-archive"
        );
        assert_eq!(
            apk.headers()["content-disposition"],
            "attachment; filename*=UTF-8''hosting%2Dgpu%2Eapk"
        );
        let body = axum::body::to_bytes(apk.into_body(), 64).await.unwrap();
        assert_eq!(&body[..], b"PK apk");
    }
}
