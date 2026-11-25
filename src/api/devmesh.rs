mod benchmark;
mod restart;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use anyhow::{Context, bail, ensure};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use uuid::Uuid;

use super::topologies::DeployJobs;
use crate::{
    db::Db,
    deploy::{
        node_key,
        ssh::{self, TempKeyFile},
    },
};

#[derive(Clone, Default, Serialize)]
pub(crate) struct Report {
    status: String,
    action: String,
    checks: HashMap<String, String>,
    lines: Vec<String>,
    results: Vec<serde_json::Value>,
}

#[derive(Clone, Default)]
pub(crate) struct MeshJobs(Arc<Mutex<HashMap<String, Report>>>);

impl MeshJobs {
    fn check(&self, id: &str, check: &str, status: &str) {
        if let Some(report) = self.0.lock().unwrap().get_mut(id) {
            report.checks.insert(check.to_owned(), status.to_owned());
        }
    }

    fn line(&self, id: &str, line: impl Into<String>) {
        if let Some(report) = self.0.lock().unwrap().get_mut(id) {
            report.lines.push(line.into());
        }
    }
}

pub(crate) async fn status(State(jobs): State<MeshJobs>, Path(id): Path<String>) -> Json<Report> {
    Json(jobs.0.lock().unwrap().get(&id).cloned().unwrap_or_default())
}

fn stack_name(id: &str) -> anyhow::Result<String> {
    let uuid = Uuid::parse_str(id)?;
    Ok(format!("nnlab-{}", &uuid.simple().to_string()[..16]))
}

#[derive(Serialize)]
struct Inventory {
    stack: String,
    services: Vec<(String, String)>,
}

async fn read_inventory(db: &Db, id: &str) -> anyhow::Result<Inventory> {
    let stack = stack_name(id)?;
    let nodes = db.nodes().list_by_topology(id).await?;
    let mut incomplete = false;
    for node in nodes {
        let Some(address) = node.ip.as_deref() else {
            incomplete = true;
            continue;
        };
        let ip = address.parse::<Ipv4Addr>()?.to_string();
        let key = node_key(db, &node).await?;
        let state = ssh::exec(
            &ip,
            key.path(),
            "docker info --format '{{.Swarm.LocalNodeState}} {{.Swarm.ControlAvailable}}'",
        )
        .await;
        match state.as_deref().map(str::trim) {
            Ok("active true") => {
                let command = format!(
                    "docker service ls --filter label=com.docker.stack.namespace={stack} --format '{{{{.Name}}}} {{{{.Replicas}}}}'"
                );
                let rows = ssh::exec(&ip, key.path(), &command).await?;
                let mut services = Vec::new();
                for row in rows.lines() {
                    let (name, replicas) = row
                        .split_once(' ')
                        .context("Invalid Docker service listing")?;
                    services.push((
                        name.trim_start_matches(&format!("{stack}_")).to_owned(),
                        replicas.to_owned(),
                    ));
                }
                return Ok(Inventory { stack, services });
            }
            Ok("inactive false") => {}
            _ => incomplete = true,
        }
    }
    ensure!(!incomplete, "Swarm manager unavailable");
    Ok(Inventory {
        stack,
        services: Vec::new(),
    })
}

