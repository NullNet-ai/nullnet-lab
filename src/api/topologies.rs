use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use super::builds::BuildView;
use super::error::to_response;
use crate::builder::queue::{BuildQueueHandle, BuildTask};
use crate::{builder, db, deploy};

pub(crate) use crate::builder::queue::BuildJobs;

/// Same shape as [`BuildJobs`], for deploy jobs — kept separate since a
/// build and a deploy are different operations that shouldn't share one
/// "is something running for this Topology" flag.
#[derive(Clone, Default)]
pub(crate) struct DeployJobs {
    handles: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
}

impl DeployJobs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn register(&self, topology_id: String, handle: tokio::task::AbortHandle) {
        self.handles.lock().unwrap().insert(topology_id, handle);
    }

    fn remove(&self, topology_id: &str) {
        self.handles.lock().unwrap().remove(topology_id);
    }

    fn is_running(&self, topology_id: &str) -> bool {
        self.handles.lock().unwrap().contains_key(topology_id)
    }
}

#[derive(Serialize)]
pub(crate) struct TopologyView {
    id: String,
    name: String,
    current_build_id: Option<String>,
    created_at: i64,
    updated_at: i64,
    deploy_status: Option<String>,
    deploy_log: String,
    deploy_error: Option<String>,
    deployed_at: Option<i64>,
    net_type: Option<String>,
    ingress_tcp_ports: Option<String>,
    ingress_udp_ports: Option<String>,
    egress_tcp_ports: Option<String>,
    egress_udp_ports: Option<String>,
}

impl From<db::models::Topology> for TopologyView {
    fn from(e: db::models::Topology) -> Self {
        Self {
            id: e.id,
            name: e.name,
            current_build_id: e.current_build_id,
            created_at: e.created_at,
            updated_at: e.updated_at,
            deploy_status: e.deploy_status,
            deploy_log: e.deploy_log,
            deploy_error: e.deploy_error,
            deployed_at: e.deployed_at,
            net_type: e.net_type,
            ingress_tcp_ports: e.ingress_tcp_ports,
            ingress_udp_ports: e.ingress_udp_ports,
            egress_tcp_ports: e.egress_tcp_ports,
            egress_udp_ports: e.egress_udp_ports,
        }
    }
}

pub(crate) async fn list_topologies(State(db): State<db::Db>) -> impl IntoResponse {
    to_response(
        db.topologies()
            .list()
            .await
            .map(|rows| rows.into_iter().map(TopologyView::from).collect::<Vec<_>>()),
    )
}

#[derive(Deserialize)]
pub(crate) struct CreateTopologyRequest {
    name: String,
}

/// Just enough to attach nodes to — a real Topology needs a name, secrets (see
/// `db::secrets`, generated here the same way `topologies().create` already
/// does it) and, later, a build. See `update_topology`/`delete_topology`/
/// `set_topology_build` below for editing one afterward.
pub(crate) async fn create_topology(
    State(db): State<db::Db>,
    Json(body): Json<CreateTopologyRequest>,
) -> impl IntoResponse {
    let name = body.name.trim();
    if name.is_empty() {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            "name must not be blank",
        )
            .into_response();
    }

    match db.topologies().create(name).await {
        Ok(topology) => {
            // Best-effort: a Topology is still usable without its secrets
            // freshly generated (nothing reads them until a real deploy
            // happens in Phase 6), but generate them now rather than lazily
            // so they're never missing later — mirrors the topology_id-keyed
            // shape `db::secrets` already exists in.
            let _ = db.secrets().generate_for_topology(&topology.id).await;
            (
                axum::http::StatusCode::CREATED,
                Json(TopologyView::from(topology)),
            )
                .into_response()
        }
        Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Partial update — every field optional, `None`/omitted means "leave
/// unchanged". Covers both Phase 7 mutability bullets that are really just
/// "edit a field on this Topology": renaming it, and overriding
/// `env_template`'s otherwise-hardcoded `NET_TYPE`/port-allowlist defaults.
#[derive(Deserialize, Default)]
pub(crate) struct UpdateTopologyRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    net_type: Option<String>,
    #[serde(default)]
    ingress_tcp_ports: Option<String>,
    #[serde(default)]
    ingress_udp_ports: Option<String>,
    #[serde(default)]
    egress_tcp_ports: Option<String>,
    #[serde(default)]
    egress_udp_ports: Option<String>,
}

