//! Agent binaries from `--agent-dir` and the install scripts that fetch them,
//! so sharing a GPU needs neither the repo nor Rust.

use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header::HOST, uri::Authority},
    response::{IntoResponse, Response},
    routing::get,
};
use protocol::{AgentArch, AgentBuild, AgentOs, CoordinatorInfo};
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
const SCRIPT_MIME: &str = "text/plain; charset=utf-8";

/// `<dir>/<target>/hosting-gpu-agent[.exe]`, rescanned on every request so a
/// fresh build shows up without a restart. Hashes are kept until the file changes.
#[derive(Clone)]
pub struct AgentDist {
    dir: Arc<PathBuf>,
    hashes: Arc<Mutex<HashMap<&'static str, (FileStamp, String)>>>,
}

type FileStamp = (u64, Option<SystemTime>);

#[derive(Clone)]
struct DistState {
    dist: AgentDist,
    tailnet: Arc<CoordinatorInfo>,
    port: u16,
}

pub fn routes(dist: AgentDist, tailnet: CoordinatorInfo, port: u16) -> Router {
    Router::new()
        .route("/api/agent/builds", get(builds))
        .route("/download/agent/{target}", get(download))
        .route("/install.sh", get(install_sh))
        .route("/install.ps1", get(install_ps1))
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

    fn binary_path(&self, target: &str, os: AgentOs) -> PathBuf {
        self.dir.join(target).join(binary_name(os))
    }

    async fn open_build(
        &self,
        target: &str,
        os: AgentOs,
    ) -> io::Result<Option<(File, std::fs::Metadata)>> {
        let path = self.binary_path(target, os);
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

    async fn builds(&self) -> io::Result<Vec<AgentBuild>> {
        let mut builds = Vec::new();
        for &(target, os, arch) in TARGETS {
            let Some((file, meta)) = self.open_build(target, os).await? else {
                continue;
            };
            let stamp = (meta.len(), meta.modified().ok());
            let cached = self.hashes.lock().unwrap().get(target).cloned();
            let sha256 = match cached {
                Some((at, sha256)) if at == stamp => sha256,
                _ => {
                    let sha256 = sha256_file(file).await?;
                    self.hashes
                        .lock()
                        .unwrap()
                        .insert(target, (stamp, sha256.clone()));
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

fn binary_name(os: AgentOs) -> &'static str {
    match os {
        AgentOs::Windows => "hosting-gpu-agent.exe",
        AgentOs::Linux | AgentOs::Macos => "hosting-gpu-agent",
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

async fn builds(State(s): State<DistState>) -> Result<Json<Vec<AgentBuild>>, Response> {
    Ok(Json(s.dist.builds().await.map_err(internal)?))
}

async fn download(
    State(s): State<DistState>,
    Path(target): Path<String>,
) -> Result<Response, Response> {
    let missing = || (StatusCode::NOT_FOUND, "no agent build for that target").into_response();
    let &(target, os, _) = TARGETS
        .iter()
        .find(|(triple, _, _)| *triple == target)
        .ok_or_else(missing)?;
    let (file, _) = s
        .dist
        .open_build(target, os)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    file_response(file, "application/octet-stream", Some(binary_name(os)))
        .await
        .map_err(IntoResponse::into_response)
}

async fn install_sh(State(s): State<DistState>, headers: HeaderMap) -> Result<Response, Response> {
    script(s, &headers, Script::Sh).await
}

async fn install_ps1(State(s): State<DistState>, headers: HeaderMap) -> Result<Response, Response> {
    script(s, &headers, Script::Ps1).await
}

#[derive(Clone, Copy)]
enum Script {
    Sh,
    Ps1,
}

async fn script(s: DistState, headers: &HeaderMap, kind: Script) -> Result<Response, Response> {
    let base = BaseUrl::for_request(&s.tailnet, s.port, headers).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "no Host header to build links from",
        )
            .into_response()
    })?;
    let builds = s.dist.builds().await.map_err(internal)?;
    let text = match kind {
        Script::Sh => render_sh(&base, &builds),
        Script::Ps1 => render_ps1(&base, &builds),
    };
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

fn render(template: &str, base: &BaseUrl, builds: String) -> String {
    template
        .replace("__BUILDS__", &builds)
        .replace("__COORDINATOR_HTTP__", &base.http())
        .replace("__AGENT_SOCKET__", &base.agent_socket())
}

/// Arms of a `case "$target" in` that set `sha256`.
fn render_sh(base: &BaseUrl, builds: &[AgentBuild]) -> String {
    let arms = builds
        .iter()
        .filter(|b| b.os != AgentOs::Windows)
        .map(|b| format!("    {}) sha256={} ;;\n", b.target, b.sha256))
        .collect();
    render(INSTALL_SH, base, arms)
}

/// Entries of a target to SHA-256 hashtable.
fn render_ps1(base: &BaseUrl, builds: &[AgentBuild]) -> String {
    let entries = builds
        .iter()
        .filter(|b| b.os == AgentOs::Windows)
        .map(|b| format!("    '{}' = '{}'\n", b.target, b.sha256))
        .collect();
    render(INSTALL_PS1, base, entries)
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

        let sh = render_sh(&base, &builds);
        assert!(sh.contains("coordinator='http://renderbox.tail1234.ts.net:7420'"));
        assert!(sh.contains("agent_socket='ws://renderbox.tail1234.ts.net:7420/api/agent'"));
        assert!(sh.contains("    x86_64-unknown-linux-gnu) sha256=aa ;;\n"));
        assert!(!sh.contains("bb") && !sh.contains("__"));

        let ps1 = render_ps1(&base, &builds);
        assert!(ps1.contains("$Coordinator = 'http://renderbox.tail1234.ts.net:7420'"));
        assert!(ps1.contains("$AgentSocket = 'ws://renderbox.tail1234.ts.net:7420/api/agent'"));
        assert!(ps1.contains("    'x86_64-pc-windows-gnu' = 'bb'\n"));
        assert!(!ps1.contains("= 'aa'") && !ps1.contains("__"));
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

        let builds = dist.builds().await.unwrap();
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
        let rebuilt = dist.builds().await.unwrap();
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
        let get = |target: &str| download(State(state.clone()), Path(target.into()));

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
}
