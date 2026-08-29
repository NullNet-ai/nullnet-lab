//! Clones a node VM off a backend's `ready` golden template (see
//! `golden_template.rs`) and boots it — the Proxmox side of Phase 5's node
//! lifecycle. Runs as a background job right after `POST /api/nodes`, same
//! convention as the golden-template job (`api::backends`).
//!
//! Unlike the golden-template job itself, the clone genuinely has
//! `qemu-guest-agent` installed and running (the golden template's own
//! provisioning script installed and enabled it — see `golden_template.rs`'s
//! `USER_DATA` and `create_vm`'s `agent=1`), so success here isn't decided
//! by a poweroff-or-timeout signal: it's decided by whether the guest agent
//! reports a real IP within [`AGENT_TIMEOUT`]. Cloud-init still runs, but
//! only the parts a fresh instance-id triggers by default (Proxmox
//! regenerates the attached cloud-init drive's `meta-data` per clone, so
//! each node looks like a brand-new instance to cloud-init even though it's
//! the same disk image as every other node).

use std::time::{Duration, Instant};

use serde_json::Value;

use super::ProxmoxBackend;
use super::api::{DEFAULT_TASK_TIMEOUT, api_get, api_post, next_vmid, run_and_wait, start_vm};
use crate::backend::{NodePowerAction, ssh_key};
use crate::crypto;
use crate::db::Db;
use crate::db::enums::{NodeStatus, active_status_for};

/// Full clone (independent disk, not a linked clone tied to the template's
/// own storage) can take a while for a several-GB disk — generous, same
/// reasoning as the golden template's `DOWNLOAD_TASK_TIMEOUT`.
const CLONE_TASK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long to wait for the cloned VM's `qemu-guest-agent` to report a real
/// IP after boot — generous relative to how long a pre-baked image actually
/// takes (well under a minute, normally), since an agent that never comes up
/// is a real, worth-surfacing failure (not this job's problem to diagnose
/// further than that).
const AGENT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const AGENT_POLL_INTERVAL: Duration = Duration::from_secs(5);

pub(super) async fn provision(
    backend: &ProxmoxBackend,
    db: &Db,
    node_id: &str,
) -> anyhow::Result<()> {
    let node =
        db.nodes().get(node_id).await?.ok_or_else(|| {
            anyhow::anyhow!("node {node_id} disappeared before provisioning started")
        })?;

    db.nodes()
        .set_status(node_id, NodeStatus::Preparing, None)
        .await?;

    log(db, node_id, "looking up this backend's golden template").await;
    let golden = db
        .golden_templates()
        .get_by_backend(&node.backend_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("this backend has no golden template yet"))?;
    anyhow::ensure!(
        golden.status == "ready",
        "this backend's golden template isn't ready yet (status: {})",
        golden.status
    );
    let golden_vmid = golden
        .vmid
        .ok_or_else(|| anyhow::anyhow!("golden template has no vmid recorded"))?;

    log(db, node_id, "requesting a free VMID").await;
    let vmid = next_vmid(backend).await?;
    // Recorded immediately, not just on success — same reasoning as
    // `golden_template::provision`'s early `set_vmid`: this is what lets a
    // cancelled/deleted node still get torn down for whatever Proxmox
    // actually did create, even if a later step fails.
    db.nodes()
        .set_remote_ref(node_id, &vmid.to_string())
        .await?;
    log(db, node_id, &format!("using VMID {vmid}")).await;

    log(db, node_id, "generating an SSH keypair for this node").await;
    let keypair = ssh_key::generate()?;
    let private_key_enc = crypto::cipher().encrypt(&keypair.private_openssh)?;
    db.nodes()
        .set_ssh_key(node_id, &keypair.public_openssh, &private_key_enc)
        .await?;

    log(db, node_id, "cloning the golden template").await;
    clone_vm(backend, golden_vmid, vmid, &node.name).await?;
    let mac = net0_mac(backend, vmid).await?;

    log(db, node_id, "configuring SSH access").await;
    configure_clone(backend, vmid, &keypair.public_openssh).await?;

    log(db, node_id, "booting the node").await;
    start_vm(backend, vmid).await?;

    log(db, node_id, "waiting for the node to report an IP").await;
    let ip = wait_for_agent_ip(backend, vmid, &mac, db, node_id).await?;
    db.nodes().set_ip(node_id, &ip).await?;

    db.nodes()
        .set_status(
            node_id,
            active_status_for(node.topology_id.as_deref()),
            None,
        )
        .await?;
    log(db, node_id, &format!("node is up at {ip}")).await;
    Ok(())
}

