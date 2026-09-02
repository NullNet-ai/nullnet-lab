//! Turns a Topology (a build + an assigned set of nodes) into an actually
//! running nullnet deployment, over SSH — see `ssh` for the transport and
//! `env_template` for what gets written to each node's `.env`.
//!
//! Deliberately backend-agnostic: everything here only needs a node's `ip`
//! and its stored SSH keypair (both already populated by Phase 5's
//! provisioning, regardless of which `Backend` created the node), so this
//! never touches `backend::Backend` at all.

pub(crate) mod env_template;
pub(crate) mod reachability;
pub(crate) mod ssh;
pub(crate) mod stacks;

use std::path::Path;
use std::time::{Duration, Instant};

use ssh::TempKeyFile;

use crate::db::Db;
use crate::db::enums::{BuildStatus, DeployStatus, NodeStatus, StackStatus};
use crate::db::models::Node;

const CA_POLL_TIMEOUT: Duration = Duration::from_secs(60);
const CA_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Runs a full deploy for `topology_id` — the sole topology point `api::topologies`'
/// deploy-trigger job calls. Always finalizes `topologies().finish_deploy`
/// with the right status/error before returning, whichever way it ends.
/// `wipe_database` additionally removes nullnet-server's own database
/// before redeploying it — see `clean_node`'s doc comment for why that's
/// opt-in rather than part of the wipe every deploy already does.
pub(crate) async fn run(db: &Db, topology_id: &str, wipe_database: bool) -> anyhow::Result<()> {
    let result = run_inner(db, topology_id, wipe_database).await;
    match &result {
        Ok(()) => {
            log(db, topology_id, "deploy finished successfully").await;
            let _ = db
                .topologies()
                .finish_deploy(topology_id, DeployStatus::Success, None)
                .await;
        }
        Err(e) => {
            log(db, topology_id, &format!("deploy failed: {e}")).await;
            let _ = db
                .topologies()
                .finish_deploy(topology_id, DeployStatus::Failed, Some(&e.to_string()))
                .await;
        }
    }
    result
}

async fn log(db: &Db, topology_id: &str, line: &str) {
    let _ = db.topologies().append_deploy_log(topology_id, line).await;
}

