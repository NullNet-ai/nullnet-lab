//! Provisions a golden VM template on a Proxmox backend — the base image
//! future nodes will be cloned from (Phase 5's node-lifecycle work, not yet
//! implemented — see TODO.md). Runs as a background job right after a
//! Proxmox `Backend` is added (see `api::backends::create_backend`).
//!
//! Every step goes through the Proxmox REST API only, using the backend's
//! own stored token — no SSH to the Proxmox host, so this works the same
//! way against a real customer's box as it did against the lab's. Two real
//! constraints, both confirmed live rather than assumed, shape the design:
//!
//! - Proxmox's `storage/.../upload` endpoint only accepts `content=import|
//!   iso|vztmpl` — there is no way to upload a custom cloud-init snippet
//!   through the API. And Debian's cloud images don't ship
//!   `qemu-guest-agent` pre-installed (confirmed by mounting one read-only
//!   with `qemu-nbd`), so `agent/exec` isn't available either. Workaround:
//!   build our own NoCloud `cidata` ISO (user-data/meta-data/network-config)
//!   with `genisoimage` and upload *that* as a plain ISO — cloud-init finds
//!   it on the CD-ROM the same way it would a Proxmox-managed cloud-init
//!   drive.
//! - The provisioning VM defaults to plain DHCP — same as Proxmox's own
//!   cloud-init behavior when `ipconfig0` is omitted (confirmed against the
//!   community docs, not assumed). A backend only needs
//!   [`GoldenTemplateNetwork`] configured when DHCP doesn't actually work on
//!   its network, which is true of this lab's bridge (confirmed live: no
//!   lease, no route, even though the Proxmox host itself has full
//!   connectivity on the same physical network) but isn't assumed to be
//!   true elsewhere.
//!
//! Success/failure is determined by one signal: does the VM power itself
//! off within [`PROVISION_TIMEOUT`]? [`USER_DATA`]'s script starts with
//! `set -e` and ends with `poweroff` — cloud-init concatenates every
//! `runcmd` entry into one shell script, so any failing step (most likely:
//! the network issue above) stops the script before it ever reaches
//! `poweroff`, leaving the VM running until this job's own timeout forces
//! it off and reports failure. There is no reliable in-band way to read a
//! partial error out of a VM we can neither SSH into (no key) nor query via
//! guest-agent (not installed until the very steps that might be failing).

use std::time::{Duration, Instant};

use serde_json::Value;

use super::{GoldenTemplateNetwork, ProxmoxBackend};
use crate::db::Db;
use crate::db::enums::GoldenTemplateStatus;

const DEBIAN_IMAGE_URL: &str =
    "https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2";
const IMAGE_FILENAME: &str = "nullnet-lab-golden-base.qcow2";
const CIDATA_PREFIX: &str = "nullnet-lab-golden-cidata";
const DISK_GROW: &str = "+5G";
const TEMPLATE_NAME: &str = "nullnet-lab-golden";

/// How long to wait for the provisioning VM to power itself off before
/// giving up. Generous: a real `apt-get update`/`install docker.io` can
/// take several minutes, and this only ever runs once per backend.
const PROVISION_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const POWEROFF_POLL_INTERVAL: Duration = Duration::from_secs(10);
const DEFAULT_TASK_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_TASK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const TASK_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// `#cloud-config` for the one-off provisioning boot. Static — nothing
/// here depends on a specific backend, so it's a plain constant rather than
/// something rendered per call.
const USER_DATA: &str = "#cloud-config
runcmd:
  - set -e
  - export DEBIAN_FRONTEND=noninteractive
  - export NEEDRESTART_MODE=a
  - apt-get update
  - apt-get install -y qemu-guest-agent docker.io ufw
  - systemctl enable --now qemu-guest-agent
  - ufw allow OpenSSH
  - ufw --force enable
  - sed -i 's/^#\\?PasswordAuthentication.*/PasswordAuthentication no/' /etc/ssh/sshd_config
  - systemctl restart ssh
  - cloud-init clean --logs
  - poweroff
