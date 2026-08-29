use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use super::builds::BuildView;
use super::error::to_response;
use crate::{builder, db, deploy};

/// Tracks each Entry's in-flight build/deploy background task by `entry_id`
/// — same shape as `nodes::NodeJobs`/`backends::GoldenTemplateJobs` (kept as
/// its own small per-purpose type rather than a shared generic registry,
/// consistent with this codebase's style elsewhere). Doubles as a guard
/// against triggering a second build/deploy for an Entry while one's still
/// running.
#[derive(Clone, Default)]
pub(crate) struct BuildJobs {
    handles: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
}

impl BuildJobs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn register(&self, entry_id: String, handle: tokio::task::AbortHandle) {
        self.handles.lock().unwrap().insert(entry_id, handle);
    }

    fn remove(&self, entry_id: &str) {
        self.handles.lock().unwrap().remove(entry_id);
    }

    fn is_running(&self, entry_id: &str) -> bool {
        self.handles.lock().unwrap().contains_key(entry_id)
    }
}

/// Same shape as [`BuildJobs`], for deploy jobs — kept separate since a
/// build and a deploy are different operations that shouldn't share one
/// "is something running for this Entry" flag.
#[derive(Clone, Default)]
pub(crate) struct DeployJobs {
    handles: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
}

impl DeployJobs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn register(&self, entry_id: String, handle: tokio::task::AbortHandle) {
        self.handles.lock().unwrap().insert(entry_id, handle);
    }

    fn remove(&self, entry_id: &str) {
        self.handles.lock().unwrap().remove(entry_id);
    }

    fn is_running(&self, entry_id: &str) -> bool {
        self.handles.lock().unwrap().contains_key(entry_id)
    }
}

#[derive(Serialize)]
pub(crate) struct EntryView {
    id: String,
    name: String,
    current_build_id: Option<String>,
    created_at: i64,
    updated_at: i64,
    deploy_status: Option<String>,
    deploy_log: String,
    deploy_error: Option<String>,
    deployed_at: Option<i64>,
}

impl From<db::models::Entry> for EntryView {
    fn from(e: db::models::Entry) -> Self {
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
        }
    }
}

pub(crate) async fn list_entries(State(db): State<db::Db>) -> impl IntoResponse {
    to_response(
        db.entries()
            .list()
            .await
            .map(|rows| rows.into_iter().map(EntryView::from).collect::<Vec<_>>()),
    )
}

#[derive(Deserialize)]
pub(crate) struct CreateEntryRequest {
    name: String,
}