pub(crate) async fn update_topology(
    State(db): State<db::Db>,
    Path(id): Path<String>,
    Json(body): Json<UpdateTopologyRequest>,
) -> impl IntoResponse {
    match db.topologies().get(&id).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
    if let Some(name) = &body.name
        && name.trim().is_empty()
    {
        return (StatusCode::BAD_REQUEST, "name must not be blank").into_response();
    }

    if let Some(kind) = &body.net_type
        && !(kind.eq_ignore_ascii_case("VXLAN") || kind.eq_ignore_ascii_case("VLAN"))
    {
        return (StatusCode::BAD_REQUEST, "NET_TYPE must be VXLAN or VLAN").into_response();
    }
    for ports in [
        &body.ingress_tcp_ports,
        &body.ingress_udp_ports,
        &body.egress_tcp_ports,
        &body.egress_udp_ports,
    ]
    .into_iter()
    .flatten()
    {
        if ports.contains(['\n', '\r'])
            || (!ports.is_empty()
                && ports
                    .split(',')
                    .any(|port| port.trim().parse::<u16>().is_err()))
        {
            return (
                StatusCode::BAD_REQUEST,
                "expected comma-separated port numbers",
            )
                .into_response();
        }
    }
    let update = db::models::TopologyUpdate {
        name: body.name.as_deref(),
        net_type: body.net_type.as_deref(),
        ingress_tcp_ports: body.ingress_tcp_ports.as_deref(),
        ingress_udp_ports: body.ingress_udp_ports.as_deref(),
        egress_tcp_ports: body.egress_tcp_ports.as_deref(),
        egress_udp_ports: body.egress_udp_ports.as_deref(),
        updated_at: None,
    };
    match db.topologies().update(&id, update).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Deletes a Topology — refuses (`409`) while a deploy is currently running
/// for it, same shape as `api::backends::delete_backend`'s golden-template-
/// job guard. Its nodes free back to the pool: `nodes.topology_id`'s
/// `ON DELETE SET NULL` FK clears the assignment itself, but a raw FK
/// cascade can't also recompute `status` — left alone, a node that was
/// `occupied` would stay `occupied` forever, never showing up again
/// anywhere a node picker filters on `idle` (the topology-creation wizard's
/// node-selection step included). So every one of this topology's nodes
/// also gets explicitly freed via `assign_topology(.., None)` — the same
/// method `assign_node_topology` already uses for exactly this, which only
/// resets an up (idle/occupied) node to `idle` and leaves a preparing/
/// offline/error one exactly as it is. Each one that was ever actually
/// deployed to (this Topology's `deployed_at` set) is first best-effort
/// torn down too, same as a node leaving via `assign_node_topology` — see
/// `deploy::teardown_node`.
pub(crate) async fn delete_topology(
    State(db): State<db::Db>,
    State(jobs): State<DeployJobs>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let topology = match db.topologies().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if jobs.is_running(&id) {
        return (
            StatusCode::CONFLICT,
            "a deploy is currently running for this topology",
        )
            .into_response();
    }

    let nodes = match db.nodes().list_by_topology(&id).await {
        Ok(n) => n,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if topology.deployed_at.is_some() {
        for node in &nodes {
            let db_for_task = db.clone();
            let node = node.clone();
            tokio::spawn(async move { deploy::teardown_node(&db_for_task, &node).await });
        }
    }

    if let Err(e) = db.topologies().delete(&id).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    for node in &nodes {
        let _ = db.nodes().assign_topology(&node.id, None).await;
    }

    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
pub(crate) struct SetTopologyBuildRequest {
    build_id: String,
}

/// Points this Topology's `current_build_id` at any existing **Success**
/// build, independent of triggering a new one — the actual fix for "deploy
/// a different build": `trigger_deploy` already deploys whatever
/// `current_build_id` currently points at, it just had no way to be pointed
/// anywhere but the one build that happened to finish most recently.
/// `db::topologies::set_current_build` already existed (only ever called by
/// the build queue worker on its own completion) — this is its first API
/// exposure, plus the "must be Success" check that call site never needed.
pub(crate) async fn set_topology_build(
    State(db): State<db::Db>,
    Path(id): Path<String>,
    Json(body): Json<SetTopologyBuildRequest>,
) -> impl IntoResponse {
    match db.topologies().get(&id).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
    let build = match db.builds().get(&body.build_id).await {
        Ok(Some(b)) => b,
        Ok(None) => return (StatusCode::BAD_REQUEST, "no such build").into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if build.status != db::enums::BuildStatus::Success.as_str() {
        return (
            StatusCode::CONFLICT,
            format!("that build did not succeed (status: {})", build.status),
        )
            .into_response();
    }

    match db.topologies().set_current_build(&id, &build.id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct TriggerBuildRequest {
    git_ref: String,
}

/// Submits a build for `git_ref` to the build queue (`builder::queue`,
/// which serializes every build against `LocalBuilder`'s one shared git
/// checkout — see there) using the operator's chosen `Builder` (`local`
/// today); once it succeeds, the queue's worker points this Topology's
/// `current_build_id` at the result. Refuses (`409`) if no builder is
/// chosen yet, or if a build is already running (queued or in progress)
/// for this Topology.
pub(crate) async fn trigger_build(
    State(db): State<db::Db>,
    State(jobs): State<BuildJobs>,
    State(queue): State<BuildQueueHandle>,
    Path(topology_id): Path<String>,
    Json(body): Json<TriggerBuildRequest>,
) -> impl IntoResponse {
    let git_ref = body.git_ref.trim();
    if git_ref.is_empty() {
        return (StatusCode::BAD_REQUEST, "git_ref must not be blank").into_response();
    }
    match db.topologies().get(&topology_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
    if jobs.is_running(&topology_id) {
        return (
            StatusCode::CONFLICT,
            "a build is already running for this topology",
        )
            .into_response();
    }
    let has_builder = match builder::from_db(&db).await {
        Ok(b) => b.is_some(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if !has_builder {
        return (StatusCode::CONFLICT, "no builder kind chosen yet").into_response();
    }

    let build = match db.builds().create(git_ref).await {
        Ok(b) => b,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    // Registered here, at submit time — not once the queue's worker
    // actually starts the build — so two rapid triggers for the same
    // Topology can't both queue before this flag is set.
    jobs.register(topology_id.clone());
    queue
        .submit(BuildTask {
            job_key: topology_id.clone(),
            topology_id: Some(topology_id),
            build_id: build.id.clone(),
            git_ref: git_ref.to_string(),
        })
        .await;

    (StatusCode::CREATED, Json(BuildView::from(build))).into_response()
}

#[derive(Deserialize, Default)]
pub(crate) struct TriggerDeployRequest {
    /// Defaults to `false` (preserve) — nullnet-server is the only role
    /// with a database (`DATABASE_URL=/var/nullnet/data/nullnet.db`, see
    /// `env_template::render_server_env`), untouched by the wipe every
    /// deploy already does to `/root/nullnet` (see `deploy::clean_node`).
    /// Set `true` for a genuinely from-scratch deploy — a fresh admin
    /// bootstrap, no leftover users/config from whatever was here before.
    #[serde(default)]
    wipe_database: bool,
}

/// Triggers `deploy::run` for this Topology in the background — refuses
/// (`409`) up front if a deploy is already running, or if the precondition
/// checks `deploy::run` would fail on anyway (no server/proxy node, a node
/// not up yet, no successful build) are already knowably false, so the
/// caller gets an immediate, specific reason rather than waiting for the
/// job to fail and having to go read its log.
pub(crate) async fn trigger_deploy(
    State(db): State<db::Db>,
    State(jobs): State<DeployJobs>,
    Path(topology_id): Path<String>,
    body: Option<Json<TriggerDeployRequest>>,
) -> impl IntoResponse {
    if jobs.is_running(&topology_id) {
        return (
            StatusCode::CONFLICT,
            "a deploy is already running for this topology",
        )
            .into_response();
    }
    match precheck_deploy(&db, &topology_id).await {
        Ok(Ok(())) => {}
        Ok(Err(message)) => return (StatusCode::CONFLICT, message).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }

    if let Err(e) = db.topologies().start_deploy(&topology_id).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let wipe_database = body.map(|Json(b)| b.wipe_database).unwrap_or_default();
    spawn_deploy_job(db, jobs, topology_id, wipe_database);
    StatusCode::ACCEPTED.into_response()
}

/// Same checks `deploy::validate_topology`/`run_inner` make internally,
/// duplicated here so a bad trigger fails the HTTP request immediately
/// instead of only showing up later in the Topology's deploy log. The outer
/// `Result` is a real error (500); the inner one is a precondition failure
/// (409, `Err(message)`) vs. all clear (`Ok(())`).
async fn precheck_deploy(db: &db::Db, topology_id: &str) -> anyhow::Result<Result<(), String>> {
    let Some(topology) = db.topologies().get(topology_id).await? else {
        return Ok(Err("no such topology".to_string()));
    };
    if topology.current_build_id.is_none() {
        return Ok(Err(
            "this topology has no build yet — trigger one first".to_string()
        ));
    }
    let nodes = db.nodes().list_by_topology(topology_id).await?;
    let server_count = nodes.iter().filter(|n| n.runs_server).count();
    let proxy_count = nodes.iter().filter(|n| n.runs_proxy).count();
    if server_count != 1 {
        return Ok(Err(format!(
            "needs exactly one server node assigned (has {server_count})"
        )));
    }
    if proxy_count != 1 {
        return Ok(Err(format!(
            "needs exactly one proxy node assigned (has {proxy_count})"
        )));
    }
    Ok(Ok(()))
}

fn spawn_deploy_job(db: db::Db, jobs: DeployJobs, topology_id: String, wipe_database: bool) {
    let jobs_for_task = jobs.clone();
    let topology_id_for_task = topology_id.clone();
    let handle = tokio::spawn(async move {
        let _ = deploy::run(&db, &topology_id_for_task, wipe_database).await;
        jobs_for_task.remove(&topology_id_for_task);
    });
    jobs.register(topology_id, handle.abort_handle());
}
