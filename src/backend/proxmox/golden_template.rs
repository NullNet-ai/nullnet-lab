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
//! `runcmd` topology into one shell script, so any failing step (most likely:
//! the network issue above) stops the script before it ever reaches
//! `poweroff`, leaving the VM running until this job's own timeout forces
//! it off and reports failure. There is no reliable in-band way to read a
//! partial error out of a VM we can neither SSH into (no key) nor query via
//! guest-agent (not installed until the very steps that might be failing).

use std::time::{Duration, Instant};

use serde_json::Value;

use super::api::{
    DEFAULT_TASK_TIMEOUT, api_delete, api_get, api_post, api_put, api_upload, next_vmid,
    run_and_wait, start_vm, stop_vm,
};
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
/// giving up. Generous: a real `apt-get update`/`install docker.io` plus
/// downloading the Compose CLI plugin binary can take several minutes, and
/// this only ever runs once per backend.
const PROVISION_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const POWEROFF_POLL_INTERVAL: Duration = Duration::from_secs(10);
const DOWNLOAD_TASK_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// `#cloud-config` for the one-off provisioning boot. Static — nothing
/// here depends on a specific backend, so it's a plain constant rather than
/// something rendered per call.
///
/// Deliberately no OS-level firewall (`ufw` or otherwise): nullnet's own
/// design puts a single point of decision for host-NIC traffic in
/// `nullnet-client`'s eBPF firewall (`INGRESS_ALLOW_TCP_PORTS` etc.,
/// enforced via a TC `clsact` hook), and a second, independently-managed
/// `ufw` allowlist on top of that turned out to be genuinely redundant
/// complexity to keep in sync, not a meaningful extra layer, once every
/// port that needed opening was already correctly derived and pushed
/// through the eBPF side (see `deploy::env_template`'s ingress-port
/// merging). By request, accepted tradeoff: a node has no firewall at all
/// from boot until `nullnet-client` is actually deployed to it, and one
/// that's never deployed to (sitting idle in the pool) never gets one.
// Compose v2 is a CLI plugin, not a daemon feature — Debian's own repos
// don't package it at all (`docker-compose-plugin` doesn't exist there;
// only the deprecated Python `docker-compose` v1 does, and that lacks the
// `docker compose` subcommand `deploy::stacks` relies on), so
// `apt-get install`ing it alongside `docker.io` just fails outright,
// `set -e` kills the script before `poweroff`, and provisioning hangs
// until `PROVISION_TIMEOUT` gives up. Instead, fetch the official static
// binary straight from GitHub releases (pinned to v5.5.0; verified: a real
// linux/amd64 ELF) into root's own `~/.docker/cli-plugins/` — since every
// SSH session this codebase opens logs in as root, that's exactly where
// the Docker CLI looks first, regardless of how the distro's `docker.io`
// package happens to be built.
const USER_DATA: &str = "#cloud-config
runcmd:
  - set -e
  - export DEBIAN_FRONTEND=noninteractive
  - export NEEDRESTART_MODE=a
  - apt-get update
  - apt-get install -y qemu-guest-agent docker.io curl
  - systemctl enable --now qemu-guest-agent
  - mkdir -p /root/.docker/cli-plugins
  - curl -fsSL -o /root/.docker/cli-plugins/docker-compose https://github.com/docker/compose/releases/download/v5.5.0/docker-compose-linux-x86_64
  - chmod +x /root/.docker/cli-plugins/docker-compose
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
    // `api::destroy_vm` stops the VM before destroying it — Proxmox refuses
    // to destroy a running VM outright ("VM is running - destroy failed"),
    // confirmed live: a job cancelled mid-flight leaves the VM running
    // (it's still installing packages). Best-effort either way: it might
    // already be stopped (a `ready` template always is — `qm template`
    // itself requires that), or never even started.
    super::api::destroy_vm(backend, vmid).await;
    let filename = format!("{CIDATA_PREFIX}-{vmid}.iso");
    let _ = delete_cidata(backend, &filename).await;
}

async fn log(db: &Db, template_id: &str, line: &str) {
    let _ = db.golden_templates().append_log(template_id, line).await;
}

// ---- Provisioning steps -----------------------------------------------------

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

/// Polls until the VM reports `stopped` (see this module's doc comment for
/// why that's the success signal) or `PROVISION_TIMEOUT` elapses.
///
/// Requires having observed `running` at least once before a `stopped`
/// reading counts — confirmed live that `status/current` can still
/// momentarily reflect the pre-start "stopped" state for a brief window
/// right after `qmstart`'s own task reports `OK` (the task completing
/// doesn't guarantee `pvestatd` has already caught up). Without this guard,
/// the very first poll right after boot can read that stale value and
/// declare success before the VM has done anything at all — caught for
/// real: the job raced ahead into `qmtemplate` while the VM was still
/// booting, which failed with "you can't convert a VM to template if VM is
/// running" once it actually came up a moment later.
async fn wait_for_poweroff(
    backend: &ProxmoxBackend,
    vmid: i64,
    db: &Db,
    template_id: &str,
) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/status/current", backend.node);
    let deadline = Instant::now() + PROVISION_TIMEOUT;
    let mut polls = 0u32;
    let mut seen_running = false;
    loop {
        let body = api_get(backend, &path).await?;
        let status = body
            .get("data")
            .and_then(|d| d.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if status == "running" {
            seen_running = true;
        } else if status == "stopped" && seen_running {
            return Ok(());
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "provisioning timed out after {} minutes — the VM never powered itself off, meaning \
             a step failed or hung inside it (a common cause: outbound network from this \
             backend's guest VMs is unreliable — see TODO.md's golden-template topology)",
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