pub(crate) async fn inventory(State(db): State<Db>, Path(id): Path<String>) -> Response {
    match read_inventory(&db, &id).await {
        Ok(inventory) => Json(inventory).into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

pub(crate) async fn start(
    State(db): State<Db>,
    State(jobs): State<MeshJobs>,
    State(lock): State<DeployJobs>,
    Path((id, action)): Path<(String, String)>,
) -> Response {
    if !matches!(action.as_str(), "install" | "run" | "benchmark") {
        return StatusCode::NOT_FOUND.into_response();
    }
    match db.topologies().get(&id).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
    if !lock.reserve(&id) {
        return (
            StatusCode::CONFLICT,
            "A topology operation is already running",
        )
            .into_response();
    }
    jobs.0.lock().unwrap().insert(
        id.clone(),
        Report {
            status: "running".into(),
            action: action.clone(),
            checks: HashMap::new(),
            results: Vec::new(),
            lines: vec![format!("Starting {action}")],
        },
    );
    tokio::spawn(async move {
        let result = execute(db, &jobs, &id, &action).await;
        if let Some(report) = jobs.0.lock().unwrap().get_mut(&id) {
            report.status = if result.is_ok() { "passed" } else { "failed" }.into();
            if let Err(e) = result {
                for state in report.checks.values_mut() {
                    if state == "running" {
                        *state = "failed".into();
                    }
                }
                report.lines.push(format!("{e:#}"));
            }
        }
        lock.remove(&id);
    });
    StatusCode::ACCEPTED.into_response()
}

struct Host {
    ip: Ipv4Addr,
    key: TempKeyFile,
    server: bool,
    proxy: bool,
    dir: String,
    stack: String,
}
impl Host {
    async fn call(&self, args: &str) -> anyhow::Result<String> {
        ssh::exec(
            &self.ip.to_string(),
            self.key.path(),
            &format!("python3 {}/devmesh.py {} {args}", self.dir, self.stack),
        )
        .await
    }
    async fn write(&self, name: &str, data: &str) -> anyhow::Result<()> {
        ssh::write_remote_file(
            &self.ip.to_string(),
            self.key.path(),
            &format!("{}/{name}", self.dir),
            data,
        )
        .await
    }
}

async fn execute(db: Db, jobs: &MeshJobs, id: &str, action: &str) -> anyhow::Result<()> {
    if action == "run" {
        jobs.check(id, "setup", "running");
    }
    let stack = stack_name(id)?;
    let nodes = db.nodes().list_by_topology(id).await?;
    ensure!(
        nodes.len() == 2 && nodes.iter().all(|n| n.status == "occupied"),
        "Assign exactly two running nodes to this topology"
    );
    let mut hosts = Vec::new();
    for node in nodes {
        let ip = node.ip.as_deref().context("node has no address")?.parse()?;
        let host = Host {
            ip,
            key: node_key(&db, &node).await?,
            server: node.runs_server,
            proxy: node.runs_proxy,
            dir: format!("/root/nullnet-lab-presets/{stack}"),
            stack: stack.clone(),
        };
        ssh::exec(
            &ip.to_string(),
            host.key.path(),
            &format!("install -d -m 700 {}", host.dir),
        )
        .await?;
        host.write("devmesh.py", include_str!("../deploy/devmesh.py"))
            .await?;
        host.write("service.py", include_str!("../deploy/mesh_service.py"))
            .await?;
        host.write(
            "mesh_benchmark.py",
            include_str!("../deploy/mesh_benchmark.py"),
        )
        .await?;
        if action == "run" {
            host.write("mesh_restart.py", include_str!("../deploy/mesh_restart.py"))
                .await?;
        }
        hosts.push(host);
    }
    let server = hosts
        .iter()
        .find(|h| h.server)
        .context("Missing server role")?;
    let proxy = hosts
        .iter()
        .find(|h| h.proxy)
        .context("Missing proxy role")?;
    server.call(&format!("preflight {action}")).await?;
    ssh::exec(
        &proxy.ip.to_string(),
        proxy.key.path(),
        "systemctl is-active --quiet nullnet-proxy",
    )
    .await?;
    let a = hosts[0].call("state").await?;
    let b = hosts[1].call("state").await?;
    let manager_index = match (a.trim(), b.trim()) {
        ("active true", "active false" | "inactive false") => 0,
        ("active false" | "inactive false", "active true") => 1,
        ("inactive false", "inactive false") if action == "install" => usize::from(hosts[0].proxy),
        _ => bail!("Expected an existing manager and worker or fresh nodes; found {a:?}, {b:?}"),
    };
    let manager = &hosts[manager_index];
    let worker = &hosts[1 - manager_index];
    jobs.line(
        id,
        format!(
            "Manager {} · worker {} · proxy {}",
            manager.ip, worker.ip, proxy.ip
        ),
    );
    if action == "install" {
        jobs.line(id, "Preparing the workload image on both nodes");
        tokio::try_join!(manager.call("image"), worker.call("image"))?;
        if manager.call("state").await?.trim() == "inactive false" {
            manager.call(&format!("init {}", manager.ip)).await?;
        }
        if worker.call("state").await?.trim() == "inactive false" {
            let token = manager.call("token").await?;
            worker.write("join-token", token.trim()).await?;
            worker
                .call(&format!("join {} {}", manager.ip, worker.ip))
                .await?;
        }
        jobs.line(
            id,
            "Deploying ten services and importing their Nullnet dependencies",
        );
        manager
            .call(&format!("install {} {}", manager.ip, worker.ip))
            .await?;
        let ca = manager.call("ca").await?;
        for host in &hosts {
            host.write("public-ca.pem", &ca).await?;
        }
        server.call("import").await?;
    }
    server.call("ready").await?;
    jobs.line(id, "All ten services registered with one replica each");
    if action == "install" {
        jobs.line(id, "Ingress checks from the proxy node:");
        jobs.line(id, proxy.call(&format!("endpoints {}", proxy.ip)).await?);
        return Ok(());
    }
    if action == "benchmark" {
        return benchmark::run(server, proxy, manager, worker, jobs, id).await;
    }
    jobs.check(id, "baseline", "running");
    benchmark::clean(server, manager, worker).await?;
    jobs.check(id, "baseline", "passed");
    let since = ssh::exec(&server.ip.to_string(), server.key.path(), "date +%s")
        .await?
        .trim()
        .parse::<u64>()?;
    let traffic = async {
        let run = Uuid::new_v4().simple().to_string();
        async fn snapshot(host: &Host, peer: &Host) -> anyhow::Result<serde_json::Value> {
            let json = host
                .call(&format!("snapshot {} {}", host.ip, peer.ip))
                .await?;
            Ok(serde_json::from_str(&json)?)
        }
        proxy.call(&format!("start-sink {run}")).await?;
        // Establish the workload paths before sampling so setup packets cannot pass a data check.
        let baseline = async {
            let m = format!("warmup manager {} {run} {}", proxy.ip, manager.ip);
            let w = format!("warmup worker {} {run} {}", proxy.ip, worker.ip);
            let (left, right) = tokio::join!(manager.call(&m), worker.call(&w));
            left?;
            right?;
            tokio::try_join!(snapshot(manager, worker), snapshot(worker, manager))
        }
        .await;
        let (mgr_before, worker_before) = match baseline {
            Ok(pair) => pair,
            Err(e) => {
                proxy.call(&format!("stop-sink {run}")).await?;
                return Err(e);
            }
        };
        let m = format!("traffic manager {} {run} {}", proxy.ip, manager.ip);
        let w = format!("traffic worker {} {run} {}", proxy.ip, worker.ip);
        jobs.check(id, "setup", "passed");
        async fn probe(host: &Host, args: &str, check: &str, jobs: &MeshJobs, id: &str) -> bool {
            jobs.check(id, check, "running");
            match host.call(args).await {
                Ok(lines) => {
                    jobs.line(id, lines);
                    jobs.check(id, check, "passed");
                    true
                }
                Err(e) => {
                    jobs.line(id, e.to_string());
                    jobs.check(id, check, "failed");
                    false
                }
            }
        }
        let (mgr_check, worker_check) = if manager.ip == proxy.ip {
            ("local", "remote")
        } else {
            ("remote", "local")
        };
        let (left, right) = tokio::join!(
            probe(manager, &m, mgr_check, jobs, id),
            probe(worker, &w, worker_check, jobs, id)
        );
        proxy.call(&format!("stop-sink {run}")).await?;
        ensure!(left && right, "Traffic checks failed");
        jobs.check(id, "encryption", "running");
        let (mgr_after, worker_after) =
            tokio::try_join!(snapshot(manager, worker), snapshot(worker, manager))?;
        let samples = HashMap::from([
            (manager.ip, [mgr_before, mgr_after]),
            (worker.ip, [worker_before, worker_after]),
        ]);
        server
            .write("counter-samples.json", &serde_json::to_string(&samples)?)
            .await?;
        let esp = format!("verify-esp {} {}", manager.ip, worker.ip);
        let endpoints = format!("{since} {} {} {}", manager.ip, worker.ip, proxy.ip);
        let macsec = format!("verify-macsec {endpoints}");
        let egress_macsec = format!("verify-egress-macsec {endpoints}");
        let ingress_macsec = format!("verify-ingress-macsec {endpoints}");
        let vxlan = format!("verify-vxlan {endpoints}");
        let (esp_ok, macsec_ok, ingress_macsec_ok, egress_macsec_ok, vxlan_ok) = tokio::join!(
            probe(server, &esp, "encryption", jobs, id),
            probe(server, &macsec, "macsec", jobs, id),
            probe(server, &ingress_macsec, "ingress_macsec", jobs, id),
            probe(server, &egress_macsec, "egress_macsec", jobs, id),
            probe(server, &vxlan, "vxlan", jobs, id),
        );
        jobs.check(id, "sessions", "running");
        jobs.line(
            id,
            server
                .call(&format!(
                    "evidence {since} {} {} {}",
                    manager.ip, worker.ip, proxy.ip
                ))
                .await?,
        );
        jobs.check(id, "sessions", "passed");
        ensure!(
            esp_ok && macsec_ok && ingress_macsec_ok && egress_macsec_ok && vxlan_ok,
            "Encryption verification failed"
        );
        Ok(())
    }
    .await;
    jobs.check(id, "teardown", "running");
    benchmark::clean(server, manager, worker).await?;
    let counts = server.bench(&format!("closed-networks {since}")).await?;
    for direction in ["ingress", "backend", "egress"] {
        jobs.line(
            id,
            format!(
                "{direction}: {} distinct network IDs closed",
                counts[direction]
            ),
        );
        jobs.check(id, &format!("closed_{direction}"), "passed");
    }
    jobs.check(id, "teardown", "passed");
    restart::run(server, proxy, manager, worker, jobs, id).await?;
    traffic
}
