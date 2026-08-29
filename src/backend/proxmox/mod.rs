//! Proxmox VE adapter. Auth is a static API token (`user@realm!tokenid=secret`,
//! generated via the Proxmox UI/CLI — see README for how), sent as an
//! `Authorization: PVEAPIToken=...` header. No ticket/cookie/CSRF flow, since
//! token auth doesn't need one.

mod api;
mod golden_template;
mod node;

use async_trait::async_trait;
use serde::Deserialize;

use super::{Backend, BackendState, BackendStatus, NodePowerAction};
use crate::db::Db;

/// Non-secret Proxmox-specific settings — the `Backend` row's plain `config`
/// JSON (see `db::backends::BackendRepository::create`).
#[derive(Deserialize)]
struct ProxmoxConfig {
    /// The Proxmox node name this backend targets (a Proxmox cluster can
    /// have several; nullnet-lab's `Backend` row is scoped to one).
    node: String,
    /// Static network the one-off golden-template provisioning VM boots
    /// with. `None` (the default) means the provisioning VM boots with plain
    /// DHCP, same as Proxmox's own cloud-init default when `ipconfig0` is
    /// omitted — set this only for a network where DHCP doesn't actually
    /// work (this lab's bridge is one such case — see [`GoldenTemplateNetwork`]
    /// and TODO.md).
    #[serde(default)]
    golden_template: Option<GoldenTemplateNetwork>,
    /// Storage holding the downloaded cloud image + our cidata ISO.
    #[serde(default = "default_image_storage")]
    image_storage: String,
    /// Storage the golden template's own disk is created on.
    #[serde(default = "default_disk_storage")]
    disk_storage: String,
    /// Network bridge the golden template's (and future nodes') NIC
    /// attaches to.
    #[serde(default = "default_bridge")]
    bridge: String,
}

fn default_image_storage() -> String {
    "local".to_string()
}

fn default_disk_storage() -> String {
    "local-lvm".to_string()
}

fn default_bridge() -> String {
    "vmbr0".to_string()
}

/// Static network override for the one-off VM the golden-template job boots
/// to install software (see `golden_template::provision`) — never used for
/// real nodes cloned from the finished template, only this bootstrap VM.
/// Only needed when DHCP doesn't actually work on this backend's network;
/// Proxmox's own cloud-init defaults to DHCP whenever `ipconfig0` is
/// omitted, and that's what the provisioning VM does too unless this is
/// set. Confirmed live that this lab's own bridge is one such case (no
/// DHCP lease at all for a guest VM, even though the Proxmox host itself
/// has full connectivity — see TODO.md's Phase 5 golden-template topology);
/// nothing about that is assumed to be true elsewhere.
#[derive(Deserialize, Clone)]
pub(crate) struct GoldenTemplateNetwork {
    /// e.g. `10.88.111.50/24` — must be free; nothing checks that.
    pub(crate) ip_cidr: String,
    pub(crate) gateway: String,
    #[serde(default = "default_dns")]
    pub(crate) dns: Vec<String>,
}

fn default_dns() -> Vec<String> {
    vec!["1.1.1.1".to_string(), "8.8.8.8".to_string()]
}

pub(crate) struct ProxmoxBackend {
    client: reqwest::Client,
    /// Base URL, e.g. `https://10.88.111.10:8006` — no trailing slash.
    api_url: String,
    node: String,
    /// Full `Authorization` header value, e.g.
    /// `PVEAPIToken=root@pam!nullnetlab=<secret>`.
    auth_header: String,
    golden_template_network: Option<GoldenTemplateNetwork>,
    image_storage: String,
    disk_storage: String,
    bridge: String,
}

/// Canonical identity for "which real Proxmox node this points at" — same
/// host + same node name is the same target, regardless of what name or
/// token the operator registered it under. Used to catch a duplicate
/// registration before it happens (see `backend::target_key`).
pub(crate) fn target_key(api_url: &str, config: &str) -> anyhow::Result<String> {
    let ProxmoxConfig { node, .. } =
        serde_json::from_str(config).map_err(|e| anyhow::anyhow!("invalid proxmox config: {e}"))?;
    let normalized_url = api_url.trim().trim_end_matches('/').to_lowercase();
    Ok(format!("{normalized_url}::{node}"))
}

