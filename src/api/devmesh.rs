mod benchmark;
mod direct;
mod graph;
mod ingress;
mod restart;
mod sources;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

use crate::builder::queue::BuildQueueHandle;
use anyhow::{Context, bail, ensure};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::topologies::DeployJobs;
use crate::{
    db::Db,
    deploy::{
        node_key,
        ssh::{self, TempKeyFile},
    },
};

const TRAFFIC_CHECK_SECONDS: u64 = 720;
const RESTORE_SECONDS: u64 = 15;

#[derive(Clone, Default, Serialize)]
pub(crate) struct Report {
    #[serde(skip)]
    stop: crate::stop::Stop,
    run_id: Option<String>,
    git_ref: Option<String>,
    commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixed: Option<benchmark::Fixed>,
    status: String,
    action: String,
    checks: HashMap<String, String>,
    lines: Vec<String>,
    results: Vec<serde_json::Value>,
    elapsed_ms: Option<Timer>,
    check_order: Vec<String>,
    check_elapsed_ms: HashMap<String, Timer>,
    failures: HashMap<String, String>,
    run_failure: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    graph: Option<serde_json::Value>,
}

#[derive(Clone)]
struct Timer {
    started: Instant,
    finished: Option<Instant>,
}

impl Report {
    fn confirm_traffic_checks(&self) -> anyhow::Result<()> {
        let checks: Vec<[&str; 3]> =
            serde_json::from_str(include_str!("../../ui/src/trafficChecks.json"))?;
        let incomplete: Vec<_> = checks
            .iter()
            .filter(|[key, _, _]| !self.checks.get(*key).is_some_and(|state| state == "passed"))
            .map(|[_, name, _]| *name)
            .collect();
        ensure!(
            incomplete.is_empty(),
            "Unconfirmed traffic checks: {}",
            incomplete.join(", ")
        );
        Ok(())
    }

    fn fail_running_checks(&mut self, except: Option<&str>, reason: &str) {
        for (check, state) in &mut self.checks {
            if state == "running" && Some(check.as_str()) != except {
                *state = "failed".into();
                let prefix = format!("{check}: ");
                let stage = self
                    .lines
                    .iter()
                    .rev()
                    .find_map(|line| line.strip_prefix(&prefix));
                let reason =
                    stage.map_or_else(|| reason.to_owned(), |stage| format!("{stage}: {reason}"));
                self.failures.insert(check.clone(), reason);
                if let Some(timer) = self.check_elapsed_ms.get_mut(check) {
                    timer.finish();
                }
            }
        }
    }
}

impl Timer {
    fn start() -> Self {
        Self {
            started: Instant::now(),
            finished: None,
        }
    }

    fn finish(&mut self) {
        self.finished.get_or_insert_with(Instant::now);
    }
}

impl Serialize for Timer {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let end = self.finished.unwrap_or_else(Instant::now);
        serializer.serialize_u64((end - self.started).as_millis() as u64)
    }
}

#[derive(Clone, Default)]
pub(crate) struct MeshJobs(Arc<Mutex<HashMap<String, Report>>>);

// SSH wraps the remote diagnostic with the full command and may include a Python traceback.
fn failure_summary(detail: &str) -> String {
    let Some((context, ssh)) = detail.split_once("ssh to ") else {
        return detail.trim().to_owned();
    };
    let cause = ssh
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty() && !line.contains("Warning: Permanently added"))
        .unwrap_or(ssh);
    let cause = cause.strip_prefix("RuntimeError: ").unwrap_or(cause);
    let peer = ssh.split_whitespace().next().unwrap_or("node");
    if cause == ssh {
        return detail.trim().to_owned();
    }
    format!("{context}{peer}: {cause}")
}

impl MeshJobs {
    fn check(&self, id: &str, check: &str, status: &str) {
        if let Some(report) = self.0.lock().unwrap().get_mut(id) {
            if status == "running" {
                if !report.check_elapsed_ms.contains_key(check) {
                    report.check_order.push(check.to_owned());
                }
                report
                    .check_elapsed_ms
                    .entry(check.to_owned())
                    .or_insert_with(Timer::start);
            } else if let Some(timer) = report.check_elapsed_ms.get_mut(check) {
                timer.finish();
            }
            report.checks.insert(check.to_owned(), status.to_owned());
        }
    }

