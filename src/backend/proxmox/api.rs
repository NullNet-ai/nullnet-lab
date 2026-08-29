//! Shared Proxmox REST plumbing — pulled out of `golden_template.rs` once
//! `node.rs` needed the exact same HTTP helpers (auth header, `/api2/json`
//! prefix, UPID task polling). Nothing here is golden-template- or
//! node-lifecycle-specific; both modules build on top of this.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::ProxmoxBackend;

/// Sensible default for a Proxmox write endpoint that's usually fast
/// (config changes, start/stop, clone-metadata-only steps) — a caller doing
/// something known to be slower (an image download, a full clone with real
/// disk copy) passes its own, longer timeout to `poll_task` instead.
pub(super) const DEFAULT_TASK_TIMEOUT: Duration = Duration::from_secs(60);
const TASK_POLL_INTERVAL: Duration = Duration::from_millis(500);

async fn check_response(response: reqwest::Response) -> anyhow::Result<Value> {
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("request failed");
        anyhow::bail!("proxmox API error (HTTP {status}): {message}");
    }
    Ok(body)
}

/// Proxmox's actual REST API lives under `/api2/json`, not at the plain host
/// root — `backend.api_url` is just the bare `https://host:8006` base (see
/// `ProxmoxBackend::new`), so every request built here needs this prefix
/// added explicitly. Missed here originally (this module's helpers built
/// bare-root URLs while `status()` in `mod.rs` correctly included the
/// prefix) — caught the first time this code actually ran against a live
/// Proxmox instance rather than only unit tests, where every request
/// 500'd at the very first step.
pub(super) fn api_path(backend: &ProxmoxBackend, path: &str) -> String {
    format!("{}/api2/json{path}", backend.api_url)
}

pub(super) async fn api_get(backend: &ProxmoxBackend, path: &str) -> anyhow::Result<Value> {
    let response = backend
        .client
        .get(api_path(backend, path))
        .header("Authorization", &backend.auth_header)
        .send()
        .await?;
    check_response(response).await
}

pub(super) async fn api_post(
    backend: &ProxmoxBackend,
    path: &str,
    form: &[(&str, &str)],
) -> anyhow::Result<Value> {
    let response = backend
        .client
        .post(api_path(backend, path))
        .header("Authorization", &backend.auth_header)
        .form(form)
        .send()
        .await?;
    check_response(response).await
}

pub(super) async fn api_put(
    backend: &ProxmoxBackend,
    path: &str,
    form: &[(&str, &str)],
) -> anyhow::Result<Value> {
    let response = backend
        .client
        .put(api_path(backend, path))
        .header("Authorization", &backend.auth_header)
        .form(form)
        .send()
        .await?;
    check_response(response).await
}

pub(super) async fn api_delete(backend: &ProxmoxBackend, path: &str) -> anyhow::Result<Value> {
    let response = backend
        .client
        .delete(api_path(backend, path))
        .header("Authorization", &backend.auth_header)
        .send()
        .await?;
    check_response(response).await
}

pub(super) async fn api_upload(
    backend: &ProxmoxBackend,
    path: &str,
    content: &str,
    filename: &str,
    bytes: Vec<u8>,
) -> anyhow::Result<Value> {
    // Proxmox's upload endpoint is unusual: the multipart field carrying the
    // bytes is itself named "filename" (its own `Content-Disposition`
    // filename attribute becomes the target name in storage) — verified
    // live, this isn't a separate "filename" text field alongside it.
    let part = reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string());
    let form = reqwest::multipart::Form::new()
        .text("content", content.to_string())
        .part("filename", part);
    let response = backend
        .client
        .post(api_path(backend, path))
        .header("Authorization", &backend.auth_header)
        .multipart(form)
        .send()
        .await?;
    check_response(response).await
}

/// Most Proxmox write endpoints hand back either a UPID (async task — wait
/// for it) or `null` (already applied synchronously) — this makes the two
/// cases uniform for callers.
pub(super) async fn run_and_wait(
    backend: &ProxmoxBackend,
    data: Value,
    timeout: Duration,
) -> anyhow::Result<()> {
    match data.as_str() {
        Some(upid) if upid.starts_with("UPID:") => poll_task(backend, upid, timeout).await,
        _ => Ok(()),
    }
}

pub(super) async fn poll_task(
    backend: &ProxmoxBackend,
    upid: &str,
    timeout: Duration,
) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/tasks/{upid}/status", backend.node);
    let deadline = Instant::now() + timeout;
    loop {
        let body = api_get(backend, &path).await?;
        let data = body.get("data").cloned().unwrap_or(Value::Null);
        let status = data.get("status").and_then(Value::as_str).unwrap_or("");
        if status == "stopped" {
            return match data.get("exitstatus").and_then(Value::as_str) {
                Some("OK") => Ok(()),
                Some(other) => anyhow::bail!("proxmox task failed: {other}"),
                None => anyhow::bail!("proxmox task stopped with no exit status"),
            };
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "timed out waiting for proxmox task {upid} to finish"
        );
        tokio::time::sleep(TASK_POLL_INTERVAL).await;
    }
}

/// Requests a free VMID from Proxmox's own cluster-wide allocator — shared
/// by both the golden-template job and node provisioning, since both create
/// a new VM (the golden template's own VM, or a node cloned from it).
pub(super) async fn next_vmid(backend: &ProxmoxBackend) -> anyhow::Result<i64> {
    let body = api_get(backend, "/cluster/nextid").await?;
    let id_str = body
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("unexpected /cluster/nextid response shape"))?;
    id_str
        .parse()
        .map_err(|e| anyhow::anyhow!("invalid vmid '{id_str}' from proxmox: {e}"))
}

pub(super) async fn start_vm(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/status/start", backend.node);
    let body = api_post(backend, &path, &[]).await?;
    run_and_wait(backend, body, DEFAULT_TASK_TIMEOUT).await
}

pub(super) async fn stop_vm(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/status/stop", backend.node);
    let body = api_post(backend, &path, &[]).await?;
    run_and_wait(backend, body, DEFAULT_TASK_TIMEOUT).await
}

/// Best-effort destroy: stops the VM first (Proxmox flatly refuses `qm
/// destroy` on a running VM — confirmed live during the golden-template
/// cleanup work) then purges it (`purge=1`, so its disks go too). Ignores
/// its own errors on purpose — "never existed", "already gone", and "a real
/// running VM" are all fine outcomes for a caller that just wants it gone.
pub(super) async fn destroy_vm(backend: &ProxmoxBackend, vmid: i64) {
    let _ = stop_vm(backend, vmid).await;
    let path = format!("/nodes/{}/qemu/{vmid}?purge=1", backend.node);
    // Retried a couple of times, not just attempted once: confirmed live
    // that a destroy issued immediately after `stop_vm`'s own task reports
    // `OK` can still fail (no `qmdestroy` task even gets queued) — Proxmox
    // apparently doesn't always finish releasing the VM's lock/lockfile in
    // the same instant the stop task itself is marked done. A short retry
    // window is cheap and harmless when it isn't needed; still silently
    // gives up after this many attempts, same best-effort contract as
    // before.
    for attempt in 0..3 {
        if api_delete(backend, &path).await.is_ok() {
            return;
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}
