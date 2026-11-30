use crate::{
    crypto,
    db::{Db, enums::NodeStatus, models::TopologyUpdate},
};
use anyhow::{Context, ensure};
use std::{net::Ipv4Addr, path::Path};

/// Register two existing SSH nodes on first start. No VM lifecycle is managed here.
pub(crate) async fn configure(db: &Db, addresses: &str, key: &Path) -> anyhow::Result<()> {
    let private = std::fs::read_to_string(key).context("reading LAB_SSH_KEY")?;
    let ips: Vec<Ipv4Addr> = addresses
        .split(',')
        .map(|ip| ip.trim().parse())
        .collect::<Result<_, _>>()?;
    let [server, worker] = ips.as_slice() else {
        anyhow::bail!("LAB_SSH_NODES requires two IPv4 addresses")
    };
    save(db, *server, *worker, &private).await
}

pub(crate) async fn save(
    db: &Db,
    server: Ipv4Addr,
    worker: Ipv4Addr,
    private: &str,
) -> anyhow::Result<()> {
    ensure!(server != worker, "The preset requires distinct nodes");
    let key = ssh_key::PrivateKey::from_openssh(private).context("Invalid OpenSSH private key")?;
    ensure!(!key.is_encrypted(), "A noninteractive SSH key is required");
    let public = key.public_key().to_openssh()?;
    let encrypted = crypto::cipher().encrypt(private)?;
    let name = format!("SSH CI {server} {worker}");
    let presets = db.topologies().list().await?;
    let mut existing = None;
    for p in presets {
        let nodes = db.nodes().list_by_topology(&p.id).await?;
        if p.name == name
            || (nodes.len() == 2
                && nodes.iter().any(|n| {
                    n.runs_server && n.runs_proxy && n.ip.as_deref() == Some(&server.to_string())
                })
                && nodes.iter().any(|n| {
                    !n.runs_server && !n.runs_proxy && n.ip.as_deref() == Some(&worker.to_string())
                }))
        {
            existing = Some(p);
            break;
        }
    }
    let preset = match existing {
        Some(p) => p,
        None => db.topologies().create(&name).await?,
    };
    let backends = db.backends().list().await?;
    let backend = match backends.into_iter().find(|b| b.kind == "ssh") {
        Some(b) => b,
        None => db.backends().create("SSH", "ssh", "", "", "{}").await?,
    };
    let nodes = db.nodes().list_by_topology(&preset.id).await?;
    for (name, addr, hosts_server) in [("server-proxy", server, true), ("worker", worker, false)] {
        let address = addr.to_string();
        let node = match nodes
            .iter()
            .find(|n| n.ip.as_deref() == Some(&address) || n.name == name)
        {
            Some(n) => {
                ensure!(
                    n.ip.as_ref().is_none_or(|ip| ip == &address),
                    "SSH CI node {name} has a different address in this database"
                );
                n.clone()
            }
            None => {
                db.nodes()
                    .create(&backend.id, Some(&preset.id), name)
                    .await?
            }
        };
        db.nodes().set_ip(&node.id, &address).await?;
        db.nodes()
            .set_ssh_key(&node.id, public.trim(), &encrypted)
            .await?;
        db.nodes()
            .set_roles(&node.id, hosts_server, hosts_server)
            .await?;
        db.nodes()
            .set_status(&node.id, NodeStatus::Occupied, None)
            .await?;
    }
    if db.secrets().get_for_topology(&preset.id).await?.is_none() {
        db.secrets().generate_for_topology(&preset.id).await?;
    }
    let ports = (20443..=20452)
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(",");
    db.topologies()
        .update(
            &preset.id,
            TopologyUpdate {
                egress_tcp_ports: Some(&format!("80,443,2377,7946,{ports}")),
                ..Default::default()
            },
        )
        .await?;
    db.select_ci_preset(&preset.id).await
}
