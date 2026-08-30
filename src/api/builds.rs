use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::Serialize;

use super::error::to_response;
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
