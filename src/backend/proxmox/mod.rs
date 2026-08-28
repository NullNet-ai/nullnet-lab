//! Proxmox VE adapter. Auth is a static API token (`user@realm!tokenid=secret`,
//! generated via the Proxmox UI/CLI — see README for how), sent as an
//! `Authorization: PVEAPIToken=...` header. No ticket/cookie/CSRF flow, since
//! token auth doesn't need one.

use async_trait::async_trait;
use serde::Deserialize;

use super::{Backend, BackendState, BackendStatus};

/// Non-secret Proxmox-specific settings — the `Backend` row's plain `config`
/// JSON (see `db::backends::BackendRepository::create`).
#[derive(Deserialize)]
struct ProxmoxConfig {
    /// The Proxmox node name this backend targets (a Proxmox cluster can
    /// have several; nullnet-lab's `Backend` row is scoped to one).
    node: String,
}

pub(crate) struct ProxmoxBackend {
    client: reqwest::Client,
    /// Base URL, e.g. `https://10.88.111.10:8006` — no trailing slash.
    api_url: String,
    node: String,
    /// Full `Authorization` header value, e.g.
    /// `PVEAPIToken=root@pam!nullnetlab=<secret>`.
    auth_header: String,
}

impl ProxmoxBackend {
    pub(crate) fn new(api_url: &str, credential: &str, config: &str) -> anyhow::Result<Self> {
        let ProxmoxConfig { node } = serde_json::from_str(config)
            .map_err(|e| anyhow::anyhow!("invalid proxmox config: {e}"))?;
        anyhow::ensure!(
            !credential.trim().is_empty(),
            "proxmox backend requires an API token (user@realm!tokenid=secret)"
        );

        let client = reqwest::Client::builder()
            // Proxmox ships a self-signed cert by default and most homelab
            // installs (this one included) never replace it with a CA-signed
            // one — accepting that is the whole point of this adapter
            // working against a real box rather than only ever a mock.
            .danger_accept_invalid_certs(true)
            .timeout(std::time::Duration::from_secs(8))
            .build()?;

        Ok(Self {
            client,
            api_url: api_url.trim_end_matches('/').to_string(),
            node,
            auth_header: format!("PVEAPIToken={}", credential.trim()),
        })
    }
}

#[derive(Deserialize)]
struct NodesResponse {
    data: Vec<NodeEntry>,
}

#[derive(Deserialize)]
struct NodeEntry {
    node: String,
    status: String,
    cpu: Option<f64>,
    mem: Option<u64>,
    maxmem: Option<u64>,
    disk: Option<u64>,
    maxdisk: Option<u64>,
    uptime: Option<u64>,
}

#[async_trait]
impl Backend for ProxmoxBackend {
    fn kind(&self) -> &'static str {
        "proxmox"
    }

    async fn status(&self) -> anyhow::Result<BackendStatus> {
        let url = format!("{}/api2/json/nodes", self.api_url);
        let response = match self
            .client
            .get(&url)
            .header("Authorization", &self.auth_header)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return Ok(BackendStatus::not_online(
                    BackendState::Unreachable,
                    e.to_string(),
                ));
            }
        };

        let http_status = response.status();
        if http_status == reqwest::StatusCode::UNAUTHORIZED
            || http_status == reqwest::StatusCode::FORBIDDEN
        {
            return Ok(BackendStatus::not_online(
                BackendState::AuthorizationRejected,
                format!("HTTP {http_status}: token rejected"),
            ));
        }
        if !http_status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Ok(BackendStatus::not_online(
                BackendState::Error,
                format!("HTTP {http_status}: {body}"),
            ));
        }

        let body = match response.text().await {
            Ok(b) => b,
            Err(e) => {
                return Ok(BackendStatus::not_online(
                    BackendState::Error,
                    format!("failed to read response: {e}"),
                ));
            }
        };
        Ok(parse_status(&body, &self.node))
    }
}

/// Pulled out of `status` so it can be exercised against real captured
/// fixtures (see tests below) without needing a live request.
fn parse_status(body: &str, node: &str) -> BackendStatus {
    let parsed: NodesResponse = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(e) => {
            return BackendStatus::not_online(
                BackendState::Error,
                format!("unexpected response shape: {e}"),
            );
        }
    };

    let Some(entry) = parsed.data.into_iter().find(|n| n.node == node) else {
        return BackendStatus::not_online(
            BackendState::Misconfigured,
            format!("node '{node}' not found on this Proxmox instance"),
        );
    };

    if entry.status != "online" {
        return BackendStatus::not_online(
            BackendState::Offline,
            format!("proxmox reports node '{node}' as '{}'", entry.status),
        );
    }

    BackendStatus {
        state: BackendState::Online,
        error: None,
        cpu: entry.cpu,
        mem_used_bytes: entry.mem,
        mem_total_bytes: entry.maxmem,
        disk_used_bytes: entry.disk,
        disk_total_bytes: entry.maxdisk,
        uptime_secs: entry.uptime,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured verbatim from a real Proxmox VE 8 box's
    // `GET /api2/json/nodes` (token-authenticated) — see
    // tests/proxmox-backend-scenarios.md for how these were obtained.
    const REAL_NODES_RESPONSE: &str = r#"{"data":[{"ssl_fingerprint":"F1:EA:7E:A9:8E:31:F4:13:23:48:23:08:AF:72:DE:B1:25:0E:90:91:8F:14:53:80:F2:1E:EA:C7:10:99:3D:1A","id":"node/proxmox","cpu":0.000868378613075301,"status":"online","type":"node","node":"proxmox","level":"","maxmem":33415245824,"disk":19582246912,"mem":10528567296,"maxcpu":16,"uptime":279653,"maxdisk":100861726720}]}"#;

    #[test]
    fn parses_real_online_response() {
        let status = parse_status(REAL_NODES_RESPONSE, "proxmox");
        assert_eq!(status.state, BackendState::Online);
        assert_eq!(status.error, None);
        assert_eq!(status.mem_total_bytes, Some(33415245824));
        assert_eq!(status.uptime_secs, Some(279653));
    }

    #[test]
    fn reports_misconfigured_when_node_name_does_not_match() {
        let status = parse_status(REAL_NODES_RESPONSE, "does-not-exist");
        assert_eq!(status.state, BackendState::Misconfigured);
        assert!(status.error.unwrap().contains("does-not-exist"));
    }

    #[test]
    fn reports_offline_when_proxmox_itself_says_so() {
        let body = REAL_NODES_RESPONSE.replace(r#""status":"online""#, r#""status":"offline""#);
        let status = parse_status(&body, "proxmox");
        assert_eq!(status.state, BackendState::Offline);
    }

    #[test]
    fn reports_error_on_malformed_body() {
        let status = parse_status("not json", "proxmox");
        assert_eq!(status.state, BackendState::Error);
    }

    #[test]
    fn config_requires_node_field() {
        assert!(ProxmoxBackend::new("https://pve.local:8006", "tok", "{}").is_err());
    }

    #[test]
    fn rejects_empty_credential() {
        assert!(ProxmoxBackend::new("https://pve.local:8006", "", r#"{"node":"pve"}"#).is_err());
    }
}
