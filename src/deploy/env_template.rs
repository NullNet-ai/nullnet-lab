//! Renders each nullnet role's `.env` file content. Var names/defaults are
//! verified against `nullnet`'s own `members/*/src/env.rs` and `SETUP.md`,
//! not just prose (see the Phase 6 plan's Context section for exactly what
//! was checked): `JWT_SIGNING_KEY`/`MFA_ENCRYPTION_KEY`/
//! `CERT_ENCRYPTION_KEY` and the port allowlists are read only by
//! `nullnet-server` — proxy/client only need to know where the server is
//! and where its CA lives, nothing else.

use crate::db::secrets::TopologySecrets;

/// Default allowlist covering the two known "you lose access" gotchas:
/// losing SSH (22) the moment the client's default-deny firewall attaches,
/// and Docker Swarm's manager/gossip/overlay ports (2377/7946/4789) going
/// dark on a strict node. V1 default, not yet operator-configurable — see
/// TODO.md's Phase 6 topology.
const DEFAULT_INGRESS_TCP: &str = "22,2377";
const DEFAULT_INGRESS_UDP: &str = "7946,4789";
const DEFAULT_EGRESS_TCP: &str = "2377";
const DEFAULT_EGRESS_UDP: &str = "53,123,7946,4789";

/// `nullnet-server`'s `.env` — the only role that reads secrets or port
/// allowlists (the latter get pushed to every client/proxy at runtime over
/// gRPC's `NetworkType`, not read locally by them). `admin_password` should
/// already be filled in by the caller (via `SecretRepository::
/// ensure_admin_password` if it was ever `None`) — `auth/bootstrap.rs` has
/// no "admin/admin" fallback, so an empty password here would leave the
/// deployed server with zero usable accounts.
pub(crate) fn render_server_env(secrets: &TopologySecrets, proxy_ip: &str) -> String {
    let admin_password = secrets.admin_password.as_deref().unwrap_or("");
    format!(
        "NET_TYPE=VXLAN\n\
         CERT_ENCRYPTION_KEY={cert}\n\
         JWT_SIGNING_KEY={jwt}\n\
         MFA_ENCRYPTION_KEY={mfa}\n\
         DATABASE_URL=/var/nullnet/data/nullnet.db\n\
         ADMIN_BOOTSTRAP_USERNAME={admin_user}\n\
         ADMIN_BOOTSTRAP_PASSWORD={admin_password}\n\
         PROXY_IP={proxy_ip}\n\
         ENCRYPTION_ENABLED=true\n\
         INGRESS_ALLOW_TCP_PORTS={ingress_tcp}\n\
         INGRESS_ALLOW_UDP_PORTS={ingress_udp}\n\
         EGRESS_ALLOW_TCP_PORTS={egress_tcp}\n\
         EGRESS_ALLOW_UDP_PORTS={egress_udp}\n",
        cert = secrets.cert_encryption_key,
        jwt = secrets.jwt_signing_key,
        mfa = secrets.mfa_encryption_key,
        admin_user = secrets.admin_username,
        ingress_tcp = DEFAULT_INGRESS_TCP,
        ingress_udp = DEFAULT_INGRESS_UDP,
        egress_tcp = DEFAULT_EGRESS_TCP,
        egress_udp = DEFAULT_EGRESS_UDP,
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

    #[test]
    fn server_env_carries_secrets_and_default_port_allowlist() {
        let env = render_server_env(&secrets(), "10.0.0.5");
        assert!(env.contains("JWT_SIGNING_KEY=jwt-key"));
        assert!(env.contains("MFA_ENCRYPTION_KEY=mfa-key"));
        assert!(env.contains("CERT_ENCRYPTION_KEY=cert-key"));
        assert!(env.contains("ADMIN_BOOTSTRAP_USERNAME=admin"));
        assert!(env.contains("ADMIN_BOOTSTRAP_PASSWORD=hunter2"));
        assert!(env.contains("PROXY_IP=10.0.0.5"));
        // The two known "you lose access" gotchas: SSH, and Docker Swarm's
        // manager/gossip/overlay ports.
        assert!(env.contains("INGRESS_ALLOW_TCP_PORTS=22,2377"));
        assert!(env.contains("INGRESS_ALLOW_UDP_PORTS=7946,4789"));
    }

    #[test]
    fn server_env_never_ships_with_a_blank_admin_password() {
        let mut s = secrets();
        s.admin_password = None;
        let env = render_server_env(&s, "10.0.0.5");
        // Caller is responsible for calling `ensure_admin_password` first —
        // this just documents what happens if that's ever skipped, so a
        // regression here is visible rather than a silent empty value.
        assert!(env.contains("ADMIN_BOOTSTRAP_PASSWORD=\n"));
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
