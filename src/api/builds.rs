use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use super::error::to_response;
use crate::builder::queue::{BuildQueueHandle, BuildTask};
use crate::{builder, db};

/// Deliberately has no log/error text of its own — the Builds tab's list
/// only ever renders this, so it stays scannable at a glance (Jenkins-
/// style: status, ref, commit, age). The detail — steps, their captured
/// output, the failure message — lives on `BuildDetailView`
/// (`get_build`), one level down.
#[derive(Serialize)]
pub(crate) struct BuildView {
    id: String,
    git_ref: String,
    commit_sha: Option<String>,
    status: String,
    artifact_path: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl From<db::models::Build> for BuildView {
    fn from(b: db::models::Build) -> Self {
        Self {
            id: b.id,
            git_ref: b.git_ref,
            commit_sha: b.commit_sha,
            status: b.status,
            artifact_path: b.artifact_path,
            created_at: b.created_at,
            updated_at: b.updated_at,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct BuildStepView {
    id: String,
    seq: i32,
    name: String,
    status: String,
    output: String,
    started_at: Option<i64>,
    finished_at: Option<i64>,
}

impl From<db::models::BuildStep> for BuildStepView {
    fn from(s: db::models::BuildStep) -> Self {
        Self {
            id: s.id,
            seq: s.seq,
            name: s.name,
            status: s.status,
            output: s.output,
            started_at: s.started_at,
            finished_at: s.finished_at,
        }
    }
}

/// One build plus its full step history, in execution order — everything
/// `BuildView` leaves out. Backs the Builds tab's per-build detail view
/// (GitHub-Actions-style: each step its own expandable card).
#[derive(Serialize)]
pub(crate) struct BuildDetailView {
    #[serde(flatten)]
    build: BuildView,
    error_message: Option<String>,
    steps: Vec<BuildStepView>,
}

pub(crate) async fn list_builds(State(db): State<db::Db>) -> impl IntoResponse {
    to_response(
        db.builds()
            .list()
            .await
            .map(|rows| rows.into_iter().map(BuildView::from).collect::<Vec<_>>()),
    )
}

pub(crate) async fn get_build(
    State(db): State<db::Db>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let build = match db.builds().get(&id).await {
        Ok(Some(b)) => b,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let steps = match db.build_steps().list_for_build(&id).await {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let error_message = build.error_message.clone();
    Json(BuildDetailView {
        build: BuildView::from(build),
        error_message,
        steps: steps.into_iter().map(BuildStepView::from).collect(),
    })
    .into_response()
}

/// Deletes one build outright: its full step history, the row itself, and
/// its packaged artifact files on disk (unless another still-existing
/// build shares them — see `builder::retention::delete_build`). Refuses
/// (`409`) a build that's still queued/running, or one a Topology
/// currently points at as its `current_build_id` — reassign or delete that
/// Topology first. Also backs the automatic retention sweep
/// (`builder::retention::prune_old_builds`), which applies the same two
/// guards itself before ever calling `delete_build`.
pub(crate) async fn delete_build(
    State(db): State<db::Db>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let build = match db.builds().get(&id).await {
        Ok(Some(b)) => b,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if builder::retention::is_active(&build.status) {
        return (
            StatusCode::CONFLICT,
            "this build is still queued or running",
        )
            .into_response();
    }
    match builder::retention::is_in_use(&db, &id).await {
        Ok(true) => {
            return (
                StatusCode::CONFLICT,
                "this build is a Topology's current build — reassign or delete that Topology first",
            )
                .into_response();
        }
        Ok(false) => {}
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }

    match builder::retention::delete_build(&db, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct CreateBuildRequest {
    git_ref: String,
}

/// Submits a standalone build — not tied to any Topology at creation,
/// unlike `topologies::trigger_build` (which also points a Topology's
/// `current_build_id` at the result once it succeeds). A `Build` row
/// itself has no `topology_id` column at all (see `db::models::Build`),
/// so this was always representable — it just had no route of its own
/// before. Assign the result to a Topology afterwards via `PATCH /api/
/// topologies/{id}/build` (`set_topology_build`) once it succeeds.
///
/// No per-build "already running" guard: unlike a Topology-scoped build,
/// there's no shared `current_build_id` a second submission could race
/// over, so nothing here needs rejecting — `BuildJobs` (see its doc
/// comment) simply isn't consulted for this path.
pub(crate) async fn create_build(
    State(db): State<db::Db>,
    State(queue): State<BuildQueueHandle>,
    Json(body): Json<CreateBuildRequest>,
) -> impl IntoResponse {
    let git_ref = body.git_ref.trim();
    if git_ref.is_empty() {
        return (StatusCode::BAD_REQUEST, "git_ref must not be blank").into_response();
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

    queue
        .submit(BuildTask {
            job_key: build.id.clone(),
            topology_id: None,
            build_id: build.id.clone(),
            git_ref: git_ref.to_string(),
        })
        .await;

    (StatusCode::CREATED, Json(BuildView::from(build))).into_response()
}

#[derive(Serialize)]
pub(crate) struct GitRefsResponse {
    branches: Vec<String>,
    tags: Vec<String>,
}

/// Lists branches/tags from the configured repo (`builder::repo_url`) so
/// the UI's "trigger a build" forms (on a Topology's own page and on the
/// Builds tab) can offer a picker instead of a free-text ref the operator
/// has to remember. Works before any builder kind is chosen — it's a plain
/// `git ls-remote`, no local checkout involved.
pub(crate) async fn list_git_refs() -> impl IntoResponse {
    let repo_url = builder::repo_url();
    match tokio::task::spawn_blocking(move || builder::git_refs::list(&repo_url)).await {
        Ok(Ok(refs)) => Json(GitRefsResponse {
            branches: refs.branches,
            tags: refs.tags,
        })
        .into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