impl ProxmoxBackend {
    pub(crate) fn new(api_url: &str, credential: &str, config: &str) -> anyhow::Result<Self> {
        let ProxmoxConfig {
            node,
            golden_template,
            image_storage,
            disk_storage,
            bridge,
        } = serde_json::from_str(config)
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
            // Golden-template provisioning polls long-running Proxmox tasks
            // (image download, package install boot) over many minutes, but
            // each individual request is still just a quick status check —
            // the 8s timeout below is about a single HTTP round-trip, not
            // the job as a whole (see `golden_template::provision`'s own
            // polling loop for that).
            .timeout(std::time::Duration::from_secs(8))
            .build()?;

        Ok(Self {
            client,
            api_url: api_url.trim_end_matches('/').to_string(),
            node,
            auth_header: format!("PVEAPIToken={}", credential.trim()),
            golden_template_network: golden_template,
            image_storage,
            disk_storage,
            bridge,
        })
    }
}

#[derive(Deserialize)]
struct NodesResponse {
    data: Vec<NodeTopology>,
}

#[derive(Deserialize)]
struct NodeTopology {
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

    async fn provision_golden_template(&self, db: &Db, template_id: &str) -> anyhow::Result<()> {
        golden_template::provision(self, db, template_id, self.golden_template_network.as_ref())
            .await
    }

    async fn cleanup_golden_template(&self, vmid: i64) {
        golden_template::cancel_and_cleanup(self, vmid).await;
    }

    async fn provision_node(&self, db: &Db, node_id: &str) -> anyhow::Result<()> {
        node::provision(self, db, node_id).await
    }

    async fn destroy_node(&self, remote_ref: &str) {
        node::destroy(self, remote_ref).await;
    }

    async fn set_node_power(
        &self,
        remote_ref: &str,
        action: NodePowerAction,
    ) -> anyhow::Result<()> {
        node::set_power(self, remote_ref, action).await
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

    let Some(topology) = parsed.data.into_iter().find(|n| n.node == node) else {
        return BackendStatus::not_online(
            BackendState::Misconfigured,
            format!("node '{node}' not found on this Proxmox instance"),
        );
    };

    if topology.status != "online" {
        return BackendStatus::not_online(
            BackendState::Offline,
            format!("proxmox reports node '{node}' as '{}'", topology.status),
        );
    }

    // Proxmox's `/nodes` list silently omits cpu/mem/disk/uptime (rather
    // than erroring) for a token that lacks `Sys.Audit` on the node —
    // confirmed for real against a deliberately unprivileged token, which
    // got back only `status`/`id`/`node`/`type`. Still genuinely online (we
    // got a real authenticated response naming this exact node), so the
    // state stays `Online` — but a blank stats row would otherwise look
    // like a bug rather than a fixable permission gap, so name it.
    let all_stats_missing = topology.cpu.is_none()
        && topology.mem.is_none()
        && topology.maxmem.is_none()
        && topology.disk.is_none()
        && topology.maxdisk.is_none()
        && topology.uptime.is_none();

    BackendStatus {
        state: BackendState::Online,
        error: all_stats_missing.then(|| {
            "online, but the token has no stats visibility — grant it Sys.Audit on this node to see cpu/mem/disk/uptime".to_string()
        }),
        cpu: topology.cpu,
        mem_used_bytes: topology.mem,
        mem_total_bytes: topology.maxmem,
        disk_used_bytes: topology.disk,
        disk_total_bytes: topology.maxdisk,
        uptime_secs: topology.uptime,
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

    // Captured verbatim from the same box, queried with a deliberately
    // unprivileged (`privsep=1`, no ACL) token — confirmed live that
    // Proxmox omits cpu/mem/disk/uptime entirely rather than erroring or
    // reporting the node non-online.
    const REAL_UNPRIVILEGED_RESPONSE: &str = r#"{"data":[{"status":"online","id":"node/proxmox","level":"","ssl_fingerprint":"F1:EA:7E:A9:8E:31:F4:13:23:48:23:08:AF:72:DE:B1:25:0E:90:91:8F:14:53:80:F2:1E:EA:C7:10:99:3D:1A","type":"node","node":"proxmox"}]}"#;

    #[test]
    fn stays_online_but_flags_missing_stats_for_an_unprivileged_token() {
        let status = parse_status(REAL_UNPRIVILEGED_RESPONSE, "proxmox");
        assert_eq!(status.state, BackendState::Online);
        assert!(status.mem_total_bytes.is_none());
        assert!(status.error.unwrap().contains("Sys.Audit"));
    }

    #[test]
    fn target_key_ignores_trailing_slash_and_case() {
        let a = target_key("https://10.0.0.5:8006", r#"{"node":"pve"}"#).unwrap();
        let b = target_key("HTTPS://10.0.0.5:8006/", r#"{"node":"pve"}"#).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn target_key_differs_by_node() {
        let a = target_key("https://10.0.0.5:8006", r#"{"node":"pve1"}"#).unwrap();
        let b = target_key("https://10.0.0.5:8006", r#"{"node":"pve2"}"#).unwrap();
        assert_ne!(a, b);
    }
}