async fn run_inner(db: &Db, topology_id: &str, wipe_database: bool) -> anyhow::Result<()> {
    log(db, topology_id, "validating topology").await;
    let nodes = db.nodes().list_by_topology(topology_id).await?;
    let (server_node, proxy_node) = validate_topology(&nodes)?;

    log(
        db,
        topology_id,
        "cleaning up any previous deployment on each node",
    )
    .await;
    for node in &nodes {
        let ip = node
            .ip
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("node '{}' has no IP yet", node.name))?;
        let key = node_key(db, node).await?;
        clean_node(ip, key.path()).await?;
        if wipe_database && node.id == server_node.id {
            log(db, topology_id, "wiping nullnet-server's database").await;
            ssh::exec(ip, key.path(), "rm -rf /var/nullnet/data").await?;
        }
    }

    log(db, topology_id, "resolving the topology's build").await;
    let topology = db
        .topologies()
        .get(topology_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("topology not found"))?;
    let build_id = topology
        .current_build_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("this topology has no build yet — trigger one first"))?;
    let build = db
        .builds()
        .get(build_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("build not found"))?;
    anyhow::ensure!(
        build.status == BuildStatus::Success.as_str(),
        "the topology's current build did not succeed (status: {})",
        build.status
    );
    let artifact_dir = build
        .artifact_path
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("build has no artifact"))?;
    let artifact_dir = Path::new(artifact_dir);

    log(db, topology_id, "loading topology secrets").await;
    let mut secrets = db
        .secrets()
        .get_for_topology(topology_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("topology has no secrets"))?;
    // Unconditional, not just a `None` backfill: `admin_password` is a fixed
    // `admin`/`admin` default by request (see `SecretRepository::
    // generate_for_topology`), so this also normalizes a Topology whose
    // secrets predate that change and still has the old random password on
    // record. Note this alone doesn't reset a server that's already
    // bootstrapped its admin account with the old password — that account
    // already exists in its own database, and `auth::bootstrap` only ever
    // creates one on a truly empty `users` table. A Topology in that state
    // needs `wipe_database: true` on this deploy too.
    secrets.admin_password = Some(db.secrets().ensure_admin_password(topology_id).await?);

    let server_ip = server_node
        .ip
        .as_deref()
        .expect("validated by validate_topology");
    let proxy_ip = proxy_node
        .ip
        .as_deref()
        .expect("validated by validate_topology");
    let server_key = node_key(db, server_node).await?;

    log(
        db,
        topology_id,
        &format!("deploying nullnet-server on {}", server_node.name),
    )
    .await;
    let server_env = env_template::render_server_env(&secrets, server_ip, proxy_ip, &topology);
    deploy_role(
        server_ip,
        server_key.path(),
        artifact_dir,
        "nullnet-server",
        &server_env,
    )
    .await?;

    log(db, topology_id, "waiting for the server to generate its CA").await;
    let ca_cert_pem = wait_for_ca(server_ip, server_key.path()).await?;
    db.topologies()
        .set_ca_cert(topology_id, &ca_cert_pem)
        .await?;
    log(db, topology_id, "fetched the server's CA").await;

    // Every node (including the server's own) also runs client, and
    // whichever node is flagged `runs_proxy` also runs proxy — deploy those
    // only now that the CA actually exists to push. The server node reuses
    // `server_key` instead of opening a second SSH keypair to itself.
    for node in &nodes {
        let ip = node
            .ip
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("node '{}' has no IP yet", node.name))?;
        let own_key = if node.id == server_node.id {
            None
        } else {
            Some(node_key(db, node).await?)
        };
        let key_path = own_key.as_ref().map_or(server_key.path(), |k| k.path());

        log(db, topology_id, &format!("pushing the CA to {}", node.name)).await;
        // `/root/nullnet` itself is normally only created as a side effect
        // of `deploy_role`'s own `mkdir -p` — fine for the server node
        // (already deployed to, earlier, above), but every other node here
        // hasn't had anything land on it yet at this point in the loop, so
        // writing straight into a directory that doesn't exist yet failed
        // outright ("No such file or directory"). Idempotent either way.
        ssh::exec(ip, key_path, "mkdir -p /root/nullnet").await?;
        ssh::write_remote_file(ip, key_path, "/root/nullnet/ca-cert.pem", &ca_cert_pem).await?;

        if node.runs_proxy {
            log(
                db,
                topology_id,
                &format!("deploying nullnet-proxy on {}", node.name),
            )
            .await;
            let env = env_template::render_proxy_env(server_ip);
            deploy_role(ip, key_path, artifact_dir, "nullnet-proxy", &env).await?;
        }

        log(
            db,
            topology_id,
            &format!("deploying nullnet-client on {}", node.name),
        )
        .await;
        let env = env_template::render_client_env(server_ip);
        deploy_role(ip, key_path, artifact_dir, "nullnet-client", &env).await?;

        nudge_dependent_docker(db, topology_id, node, ip, key_path).await;
        apply_stacks_for_node(db, topology_id, node, ip, key_path).await;
    }

    Ok(())
}

pub(crate) async fn node_key(db: &Db, node: &Node) -> anyhow::Result<TempKeyFile> {
    let private_key = db
        .nodes()
        .ssh_private_key(&node.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("node '{}' has no SSH key yet", node.name))?;
    TempKeyFile::write(&private_key).await
}

/// Stops every nullnet-{server,proxy,client} unit, removes the unit files,
/// and removes `/root/nullnet` outright — the full wipe both `clean_node`
/// (before a fresh deploy) and `teardown_node` (a node leaving its
/// Topology) need. Safe to run on a node that's never had anything deployed
/// to it at all: `disable --now` on units that don't exist just reports so
/// on stderr (swallowed by the `2>/dev/null`), and `rm -f`/`rm -rf` on paths
/// that don't exist are already no-ops — the command's own exit status is
/// always that of the final `rm -rf`, regardless of what the earlier ones
/// individually reported (`;`, not `&&`, joins them).
const CLEAN_NODE_CMD: &str = "systemctl disable --now nullnet-server nullnet-proxy nullnet-client 2>/dev/null; \
     rm -f /etc/systemd/system/nullnet-server.service \
           /etc/systemd/system/nullnet-proxy.service \
           /etc/systemd/system/nullnet-client.service; \
     systemctl daemon-reload; \
     rm -rf /root/nullnet";

