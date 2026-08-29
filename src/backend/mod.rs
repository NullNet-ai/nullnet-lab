// `kind` still has no caller in production code today (only the DB row's
// own `kind` column, read separately, is used for display/dispatch) —
// everything else on `Backend` does now. Re-check before removing this once
// `kind()` gets a real caller.
#![allow(dead_code)]

mod proxmox;
pub(crate) mod ssh_key;

pub(crate) use proxmox::ProxmoxBackend;

use async_trait::async_trait;
use serde::Serialize;

use crate::db::Db;

/// Abstraction over "a place nullnet-lab can deploy nodes onto." Today only
/// [`ProxmoxBackend`] exists, and even that only proves connectivity
/// (`status`) — a future backend kind (a second Proxmox cluster, some other
/// hypervisor, ...) is a new struct implementing this same trait in its own
/// submodule, added as a new arm in [`from_kind`].
#[async_trait]
pub(crate) trait Backend: Send + Sync {
    /// Short, human-readable identifier (for logging/status/persistence),
    /// e.g. "proxmox".
    fn kind(&self) -> &'static str;

    /// Checks connectivity and pulls whatever live stats the backend
    /// exposes. Never errors just because the remote side is unreachable, a
    /// credential was rejected, or the configured resource doesn't exist —
    /// those are all legitimate non-`Online` [`BackendState`]s, not
    /// application errors. `Err` is reserved for this call itself being
    /// impossible to make (e.g. malformed internal state).
    async fn status(&self) -> anyhow::Result<BackendStatus>;

    /// Provisions a golden VM template on this backend — the base image
    /// future nodes get cloned from — updating `template_id`'s
    /// `golden_templates` row in `db` as it progresses (status +
    /// step-by-step log), same convention as `Builder::build`. Unlike
    /// `status`, a real failure (network unreachable mid-job, a step the
    /// backend can't do) is reported as `Err` — the caller is responsible
    /// for recording it as the row's `error_message`, not this method.
    async fn provision_golden_template(&self, db: &Db, template_id: &str) -> anyhow::Result<()>;

    /// Tears down whatever a golden-template job created on this backend for
    /// `vmid` (recorded in the `golden_templates` row as soon as one is
    /// allocated, not just at success — see `provision_golden_template`'s
    /// implementation) — a fully converted `ready` template exactly as much
    /// as a `provisioning` VM cancelled mid-flight. Called by
    /// `api::backends::delete_backend` whenever a backend being deleted has
    /// any recorded `vmid` at all, regardless of the job's final status,
    /// right after aborting its background task if one is still running —
    /// the DB row itself needs no update here, since deleting the backend
    /// cascades it away regardless. Best-effort and infallible on purpose:
    /// a job could have been interrupted or failed at any point, so
    /// "nothing there yet", "already gone", and "a real running template"
    /// are all normal outcomes, not errors worth surfacing.
    async fn cleanup_golden_template(&self, vmid: i64);

    /// Clones a node off this backend's `ready` golden template and boots
    /// it, updating `node_id`'s `nodes` row as it progresses (status +
    /// step-by-step log, `remote_ref`, discovered `ip`, generated SSH
    /// keypair) — same "update the db row as you go" convention as
    /// `provision_golden_template`. Errors (rather than a status field) if
    /// this backend has no `ready` golden template — `api::nodes::create_node`
    /// is expected to have already checked that before even inserting the
    /// `pending` row, but this re-checks rather than trusting that.
    async fn provision_node(&self, db: &Db, node_id: &str) -> anyhow::Result<()>;

    /// Tears down whatever `provision_node` created for a node identified by
    /// its backend-specific `remote_ref` (recorded as soon as it's
    /// allocated, not just at success — same reasoning as
    /// `cleanup_golden_template`). Same best-effort, infallible-on-purpose
    /// contract: "nothing there yet", "already gone", and "a real running
    /// node" are all normal outcomes, not errors worth surfacing.
    async fn destroy_node(&self, remote_ref: &str);

    /// Starts, stops, or power-cycles an already-provisioned node.
    async fn set_node_power(&self, remote_ref: &str, action: NodePowerAction)
    -> anyhow::Result<()>;
}

/// Lifecycle control for an already-provisioned node — deliberately just
/// the VM-level power state (Phase 5's scope); controlling the nullnet
/// *service* running on top of it (restart after a redeploy, per AGENTS.md
/// Gate 3) is Phase 6's concern, once something is actually deployed there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodePowerAction {
    Start,
    Stop,
    /// A full power-cycle (stop then start), not an in-guest ACPI reboot
    /// request — deterministic regardless of what's actually running inside
    /// the guest yet.
    Restart,
}

