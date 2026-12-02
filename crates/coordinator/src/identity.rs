//! Who is calling: the Tailscale login of the connection's peer.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use protocol::{Me, UserLogin};
use serde::Deserialize;
use tokio::process::Command;
use tracing::warn;

const CACHE_FOR: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Identity {
    dev_user: Option<UserLogin>,
    cache: Arc<Mutex<HashMap<IpAddr, (Instant, Me)>>>,
}

#[derive(Deserialize)]
struct WhoIs {
    #[serde(rename = "UserProfile")]
    user: WhoIsUser,
}

#[derive(Deserialize)]
struct WhoIsUser {
    #[serde(rename = "LoginName")]
    login: String,
    #[serde(rename = "DisplayName")]
    display_name: String,
}

impl Identity {
    pub fn new(dev_user: Option<UserLogin>) -> Self {
        Identity {
            dev_user,
            cache: Arc::default(),
        }
    }

    pub async fn resolve(&self, peer: SocketAddr) -> Option<Me> {
        let ip = peer.ip();
        if ip.is_loopback() {
            let login = self.dev_user.clone()?;
            return Some(Me {
                display_name: login.0.clone(),
                login,
            });
        }
        if let Some((at, me)) = self.cache.lock().unwrap().get(&ip)
            && at.elapsed() < CACHE_FOR
        {
            return Some(me.clone());
        }
        match whois(peer).await {
            Ok(me) => {
                self.cache
                    .lock()
                    .unwrap()
                    .insert(ip, (Instant::now(), me.clone()));
                Some(me)
            }
            Err(e) => {
                warn!("whois {peer}: {e:#}");
                None
            }
        }
    }
}

async fn whois(peer: SocketAddr) -> anyhow::Result<Me> {
    let out = Command::new("tailscale")
        .args(["whois", "--json", &peer.to_string()])
        .output()
        .await?;
    anyhow::ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let whois: WhoIs = serde_json::from_slice(&out.stdout)?;
    anyhow::ensure!(!whois.user.login.is_empty(), "empty LoginName");
    Ok(Me {
        login: UserLogin(whois.user.login),
        display_name: whois.user.display_name,
    })
}

/// Puts the caller's `Me` in the request extensions, or answers 401.
pub async fn require_caller(
    State(identity): State<Identity>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request,
    next: Next,
) -> Response {
    match identity.resolve(peer).await {
        Some(me) => {
            request.extensions_mut().insert(me);
            next.run(request).await
        }
        None => (
            StatusCode::UNAUTHORIZED,
            "caller is not a known tailnet user",
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    #[tokio::test]
    async fn dev_user_applies_to_loopback_only() {
        let id = Identity::new(Some(UserLogin("dev@local".into())));
        let local = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 50000);
        let me = id.resolve(local).await.expect("loopback resolves");
        assert_eq!(me.login, UserLogin("dev@local".into()));

        let no_dev = Identity::new(None);
        assert_eq!(no_dev.resolve(local).await, None);

        // RFC 5737 TEST-NET address: never a Tailscale peer, must not fall back to dev_user.
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 50000);
        assert_eq!(id.resolve(remote).await, None);
    }
}