    fn fail(&self, id: &str, check: &str, detail: String) {
        if let Some(report) = self.0.lock().unwrap().get_mut(id) {
            report
                .failures
                .insert(check.to_owned(), failure_summary(&detail));
            report.lines.push(format!("{check}: {detail}"));
            report.checks.insert(check.to_owned(), "failed".into());
            if let Some(timer) = report.check_elapsed_ms.get_mut(check) {
                timer.finish();
            }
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
    launch(db, jobs, lock, id, action, None, None).await
}

async fn preset_id(db: &Db) -> anyhow::Result<String> {
    if let Some(id) = db.ci_preset_id().await? {
        return Ok(id);
    }
    if let Ok(id) = std::env::var("LAB_PRESET_ID") {
        ensure!(
            db.topologies().get(&id).await?.is_some(),
            "Configured CI preset is missing"
        );
        return Ok(id);
    }
    let presets = db.topologies().list().await?;
    let [preset] = presets.as_slice() else {
        bail!("Configure the two-node CI preset on the controller (LAB_PRESET_ID)")
    };
    Ok(preset.id.clone())
}

pub(crate) async fn ci_status(State(db): State<Db>, State(jobs): State<MeshJobs>) -> Response {
    let state = async {
        if db.topologies().list().await?.is_empty() {
            return Ok(serde_json::json!({"nodes":[], "report":Report::default()}));
        }
        let id = preset_id(&db).await?;
        let nodes = db.nodes().list_by_topology(&id).await?;
        let nodes: Vec<_> = nodes.iter().map(|n| serde_json::json!({"name": n.name, "ip": n.ip, "status": n.status, "server": n.runs_server, "proxy": n.runs_proxy})).collect();
        let report = jobs.0.lock().unwrap().get(&id).cloned().unwrap_or_default();
        Ok::<_,anyhow::Error>(serde_json::json!({"nodes": nodes, "report": report}))
    }.await;
    match state {
        Ok(s) => Json(s).into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct NodeSettings {
    server: Ipv4Addr,
    worker: Ipv4Addr,
    private_key: String,
}

pub(crate) async fn settings(
    State(db): State<Db>,
    State(lock): State<DeployJobs>,
    Json(req): Json<NodeSettings>,
) -> Response {
    if req.server == req.worker || req.private_key.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "Choose two distinct addresses and an SSH identity",
        )
            .into_response();
    }
    if !lock.reserve("ci-preset") {
        return (StatusCode::CONFLICT, "A CI operation is running").into_response();
    }
    let result = async {
        let key = TempKeyFile::write(&req.private_key).await?;
        let a = req.server.to_string();
        let b = req.worker.to_string();
        tokio::try_join!(
            ssh::exec(&a, key.path(), "systemctl is-active docker"),
            ssh::exec(&b, key.path(), "systemctl is-active docker")
        )?;
        crate::preset::save(&db, req.server, req.worker, &req.private_key).await
    }
    .await;
    lock.remove("ci-preset");
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct RefRequest {
    git_ref: String,
    fixed: Option<benchmark::Fixed>,
}

pub(crate) async fn ci_start(
    State(db): State<Db>,
    State(jobs): State<MeshJobs>,
    State(lock): State<DeployJobs>,
    State(queue): State<BuildQueueHandle>,
    Path(action): Path<String>,
    Json(request): Json<RefRequest>,
) -> Response {
    let git_ref = request.git_ref.trim();
    if !matches!(action.as_str(), "run" | "benchmark") || git_ref.is_empty() {
        return (StatusCode::BAD_REQUEST, "Choose a Git ref and a CI action").into_response();
    }
    if let Some(fixed) = request.fixed {
        if action != "benchmark" {
            return (
                StatusCode::BAD_REQUEST,
                "Fixed rate applies only to benchmarks",
            )
                .into_response();
        }
        if let Err(e) = fixed.validate() {
            return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
        }
    }
    if !lock.reserve("ci-preset") {
        return (StatusCode::CONFLICT, "A CI operation is running").into_response();
    }
    let response = match preset_id(&db).await {
        Ok(id) => {
            launch(
                db,
                jobs,
                lock.clone(),
                id,
                action,
                Some((queue, git_ref.to_owned())),
                request.fixed,
            )
            .await
        }
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    };
    if response.status() != StatusCode::ACCEPTED {
        lock.remove("ci-preset");
    }
    response
}

pub(crate) async fn ci_stop(
    State(db): State<Db>,
    State(jobs): State<MeshJobs>,
    Path(run_id): Path<String>,
) -> Response {
    let id = match preset_id(&db).await {
        Ok(id) => id,
        Err(e) => return (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    };
    let mut reports = jobs.0.lock().unwrap();
    let Some(report) = reports
        .get_mut(&id)
        .filter(|r| r.run_id.as_deref() == Some(&run_id))
    else {
        return (StatusCode::CONFLICT, "Run has changed").into_response();
    };
    if report.status == "running" {
        report.status = "stopping".into();
        report.stop.request();
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn launch(
    db: Db,
    jobs: MeshJobs,
    lock: DeployJobs,
    id: String,
    action: String,
    ci: Option<(BuildQueueHandle, String)>,
    fixed: Option<benchmark::Fixed>,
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
    let run_id = ci.as_ref().map(|_| Uuid::new_v4().to_string());
    let stop = crate::stop::Stop::default();
    jobs.0.lock().unwrap().insert(
        id.clone(),
        Report {
            stop: stop.clone(),
            run_id: run_id.clone().or_else(|| Some(Uuid::new_v4().to_string())),
            git_ref: ci.as_ref().map(|(_, r)| r.clone()),
            commit_sha: None,
            fixed,
            status: "running".into(),
            action: action.clone(),
            checks: HashMap::new(),
            results: Vec::new(),
            lines: vec![format!("Starting {action}")],
            elapsed_ms: Some(Timer::start()),
            check_order: Vec::new(),
            check_elapsed_ms: HashMap::new(),
            failures: HashMap::new(),
            run_failure: None,
            graph: None,
        },
    );
    let preset_run = ci.is_some();
    tokio::spawn(async move {
        let result = async {
            if let Some((queue, git_ref)) = ci {
                let nodes = db.nodes().list_by_topology(&id).await?;
                ensure!(
                    nodes.len() == 2
                        && nodes
                            .iter()
                            .all(|n| n.status == "occupied" && n.ip.is_some()),
                    "CI requires two assigned workload nodes"
                );
                jobs.line(&id, format!("Building {git_ref}"));
                let build = queue.build_for_ci(&db, &id, &git_ref, &stop).await?;
                stop.check()?;
                let sha = build.commit_sha.context("Build has no commit SHA")?;
                jobs.0.lock().unwrap().get_mut(&id).unwrap().commit_sha = Some(sha.clone());
                jobs.line(&id, format!("Deploying {sha}"));
                crate::preset::ensure_probe_ports(&db, &id).await?;
                db.topologies().start_deploy(&id).await?;
                crate::deploy::run_selected(&db, &id, true, Some(&build.id)).await?;
                stop.check()?;
                // Swarm tasks can outlive the server database and its service configuration.
                jobs.line(&id, "Installing the CI workload");
                execute(db.clone(), &jobs, &id, "install", Instant::now(), &stop, None).await?;
            }
            stop.check()?;
            let deadline =
                Instant::now() + Duration::from_secs(TRAFFIC_CHECK_SECONDS + RESTORE_SECONDS);
            let work = execute(db, &jobs, &id, &action, deadline, &stop, fixed);
            tokio::pin!(work);
            if action == "run" {
                tokio::select! {
                    biased;
                    _ = stop.wait() => work.await,
                    result = timeout_at(deadline, &mut work) => result
                    .context("Traffic-check deadline exceeded during setup, checks, or restoration").and_then(|r| r),
                }
            } else {
                work.await
            }
        }
        .await;
        if let Some(report) = jobs.0.lock().unwrap().get_mut(&id) {
            if let Some(timer) = &mut report.elapsed_ms {
                timer.finish();
            }
            let result = result.and_then(|()| {
                stop.check()?;
                if action == "run" {
                    report.confirm_traffic_checks()
                } else {
                    Ok(())
                }
            });
            report.status = match &result {
                Ok(_) => "passed",
                Err(e) if e.is::<crate::stop::Stopped>() => "stopped",
                Err(_) => "failed",
            }
            .into();
            if let Err(e) = result {
                let detail = format!("{e:#}");
                let reason = failure_summary(&detail);
                if report.status == "stopped" {
                    for (key, state) in &mut report.checks {
                        if state == "running" {
                            *state = "stopped".into();
                            if let Some(t) = report.check_elapsed_ms.get_mut(key) {
                                t.finish();
                            }
                        }
                    }
                } else {
                    report.fail_running_checks(None, &reason);
                }
                report.run_failure = Some(reason);
                report.lines.push(detail);
            }
        }
        lock.remove(&id);
        if preset_run {
            lock.remove("ci-preset");
        }
    });
    match run_id {
        Some(id) => (StatusCode::ACCEPTED, Json(serde_json::json!({"run_id":id}))).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

struct Host {
    ip: Ipv4Addr,
    key: TempKeyFile,
    server: bool,
    proxy: bool,
    run_token: Option<String>,
    benchmark: bool,
    dir: String,
    stack: String,
}
impl Host {
    async fn stop_units(&self, token: &str) -> anyhow::Result<()> {
        let command = format!(
            "systemctl stop 'nnlab-op-{token}-*.service' 'nnlab-route-nnlab-op-{token}-*.service'"
        );
        ssh::exec(&self.ip.to_string(), self.key.path(), &command).await?;
        Ok(())
    }

    async fn stop_work(&self, token: &str) -> anyhow::Result<String> {
        self.stop_units(token).await?;
        let command = format!(
            "python3 {}/devmesh.py {} stop-fixtures {token}",
            self.dir, self.stack
        );
        ssh::exec(&self.ip.to_string(), self.key.path(), &command).await
    }

    async fn script(&self, command: String) -> anyhow::Result<String> {
        let command = if let Some(token) = &self.run_token {
            let unit = format!("nnlab-op-{token}-{}", Uuid::new_v4().simple());
            let owner = if self.benchmark {
                format!("--setenv=NNLAB_ROLE_UNIT={unit}.service ")
            } else {
                String::new()
            };
            let runtime_seconds = if self.benchmark {
                345
            } else {
                TRAFFIC_CHECK_SECONDS
            };
            format!(
                "systemd-run --quiet --wait --pipe --collect --unit={unit} {owner}--property=RuntimeMaxSec={runtime_seconds}s {command}"
            )
        } else {
            command
        };
        ssh::exec(&self.ip.to_string(), self.key.path(), &command).await
    }

    async fn call(&self, args: &str) -> anyhow::Result<String> {
        self.script(format!(
            "python3 {}/devmesh.py {} {args}",
            self.dir, self.stack
        ))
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

async fn execute(
    db: Db,
    jobs: &MeshJobs,
    id: &str,
    action: &str,
    deadline: Instant,
    stop: &crate::stop::Stop,
    fixed: Option<benchmark::Fixed>,
) -> anyhow::Result<()> {
    if action == "run" {
        jobs.check(id, "setup", "running");
    }
    let stack = stack_name(id)?;
    let nodes = db.nodes().list_by_topology(id).await?;
    ensure!(
        nodes.len() == 2 && nodes.iter().all(|n| n.status == "occupied"),
        "Assign exactly two running nodes to this topology"
    );
    let token = Uuid::new_v4().simple().to_string();
    let mut hosts = Vec::new();
    for node in nodes {
        let ip = node.ip.as_deref().context("node has no address")?.parse()?;
        let host = Host {
            ip,
            key: node_key(&db, &node).await?,
            server: node.runs_server,
            benchmark: action == "benchmark",
            run_token: matches!(action, "run" | "benchmark").then(|| token.clone()),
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
        if fixed.is_some_and(|f| f.direct_rate().is_some()) {
            host.write("mesh_direct.py", include_str!("../deploy/mesh_direct.py"))
                .await?;
        }
        if action == "run" {
            host.write("mesh_sources.py", include_str!("../deploy/mesh_sources.py"))
                .await?;
            host.write("mesh_probe.py", include_str!("../deploy/mesh_probe.py"))
                .await?;
        }
        if matches!(action, "run" | "benchmark") {
            host.write("mesh_profile.py", include_str!("../deploy/mesh_profile.py"))
                .await?;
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
    if action == "install"
        || manager.call("current-fixture").await?.trim() == "false"
        || server.call("current-ingress").await?.trim() == "false"
    {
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
        if server.ip != manager.ip {
            for (action, name) in [
                ("ingress-cert", "ingress-crt.pem"),
                ("ingress-key", "ingress-key.pem"),
            ] {
                server.write(name, &manager.call(action).await?).await?;
            }
            server.call("install-cert transferred").await?;
        } else {
            server.call("install-cert").await?;
        }
        server.call("import").await?;
    }
    tokio::try_join!(server.call("ready"), proxy.call("listeners"))?;
    jobs.line(
        id,
        "All ten services registered with fourteen tasks across both nodes",
    );
    if action == "install" {
        jobs.line(id, "Ingress checks from the proxy node:");
        jobs.line(id, proxy.call(&format!("endpoints {}", proxy.ip)).await?);
        return Ok(());
    }
    let preview = graph::observe(server, jobs, id);
    tokio::pin!(preview);
    if action == "benchmark" {
        if let Some(rate) = fixed.and_then(|f| f.direct_rate()) {
            let trial = stop
                .during(direct::run(manager, worker, server, proxy, jobs, id, rate))
                .await;
            jobs.line(
                id,
                "Restoring Nullnet and verifying the workload on both nodes",
            );
            let (a, b) = tokio::join!(manager.stop_units(&token), worker.stop_units(&token));
            let recovery = async {
                direct::release(manager, worker).await?;
                a?;
                b?;
                tokio::try_join!(server.call("ready"), proxy.call("listeners"))?;
                benchmark::finish(server, manager, worker, &token).await
            }
            .await;
            recovery.with_context(|| {
                format!(
                    "Direct benchmark recovery failed (trial error: {:?})",
                    trial.as_ref().err()
                )
            })?;
            let row = trial?;
            jobs.0
                .lock()
                .unwrap()
                .get_mut(id)
                .unwrap()
                .results
                .push(row);
            return Ok(());
        }
        let trial = benchmark::run(server, proxy, manager, worker, jobs, id, fixed);
        let outcome = tokio::select! {
            result = stop.during(trial) => result,
            never = &mut preview => match never {},
        };
        jobs.line(id, "Checking benchmark cleanup on both nodes");
        if let Err(cleanup) = benchmark::finish(server, manager, worker, &token).await {
            return Err(cleanup.context(match &outcome {
                Ok(()) => "Benchmark cleanup failed".into(),
                Err(error) => format!("Benchmark cleanup failed after {error:#}"),
            }));
        }
        return outcome;
    }
    async fn profile(host: &Host, action: &str, token: &str) -> anyhow::Result<()> {
        let role = if host.server { "server" } else { "client" };
        let watchdog = if action == "begin" {
            format!(" {}", TRAFFIC_CHECK_SECONDS + RESTORE_SECONDS)
        } else {
            String::new()
        };
        ssh::exec(
            &host.ip.to_string(),
            host.key.path(),
            &format!(
                "python3 {}/mesh_profile.py {} {action} {token} {role}{watchdog}",
                host.dir, host.stack
            ),
        )
        .await?;
        Ok(())
    }
    let work = async {
        let (m, w) = tokio::join!(
            profile(manager, "begin", &token),
            profile(worker, "begin", &token)
        );
        m?;
        w?;
        stop.during(traffic_checks(
            server, proxy, manager, worker, jobs, id, &token,
        ))
        .await
    };
    let outcome = tokio::select! {
        result = timeout_at(deadline - Duration::from_secs(RESTORE_SECONDS), work) => result,
        never = &mut preview => match never {},
    }
    .with_context(|| {
        format!("Traffic checks exceeded {TRAFFIC_CHECK_SECONDS} seconds; restoring the mesh")
    })
    .and_then(|r| r);
    let (a, b) = tokio::join!(manager.stop_work(&token), worker.stop_work(&token));
    let restore = server.bench(&format!("restore {token}")).await;
    let (m, w) = tokio::join!(
        profile(manager, "finish", &token),
        profile(worker, "finish", &token)
    );
    a?;
    b?;
    restore?;
    m?;
    w?;
    if stop.requested() {
        benchmark::clean(server, manager, worker).await?;
    }
    outcome
}

async fn warm_shared_attachments(
    server: &Host,
    proxy: &Host,
    manager: &Host,
    worker: &Host,
    token: &str,
) -> anyhow::Result<()> {
    server.bench(&format!("limit-all {token}")).await?;
    let m = format!("baseline-ingress {} {} {token}", proxy.ip, manager.ip);
    let w = format!("baseline-ingress {} {} {token}", proxy.ip, worker.ip);
    let warmup = tokio::try_join!(manager.call(&m), worker.call(&w));
    server.bench(&format!("restore {token}")).await?;
    warmup?;
    benchmark::clean(server, manager, worker).await
}

async fn traffic_checks(
    server: &Host,
    proxy: &Host,
    manager: &Host,
    worker: &Host,
    jobs: &MeshJobs,
    id: &str,
    token: &str,
) -> anyhow::Result<()> {
    jobs.check(id, "baseline", "running");
    benchmark::clean(server, manager, worker).await?;
    async fn capture_baseline(host: &Host) -> anyhow::Result<bool> {
        let command = if host.proxy {
            "baseline proxy"
        } else {
            "baseline"
        };
        Ok(serde_json::from_str(&host.restart_check(command).await?)?)
    }
    let (m, w) = tokio::try_join!(capture_baseline(manager), capture_baseline(worker))?;
    if !(m && w) {
        warm_shared_attachments(server, proxy, manager, worker, token).await?;
        let (m, w) = tokio::try_join!(capture_baseline(manager), capture_baseline(worker))?;
        ensure!(
            m && w,
            "Baseline warmup did not attach every mesh task and the proxy"
        );
    }
    jobs.check(id, "baseline", "passed");
    jobs.check(id, "setup", "passed");
    // Measure recovery before restart/replay traffic can leave backend and egress teardown in flight.
    let ingress = ingress::run(
        server,
        proxy,
        [manager, worker],
        jobs,
        id,
        token,
        ingress::Mode::Adaptive,
    )
    .await;
    if let Err(error) = &ingress {
        jobs.line(id, format!("Ingress recovery phase: {error:#}"));
    }
    let restarts = restart::run(server, proxy, manager, worker, jobs, id, token).await;
    if let Err(error) = &restarts {
        jobs.line(id, format!("Restart verification: {error:#}"));
    }
    let [since, first_row]: [u64; 2] =
        serde_json::from_str(&server.restart_check("watermark").await?)?;
    let traffic = async {
        let run = format!("{token}-traffic");
        async fn snapshot(host: &Host, peer: &Host) -> anyhow::Result<serde_json::Value> {
            let json = host
                .call(&format!("snapshot {} {}", host.ip, peer.ip))
                .await?;
            Ok(serde_json::from_str(&json)?)
        }
        proxy.call(&format!("start-sink {run}")).await?;
        let (mgr_check, worker_check) = if manager.ip == proxy.ip {
            ("local", "remote")
        } else {
            ("remote", "local")
        };
        // Establish the workload paths before sampling so setup packets cannot pass a data check.
        let mut cold_egress_failure = None;
        let baseline = async {
            let m = format!("establish-backends manager {run}");
            let w = format!("establish-backends worker {run}");
            let role = if proxy.ip == manager.ip {
                "manager"
            } else {
                "worker"
            };
            let cold = format!("cold-egress {role} {run}");
            let (backend, udp) = tokio::join!(
                async { tokio::try_join!(manager.call(&m), worker.call(&w)) },
                proxy.call(&cold)
            );
            if let Err(error) = udp {
                cold_egress_failure = Some(format!("First UDP request/reply: {error:#}"));
            }
            if let Err(error) = backend {
                jobs.fail(id, "replicas", format!("Backend setup: {error:#}"));
                return Err(error);
            }
            let m = format!("warmup manager {} {run} {}", proxy.ip, manager.ip);
            let w = format!("warmup worker {} {run} {}", proxy.ip, worker.ip);
            let (left, right) = tokio::join!(manager.call(&m), worker.call(&w));
            for (check, result) in [(mgr_check, &left), (worker_check, &right)] {
                if let Err(error) = result {
                    jobs.fail(id, check, format!("HTTPS warmup: {error:#}"));
                }
            }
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
        async fn probe(host: &Host, args: &str, check: &str, jobs: &MeshJobs, id: &str) -> bool {
            jobs.check(id, check, "running");
            match host.call(args).await {
                Ok(lines) => {
                    jobs.line(id, lines);
                    jobs.check(id, check, "passed");
                    true
                }
                Err(e) => {
                    jobs.fail(id, check, format!("{e:#}"));
                    false
                }
            }
        }
        let workload = async {
            tokio::join!(
                probe(manager, &m, mgr_check, jobs, id),
                probe(worker, &w, worker_check, jobs, id)
            )
        };
        tokio::pin!(workload);
        let mut mgr = vec![mgr_before];
        let mut wrk = vec![worker_before];
        let results = loop {
            tokio::select! {
                pair = &mut workload => break Ok(pair),
                _ = tokio::time::sleep(Duration::from_secs(1)) => {
                    match tokio::try_join!(snapshot(manager,worker),snapshot(worker,manager)) {
                        Ok((a,b)) => { mgr.push(a); wrk.push(b); }
                        Err(e) => break Err(e),
                    }
                }
            }
        };
        proxy.call(&format!("stop-sink {run}")).await?;
        let (left, right) = results?;
        ensure!(left && right, "Traffic checks failed");
        jobs.check(id, "encryption", "running");
        let (a, b) = tokio::try_join!(snapshot(manager, worker), snapshot(worker, manager))?;
        mgr.push(a);
        wrk.push(b);
        let samples = HashMap::from([(manager.ip, mgr), (worker.ip, wrk)]);
        server
            .write("counter-samples.json", &serde_json::to_string(&samples)?)
            .await?;
        jobs.check(id, "replicas", "running");
        let command = format!("observed {run}");
        let (m, w) = tokio::try_join!(manager.call(&command), worker.call(&command))?;
        let both = [
            serde_json::from_str::<serde_json::Value>(&m)?,
            serde_json::from_str(&w)?,
        ];
        manager
            .write("observed-both.json", &serde_json::to_string(&both)?)
            .await?;
        let data = manager
            .call(&format!(
                "replica-paths {} {} {}",
                manager.ip, worker.ip, proxy.ip
            ))
            .await?;
        let proof: serde_json::Value = serde_json::from_str(&data)?;
        server
            .write("replica-transport.json", &proof["paths"].to_string())
            .await?;
        let missing: Vec<String> = serde_json::from_value(proof["missing"].clone())?;
        if missing.is_empty() {
            jobs.check(id, "replicas", "passed");
        } else {
            jobs.fail(id, "replicas", missing.join(", "));
        }
        let cross_crypto = format!("verify-cross-crypto {} {}", manager.ip, worker.ip);
        let endpoints = format!(
            "{since} {} {} {} {first_row}",
            manager.ip, worker.ip, proxy.ip
        );
        let crypto = format!("verify-crypto {endpoints}");
        let egress_crypto = format!("verify-egress-crypto {endpoints}");
        let ingress_crypto = format!("verify-ingress-crypto {endpoints}");
        let vxlan = format!("verify-vxlan {endpoints}");
        let (cross_crypto_ok, crypto_ok, ingress_crypto_ok, mut egress_crypto_ok, vxlan_ok) = tokio::join!(
            probe(server, &cross_crypto, "encryption", jobs, id),
            probe(server, &crypto, "crypto", jobs, id),
            probe(server, &ingress_crypto, "ingress_crypto", jobs, id),
            probe(server, &egress_crypto, "egress_crypto", jobs, id),
            probe(server, &vxlan, "vxlan", jobs, id),
        );
        if let Some(reason) = cold_egress_failure {
            jobs.fail(id, "egress_crypto", reason);
            egress_crypto_ok = false;
        }
        jobs.check(id, "sessions", "running");
        let replay_ids = server
            .call(&format!(
                "evidence-ids {since} {} {} {} {first_row}",
                manager.ip, worker.ip, proxy.ip
            ))
            .await?;
        let _: Vec<u32> = serde_json::from_str(&replay_ids)?;
        tokio::try_join!(
            manager.write("restart-edges.json", &replay_ids),
            worker.write("restart-edges.json", &replay_ids)
        )?;
        jobs.check(id, "sessions", "passed");
        ensure!(
            cross_crypto_ok && crypto_ok && ingress_crypto_ok && egress_crypto_ok && vxlan_ok,
            "Encryption verification failed"
        );
        Ok(())
    }
    .await;
    if let Err(error) = &traffic {
        jobs.line(id, format!("Traffic phase: {error:#}"));
        if let Some(report) = jobs.0.lock().unwrap().get_mut(id) {
            report.fail_running_checks(
                Some("restart_deploy"),
                &failure_summary(&format!("{error:#}")),
            );
        }
    }
    jobs.check(id, "teardown", "running");
    benchmark::clean(server, manager, worker).await?;
    for direction in ["ingress", "backend", "egress"] {
        jobs.check(id, &format!("closed_{direction}"), "running");
    }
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
    warm_shared_attachments(server, proxy, manager, worker, token).await?;
    tokio::try_join!(
        manager.restart_check("verify"),
        worker.restart_check("verify")
    )?;
    jobs.check(id, "teardown", "passed");
    // Deployment replay uses the regular workload. A card can pass only after
    // both ingress placements, session evidence and final kernel inventory are confirmed.
    {
        let mut reports = jobs.0.lock().unwrap();
        if let Some(report) = reports.get_mut(id)
            && report
                .checks
                .get("restart_deploy")
                .is_some_and(|s| s == "running")
        {
            let passed = ["local", "remote", "sessions", "replicas", "teardown"]
                .iter()
                .all(|key| report.checks.get(*key).is_some_and(|s| s == "passed"));
            report.checks.insert(
                "restart_deploy".into(),
                if passed { "passed" } else { "failed" }.into(),
            );
            if !passed {
                let missing: Vec<_> = ["local", "remote", "sessions", "replicas", "teardown"]
                    .into_iter()
                    .filter(|key| !report.checks.get(*key).is_some_and(|s| s == "passed"))
                    .collect();
                report.failures.insert(
                    "restart_deploy".into(),
                    format!(
                        "Post-deployment verification incomplete: {}",
                        missing.join(", ")
                    ),
                );
            }
            if let Some(timer) = report.check_elapsed_ms.get_mut("restart_deploy") {
                timer.finish();
            }
        }
    }
    // The restart inventory requires the original tasks. Roll the leaf only after
    // that assertion, then drain the one HTTPS session created by the replacement.
    jobs.check(id, "task_replacement", "running");
    let replacement = manager
        .restart_check(&format!(
            "replace-task {} {} {token}-replacement",
            proxy.ip, manager.ip
        ))
        .await;
    let drained = benchmark::clean(server, manager, worker).await;
    match replacement.and_then(|detail| drained.map(|()| detail)) {
        Ok(detail) => {
            jobs.line(id, detail);
            jobs.check(id, "task_replacement", "passed");
        }
        Err(error) => {
            jobs.fail(id, "task_replacement", format!("{error:#}"));
            return Err(error);
        }
    }
    let mixed = sources::run(server, proxy, manager, worker, jobs, id, token).await;
    restarts.and(ingress).and(traffic).and(mixed)
}

#[cfg(test)]
mod report_tests {
    use super::*;

    #[test]
    fn traffic_success_requires_a_pass_for_every_displayed_check() {
        let mut report = Report::default();
        let checks: Vec<[&str; 3]> =
            serde_json::from_str(include_str!("../../ui/src/trafficChecks.json")).unwrap();
        for [key, _, _] in checks {
            report.checks.insert(key.to_owned(), "passed".to_owned());
        }
        assert!(report.confirm_traffic_checks().is_ok());
        for state in ["running", "failed"] {
            report.checks.insert("restart_deploy".into(), state.into());
            assert!(report.confirm_traffic_checks().is_err());
        }
        report.checks.remove("restart_deploy");
        assert!(report.confirm_traffic_checks().is_err());
    }
}