";

pub(super) async fn provision(
    backend: &ProxmoxBackend,
    db: &Db,
    template_id: &str,
    network: Option<&GoldenTemplateNetwork>,
) -> anyhow::Result<()> {
    db.golden_templates()
        .set_status(template_id, GoldenTemplateStatus::Provisioning, None)
        .await?;

    log(db, template_id, "requesting a free VMID").await;
    let vmid = next_vmid(backend).await?;
    // Persisted immediately, not just on success: this is what lets
    // `api::backends::delete_backend` know which (possibly half-built) VM
    // to tear down if the backend is deleted mid-provisioning — see
    // `cancel_and_cleanup`.
    db.golden_templates().set_vmid(template_id, vmid).await?;
    log(db, template_id, &format!("using VMID {vmid}")).await;

    log(
        db,
        template_id,
        "checking the image storage allows imported disk images",
    )
    .await;
    check_import_content_enabled(backend).await?;

    log(
        db,
        template_id,
        "fetching the Debian 12 cloud image (skipped if already cached from a previous attempt)",
    )
    .await;
    download_image(backend).await?;

    log(db, template_id, "creating the VM").await;
    create_vm(backend, vmid).await?;

    log(
        db,
        template_id,
        "importing the cloud image as this VM's disk",
    )
    .await;
    import_disk(backend, vmid).await?;
    grow_disk(backend, vmid).await?;

    let network_desc = match network {
        Some(n) => format!(
            "building this backend's cloud-init boot media (static IP {})",
            n.ip_cidr
        ),
        None => "building this backend's cloud-init boot media (DHCP)".to_string(),
    };
    log(db, template_id, &network_desc).await;
    let network = network.cloned();
    let iso_bytes =
        tokio::task::spawn_blocking(move || build_cidata_iso(network.as_ref())).await??;

    log(db, template_id, "uploading the boot media to Proxmox").await;
    let cidata_filename = upload_cidata(backend, vmid, iso_bytes).await?;
    attach_cidata(backend, vmid, &cidata_filename).await?;

    log(
        db,
        template_id,
        "booting the VM to install software (this can take several minutes)",
    )
    .await;
    start_vm(backend, vmid).await?;

    let poweroff_result = wait_for_poweroff(backend, vmid, db, template_id).await;
    if let Err(e) = poweroff_result {
        // Best-effort: don't leave a half-provisioned VM running forever
        // just because we're about to report failure.
        let _ = stop_vm(backend, vmid).await;
        return Err(e);
    }
    log(db, template_id, "software installed, VM powered itself off").await;

    log(db, template_id, "detaching the one-off boot media").await;
    detach_cidata_and_reset_cloudinit(backend, vmid).await?;
    let _ = delete_cidata(backend, &cidata_filename).await; // best-effort

    log(db, template_id, "converting the VM to a template").await;
    convert_to_template(backend, vmid).await?;

    db.golden_templates()
        .set_status(template_id, GoldenTemplateStatus::Ready, None)
        .await?;
    Ok(())
}

/// Best-effort teardown for a golden-template job's VM on backend delete
/// (see `Backend::cleanup_golden_template`) — whether that job is cancelled
/// mid-flight or already finished with a real converted template: destroys
/// `vmid` (with `purge=1`, so its disks go too — this works the same on a
/// plain VM or a template, Proxmox draws no distinction for `DELETE
/// .../qemu/{vmid}`) and any cidata ISO that job would have uploaded for
/// it. Every step ignores its own errors on purpose — a job cancelled early
/// may never have gotten as far as creating the VM at all (a plain 404 from
/// Proxmox here is the expected, fine outcome, not a real failure), and a
/// finished job already cleaned up its own cidata ISO, so that delete is
/// expected to no-op too.
pub(super) async fn cancel_and_cleanup(backend: &ProxmoxBackend, vmid: i64) {
    // Proxmox refuses to destroy a running VM outright ("VM is running -
    // destroy failed") — confirmed live: a job cancelled mid-flight leaves
    // the VM running (it's still installing packages), so `qm destroy`
    // alone silently no-ops here every time without this. Best-effort: it
    // might already be stopped (a `ready` template always is — `qm
    // template` itself requires that — and so would a job that failed
    // after its own poweroff), or never even started, both fine.
    let _ = stop_vm(backend, vmid).await;
    let path = format!("/nodes/{}/qemu/{vmid}?purge=1", backend.node);
    let _ = api_delete(backend, &path).await;
    let filename = format!("{CIDATA_PREFIX}-{vmid}.iso");
    let _ = delete_cidata(backend, &filename).await;
}

