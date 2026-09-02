//! HTTP surface for `db::stacks`/`deploy::stacks` — one docker-compose
//! stack, owned by a Topology, pinned to at most one of its nodes. No
//! nested single-resource `GET` here (same convention as `nodes`/
//! `topologies`, not `builds`' one exception) — a stack has no persisted
//! child rows to justify that.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use super::error::to_response;
use crate::db::enums::{NodeStatus, StackStatus};
use crate::db::models::Node;
use crate::{db, deploy};

/// Tracks each stack's in-flight apply/update job by `stack_id` — same
/// shape as `topologies::DeployJobs`/`nodes::NodeJobs`, kept as its own
/// type per this codebase's per-purpose-registry convention.
#[derive(Clone, Default)]
pub(crate) struct StackJobs {
    handles: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
}

impl StackJobs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn register(&self, stack_id: String, handle: tokio::task::AbortHandle) {
        self.handles.lock().unwrap().insert(stack_id, handle);
    }

    fn remove(&self, stack_id: &str) {
        self.handles.lock().unwrap().remove(stack_id);
    }

    fn is_running(&self, stack_id: &str) -> bool {
        self.handles.lock().unwrap().contains_key(stack_id)
    }
}

#[derive(Serialize)]
pub(crate) struct StackView {
    id: String,
    topology_id: String,
    node_id: Option<String>,
    name: String,
    compose_yaml: String,
    status: String,
    log: String,
    error_message: Option<String>,
    applied_at: Option<i64>,
    created_at: i64,
    updated_at: i64,
}

impl From<db::models::Stack> for StackView {
    fn from(s: db::models::Stack) -> Self {
        Self {
            id: s.id,
            topology_id: s.topology_id,
            node_id: s.node_id,
            name: s.name,
            compose_yaml: s.compose_yaml,
            status: s.status,
            log: s.log,
            error_message: s.error_message,
            applied_at: s.applied_at,
            created_at: s.created_at,
            updated_at: s.updated_at,
        }
    }
}

/// All stacks across every Topology — no per-Topology scoping in this
/// read-only overview API, same as `nodes::list_nodes`; the frontend
/// filters by `topology_id` itself.
pub(crate) async fn list_stacks(State(db): State<db::Db>) -> impl IntoResponse {
    to_response(
        db.stacks()
            .list()
            .await
            .map(|rows| rows.into_iter().map(StackView::from).collect::<Vec<_>>()),
    )
}

#[derive(Deserialize)]
pub(crate) struct CreateStackRequest {
    topology_id: String,
    name: String,
    #[serde(default)]
    compose_yaml: String,
    #[serde(default)]
    node_id: Option<String>,
}

/// A node pinned at creation must already belong to `topology_id` — same
/// invariant `assign_node`/`patch_stack` enforce afterward.
async fn node_belongs_to_topology(
    db: &db::Db,
    node_id: &str,
    topology_id: &str,
) -> anyhow::Result<Result<(), &'static str>> {
    match db.nodes().get(node_id).await? {
        Some(n) if n.topology_id.as_deref() == Some(topology_id) => Ok(Ok(())),
        Some(_) => Ok(Err("that node isn't assigned to this topology")),
        None => Ok(Err("no such node")),
    }
}