/// Wipes any previous deploy off this node before landing a fresh one, so
/// every deploy starts from a clean slate instead of layering new binaries/
/// services on top of whatever an earlier (possibly partial, possibly for a
/// different role mix) attempt left behind. This is more than tidiness:
/// overwriting a role's binary while its old service is still running from
/// a previous attempt fails outright (`ETXTBSY` — the kernel refuses to
/// open a currently-executing file for writing), and a node whose role
/// changed between deploys (was proxy+client, now just client) would
/// otherwise keep the stale proxy running forever, since nothing else would
/// ever tell it to stop.
async fn clean_node(ip: &str, key_path: &Path) -> anyhow::Result<()> {
    ssh::exec(ip, key_path, CLEAN_NODE_CMD).await?;
    Ok(())
}

/// Best-effort reverse of `deploy_role` — same wipe `clean_node` does, but
/// for a node leaving its Topology (moving to another one, or back to the
/// pool) rather than one about to receive a fresh deploy. Called from
/// `api::nodes::assign_node_topology` whenever `topology_id` changes away
/// from a Topology that has ever deployed successfully.
///
/// Also tears down (and unpins) every Stack currently pinned to this node —
/// a Stack's config lives on the Topology, not the node, but whatever
/// `docker compose` actually started on this specific node has to come down
/// with it, same as nullnet's own services do.
///
/// Deliberately swallows every error into the node's own log rather than
/// propagating it — the node may already be unreachable (powered off,
/// destroyed on the backend, network changed), and none of that is a
/// reason to block the reassignment that triggered this.
pub(crate) async fn teardown_node(db: &Db, node: &Node) {
    if let Some(ip) = node.ip.as_deref()
        && let Ok(key) = node_key(db, node).await
        && let Ok(pinned) = db.stacks().list_by_node(&node.id).await
    {
        for stack in pinned {
            match stacks::remove(ip, key.path(), &stack.name).await {
                Ok(()) => {
                    let _ = db
                        .stacks()
                        .append_log(&stack.id, &format!("torn down (node {} left)", node.name))
                        .await;
                }
                Err(e) => {
                    let _ = db
                        .stacks()
                        .append_log(
                            &stack.id,
                            &format!("best-effort teardown failed (node may be unreachable): {e}"),
                        )
                        .await;
                }
            }
        }
    }
    let _ = db.stacks().clear_node_assignment_for_node(&node.id).await;

    let Some(ip) = node.ip.as_deref() else {
        // Never got an IP (still preparing, or provisioning never got that
        // far) — nothing could ever have been deployed to it.
        return;
    };
    let key = match node_key(db, node).await {
        Ok(k) => k,
        Err(e) => {
            let _ = db
                .nodes()
                .append_log(&node.id, &format!("teardown: no SSH key on record: {e}"))
                .await;
            return;
        }
    };
    match ssh::exec(ip, key.path(), CLEAN_NODE_CMD).await {
        Ok(_) => {
            let _ = db
                .nodes()
                .append_log(
                    &node.id,
                    "teardown: removed nullnet services and /root/nullnet",
                )
                .await;
        }
        Err(e) => {
            let _ = db
                .nodes()
                .append_log(
                    &node.id,
                    &format!("teardown: best-effort cleanup failed (node may be unreachable): {e}"),
                )
                .await;
        }
    }
}