/// Just enough to attach nodes to — a real Entry needs a name, secrets (see
/// `db::secrets`, generated here the same way `entries().create` already
/// does it) and, later, a build. Full Entry management (edit, delete,
/// trigger deploy) is still Phase 9's to build.
pub(crate) async fn create_entry(
    State(db): State<db::Db>,
    Json(body): Json<CreateEntryRequest>,
) -> impl IntoResponse {
    let name = body.name.trim();
    if name.is_empty() {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            "name must not be blank",
        )
            .into_response();
    }

    match db.entries().create(name).await {
        Ok(entry) => {
            // Best-effort: an Entry is still usable without its secrets
            // freshly generated (nothing reads them until a real deploy
            // happens in Phase 6), but generate them now rather than lazily
            // so they're never missing later — mirrors the entry_id-keyed
            // shape `db::secrets` already exists in.
            let _ = db.secrets().generate_for_entry(&entry.id).await;
            (
                axum::http::StatusCode::CREATED,
                Json(EntryView::from(entry)),
            )
                .into_response()
        }
        Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct TriggerBuildRequest {
    git_ref: String,
}

/// Builds nullnet from `git_ref` using the operator's chosen `Builder`
/// (`local` today) and, once it succeeds, points this Entry's
/// `current_build_id` at the result — the first production caller of
/// `Builder::build`/`db.builds().create()`/`entries().set_current_build`,
/// all of which previously only had test callers. Refuses (`409`) if no
/// builder is chosen yet, or if a build is already running for this Entry.
pub(crate) async fn trigger_build(
    State(db): State<db::Db>,
    State(jobs): State<BuildJobs>,
    Path(entry_id): Path<String>,
    Json(body): Json<TriggerBuildRequest>,
) -> impl IntoResponse {
    let git_ref = body.git_ref.trim();
    if git_ref.is_empty() {
        return (StatusCode::BAD_REQUEST, "git_ref must not be blank").into_response();
    }
    match db.entries().get(&entry_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
    if jobs.is_running(&entry_id) {
        return (
            StatusCode::CONFLICT,
            "a build is already running for this entry",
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

    spawn_build_job(db, jobs, entry_id, build.id.clone(), git_ref.to_string());

    (StatusCode::CREATED, Json(BuildView::from(build))).into_response()
}

fn spawn_build_job(
    db: db::Db,
    jobs: BuildJobs,
    entry_id: String,
    build_id: String,
    git_ref: String,
) {
    let jobs_for_task = jobs.clone();
    let entry_id_for_task = entry_id.clone();
    let handle = tokio::spawn(async move {
        run_build_job(&db, &entry_id_for_task, &build_id, &git_ref).await;
        jobs_for_task.remove(&entry_id_for_task);
    });
    jobs.register(entry_id, handle.abort_handle());
}

async fn run_build_job(db: &db::Db, entry_id: &str, build_id: &str, git_ref: &str) {
    let b = match builder::from_db(db).await {
        Ok(Some(b)) => b,
        Ok(None) => {
            let _ = db
                .builds()
                .set_status(
                    build_id,
                    db::enums::BuildStatus::Failed,
                    None,
                    None,
                    Some("no builder kind chosen"),
                )
                .await;
            return;
        }
        Err(e) => {
            let _ = db
                .builds()
                .set_status(
                    build_id,
                    db::enums::BuildStatus::Failed,
                    None,
                    None,
                    Some(&e.to_string()),
                )
                .await;
            return;
        }
    };

    if let Err(e) = b.build(db, build_id, git_ref).await {
        let _ = db
            .builds()
            .set_status(
                build_id,
                db::enums::BuildStatus::Failed,
                None,
                None,
                Some(&e.to_string()),
            )
            .await;
        return;
    }

    // `Builder::build` already recorded success/failure on the build row
    // itself; only actually link it to the Entry on success.
    match db.builds().get(build_id).await {
        Ok(Some(row)) if row.status == db::enums::BuildStatus::Success.as_str() => {
            let _ = db.entries().set_current_build(entry_id, build_id).await;
        }
        _ => {}
    }
}

/// Triggers `deploy::run` for this Entry in the background — refuses
/// (`409`) up front if a deploy is already running, or if the precondition
/// checks `deploy::run` would fail on anyway (no server/proxy node, a node
/// not up yet, no successful build) are already knowably false, so the
/// caller gets an immediate, specific reason rather than waiting for the
/// job to fail and having to go read its log.
pub(crate) async fn trigger_deploy(
    State(db): State<db::Db>,
    State(jobs): State<DeployJobs>,
    Path(entry_id): Path<String>,
) -> impl IntoResponse {
    if jobs.is_running(&entry_id) {
        return (
            StatusCode::CONFLICT,
            "a deploy is already running for this entry",
        )
            .into_response();
    }
    match precheck_deploy(&db, &entry_id).await {
        Ok(Ok(())) => {}
        Ok(Err(message)) => return (StatusCode::CONFLICT, message).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }

    if let Err(e) = db.entries().start_deploy(&entry_id).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    spawn_deploy_job(db, jobs, entry_id);
    StatusCode::ACCEPTED.into_response()
}

/// Same checks `deploy::validate_topology`/`run_inner` make internally,
/// duplicated here so a bad trigger fails the HTTP request immediately
/// instead of only showing up later in the Entry's deploy log. The outer
/// `Result` is a real error (500); the inner one is a precondition failure
/// (409, `Err(message)`) vs. all clear (`Ok(())`).
async fn precheck_deploy(db: &db::Db, entry_id: &str) -> anyhow::Result<Result<(), String>> {
    let Some(entry) = db.entries().get(entry_id).await? else {
        return Ok(Err("no such entry".to_string()));
    };
    if entry.current_build_id.is_none() {
        return Ok(Err(
            "this entry has no build yet — trigger one first".to_string()
        ));
    }
    let nodes = db.nodes().list_by_entry(entry_id).await?;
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

fn spawn_deploy_job(db: db::Db, jobs: DeployJobs, entry_id: String) {
    let jobs_for_task = jobs.clone();
    let entry_id_for_task = entry_id.clone();
    let handle = tokio::spawn(async move {
        let _ = deploy::run(&db, &entry_id_for_task).await;
        jobs_for_task.remove(&entry_id_for_task);
    });
    jobs.register(entry_id, handle.abort_handle());
}
