use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use super::error::to_response;
use crate::backend::{self, NodePowerAction};
use crate::{crypto, db, deploy};

/// Tracks each node's in-flight provisioning background task by `node_id`,
/// purely so `delete_node` can cancel it — same shape and same reasoning as
/// `backends::GoldenTemplateJobs` (kept as its own small type rather than a
/// shared generic registry, consistent with this codebase's per-purpose
/// repository/type style elsewhere). Nothing here persists: a job still
/// `pending`/`provisioning` after a restart is simply no longer cancellable
/// this way, same as it would be un-resumable either.
#[derive(Clone, Default)]
pub(crate) struct NodeJobs {
    handles: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
}

impl NodeJobs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn register(&self, node_id: String, handle: tokio::task::AbortHandle) {
        self.handles.lock().unwrap().insert(node_id, handle);
    }

    fn remove(&self, node_id: &str) {
        self.handles.lock().unwrap().remove(node_id);
    }

    /// Aborts this node's job if one is still running, and forgets it
    /// either way — a no-op if it already finished or never existed.
    fn abort(&self, node_id: &str) {
        if let Some(handle) = self.handles.lock().unwrap().remove(node_id) {
            handle.abort();
        }
    }
}

/// Public view of a `Node` row. Deliberately excludes `ssh_private_key_enc`
/// — that's an encrypted secret Phase 6's deploy step will need, and must
/// never leave the process even encrypted, same rule as
/// `backend::BackendView` and `credential_enc`. `ssh_public_key` is fine to
/// expose — it's not sensitive, and showing it lets an operator drop it
/// somewhere else if they ever need to reach the node directly.
#[derive(Serialize)]
pub(crate) struct NodeView {
    id: String,
    backend_id: String,
    /// `None` until assigned to a Topology — see `db::models::Node::topology_id`.
    topology_id: Option<String>,
    name: String,
    /// Independent, not mutually exclusive — a node can run both. Every
    /// node also always runs nullnet-client; that's universal and isn't
    /// its own field.
    runs_server: bool,
    runs_proxy: bool,
    status: String,
    remote_ref: Option<String>,
    ip: Option<String>,
    ssh_public_key: Option<String>,
    log: String,
    error_message: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl From<db::models::Node> for NodeView {
    fn from(n: db::models::Node) -> Self {
        Self {
            id: n.id,
            backend_id: n.backend_id,
            topology_id: n.topology_id,
            name: n.name,
            runs_server: n.runs_server,
            runs_proxy: n.runs_proxy,
            status: n.status,
            remote_ref: n.remote_ref,
            ip: n.ip,
            ssh_public_key: n.ssh_public_key,
            log: n.log,
            error_message: n.error_message,
            created_at: n.created_at,
            updated_at: n.updated_at,
        }
    }
}

/// All nodes across every Topology — there's no per-Topology scoping in this
/// read-only overview API (yet).
pub(crate) async fn list_nodes(State(db): State<db::Db>) -> impl IntoResponse {
    to_response(
        db.nodes()
            .list()
            .await
            .map(|rows| rows.into_iter().map(NodeView::from).collect::<Vec<_>>()),
    )
}

#[derive(Deserialize)]
pub(crate) struct CreateNodeRequest {
    /// Optional — a node is a resource pooled on a backend first, not
    /// owned by a Topology from creation. Leave unset to add it to the pool
    /// unassigned (`idle`), or set it to assign immediately (`occupied`).
    #[serde(default)]
    topology_id: Option<String>,
    backend_id: String,
    name: String,
}

/// Creates a node and spawns its provisioning job in the background — never
/// on the request that creates it, same "don't block on a slow job"
/// convention as `api::backends::create_backend`. Refuses up front (before
/// even inserting the `preparing` row) if the backend has no `ready` golden
/// template yet, or if the topology/backend references don't resolve —
/// `Backend::provision_node` re-checks the golden template regardless, but
/// there's no reason to create a row doomed to fail immediately.
///
/// Always created role-less: a node is a plain building block here, not
/// yet a server/proxy/client — assigning it a role is a Topology's decision
/// to make about it afterward (`set_node_roles`), never the node's own.
pub(crate) async fn create_node(
    State(db): State<db::Db>,
    State(jobs): State<NodeJobs>,
    Json(body): Json<CreateNodeRequest>,
) -> impl IntoResponse {
    let name = body.name.trim();
    if name.is_empty() {
        return (StatusCode::BAD_REQUEST, "name must not be blank").into_response();
    }

    let backend_row = match db.backends().get(&body.backend_id).await {
        Ok(Some(row)) => row,
        Ok(None) => return (StatusCode::BAD_REQUEST, "no such backend").into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if let Some(topology_id) = &body.topology_id {
        match db.topologies().get(topology_id).await {
            Ok(Some(_)) => {}
            Ok(None) => return (StatusCode::BAD_REQUEST, "no such topology").into_response(),
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    }
    match db.golden_templates().get_by_backend(&backend_row.id).await {
        Ok(Some(t)) if t.status == "ready" => {}
        Ok(Some(t)) => {
            return (
                StatusCode::CONFLICT,
                format!(
                    "this backend's golden template isn't ready yet (status: {})",
                    t.status
                ),
            )
                .into_response();
        }
        Ok(None) => {
            return (
                StatusCode::CONFLICT,
                "this backend has no golden template yet",
            )
                .into_response();
        }
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }

    let node = match db
        .nodes()
        .create(&backend_row.id, body.topology_id.as_deref(), name)
        .await
    {
        Ok(n) => n,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    spawn_node_job(db, jobs, node.id.clone(), backend_row);

    (StatusCode::CREATED, Json(NodeView::from(node))).into_response()
}

/// Registers the spawned task's `AbortHandle` in `jobs` so `delete_node` can
/// cancel it later — same convention as
/// `api::backends::spawn_golden_template_job`, see there for the full
/// reasoning.
fn spawn_node_job(db: db::Db, jobs: NodeJobs, node_id: String, backend_row: db::models::Backend) {
    let jobs_for_task = jobs.clone();
    let node_id_for_task = node_id.clone();
    let handle = tokio::spawn(async move {
        run_node_job(&db, &node_id_for_task, &backend_row).await;
        jobs_for_task.remove(&node_id_for_task);
    });
    jobs.register(node_id, handle.abort_handle());
}

async fn run_node_job(db: &db::Db, node_id: &str, backend_row: &db::models::Backend) {
    let credential = match crypto::cipher().decrypt(&backend_row.credential_enc) {
        Ok(c) => c,
        Err(e) => {
            fail_node(db, node_id, &e.to_string()).await;
            return;
        }
    };
    let adapter = match backend::from_kind(
        &backend_row.kind,
        &backend_row.api_url,
        &credential,
        &backend_row.config,
    ) {
        Ok(a) => a,
        Err(e) => {
            fail_node(db, node_id, &e.to_string()).await;
            return;
        }
    };

    if let Err(e) = adapter.provision_node(db, node_id).await {
        fail_node(db, node_id, &e.to_string()).await;
    }
}

async fn fail_node(db: &db::Db, node_id: &str, message: &str) {
    let _ = db
        .nodes()
        .set_status(node_id, db::enums::NodeStatus::Error, Some(message))
        .await;
}

/// Deletes a node: cancels its in-flight provisioning job (if any) and
/// tears down whatever it created on the real backend, regardless of the
/// job's final status — same "any recorded remote_ref is worth destroying"
/// reasoning as `api::backends::delete_backend`'s golden-template cleanup.
pub(crate) async fn delete_node(
    State(db): State<db::Db>,
    State(jobs): State<NodeJobs>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let row = match db.nodes().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    jobs.abort(&id);
    if let Some(remote_ref) = &row.remote_ref
        && let Some(adapter) = live_adapter(&db, &row.backend_id).await
    {
        adapter.destroy_node(remote_ref).await;
    }

    match db.nodes().delete(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct CheckReachabilityRequest {
    node_ids: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct CheckReachabilityResponse {
    pairs: Vec<deploy::reachability::PairResult>,
}

/// Backs the topology-creation wizard's "verify these nodes can reach each
/// other" step. Deliberately not scoped to a Topology at all — the wizard
/// runs this against its in-progress node selection, which may not be
/// assigned to (or may not yet even have) a Topology to belong to; all it
/// needs is `node_ids` resolving to real, already-provisioned nodes. See
/// `deploy::reachability` for how each pair is actually checked. With fewer
/// than two nodes there's nothing to check — returns an empty result rather
/// than a 400, since "just one node" is a perfectly valid (if trivial)
/// selection to move past this step with.
pub(crate) async fn check_reachability(
    State(db): State<db::Db>,
    Json(body): Json<CheckReachabilityRequest>,
) -> impl IntoResponse {
    if body.node_ids.len() < 2 {
        return Json(CheckReachabilityResponse { pairs: Vec::new() }).into_response();
    }
    let mut nodes = Vec::with_capacity(body.node_ids.len());
    for id in &body.node_ids {
        match db.nodes().get(id).await {
            Ok(Some(n)) => nodes.push(n),
            Ok(None) => {
                return (StatusCode::BAD_REQUEST, format!("no such node: {id}")).into_response();
            }
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    }
    let pairs = deploy::reachability::check_all(&db, &nodes).await;
    Json(CheckReachabilityResponse { pairs }).into_response()
}

#[derive(Deserialize)]
pub(crate) struct PowerRequest {
    action: PowerActionRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PowerActionRequest {
    Start,
    Stop,
    Restart,
}

impl From<PowerActionRequest> for NodePowerAction {
    fn from(a: PowerActionRequest) -> Self {
        match a {
            PowerActionRequest::Start => NodePowerAction::Start,
            PowerActionRequest::Stop => NodePowerAction::Stop,
            PowerActionRequest::Restart => NodePowerAction::Restart,
        }
    }
}

/// Starts, stops, or restarts an already-provisioned node — refuses with
/// `409` if the node has no `remote_ref` yet (still provisioning, or
/// provisioning never got far enough to create anything).
pub(crate) async fn set_node_power(
    State(db): State<db::Db>,
    Path(id): Path<String>,
    Json(body): Json<PowerRequest>,
) -> impl IntoResponse {
    let row = match db.nodes().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let Some(remote_ref) = &row.remote_ref else {
        return (
            StatusCode::CONFLICT,
            "this node has nothing provisioned yet",
        )
            .into_response();
    };
    let Some(adapter) = live_adapter(&db, &row.backend_id).await else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not reach this node's backend",
        )
            .into_response();
    };

    let action: NodePowerAction = body.action.into();
    if let Err(e) = adapter.set_node_power(remote_ref, action).await {
        return (StatusCode::BAD_GATEWAY, e.to_string()).into_response();
    }

    let new_status = match action {
        NodePowerAction::Start | NodePowerAction::Restart => {
            db::enums::active_status_for(row.topology_id.as_deref())
        }
        NodePowerAction::Stop => db::enums::NodeStatus::Offline,
    };
    let _ = db.nodes().set_status(&id, new_status, None).await;
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
pub(crate) struct AssignNodeRequest {
    topology_id: Option<String>,
}

/// nullnet is single-server/single-proxy (see `deploy::validate_topology`) —
/// returns which role, if any, giving a node `runs_server`/`runs_proxy` on
/// `topology_id` would collide with a *different* node already holding that
/// role there. Only `set_node_roles` calls this now — role belongs to the
/// Topology's decision alone, and `assign_node_topology` always hands a
/// node over role-less (see `db::nodes::assign_topology`), so there's
/// nothing left for assignment time to conflict over — but this still gives
/// the operator an immediate, specific 409 at role-edit time instead of a
/// deploy that fails later.
async fn conflicting_role(
    db: &db::Db,
    topology_id: &str,
    exclude_node_id: &str,
    runs_server: bool,
    runs_proxy: bool,
) -> anyhow::Result<Option<&'static str>> {
    let nodes = db.nodes().list_by_topology(topology_id).await?;
    let other = |n: &&db::models::Node| n.id != exclude_node_id;
    if runs_server && nodes.iter().filter(other).any(|n| n.runs_server) {
        return Ok(Some("server"));
    }
    if runs_proxy && nodes.iter().filter(other).any(|n| n.runs_proxy) {
        return Ok(Some("proxy"));
    }
    Ok(None)
}

/// Assigns (or unassigns, if `topology_id` is `null`) an existing node to a
/// Topology — Phase 5 only let this be set at node-creation time; Phase 6
/// added this so a node can be added to (or moved out of) a Topology
/// afterward, e.g. to fix up a topology that's missing a role. A node
/// always arrives role-less at its new Topology (or the pool) regardless of
/// whatever role it held before — see `db::nodes::assign_topology` — so
/// there's nothing here to conflict over; picking its role (if any) is a
/// separate, deliberate step via `set_node_roles` once it's landed.
/// Best-effort tears down whatever was deployed to this node on the
/// Topology it's leaving, if that Topology was ever actually deployed.
pub(crate) async fn assign_node_topology(
    State(db): State<db::Db>,
    Path(id): Path<String>,
    Json(body): Json<AssignNodeRequest>,
) -> impl IntoResponse {
    let node = match db.nodes().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if let Some(topology_id) = &body.topology_id {
        match db.topologies().get(topology_id).await {
            Ok(Some(_)) => {}
            Ok(None) => return (StatusCode::BAD_REQUEST, "no such topology").into_response(),
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    }

    let old_topology_id = node.topology_id.clone();
    let updated = match db
        .nodes()
        .assign_topology(&id, body.topology_id.as_deref())
        .await
    {
        Ok(n) => n,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    if old_topology_id != body.topology_id
        && let Some(old_id) = old_topology_id
        && let Ok(Some(old_topology)) = db.topologies().get(&old_id).await
        && old_topology.deployed_at.is_some()
    {
        // Fire-and-forget: this node has already moved in the DB, so the
        // response shouldn't wait on (or fail because of) an SSH round
        // trip to a node that just left this Topology and may well be
        // unreachable — see `deploy::teardown_node`.
        tokio::spawn(async move { deploy::teardown_node(&db, &updated).await });
    }

    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
pub(crate) struct SetNodeRolesRequest {
    runs_server: bool,
    runs_proxy: bool,
}

/// Flips `runs_server`/`runs_proxy` on an already-created node — a role is
/// a Topology's decision about one of its own nodes (see `db::nodes::
/// create`/`assign_topology`), so this refuses (`409`) on a node with no
/// Topology at all: assign it somewhere first. Enforces the same
/// exactly-one-server/exactly-one-proxy-per-Topology invariant
/// `deploy::validate_topology` needs, checked against whatever Topology
/// this node is *currently* assigned to. Doesn't touch anything already
/// deployed to this node — unlike reassigning away from a Topology, a role
/// flip alone has no defined teardown target (which service would need to
/// come down depends on exactly what changed), so this stays a plain DB
/// update.
pub(crate) async fn set_node_roles(
    State(db): State<db::Db>,
    Path(id): Path<String>,
    Json(body): Json<SetNodeRolesRequest>,
) -> impl IntoResponse {
    let node = match db.nodes().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    let Some(topology_id) = &node.topology_id else {
        return (
            StatusCode::CONFLICT,
            "this node isn't assigned to a topology yet — a role only makes sense as part of one",
        )
            .into_response();
    };
    match conflicting_role(&db, topology_id, &id, body.runs_server, body.runs_proxy).await {
        Ok(Some(role)) => {
            return (
                StatusCode::CONFLICT,
                format!("this topology already has a {role} node assigned"),
            )
                .into_response();
        }
        Ok(None) => {}
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }

    match db
        .nodes()
        .set_roles(&id, body.runs_server, body.runs_proxy)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Serialize)]
pub(crate) struct ContainerView {
    id: String,
    name: String,
    image: String,
    state: String,
    status: String,
    /// Set only when `stack` below matches one of this node's own pinned
    /// Stacks — `None` for a container `docker compose` never labeled (or
    /// one nullnet-lab simply doesn't know about).
    stack_id: Option<String>,
    stack_name: Option<String>,
    managed: bool,
}

#[derive(Serialize)]
pub(crate) struct NodeContainersResponse {
    containers: Vec<ContainerView>,
}

/// Live SSH query, not cached or persisted — container state is inherently
/// "what's true right now" (same reasoning as `check_reachability`, the one
/// other place this codebase does a fast inline SSH round trip instead of a
/// background job). Every container `docker ps -a` finds is returned, not
/// just ones from a Stack this node knows about — tagged `managed: true`
/// when its compose-project label matches one of this node's pinned
/// Stacks, so the legacy/out-of-band containers `deploy::
/// nudge_dependent_docker` already tolerates get a clear "not ours" badge
/// instead of being hidden.
pub(crate) async fn get_node_containers(
    State(db): State<db::Db>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let node = match db.nodes().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let Some(ip) = node.ip.as_deref() else {
        return (StatusCode::CONFLICT, "this node has no IP yet").into_response();
    };
    let key = match deploy::node_key(&db, &node).await {
        Ok(k) => k,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let containers = match deploy::stacks::list_containers(ip, key.path()).await {
        Ok(c) => c,
        Err(e) => return (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    };
    let stacks = db.stacks().list_by_node(&id).await.unwrap_or_default();

    let views = containers
        .into_iter()
        .map(|c| {
            let matched = c
                .stack
                .as_deref()
                .and_then(|project| stacks.iter().find(|s| s.name == project));
            ContainerView {
                id: c.id,
                name: c.name,
                image: c.image,
                state: c.state,
                status: c.status,
                stack_id: matched.map(|s| s.id.clone()),
                stack_name: c.stack,
                managed: matched.is_some(),
            }
        })
        .collect();

    Json(NodeContainersResponse { containers: views }).into_response()
}

/// Restarts one container on this node by name — same image, no pull. For
/// a pull-and-recreate, see `deploy::stacks::update` (one level up, at the
/// Stack, not one container inside it).
pub(crate) async fn restart_node_container(
    State(db): State<db::Db>,
    Path((id, container)): Path<(String, String)>,
) -> impl IntoResponse {
    if let Err(e) = deploy::stacks::validate_name(&container) {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    let node = match db.nodes().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let Some(ip) = node.ip.as_deref() else {
        return (StatusCode::CONFLICT, "this node has no IP yet").into_response();
    };
    let key = match deploy::node_key(&db, &node).await {
        Ok(k) => k,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    match deploy::stacks::restart_container(ip, key.path(), &container).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct LogsQuery {
    /// How many trailing lines to tail — defaults to 200, clamped to
    /// `[1, 2000]` so a stray huge value can't turn this into an
    /// accidental full-journal dump over SSH.
    lines: Option<u32>,
}

#[derive(Serialize)]
pub(crate) struct NodeLogsResponse {
    service: String,
    log: String,
}

/// Live `journalctl -u {service}` tail for one of this node's nullnet
/// systemd units — same "what's true right now" reasoning as
/// `get_node_containers`, not persisted or cached. `service` must be one of
/// `deploy::NULLNET_SERVICES`; anything else is a `400` before any DB
/// lookup or SSH round trip happens, same as `restart_node_container`
/// validates `container` up front.
pub(crate) async fn get_node_service_log(
    State(db): State<db::Db>,
    Path((id, service)): Path<(String, String)>,
    Query(query): Query<LogsQuery>,
) -> impl IntoResponse {
    if let Err(e) = deploy::validate_service(&service) {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    let node = match db.nodes().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let Some(ip) = node.ip.as_deref() else {
        return (StatusCode::CONFLICT, "this node has no IP yet").into_response();
    };
    let key = match deploy::node_key(&db, &node).await {
        Ok(k) => k,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let lines = query.lines.unwrap_or(200).clamp(1, 2000);
    match deploy::fetch_service_log(ip, key.path(), &service, lines).await {
        Ok(log) => Json(NodeLogsResponse { service, log }).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

/// Decrypts `backend_id`'s stored credential and constructs its adapter.
/// `None` on any failure along the way (backend gone, bad credential,
/// unknown kind) — every caller here treats that as "can't reach the
/// backend right now", not a distinct error worth its own message.
async fn live_adapter(db: &db::Db, backend_id: &str) -> Option<Box<dyn backend::Backend>> {
    let row = db.backends().get(backend_id).await.ok()??;
    let credential = crypto::cipher().decrypt(&row.credential_enc).ok()?;
    backend::from_kind(&row.kind, &row.api_url, &credential, &row.config).ok()
}
