//! This machine's own name and address on the tailnet.

use std::net::Ipv4Addr;

use anyhow::Context;
use protocol::CoordinatorInfo;
use serde::Deserialize;
use tokio::process::Command;

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "Self")]
    me: SelfNode,
}

#[derive(Deserialize)]
struct SelfNode {
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(rename = "TailscaleIPs", default)]
    ips: Option<Vec<String>>,
}

pub async fn self_info() -> anyhow::Result<CoordinatorInfo> {
    let out = Command::new("tailscale")
        .args(["status", "--json"])
        .output()
        .await
        .context("running `tailscale status --json`; pass --listen to skip it")?;
    anyhow::ensure!(
        out.status.success(),
        "`tailscale status --json` failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    parse_status(&out.stdout)
}

fn parse_status(json: &[u8]) -> anyhow::Result<CoordinatorInfo> {
    let Status { me } = serde_json::from_slice(json)?;
    let dns_name = me.dns_name.trim_end_matches('.');
    Ok(CoordinatorInfo {
        dns_name: Some(dns_name.to_owned()).filter(|name| !name.is_empty()),
        tailscale_ipv4: me
            .ips
            .into_iter()
            .flatten()
            .find(|ip| ip.parse::<Ipv4Addr>().is_ok()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dns_name_loses_its_trailing_dot_and_the_ipv4_is_picked_out() {
        let json = br#"{"Version":"1.90.0","Self":{"HostName":"renderbox",
            "DNSName":"renderbox.tail1234.ts.net.",
            "TailscaleIPs":["fd7a:115c:a1e0::1","100.64.0.7"]},
            "MagicDNSSuffix":"tail1234.ts.net"}"#;
        assert_eq!(
            parse_status(json).unwrap(),
            CoordinatorInfo {
                dns_name: Some("renderbox.tail1234.ts.net".into()),
                tailscale_ipv4: Some("100.64.0.7".into()),
            }
        );
    }

    #[test]
    fn a_logged_out_node_has_neither() {
        let json = br#"{"BackendState":"NeedsLogin","Self":{"DNSName":"","TailscaleIPs":null}}"#;
        assert_eq!(parse_status(json).unwrap(), CoordinatorInfo::default());
    }

    #[test]
    fn output_without_a_self_node_is_an_error() {
        assert!(parse_status(br#"{"BackendState":"Stopped"}"#).is_err());
    }
}