async fn log(db: &Db, template_id: &str, line: &str) {
    let _ = db.golden_templates().append_log(template_id, line).await;
}

// ---- Proxmox HTTP plumbing -------------------------------------------------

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

/// Proxmox's actual REST API lives under `/api2/json`, not at the plain
/// host root — `backend.api_url` is just the bare `https://host:8006` base
/// (see `ProxmoxBackend::new`), so every request built here needs this
/// prefix added explicitly. Missed here originally (this module's own
/// `api_get`/`api_post`/etc. built bare-root URLs while `status()` in
/// `mod.rs` correctly included the prefix) — caught the first time this
/// code actually ran against a live Proxmox instance rather than only
/// unit tests, where every request 500'd at the very first step.
fn api_path(backend: &ProxmoxBackend, path: &str) -> String {
    format!("{}/api2/json{path}", backend.api_url)
}

async fn api_get(backend: &ProxmoxBackend, path: &str) -> anyhow::Result<Value> {
    let response = backend
        .client
        .get(api_path(backend, path))
        .header("Authorization", &backend.auth_header)
        .send()
        .await?;
    check_response(response).await
}

async fn api_post(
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

async fn api_put(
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

async fn api_delete(backend: &ProxmoxBackend, path: &str) -> anyhow::Result<Value> {
    let response = backend
        .client
        .delete(api_path(backend, path))
        .header("Authorization", &backend.auth_header)
        .send()
        .await?;
    check_response(response).await
}

async fn api_upload(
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
async fn run_and_wait(
    backend: &ProxmoxBackend,
    data: Value,
    timeout: Duration,
) -> anyhow::Result<()> {
    match data.as_str() {
        Some(upid) if upid.starts_with("UPID:") => poll_task(backend, upid, timeout).await,
        _ => Ok(()),
    }
}

async fn poll_task(backend: &ProxmoxBackend, upid: &str, timeout: Duration) -> anyhow::Result<()> {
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

// ---- Provisioning steps -----------------------------------------------------

async fn next_vmid(backend: &ProxmoxBackend) -> anyhow::Result<i64> {
    let body = api_get(backend, "/cluster/nextid").await?;
    let id_str = body
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("unexpected /cluster/nextid response shape"))?;
    id_str
        .parse()
        .map_err(|e| anyhow::anyhow!("invalid vmid '{id_str}' from proxmox: {e}"))
}

/// Checks (never changes) whether `backend.image_storage` already allows
/// `import` content — required for `download-url`/`import-from` to work at
/// all. This used to auto-enable it via a `PUT /storage/{storage}` when
/// missing, which needs `Datastore.Allocate` — a real storage-*configuration*
/// permission, well beyond what a properly least-privileged token for this
/// job should need (creating/importing/booting a VM doesn't require the
/// ability to reconfigure a storage's content types). A token scoped down
/// enough to be worth using for real hit exactly this in practice: it had
/// neither `Sys.Audit` nor `Datastore.Allocate`, and 403'd here. So we only
/// ever read; if `import` isn't already enabled, this fails with the exact
/// one-time manual fix instead of trying to silently grant itself more
/// access than it needs.
async fn check_import_content_enabled(backend: &ProxmoxBackend) -> anyhow::Result<()> {
    let path = format!("/storage/{}", backend.image_storage);
    let body = api_get(backend, &path).await?;
    let content = body
        .get("data")
        .and_then(|d| d.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    anyhow::ensure!(
        content.split(',').any(|c| c == "import"),
        "storage '{}' doesn't allow 'import' content — enable it once in \
         Proxmox (Datacenter → Storage → {} → Edit → Content → check \
         \"Import\") and retry; not done automatically so this job's token \
         never needs `Datastore.Allocate`, just the narrower permissions \
         VM creation itself needs",
        backend.image_storage,
        backend.image_storage
    );
    Ok(())
}

async fn image_already_downloaded(backend: &ProxmoxBackend) -> anyhow::Result<bool> {
    let path = format!(
        "/nodes/{}/storage/{}/content?content=import",
        backend.node, backend.image_storage
    );
    let body = api_get(backend, &path).await?;
    let volid = format!("{}:import/{IMAGE_FILENAME}", backend.image_storage);
    Ok(body
        .get("data")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter()
                .any(|row| row.get("volid").and_then(Value::as_str) == Some(volid.as_str()))
        }))
}

async fn download_image(backend: &ProxmoxBackend) -> anyhow::Result<()> {
    if image_already_downloaded(backend).await? {
        return Ok(());
    }
    let path = format!(
        "/nodes/{}/storage/{}/download-url",
        backend.node, backend.image_storage
    );
    let body = api_post(
        backend,
        &path,
        &[
            ("content", "import"),
            ("filename", IMAGE_FILENAME),
            ("url", DEBIAN_IMAGE_URL),
        ],
    )
    .await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DOWNLOAD_TASK_TIMEOUT,
    )
    .await
}

async fn create_vm(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu", backend.node);
    let vmid_str = vmid.to_string();
    let net0 = format!("virtio,bridge={}", backend.bridge);
    let body = api_post(
        backend,
        &path,
        &[
            ("vmid", vmid_str.as_str()),
            ("name", TEMPLATE_NAME),
            ("memory", "2048"),
            ("cores", "2"),
            ("cpu", "host"),
            ("net0", net0.as_str()),
            ("scsihw", "virtio-scsi-pci"),
            ("ostype", "l26"),
            ("agent", "1"),
            ("serial0", "socket"),
            ("vga", "serial0"),
            ("tags", "nullnet-lab-golden"),
        ],
    )
    .await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await
}

async fn import_disk(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/config", backend.node);
    let scsi0 = format!(
        "{}:0,import-from={}:import/{IMAGE_FILENAME}",
        backend.disk_storage, backend.image_storage
    );
    let body = api_post(backend, &path, &[("scsi0", scsi0.as_str())]).await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await
}

async fn grow_disk(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/resize", backend.node);
    let body = api_put(backend, &path, &[("disk", "scsi0"), ("size", DISK_GROW)]).await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await
}

async fn upload_cidata(
    backend: &ProxmoxBackend,
    vmid: i64,
    iso_bytes: Vec<u8>,
) -> anyhow::Result<String> {
    let filename = format!("{CIDATA_PREFIX}-{vmid}.iso");
    let _ = delete_cidata(backend, &filename).await; // best-effort: clear a stale copy from a previous failed attempt
    let path = format!(
        "/nodes/{}/storage/{}/upload",
        backend.node, backend.image_storage
    );
    let body = api_upload(backend, &path, "iso", &filename, iso_bytes).await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await?;
    Ok(filename)
}

async fn delete_cidata(backend: &ProxmoxBackend, filename: &str) -> anyhow::Result<()> {
    let path = format!(
        "/nodes/{}/storage/{}/content/{}:iso/{filename}",
        backend.node, backend.image_storage, backend.image_storage
    );
    api_delete(backend, &path).await?;
    Ok(())
}

async fn attach_cidata(backend: &ProxmoxBackend, vmid: i64, filename: &str) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/config", backend.node);
    let ide2 = format!("{}:iso/{filename},media=cdrom", backend.image_storage);
    let body = api_post(backend, &path, &[("ide2", ide2.as_str())]).await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await?;
    // Set separately and re-asserted: observed live that combining this with
    // the ide2 change above can race and leave `boot` at its create-time
    // default (`order=net0`) instead — cheap to just set it again after.
    let body = api_post(backend, &path, &[("boot", "order=scsi0")]).await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await
}

