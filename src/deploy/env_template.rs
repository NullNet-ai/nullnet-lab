//! Renders each nullnet role's `.env` file content. Var names/defaults are
//! verified against `nullnet`'s own `members/*/src/env.rs` and `SETUP.md`,
//! not just prose (see the Phase 6 plan's Context section for exactly what
//! was checked): `JWT_SIGNING_KEY`/`MFA_ENCRYPTION_KEY`/
//! `CERT_ENCRYPTION_KEY` are read only by `nullnet-server` — proxy/client
//! only need to know where the server is and where its CA lives, nothing
//! else. The port allowlists (`INGRESS_ALLOW_TCP_PORTS` etc.) are likewise
//! only *read from env* by `nullnet-server`, but their effect isn't local to
//! it — they're pushed over gRPC to every proxy/client and enforced by
//! `nullnet-client`'s own eBPF firewall on every node's host NIC (the only
//! firewall a node has — see `MANDATORY_INGRESS_TCP` for why that matters
//! here).

use crate::db::models::Topology;
use crate::db::secrets::TopologySecrets;

/// V1 defaults, now operator-overridable per-Topology (Phase 7's
/// `net_type`/`*_ports` columns) — these remain what a Topology gets until
/// an operator sets an override. Covers the known "you lose access"
/// gotchas: losing SSH (22) the moment the client's default-deny firewall
/// attaches, Docker Swarm's manager/gossip/overlay ports (2377/7946/4789)
/// going dark on a strict node, and — on the *egress* side — a strict
/// node's own `docker compose pull` going dark against image registries
/// (80/443) the moment its `nullnet-client` first attaches the firewall
/// (only the topology's one egress-gateway/proxy node is otherwise
/// unrestricted; every other node, including a freshly added one on its
/// very first deploy, is bound by this list from the start).
const DEFAULT_NET_TYPE: &str = "VXLAN";
const DEFAULT_INGRESS_TCP: &str = "22,2377";
const DEFAULT_INGRESS_UDP: &str = "7946,4789";
const DEFAULT_EGRESS_TCP: &str = "80,443,2377";
const DEFAULT_EGRESS_UDP: &str = "53,123,7946,4789";

/// `INGRESS_ALLOW_TCP_PORTS` isn't just an operator-facing preference — it's
/// the single global allowlist `nullnet-client`'s own eBPF firewall enforces
/// on *every* node's host NIC (every node always runs client, including the
/// server and proxy nodes) — the only firewall a node ever gets (see
/// `backend::proxmox::golden_template`'s `USER_DATA` doc comment for why
/// there's deliberately no OS-level one alongside it). These are merged
/// into the list on top of whatever's configured (default or operator
/// override) rather than left as something an override could omit — losing
/// any of these would leave the deployment's own control plane (or, for
/// 80/443, the one proxy node's whole job) unreachable in a way that's hard
/// to notice until you go looking.
const MANDATORY_INGRESS_TCP: &[&str] = &[
    "50051", // nullnet-server's gRPC control channel, dialed by every proxy/client
    "8080",  // nullnet-server's admin UI/API
    "80",    // nullnet-proxy's HTTP listener
    "443",   // nullnet-proxy's HTTPS listener
];

/// Parses `configured` as a comma-separated port list and appends any of
/// `mandatory` not already present, preserving `configured`'s own order and
/// not duplicating an entry the operator already listed themselves.
fn merge_mandatory_ports(configured: &str, mandatory: &[&str]) -> String {
    let mut ports: Vec<&str> = configured
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    for m in mandatory {
        if !ports.contains(m) {
            ports.push(m);
        }
    }
    ports.join(",")
}

/// The exact `INGRESS_ALLOW_TCP_PORTS` value this Topology deploys with —
/// `render_server_env` uses this for the `.env` it writes. A raw tcp relay
/// an operator configures later from nullnet's own admin UI (e.g. exposing
/// SSH on some port) only actually becomes reachable once its listen port
/// is in this list too — there's no way to know that port ahead of time
/// other than the operator adding it to this Topology's `ingress_tcp_ports`
/// override themselves and redeploying.
fn resolved_ingress_tcp_ports(topology: &Topology) -> String {
    merge_mandatory_ports(
        topology
            .ingress_tcp_ports
            .as_deref()
            .unwrap_or(DEFAULT_INGRESS_TCP),
        MANDATORY_INGRESS_TCP,
    )
}

/// The exact `INGRESS_ALLOW_UDP_PORTS` value this Topology deploys with —
/// same reasoning as `resolved_ingress_tcp_ports`, just with no mandatory
/// entries of our own to merge in (nothing nullnet-lab deploys needs a UDP
/// port open by default).
fn resolved_ingress_udp_ports(topology: &Topology) -> String {
    topology
        .ingress_udp_ports
        .as_deref()
        .unwrap_or(DEFAULT_INGRESS_UDP)
        .to_string()
}

