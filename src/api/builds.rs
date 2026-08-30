use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use super::error::to_response;
use crate::builder::queue::{BuildQueueHandle, BuildTask};
use crate::{builder, db};

#[derive(Serialize)]
pub(crate) struct BuildView {
    id: String,
    git_ref: String,
    commit_sha: Option<String>,
    status: String,
    artifact_path: Option<String>,
    created_at: i64,
    updated_at: i64,
    error_message: Option<String>,
    log: String,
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
            error_message: b.error_message,
            log: b.log,
        }
    }
}

pub(crate) async fn list_builds(State(db): State<db::Db>) -> impl IntoResponse {
    to_response(
        db.builds()
            .list()
            .await
            .map(|rows| rows.into_iter().map(BuildView::from).collect::<Vec<_>>()),
    )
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