async fn start_vm(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/status/start", backend.node);
    let body = api_post(backend, &path, &[]).await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await
}

async fn stop_vm(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/status/stop", backend.node);
    let body = api_post(backend, &path, &[]).await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await
}

/// Polls until the VM reports `stopped` (see this module's doc comment for
/// why that's the success signal) or `PROVISION_TIMEOUT` elapses.
async fn wait_for_poweroff(
    backend: &ProxmoxBackend,
    vmid: i64,
    db: &Db,
    template_id: &str,
) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/status/current", backend.node);
    let deadline = Instant::now() + PROVISION_TIMEOUT;
    let mut polls = 0u32;
    loop {
        let body = api_get(backend, &path).await?;
        let status = body
            .get("data")
            .and_then(|d| d.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if status == "stopped" {
            return Ok(());
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "provisioning timed out after {} minutes — the VM never powered itself off, meaning \
             a step failed or hung inside it (a common cause: outbound network from this \
             backend's guest VMs is unreliable — see TODO.md's golden-template entry)",
            PROVISION_TIMEOUT.as_secs() / 60
        );
        polls += 1;
        if polls.is_multiple_of(6) {
            let minutes = polls * POWEROFF_POLL_INTERVAL.as_secs() as u32 / 60;
            log(
                db,
                template_id,
                &format!("still installing... ({minutes}m elapsed)"),
            )
            .await;
        }
        tokio::time::sleep(POWEROFF_POLL_INTERVAL).await;
    }
}