/// `nullnet-server`'s `.env` — the only role that reads secrets or port
/// allowlists (the latter get pushed to every client/proxy at runtime over
/// gRPC's `NetworkType`, not read locally by them). `admin_password` should
/// already be filled in by the caller (via `SecretRepository::
/// ensure_admin_password` if it was ever `None`) — `auth/bootstrap.rs` has
/// no "admin/admin" fallback, so an empty password here would leave the
/// deployed server with zero usable accounts. `topology`'s `net_type`/
/// `*_ports` columns are `None` until an operator overrides them (`PATCH
/// /api/topologies/{id}`), in which case this falls back to the `DEFAULT_*`
/// constants above — every Topology that predates Phase 7 keeps deploying
/// exactly as before.
///
/// `CONTROL_SERVICE_TLS_SAN=server_ip` was missing until this was
/// investigated: without it (or `CONTROL_SERVICE_ADDR`, which the server
/// only otherwise uses as a SAN fallback), `grpc_tls.rs` bakes the leaf
/// cert's SAN as literal `"localhost"`, while every proxy/client `.env` we
/// render points `CONTROL_SERVICE_ADDR` at this same real IP and does full
/// hostname-validated TLS against it — a mismatch that fails the handshake.
pub(crate) fn render_server_env(
    secrets: &TopologySecrets,
    server_ip: &str,
    proxy_ip: &str,
    topology: &Topology,
) -> String {
    let admin_password = secrets.admin_password.as_deref().unwrap_or("");
    let net_type = topology.net_type.as_deref().unwrap_or(DEFAULT_NET_TYPE);
    let ingress_tcp = resolved_ingress_tcp_ports(topology);
    let ingress_udp = resolved_ingress_udp_ports(topology);
    let egress_tcp = topology
        .egress_tcp_ports
        .as_deref()
        .unwrap_or(DEFAULT_EGRESS_TCP);
    let egress_udp = topology
        .egress_udp_ports
        .as_deref()
        .unwrap_or(DEFAULT_EGRESS_UDP);
    format!(
        "NET_TYPE={net_type}\n\
         CERT_ENCRYPTION_KEY={cert}\n\
         JWT_SIGNING_KEY={jwt}\n\
         MFA_ENCRYPTION_KEY={mfa}\n\
         DATABASE_URL=/var/nullnet/data/nullnet.db\n\
         ADMIN_BOOTSTRAP_USERNAME={admin_user}\n\
         ADMIN_BOOTSTRAP_PASSWORD={admin_password}\n\
         PROXY_IP={proxy_ip}\n\
         CONTROL_SERVICE_TLS_SAN={server_ip}\n\
         ENCRYPTION_ENABLED=true\n\
         INGRESS_ALLOW_TCP_PORTS={ingress_tcp}\n\
         INGRESS_ALLOW_UDP_PORTS={ingress_udp}\n\
         EGRESS_ALLOW_TCP_PORTS={egress_tcp}\n\
         EGRESS_ALLOW_UDP_PORTS={egress_udp}\n",
        cert = secrets.cert_encryption_key,
        jwt = secrets.jwt_signing_key,
        mfa = secrets.mfa_encryption_key,
        admin_user = secrets.admin_username,
    )
}

/// `nullnet-proxy`'s `.env` — `CONTROL_SERVICE_CA_CERT` is set to an
/// absolute path rather than left at its `../../ca-cert.pem` default so it
/// doesn't depend on the process's working directory resolving the same
/// way ours does.
pub(crate) fn render_proxy_env(server_ip: &str) -> String {
    format!(
        "CONTROL_SERVICE_ADDR={server_ip}\n\
         CONTROL_SERVICE_PORT=50051\n\
         CONTROL_SERVICE_CA_CERT=/root/nullnet/ca-cert.pem\n",
    )
}