/// Best-effort teardown for a node's VM — see `Backend::destroy_node`.
/// `remote_ref` not parsing as a VMID (e.g. a node that never got far
/// enough to have one) is a normal, silent no-op, not an error worth
/// surfacing: there's nothing on Proxmox to destroy either way.
pub(super) async fn destroy(backend: &ProxmoxBackend, remote_ref: &str) {
    let Ok(vmid) = remote_ref.parse::<i64>() else {
        return;
    };
    super::api::destroy_vm(backend, vmid).await;
}

pub(super) async fn set_power(
    backend: &ProxmoxBackend,
    remote_ref: &str,
    action: NodePowerAction,
) -> anyhow::Result<()> {
    let vmid: i64 = remote_ref
        .parse()
        .map_err(|_| anyhow::anyhow!("'{remote_ref}' isn't a valid VMID"))?;
    match action {
        NodePowerAction::Start => start_vm(backend, vmid).await,
        NodePowerAction::Stop => super::api::stop_vm(backend, vmid).await,
        NodePowerAction::Restart => {
            super::api::stop_vm(backend, vmid).await?;
            start_vm(backend, vmid).await
        }
    }
}

async fn log(db: &Db, node_id: &str, line: &str) {
    let _ = db.nodes().append_log(node_id, line).await;
}

async fn clone_vm(
    backend: &ProxmoxBackend,
    golden_vmid: i64,
    new_vmid: i64,
    name: &str,
) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{golden_vmid}/clone", backend.node);
    let new_vmid_str = new_vmid.to_string();
    let body = api_post(
        backend,
        &path,
        &[
            ("newid", new_vmid_str.as_str()),
            ("name", name),
            // Independent disk, not tied to the template's own storage —
            // a node must survive the golden template being re-provisioned
            // or torn down later.
            ("full", "1"),
            ("storage", backend.disk_storage.as_str()),
        ],
    )
    .await?;
    run_and_wait(backend, body, CLONE_TASK_TIMEOUT).await
}

/// Injects this node's SSH public key, requests DHCP, and tags the clone
/// for visibility in the Proxmox UI.
///
/// `ipconfig0=ip=dhcp` is set *explicitly* — confirmed live this is not
/// optional the way the golden template's own provisioning boot's "just
/// omit it" default is. That boot uses our own hand-built NoCloud cidata
/// ISO (see `golden_template.rs`), where omitting `network-config` really
/// does mean "DHCP on every NIC", cloud-init's genuine default. A clone
/// instead gets Proxmox's *own* auto-generated cloud-init drive, which sets
/// `dsmode: net` in its meta-data — under that mode cloud-init does not
/// configure networking itself at all, on the assumption something else
/// already did. Leaving `ipconfig0` unset there doesn't fall back to DHCP;
/// it leaves the NIC administratively down, full stop (`ens18: ... state
/// DOWN`, confirmed via `qm guest exec`/`ip a`). Explicitly setting
/// `ip=dhcp` is what actually makes Proxmox emit a real network-config for
/// its own generator to apply. A per-node static-IP override isn't part of
/// this phase.
///
/// `ciuser=root`: Debian's cloud image otherwise defaults to a distro-named
/// user (e.g. "debian") that Phase 6's deploy step would need to know about
/// on a distro-by-distro basis. Pinning it to `root` here means every node
/// this ever clones is reachable the same predictable way regardless of
/// what base image a future golden template ends up using.
///
/// `sshkeys` needs *double* percent-encoding — confirmed live: sending the
/// raw key through `api_post`'s normal single form-encoding gets rejected
/// with `invalid format - invalid urlencoded string: <the raw key>`.
/// Proxmox url-decodes this specific field itself on top of whatever the
/// HTTP layer already decoded, so what it actually wants to land on after
/// *its* decode is a validly percent-encoded string (which is also what
/// ends up stored in the VM's config, decoded once more for cloud-init) —
/// pre-encoding the key here before it goes through `api_post`'s own
/// encoding is what gets that second layer right.
async fn configure_clone(
    backend: &ProxmoxBackend,
    vmid: i64,
    public_key: &str,
) -> anyhow::Result<()> {
    let path = format!("/nodes/{}/qemu/{vmid}/config", backend.node);
    let sshkeys =
        percent_encoding::utf8_percent_encode(public_key, percent_encoding::NON_ALPHANUMERIC)
            .to_string();
    let body = api_post(
        backend,
        &path,
        &[
            ("sshkeys", sshkeys.as_str()),
            ("ciuser", "root"),
            ("ipconfig0", "ip=dhcp"),
            ("tags", "nullnet-lab-node"),
        ],
    )
    .await?;
    run_and_wait(backend, body, DEFAULT_TASK_TIMEOUT).await
}

