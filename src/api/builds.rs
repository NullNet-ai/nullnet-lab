use axum::extract::State;
use axum::response::IntoResponse;
use serde::Serialize;

use super::error::to_response;
use crate::db;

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