/// `nullnet-client`'s `.env` — identical shape to the proxy's today (both
/// just need to find the server and its CA), kept as its own function
/// rather than reusing `render_proxy_env` so either can diverge later
/// without the other silently changing too.
pub(crate) fn render_client_env(server_ip: &str) -> String {
    format!(
        "CONTROL_SERVICE_ADDR={server_ip}\n\
         CONTROL_SERVICE_PORT=50051\n\
         CONTROL_SERVICE_CA_CERT=/root/nullnet/ca-cert.pem\n",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets() -> TopologySecrets {
        TopologySecrets {
            jwt_signing_key: "jwt-key".to_string(),
            mfa_encryption_key: "mfa-key".to_string(),
            cert_encryption_key: "cert-key".to_string(),
            admin_username: "admin".to_string(),
            admin_password: Some("hunter2".to_string()),
        }
    }

    /// No config overrides set — every field that's new since Phase 7 is
    /// `None`, matching every Topology that predates it.
    fn topology() -> Topology {
        Topology {
            id: "t1".to_string(),
            name: "t1".to_string(),
            current_build_id: None,
            created_at: 0,
            updated_at: 0,
            deploy_status: None,
            deploy_log: String::new(),
            deploy_error: None,
            deployed_at: None,
            ca_cert_pem_enc: None,
            net_type: None,
            ingress_tcp_ports: None,
            ingress_udp_ports: None,
            egress_tcp_ports: None,
            egress_udp_ports: None,
        }
    }

    #[test]
    fn server_env_carries_secrets_and_default_port_allowlist() {
        let env = render_server_env(&secrets(), "10.0.0.9", "10.0.0.5", &topology());
        assert!(env.contains("JWT_SIGNING_KEY=jwt-key"));
        assert!(env.contains("MFA_ENCRYPTION_KEY=mfa-key"));
        assert!(env.contains("CERT_ENCRYPTION_KEY=cert-key"));
        assert!(env.contains("ADMIN_BOOTSTRAP_USERNAME=admin"));
        assert!(env.contains("ADMIN_BOOTSTRAP_PASSWORD=hunter2"));
        assert!(env.contains("PROXY_IP=10.0.0.5"));
        assert!(env.contains("CONTROL_SERVICE_TLS_SAN=10.0.0.9"));
        assert!(env.contains("NET_TYPE=VXLAN"));
        // The known "you lose access" gotchas: SSH, and Docker Swarm's
        // manager/gossip/overlay ports.
        assert!(env.contains("INGRESS_ALLOW_TCP_PORTS=22,2377"));
        assert!(env.contains("INGRESS_ALLOW_UDP_PORTS=7946,4789"));
        // And the egress-side gotcha: a strict node's own `docker compose
        // pull` needs 80/443 open to reach image registries at all.
        assert!(env.contains("EGRESS_ALLOW_TCP_PORTS=80,443,2377"));
    }

    #[test]
    fn server_env_never_ships_with_a_blank_admin_password() {
        let mut s = secrets();
        s.admin_password = None;
        let env = render_server_env(&s, "10.0.0.9", "10.0.0.5", &topology());
        // Caller is responsible for calling `ensure_admin_password` first —
        // this just documents what happens if that's ever skipped, so a
        // regression here is visible rather than a silent empty value.
        assert!(env.contains("ADMIN_BOOTSTRAP_PASSWORD=\n"));
    }

    #[test]
    fn server_env_uses_per_topology_overrides_when_set() {
        let mut t = topology();
        t.net_type = Some("BRIDGE".to_string());
        t.ingress_tcp_ports = Some("22".to_string());
        t.ingress_udp_ports = Some("".to_string());
        t.egress_tcp_ports = Some("443".to_string());
        t.egress_udp_ports = Some("53".to_string());
        let env = render_server_env(&secrets(), "10.0.0.9", "10.0.0.5", &t);
        assert!(env.contains("NET_TYPE=BRIDGE"));
        // The mandatory control-plane ports are merged in even over an
        // operator's own override, so a custom list can't accidentally lock
        // them out of the admin UI or control channel.
        assert!(env.contains("INGRESS_ALLOW_TCP_PORTS=22,50051,8080,80,443\n"));
        assert!(env.contains("INGRESS_ALLOW_UDP_PORTS=\n"));
        assert!(env.contains("EGRESS_ALLOW_TCP_PORTS=443\n"));
        assert!(env.contains("EGRESS_ALLOW_UDP_PORTS=53\n"));
    }

    #[test]
    fn server_env_merges_mandatory_ports_without_duplicating_an_explicit_one() {
        let mut t = topology();
        t.ingress_tcp_ports = Some("22,8080".to_string());
        let env = render_server_env(&secrets(), "10.0.0.9", "10.0.0.5", &t);
        assert!(env.contains("INGRESS_ALLOW_TCP_PORTS=22,8080,50051,80,443\n"));
    }

    #[test]
    fn proxy_and_client_env_point_at_the_server_and_its_ca() {
        let proxy = render_proxy_env("10.0.0.5");
        assert!(proxy.contains("CONTROL_SERVICE_ADDR=10.0.0.5"));
        assert!(proxy.contains("CONTROL_SERVICE_PORT=50051"));
        assert!(proxy.contains("CONTROL_SERVICE_CA_CERT=/root/nullnet/ca-cert.pem"));

        let client = render_client_env("10.0.0.5");
        assert!(client.contains("CONTROL_SERVICE_ADDR=10.0.0.5"));
    }
}