/// Best-effort (re)applies every Stack currently pinned to `node` — called
/// once per node, right after `nudge_dependent_docker`, so a Stack's
/// workload survives a node being wiped and redeployed rather than silently
/// vanishing until an operator remembers to reapply it by hand. Never
/// `update` (never pulls) — a routine redeploy must not silently re-pull a
/// `:latest` tag; that's `POST /api/stacks/{id}/update`'s job, triggered
/// explicitly. Never fails the surrounding deploy, same contract as
/// `nudge_dependent_docker`.
async fn apply_stacks_for_node(db: &Db, topology_id: &str, node: &Node, ip: &str, key_path: &Path) {
    let pinned = match db.stacks().list_by_node(&node.id).await {
        Ok(rows) => rows,
        Err(e) => {
            log(
                db,
                topology_id,
                &format!(
                    "couldn't list stacks for {} (continuing anyway): {e}",
                    node.name
                ),
            )
            .await;
            return;
        }
    };
    for stack in pinned {
        if stack.topology_id != topology_id {
            // Defensive: a stack should only ever be pinned to a node
            // that's actually assigned to its own Topology, but nothing
            // enforces that invariant at the DB layer, so skip rather than
            // apply someone else's stack here.
            continue;
        }
        match stacks::apply(ip, key_path, &stack.name, &stack.compose_yaml).await {
            Ok(_) => {
                let _ = db
                    .stacks()
                    .finish_apply(&stack.id, StackStatus::Running, None)
                    .await;
                log(
                    db,
                    topology_id,
                    &format!("applied stack '{}' on {}", stack.name, node.name),
                )
                .await;
            }
            Err(e) => {
                let _ = db
                    .stacks()
                    .finish_apply(&stack.id, StackStatus::Failed, Some(&e.to_string()))
                    .await;
                log(
                    db,
                    topology_id,
                    &format!(
                        "couldn't apply stack '{}' on {} (continuing anyway): {e}",
                        stack.name, node.name
                    ),
                )
                .await;
            }
        }
    }
}

/// Lands one role's binary + `.service` unit + rendered `.env` at the exact
/// paths `nullnet-{server,proxy,client}.service` already hardcode (verified
/// against the real unit files — see the Phase 6 plan's Context section),
/// then installs and starts it. No OS-level firewall step here (or anywhere
/// in this module) — see `backend::proxmox::golden_template`'s `USER_DATA`
/// doc comment for why nullnet-client's own eBPF firewall is the only one.
/// Deliberately does **not** run nullnet's own `setup-*.sh` — those compile
/// nullnet *on the node itself*, which defeats the entire point of building
/// once via `Builder` elsewhere.
async fn deploy_role(
    ip: &str,
    key_path: &Path,
    artifact_dir: &Path,
    role: &str,
    env_content: &str,
) -> anyhow::Result<()> {
    ssh::exec(
        ip,
        key_path,
        &format!("mkdir -p /root/nullnet/target/release /root/nullnet/members/{role}"),
    )
    .await?;
    ssh::upload(
        ip,
        key_path,
        &artifact_dir.join(role),
        &format!("/root/nullnet/target/release/{role}"),
    )
    .await?;
    ssh::exec(
        ip,
        key_path,
        &format!("chmod +x /root/nullnet/target/release/{role}"),
    )
    .await?;
    ssh::upload(
        ip,
        key_path,
        &artifact_dir.join(format!("{role}.service")),
        &format!("/root/nullnet/members/{role}/{role}.service"),
    )
    .await?;
    ssh::write_remote_file(
        ip,
        key_path,
        &format!("/root/nullnet/members/{role}/.env"),
        env_content,
    )
    .await?;
    ssh::exec(
        ip,
        key_path,
        &format!(
            "cp /root/nullnet/members/{role}/{role}.service /etc/systemd/system/{role}.service \
             && systemctl daemon-reload && systemctl enable --now {role}"
        ),
    )
    .await?;
    Ok(())
}

/// The only three systemd units `deploy_role` ever installs — the sole
/// valid values for a `service` path segment, checked by `validate_service`
/// before it's ever interpolated into an SSH command string (same
/// defense-in-depth `deploy::stacks::validate_name` follows for stack/
/// container names, since this is user-facing input too — a node/topology
/// operator picks which log to view).
pub(crate) const NULLNET_SERVICES: [&str; 3] =
    ["nullnet-server", "nullnet-proxy", "nullnet-client"];

pub(crate) fn validate_service(service: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        NULLNET_SERVICES.contains(&service),
        "unknown service {service:?} — must be one of {NULLNET_SERVICES:?}"
    );
    Ok(())
}