/// Reads back the MAC address Proxmox assigned this clone's `net0` NIC
/// (e.g. `net0: virtio=BC:24:11:D6:43:DE,bridge=vmbr0`) — needed to pick the
/// right interface out of the guest agent's report later (see
/// `extract_ipv4`'s doc comment for why matching by name isn't enough).
///
/// Retries a few times before giving up: confirmed live that a `config` read
/// run right after the clone task itself reports done can still momentarily
/// come back without `net0` — the same class of "task marked complete
/// slightly before every side effect is externally visible" race already
/// hit (and fixed) in `wait_for_poweroff` and `destroy_vm`.
async fn net0_mac(backend: &ProxmoxBackend, vmid: i64) -> anyhow::Result<String> {
    let path = format!("/nodes/{}/qemu/{vmid}/config", backend.node);
    for attempt in 0..5 {
        let body = api_get(backend, &path).await?;
        let net0 = body
            .get("data")
            .and_then(|d| d.get("net0"))
            .and_then(Value::as_str);
        if let Some(net0) = net0 {
            return parse_net0_mac(net0)
                .map(str::to_string)
                .ok_or_else(|| anyhow::anyhow!("couldn't parse a MAC out of net0={net0}"));
        }
        if attempt < 4 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    anyhow::bail!("clone has no net0 in its config")
}

/// Pulled out of `net0_mac` so the parsing itself is unit-testable without a
/// live config fetch. `net0` looks like `virtio=BC:24:11:D6:43:DE,bridge=vmbr0`
/// — the MAC is the value of whichever `key=value` pair comes first.
fn parse_net0_mac(net0: &str) -> Option<&str> {
    net0.split(',')
        .find_map(|part| part.split_once('='))
        .map(|(_, mac)| mac)
}

/// Polls the guest agent until it reports a real IPv4 address for the NIC
/// matching `mac` or [`AGENT_TIMEOUT`] elapses. A non-2xx response (most
/// commonly: "QEMU guest agent is not running" while the VM is still
/// booting) is treated as "not ready yet", not a hard failure — this is the
/// expected state for most of the polling window.
async fn wait_for_agent_ip(
    backend: &ProxmoxBackend,
    vmid: i64,
    mac: &str,
    db: &Db,
    node_id: &str,
) -> anyhow::Result<String> {
    let path = format!(
        "/nodes/{}/qemu/{vmid}/agent/network-get-interfaces",
        backend.node
    );
    let deadline = Instant::now() + AGENT_TIMEOUT;
    let mut polls = 0u32;
    loop {
        if let Ok(body) = api_get(backend, &path).await
            && let Some(ip) = extract_ipv4(&body, mac)
        {
            return Ok(ip);
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "timed out after {} minutes waiting for the node to report an IP via qemu-guest-agent \
             — it may still be booting, or the agent failed to start",
            AGENT_TIMEOUT.as_secs() / 60
        );
        polls += 1;
        if polls.is_multiple_of(6) {
            let minutes = polls * AGENT_POLL_INTERVAL.as_secs() as u32 / 60;
            log(
                db,
                node_id,
                &format!("still waiting for an IP... ({minutes}m elapsed)"),
            )
            .await;
        }
        tokio::time::sleep(AGENT_POLL_INTERVAL).await;
    }
}

/// Pulled out of `wait_for_agent_ip` so its parsing of Proxmox's
/// `agent/network-get-interfaces` response shape is unit-testable against a
/// captured fixture without a live agent.
///
/// Matches by `hardware-address` (case-insensitively — Proxmox's own config
/// prints it uppercase, the guest agent reports it lowercase) against the
/// clone's actual `net0` MAC, not by interface name or "just skip lo" —
/// confirmed live that name-based filtering alone picks up the wrong
/// interface: the golden template installs Docker, so every cloned node
/// also has a `docker0` bridge with its own non-loopback IPv4 address
/// (`172.17.0.1`), and a plain "skip lo" filter happily returns that instead
/// of the real NIC's (often still unconfigured, e.g. still waiting on DHCP)
/// address.
fn extract_ipv4(body: &Value, mac: &str) -> Option<String> {
    let mac = mac.to_lowercase();
    body.get("data")?
        .get("result")?
        .as_array()?
        .iter()
        .filter(|iface| {
            iface
                .get("hardware-address")
                .and_then(Value::as_str)
                .map(|hw| hw.to_lowercase() == mac)
                .unwrap_or(false)
        })
        .filter_map(|iface| iface.get("ip-addresses")?.as_array())
        .flatten()
        .find(|addr| addr.get("ip-address-type").and_then(Value::as_str) == Some("ipv4"))
        .and_then(|addr| addr.get("ip-address").and_then(Value::as_str))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured verbatim from a real cloned node's `GET
    // .../agent/network-get-interfaces` — `lo`, the real NIC (`ens18`, no
    // lease yet — DHCP hadn't finished), and `docker0` (the golden
    // template installs Docker, so every clone has this too) already
    // holding an address of its own. This exact response is what first
    // exposed `extract_ipv4`'s original "just skip lo" bug: it returned
    // `docker0`'s `172.17.0.1` instead of waiting for the real NIC.
    const AGENT_RESPONSE: &str = r#"{"data":{"result":[
        {"name":"lo","ip-addresses":[{"ip-address":"127.0.0.1","prefix":8,"ip-address-type":"ipv4"},{"ip-address":"::1","prefix":128,"ip-address-type":"ipv6"}],"hardware-address":"00:00:00:00:00:00"},
        {"hardware-address":"bc:24:11:d6:43:de","name":"ens18"},
        {"name":"docker0","ip-addresses":[{"ip-address":"172.17.0.1","prefix":16,"ip-address-type":"ipv4"}],"hardware-address":"02:42:82:1a:dd:41"}
    ]}}"#;

    #[test]
    fn returns_none_while_the_real_nic_has_no_lease_yet() {
        // The whole point of matching by MAC instead of "skip lo": this
        // must NOT fall back to docker0's address just because it's the
        // only interface with one.
        let body: Value = serde_json::from_str(AGENT_RESPONSE).unwrap();
        assert_eq!(extract_ipv4(&body, "BC:24:11:D6:43:DE"), None);
    }

    #[test]
    fn extracts_the_matched_nics_ipv4_once_it_has_a_lease() {
        let body: Value = serde_json::from_str(
            r#"{"data":{"result":[
                {"name":"lo","ip-addresses":[{"ip-address":"127.0.0.1","ip-address-type":"ipv4","prefix":8}]},
                {"name":"ens18","hardware-address":"bc:24:11:d6:43:de","ip-addresses":[
                    {"ip-address":"10.88.111.42","ip-address-type":"ipv4","prefix":24},
                    {"ip-address":"fe80::1234","ip-address-type":"ipv6","prefix":64}
                ]},
                {"name":"docker0","hardware-address":"02:42:82:1a:dd:41","ip-addresses":[{"ip-address":"172.17.0.1","ip-address-type":"ipv4","prefix":16}]}
            ]}}"#,
        )
        .unwrap();
        // Case-insensitive match, and matches even against `docker0`'s own
        // competing address.
        assert_eq!(
            extract_ipv4(&body, "BC:24:11:D6:43:DE").as_deref(),
            Some("10.88.111.42")
        );
    }

    #[test]
    fn parses_the_mac_out_of_a_real_net0_config_value() {
        assert_eq!(
            parse_net0_mac("virtio=BC:24:11:D6:43:DE,bridge=vmbr0"),
            Some("BC:24:11:D6:43:DE")
        );
    }

    #[test]
    fn returns_none_on_an_unexpected_shape() {
        assert_eq!(extract_ipv4(&Value::Null, "BC:24:11:D6:43:DE"), None);
        assert_eq!(
            extract_ipv4(&serde_json::json!({"data": null}), "BC:24:11:D6:43:DE"),
            None
        );
    }

    // Confirmed live against the real box: sending an ed25519 public key
    // through `api_post`'s normal single-encoding form gets rejected with
    // `invalid format - invalid urlencoded string: <the raw key>` — Proxmox
    // decodes `sshkeys` an extra time itself, so what needs to survive that
    // decode is a validly percent-encoded string, not the raw key. This
    // locks in that `configure_clone`'s pre-encoding step actually produces
    // that: no literal space/`+`/`=` left in the wire value (the exact
    // characters an ed25519 `ssh-ed25519 <base64>=` key always contains),
    // and decoding it once lands back on the original key untouched.
    #[test]
    fn sshkeys_pre_encoding_survives_one_more_decode_and_leaves_no_raw_specials() {
        let key =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAeHEf0CQQY3trZcrxnK0xWFbTB5Wevl9NOK+Jp7ssIi=";
        let encoded =
            percent_encoding::utf8_percent_encode(key, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        assert!(!encoded.contains(' '));
        assert!(!encoded.contains('+'));
        assert!(!encoded.contains('='));
        let decoded_once = percent_encoding::percent_decode_str(&encoded)
            .decode_utf8()
            .unwrap();
        assert_eq!(decoded_once, key);
    }
}