/// Swaps the one-off cidata drive back out for a blank, Proxmox-managed
/// cloud-init drive and clears the static `ipconfig0` we forced on the
/// provisioning boot — a template cloned many times over must let each
/// clone set its own IP/hostname/SSH key the normal Proxmox way, not
/// inherit this job's one throwaway address.
async fn detach_cidata_and_reset_cloudinit(
    backend: &ProxmoxBackend,
    vmid: i64,
) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/config", backend.node);
    let ide2 = format!("{}:cloudinit", backend.disk_storage);
    let body = api_post(
        backend,
        &path,
        &[("ide2", ide2.as_str()), ("delete", "ipconfig0")],
    )
    .await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await
}

async fn convert_to_template(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/template", backend.node);
    let body = api_post(backend, &path, &[]).await?;
    run_and_wait(
        backend,
        body.get("data").cloned().unwrap_or(Value::Null),
        DEFAULT_TASK_TIMEOUT,
    )
    .await
}

// ---- cidata ISO -------------------------------------------------------------

/// A NoCloud `network-config` (v2) pinning the provisioning VM to a static
/// address — see this module's doc comment for why DHCP isn't an option.
fn render_network_config(network: &GoldenTemplateNetwork) -> String {
    let dns = network
        .dns
        .iter()
        .map(|d| format!("'{d}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "version: 2\n\
         ethernets:\n\
         \x20 ens18:\n\
         \x20   dhcp4: false\n\
         \x20   addresses: ['{}']\n\
         \x20   routes:\n\
         \x20     - to: default\n\
         \x20       via: {}\n\
         \x20   nameservers:\n\
         \x20     addresses: [{dns}]\n",
        network.ip_cidr, network.gateway,
    )
}

fn render_meta_data() -> String {
    format!(
        "instance-id: {TEMPLATE_NAME}-{}\nlocal-hostname: {TEMPLATE_NAME}\n",
        uuid::Uuid::new_v4()
    )
}

/// Shells out to `genisoimage` (bundled in nullnet-lab's Docker images) to
/// build the NoCloud `cidata` ISO cloud-init reads user-data/meta-data/
/// (optionally) network-config from — see this module's doc comment for why
/// a plain ISO instead of Proxmox's own cloud-init drive. `network` is only
/// `Some` when the operator configured a static override; leaving out
/// `network-config` entirely (rather than writing one that says "use DHCP")
/// is deliberate — that's exactly what makes cloud-init's own NoCloud
/// default (DHCP on every present NIC) apply, same as Proxmox's own
/// `ipconfig0`-omitted default. Blocking; call via `spawn_blocking`.
fn build_cidata_iso(network: Option<&GoldenTemplateNetwork>) -> anyhow::Result<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("nullnet-lab-golden-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let user_data_path = dir.join("user-data");
    let meta_data_path = dir.join("meta-data");
    std::fs::write(&user_data_path, USER_DATA)?;
    std::fs::write(&meta_data_path, render_meta_data())?;

    let mut files = vec![user_data_path.clone(), meta_data_path.clone()];
    if let Some(network) = network {
        let network_config_path = dir.join("network-config");
        std::fs::write(&network_config_path, render_network_config(network))?;
        files.push(network_config_path);
    }

    let iso_path = dir.join("cidata.iso");
    let status = std::process::Command::new("genisoimage")
        .arg("-output")
        .arg(&iso_path)
        .args(["-volid", "cidata", "-joliet", "-rock"])
        .args(&files)
        .status()
        .map_err(|e| anyhow::anyhow!("failed to run genisoimage: {e}"))?;
    anyhow::ensure!(status.success(), "genisoimage exited with {status}");

    let bytes = std::fs::read(&iso_path)?;
    let _ = std::fs::remove_dir_all(&dir); // best-effort cleanup
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network() -> GoldenTemplateNetwork {
        GoldenTemplateNetwork {
            ip_cidr: "10.88.111.50/24".to_string(),
            gateway: "10.88.111.254".to_string(),
            dns: vec!["1.1.1.1".to_string(), "8.8.8.8".to_string()],
        }
    }

    #[test]
    fn network_config_embeds_static_address_and_dns() {
        let rendered = render_network_config(&network());
        assert!(rendered.contains("dhcp4: false"));
        assert!(rendered.contains("10.88.111.50/24"));
        assert!(rendered.contains("via: 10.88.111.254"));
        assert!(rendered.contains("'1.1.1.1'"));
        assert!(rendered.contains("'8.8.8.8'"));
    }

    #[test]
    fn meta_data_has_a_unique_instance_id() {
        let a = render_meta_data();
        let b = render_meta_data();
        assert_ne!(
            a, b,
            "each provisioning attempt must look like a new instance to cloud-init"
        );
        assert!(a.contains("local-hostname: nullnet-lab-golden"));
    }

    #[test]
    fn cidata_filename_never_contains_the_string_cloudinit() {
        // Proxmox scans an attached ISO's filename for the substring
        // "cloudinit" and, if found, tries to regenerate it on VM start —
        // silently discarding our custom user-data/network-config (a real,
        // documented gotcha: https://forum.proxmox.com/threads/configuring-cloud-init-via-api.162588/).
        // We're safe today because `CIDATA_PREFIX` says "cidata", not
        // "cloudinit" — this test makes that safety margin an explicit,
        // enforced property instead of an accident of naming.
        let filename = format!("{CIDATA_PREFIX}-101.iso");
        assert!(
            !filename.contains("cloudinit"),
            "filename {filename:?} would trigger Proxmox's cloud-init auto-regeneration"
        );
    }

    #[test]
    fn user_data_stops_on_first_failure_before_poweroff() {
        // The whole design hinges on this: `set -e` must be the first
        // line, and `poweroff` the last — see the module doc comment.
        let lines: Vec<&str> = USER_DATA
            .lines()
            .filter(|l| l.trim_start().starts_with("- "))
            .collect();
        assert_eq!(lines.first().map(|l| l.trim()), Some("- set -e"));
        assert_eq!(lines.last().map(|l| l.trim()), Some("- poweroff"));
    }
}