/// Tails one nullnet systemd unit's journal on `ip` — `journalctl -u
/// {service}`, the standard way to inspect a systemd-managed process's
/// output: `deploy_role` installs each role as a systemd unit (`systemctl
/// enable --now`), not a plain nohup'd process, so there's no flat log file
/// to `cat` instead. Never fails just because the unit has never started —
/// `journalctl` itself still exits `0` and prints `-- No entries --`.
/// Callers must run `validate_service` first; this re-checks it too so it's
/// never callable with an unvalidated `service` by accident.
pub(crate) async fn fetch_service_log(
    ip: &str,
    key_path: &Path,
    service: &str,
    lines: u32,
) -> anyhow::Result<String> {
    validate_service(service)?;
    ssh::exec(
        ip,
        key_path,
        &format!("journalctl -u {service} --no-pager -n {lines}"),
    )
    .await
}

/// Best-effort nudge for anything running in Docker on this node that might
/// depend on nullnet's own network path — nullnet's own `AGENTS.md` Gate 3
/// calls out exactly these two manual steps after restarting nullnet the
/// old, fully-manual way: a Swarm-mode service only picks up a changed
/// network peer/config on `docker service update --force`, and a plain
/// standalone container needs an outright restart to reattach. Always exits
/// 0 — no `docker` binary, no Swarm, or no containers at all are all fine
/// outcomes here, not failures, since most topologies are demoed without any
/// real dependent workload on them yet.
const NUDGE_DOCKER_CMD: &str = "if command -v docker >/dev/null 2>&1; then \
     docker service ls -q 2>/dev/null | xargs -r -n1 docker service update --force >/dev/null 2>&1; \
     docker ps -q 2>/dev/null | xargs -r docker restart >/dev/null 2>&1; \
     fi; true";

/// Runs `NUDGE_DOCKER_CMD` on `node` and folds the outcome into the deploy
/// log rather than failing the whole deploy on it — see the command's own
/// doc comment for why this is deliberately best-effort. Called once per
/// node, right after that node's own nullnet-client has been (re)deployed.
async fn nudge_dependent_docker(
    db: &Db,
    topology_id: &str,
    node: &Node,
    ip: &str,
    key_path: &Path,
) {
    match ssh::exec(ip, key_path, NUDGE_DOCKER_CMD).await {
        Ok(_) => {
            log(
                db,
                topology_id,
                &format!("nudged any dependent Docker workloads on {}", node.name),
            )
            .await;
        }
        Err(e) => {
            log(
                db,
                topology_id,
                &format!(
                    "couldn't nudge Docker workloads on {} (continuing anyway): {e}",
                    node.name
                ),
            )
            .await;
        }
    }
}

/// Polls for the CA `nullnet-server` generates on its own first boot —
/// nullnet-lab never generates this itself (see
/// `members/nullnet-server/src/grpc_tls.rs` in the `nullnet` checkout).
async fn wait_for_ca(ip: &str, key_path: &Path) -> anyhow::Result<String> {
    let deadline = Instant::now() + CA_POLL_TIMEOUT;
    loop {
        if let Ok(content) = ssh::exec(
            ip,
            key_path,
            "cat /root/nullnet/members/nullnet-server/grpc-tls/ca-cert.pem",
        )
        .await
            && !content.trim().is_empty()
        {
            return Ok(content);
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "timed out waiting for the server to generate its CA"
        );
        tokio::time::sleep(CA_POLL_INTERVAL).await;
    }
}