/// The distinguishable ways a backend health check can come back — kept as
/// separate states (not just online/offline) because each points the
/// operator at a different fix: a rejected token needs re-issuing, a
/// misconfigured node name needs correcting, a genuinely unreachable host
/// needs a network check, and so on.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BackendState {
    /// Reachable, authenticated, and the backend reports itself up.
    Online,
    /// Reachable, authenticated, but the backend itself reports the
    /// configured resource (e.g. a Proxmox node) as not up.
    Offline,
    /// Got a response, but the credential was rejected (401/403) — likely
    /// revoked, expired, or missing the needed privilege.
    AuthorizationRejected,
    /// Got a valid, authenticated response, but the configured resource
    /// (e.g. a node name) doesn't exist on this backend.
    Misconfigured,
    /// Couldn't complete a request at all — DNS/connection/TLS/timeout
    /// failure, before any response was ever received.
    Unreachable,
    /// Got a response, but it was neither a recognized error above nor a
    /// well-formed success — an unexpected API shape or server-side error.
    Error,
}

/// Live connectivity/health snapshot for one backend. `error` carries the
/// human-readable reason whenever `state` isn't `Online` — and, rarely, a
/// non-fatal note even when it is (e.g. Proxmox reporting a node online but
/// omitting its stats for an under-privileged token).
#[derive(Serialize, Debug, Clone)]
pub(crate) struct BackendStatus {
    pub(crate) state: BackendState,
    pub(crate) error: Option<String>,
    pub(crate) cpu: Option<f64>,
    pub(crate) mem_used_bytes: Option<u64>,
    pub(crate) mem_total_bytes: Option<u64>,
    pub(crate) disk_used_bytes: Option<u64>,
    pub(crate) disk_total_bytes: Option<u64>,
    pub(crate) uptime_secs: Option<u64>,
}

impl BackendStatus {
    /// A backend that isn't `Online`, with `reason` as the human-readable
    /// cause and every stat unknown (we didn't get far enough to have any).
    pub(crate) fn not_online(state: BackendState, reason: impl Into<String>) -> Self {
        debug_assert_ne!(
            state,
            BackendState::Online,
            "use a real stats-bearing value for Online"
        );
        Self {
            state,
            error: Some(reason.into()),
            cpu: None,
            mem_used_bytes: None,
            mem_total_bytes: None,
            disk_used_bytes: None,
            disk_total_bytes: None,
            uptime_secs: None,
        }
    }
}

/// All backend kinds known today. Kept next to `from_kind` so the two can't
/// drift apart.
pub(crate) const KNOWN_KINDS: &[&str] = &["proxmox"];

/// Constructs a `Backend` from a DB row's `kind`/`api_url`/decrypted
/// `credential`/`config` (the latter two are the `Backend` row's own
/// `credential_enc` decrypted, and `config` verbatim — see
/// `db::backends::BackendRepository::create`).
pub(crate) fn from_kind(
    kind: &str,
    api_url: &str,
    credential: &str,
    config: &str,
) -> anyhow::Result<Box<dyn Backend>> {
    match kind {
        "proxmox" => Ok(Box::new(ProxmoxBackend::new(api_url, credential, config)?)),
        other => anyhow::bail!("unknown backend kind '{other}' (known: {KNOWN_KINDS:?})"),
    }
}

/// A canonical identity string for "the real thing this `(kind, api_url,
/// config)` points at" — same physical target under two different names
/// (or two different tokens) still collides here. Used by
/// `api::backends::create_backend` to reject a registration that duplicates
/// an existing one, before it ever gets a confusingly separate row.
pub(crate) fn target_key(kind: &str, api_url: &str, config: &str) -> anyhow::Result<String> {
    match kind {
        "proxmox" => proxmox::target_key(api_url, config),
        other => anyhow::bail!("unknown backend kind '{other}' (known: {KNOWN_KINDS:?})"),
    }
    .map(|key| format!("{kind}:{key}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_kind_accepts_proxmox_and_rejects_unknown() {
        assert_eq!(
            from_kind(
                "proxmox",
                "https://pve.local:8006",
                "tok",
                r#"{"node":"pve"}"#
            )
            .unwrap()
            .kind(),
            "proxmox"
        );
        assert!(from_kind("vsphere", "https://x", "tok", "{}").is_err());
    }
}