pub(crate) async fn create_stack(
    State(db): State<db::Db>,
    Json(body): Json<CreateStackRequest>,
) -> impl IntoResponse {
    let name = body.name.trim();
    if let Err(e) = deploy::stacks::validate_name(name) {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    match db.topologies().get(&body.topology_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return (StatusCode::BAD_REQUEST, "no such topology").into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
    if let Some(node_id) = &body.node_id {
        match node_belongs_to_topology(&db, node_id, &body.topology_id).await {
            Ok(Ok(())) => {}
            Ok(Err(message)) => return (StatusCode::BAD_REQUEST, message).into_response(),
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    }

    match db
        .stacks()
        .create(
            &body.topology_id,
            body.node_id.as_deref(),
            name,
            &body.compose_yaml,
        )
        .await
    {
        Ok(stack) => (StatusCode::CREATED, Json(StackView::from(stack))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize, Default)]
pub(crate) struct PatchStackRequest {
    #[serde(default)]
    compose_yaml: Option<String>,
    /// Absent = leave the pin alone; `null` = unpin; a node id = pin there
    /// (moving straight from one pinned node to another is handled in one
    /// call — see `patch_stack`).
    #[serde(default, deserialize_with = "deserialize_some")]
    node_id: Option<Option<String>>,
}

// serde's `#[serde(default)]` alone can't distinguish "field absent" from
// "field present with value null" for an `Option<Option<T>>` — this maps a
// present field (whatever its value) to `Some(..)`, leaving `#[serde(default)]`
// to supply the outer `None` when the field is absent entirely. Same trick
// this crate would need anywhere else a PATCH needs a real tri-state
// (absent/null/value); nothing else here has needed it yet.
fn deserialize_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

/// Partial update — compose content and/or which node this stack is pinned
/// to. A `node_id` change (including straight from one pinned node to
/// another) is handled in one call: best-effort tears down whatever was
/// running on the *old* node before pinning the new one, fire-and-forget
/// (same "don't block the response on a possibly-unreachable node"
/// reasoning as `assign_node_topology`'s `teardown_node` spawn).
pub(crate) async fn patch_stack(
    State(db): State<db::Db>,
    Path(id): Path<String>,
    Json(body): Json<PatchStackRequest>,
) -> impl IntoResponse {
    let stack = match db.stacks().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    if let Some(compose_yaml) = &body.compose_yaml
        && let Err(e) = db.stacks().update_compose(&id, compose_yaml).await
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    if let Some(new_node_id) = &body.node_id {
        if let Some(node_id) = new_node_id {
            match node_belongs_to_topology(&db, node_id, &stack.topology_id).await {
                Ok(Ok(())) => {}
                Ok(Err(message)) => return (StatusCode::BAD_REQUEST, message).into_response(),
                Err(e) => {
                    return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
                }
            }
        }
        if let Err(e) = db.stacks().assign_node(&id, new_node_id.as_deref()).await {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        if stack.node_id.as_deref() != new_node_id.as_deref()
            && let Some(old_node_id) = &stack.node_id
            && let Ok(Some(old_node)) = db.nodes().get(old_node_id).await
        {
            let stack_name = stack.name.clone();
            tokio::spawn(
                async move { teardown_stack_from_node(&db, &stack_name, &old_node).await },
            );
        }
    }

    StatusCode::NO_CONTENT.into_response()
}

/// Best-effort `docker compose down` + directory removal for `stack_name`
/// on `node`, folding the outcome into the stack's own log — shared by
/// `patch_stack` (unpin/move) and `delete_stack`.
async fn teardown_stack_from_node(db: &db::Db, stack_name: &str, node: &Node) {
    let Some(ip) = node.ip.as_deref() else {
        return;
    };
    let Ok(key) = deploy::node_key(db, node).await else {
        return;
    };
    let _ = deploy::stacks::remove(ip, key.path(), stack_name).await;
}

/// Best-effort tears down whatever this stack has running on its pinned
/// node, then deletes the row. Refuses (`409`) while an apply/update is in
/// flight for it.
pub(crate) async fn delete_stack(
    State(db): State<db::Db>,
    State(jobs): State<StackJobs>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let stack = match db.stacks().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if jobs.is_running(&id) {
        return (
            StatusCode::CONFLICT,
            "an apply/update is currently running for this stack",
        )
            .into_response();
    }

    if let Some(node_id) = &stack.node_id
        && let Ok(Some(node)) = db.nodes().get(node_id).await
    {
        let db_for_task = db.clone();
        let stack_name = stack.name.clone();
        tokio::spawn(
            async move { teardown_stack_from_node(&db_for_task, &stack_name, &node).await },
        );
    }

    match db.stacks().delete(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Same checks `deploy::validate_topology` uses for the server/proxy nodes
/// it requires up — a stack can only be applied/updated against a node
/// that's actually up and reachable.
async fn precheck_action(
    db: &db::Db,
    stack: &db::models::Stack,
) -> anyhow::Result<Result<Node, String>> {
    let Some(node_id) = &stack.node_id else {
        return Ok(Err("this stack isn't pinned to a node yet".to_string()));
    };
    let Some(node) = db.nodes().get(node_id).await? else {
        return Ok(Err(
            "the node this stack is pinned to no longer exists".to_string()
        ));
    };
    if node.status != NodeStatus::Occupied.as_str() {
        return Ok(Err(format!(
            "node '{}' is not up yet (status: {})",
            node.name, node.status
        )));
    }
    if node.ip.is_none() {
        return Ok(Err(format!("node '{}' has no IP yet", node.name)));
    }
    Ok(Ok(node))
}

/// Shared precheck + job bookkeeping for `apply_stack`/`update_stack` — the
/// two differ only in which `deploy::stacks` function actually runs against
/// the node, so that alone is left to each caller's own spawned task.
///
/// `Err` is boxed — `axum::response::Response` is well over clippy's
/// `result_large_err` threshold (128 bytes), and this function returns
/// through several early `Err` paths, so leaving it unboxed would make
/// every one of those a large stack copy.
async fn precheck_and_start(
    db: &db::Db,
    jobs: &StackJobs,
    id: &str,
) -> Result<(db::models::Stack, Node), Box<axum::response::Response>> {
    let stack = match db.stacks().get(id).await {
        Ok(Some(row)) => row,
        Ok(None) => return Err(Box::new(StatusCode::NOT_FOUND.into_response())),
        Err(e) => {
            return Err(Box::new(
                (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
            ));
        }
    };
    if jobs.is_running(id) {
        return Err(Box::new(
            (
                StatusCode::CONFLICT,
                "an apply/update is already running for this stack",
            )
                .into_response(),
        ));
    }
    let node = match precheck_action(db, &stack).await {
        Ok(Ok(node)) => node,
        Ok(Err(message)) => return Err(Box::new((StatusCode::CONFLICT, message).into_response())),
        Err(e) => {
            return Err(Box::new(
                (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
            ));
        }
    };
    if let Err(e) = db.stacks().set_status(id, StackStatus::Applying).await {
        return Err(Box::new(
            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        ));
    }
    Ok((stack, node))
}

/// Pushes (possibly edited) `compose_yaml` and runs `docker compose up -d`
/// — no pull. Async, `202`: precheck (`409`) requires the stack be pinned
/// to a node that's `occupied` with an IP, and no apply/update already in
/// flight for this stack.
pub(crate) async fn apply_stack(
    State(db): State<db::Db>,
    State(jobs): State<StackJobs>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let (stack, node) = match precheck_and_start(&db, &jobs, &id).await {
        Ok(ok) => ok,
        Err(response) => return *response,
    };

    let jobs_for_task = jobs.clone();
    let id_for_task = id.clone();
    let handle = tokio::spawn(async move {
        let outcome = match deploy::node_key(&db, &node).await {
            Ok(key) => deploy::stacks::apply(
                node.ip.as_deref().expect("checked by precheck_action"),
                key.path(),
                &stack.name,
                &stack.compose_yaml,
            )
            .await
            .map(|_| ()),
            Err(e) => Err(e),
        };
        let _ = match outcome {
            Ok(()) => {
                db.stacks()
                    .finish_apply(&id_for_task, StackStatus::Running, None)
                    .await
            }
            Err(e) => {
                db.stacks()
                    .finish_apply(&id_for_task, StackStatus::Failed, Some(&e.to_string()))
                    .await
            }
        };
        jobs_for_task.remove(&id_for_task);
    });
    jobs.register(id, handle.abort_handle());
    StatusCode::ACCEPTED.into_response()
}

/// `docker compose pull` then `up -d` — the only one of the two actions
/// that can bring in new, unvetted image content.
pub(crate) async fn update_stack(
    State(db): State<db::Db>,
    State(jobs): State<StackJobs>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let (stack, node) = match precheck_and_start(&db, &jobs, &id).await {
        Ok(ok) => ok,
        Err(response) => return *response,
    };

    let jobs_for_task = jobs.clone();
    let id_for_task = id.clone();
    let handle = tokio::spawn(async move {
        let outcome = match deploy::node_key(&db, &node).await {
            Ok(key) => deploy::stacks::update(
                node.ip.as_deref().expect("checked by precheck_action"),
                key.path(),
                &stack.name,
                &stack.compose_yaml,
            )
            .await
            .map(|_| ()),
            Err(e) => Err(e),
        };
        let _ = match outcome {
            Ok(()) => {
                db.stacks()
                    .finish_apply(&id_for_task, StackStatus::Running, None)
                    .await
            }
            Err(e) => {
                db.stacks()
                    .finish_apply(&id_for_task, StackStatus::Failed, Some(&e.to_string()))
                    .await
            }
        };
        jobs_for_task.remove(&id_for_task);
    });
    jobs.register(id, handle.abort_handle());
    StatusCode::ACCEPTED.into_response()
}