/// nullnet's own design is single-server, single-proxy (`PROXY_IP`/
/// `CONTROL_SERVICE_ADDR` are both single values, not lists — see the Phase
/// 6 plan's Context section) — requires exactly one `runs_server` node and
/// exactly one `runs_proxy` node among `nodes` (may be the same node), each
/// already up with a real IP.
fn validate_topology(nodes: &[Node]) -> anyhow::Result<(&Node, &Node)> {
    let server_nodes: Vec<&Node> = nodes.iter().filter(|n| n.runs_server).collect();
    let proxy_nodes: Vec<&Node> = nodes.iter().filter(|n| n.runs_proxy).collect();

    match server_nodes.len() {
        0 => anyhow::bail!("no server node assigned to this topology"),
        1 => {}
        n => anyhow::bail!(
            "{n} server nodes assigned to this topology; nullnet supports exactly one"
        ),
    }
    match proxy_nodes.len() {
        0 => anyhow::bail!("no proxy node assigned to this topology"),
        1 => {}
        n => {
            anyhow::bail!("{n} proxy nodes assigned to this topology; nullnet supports exactly one")
        }
    }

    let server_node = server_nodes[0];
    let proxy_node = proxy_nodes[0];
    for node in [server_node, proxy_node] {
        anyhow::ensure!(
            node.status == NodeStatus::Occupied.as_str(),
            "node '{}' is not up yet (status: {})",
            node.name,
            node.status
        );
        anyhow::ensure!(node.ip.is_some(), "node '{}' has no IP yet", node.name);
    }
    Ok((server_node, proxy_node))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(
        name: &str,
        runs_server: bool,
        runs_proxy: bool,
        status: &str,
        ip: Option<&str>,
    ) -> Node {
        Node {
            id: name.to_string(),
            backend_id: "b1".to_string(),
            topology_id: Some("e1".to_string()),
            name: name.to_string(),
            runs_server,
            runs_proxy,
            status: status.to_string(),
            remote_ref: Some("103".to_string()),
            ip: ip.map(str::to_string),
            created_at: 0,
            updated_at: 0,
            ssh_public_key: None,
            ssh_private_key_enc: None,
            log: String::new(),
            error_message: None,
        }
    }

    #[test]
    fn accepts_one_server_and_one_proxy_up_with_ips() {
        let nodes = vec![
            node("server-1", true, false, "occupied", Some("10.0.0.1")),
            node("proxy-1", false, true, "occupied", Some("10.0.0.2")),
            node("client-1", false, false, "occupied", Some("10.0.0.3")),
        ];
        let (server, proxy) = validate_topology(&nodes).unwrap();
        assert_eq!(server.name, "server-1");
        assert_eq!(proxy.name, "proxy-1");
    }

    #[test]
    fn accepts_one_node_running_both_server_and_proxy() {
        let nodes = vec![node("combo", true, true, "occupied", Some("10.0.0.1"))];
        let (server, proxy) = validate_topology(&nodes).unwrap();
        assert_eq!(server.name, "combo");
        assert_eq!(proxy.name, "combo");
    }

    #[test]
    fn rejects_no_server_node() {
        let nodes = vec![node("proxy-1", false, true, "occupied", Some("10.0.0.2"))];
        assert!(
            validate_topology(&nodes)
                .unwrap_err()
                .to_string()
                .contains("no server node")
        );
    }

    #[test]
    fn rejects_more_than_one_proxy_node() {
        let nodes = vec![
            node("server-1", true, false, "occupied", Some("10.0.0.1")),
            node("proxy-1", false, true, "occupied", Some("10.0.0.2")),
            node("proxy-2", false, true, "occupied", Some("10.0.0.3")),
        ];
        assert!(
            validate_topology(&nodes)
                .unwrap_err()
                .to_string()
                .contains("nullnet supports exactly one")
        );
    }

    #[test]
    fn rejects_a_server_node_that_is_not_up_yet() {
        let nodes = vec![
            node("server-1", true, false, "preparing", Some("10.0.0.1")),
            node("proxy-1", false, true, "occupied", Some("10.0.0.2")),
        ];
        assert!(
            validate_topology(&nodes)
                .unwrap_err()
                .to_string()
                .contains("not up yet")
        );
    }

    #[test]
    fn rejects_a_designated_node_with_no_ip_yet() {
        let nodes = vec![
            node("server-1", true, false, "occupied", None),
            node("proxy-1", false, true, "occupied", Some("10.0.0.2")),
        ];
        assert!(
            validate_topology(&nodes)
                .unwrap_err()
                .to_string()
                .contains("no IP yet")
        );
    }

    #[test]
    fn validate_service_accepts_the_three_known_units() {
        for s in NULLNET_SERVICES {
            assert!(validate_service(s).is_ok());
        }
    }

    #[test]
    fn validate_service_rejects_anything_else() {
        assert!(validate_service("nullnet-bogus").is_err());
        assert!(validate_service("nullnet-server; rm -rf /").is_err());
        assert!(validate_service("").is_err());
    }
}
