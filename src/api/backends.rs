use axum::extract::State;
use axum::response::IntoResponse;
use serde::Serialize;

use super::error::to_response;
use crate::db;

/// Public view of a `Backend` row. Deliberately excludes `credential_enc`
/// — that's an encrypted secret and must never leave the process, even
/// read-only and even encrypted.
#[derive(Serialize)]
pub(crate) struct BackendView {
    id: String,
    name: String,
    kind: String,
    api_url: String,
    created_at: i64,
    updated_at: i64,
}

impl From<db::models::Backend> for BackendView {
    fn from(b: db::models::Backend) -> Self {
        Self {
            id: b.id,
            name: b.name,
            kind: b.kind,
            api_url: b.api_url,
            created_at: b.created_at,
            updated_at: b.updated_at,
        }
    }
}

pub(crate) async fn list_backends(State(db): State<db::Db>) -> impl IntoResponse {
    to_response(
        db.backends()
            .list()
            .await
            .map(|rows| rows.into_iter().map(BackendView::from).collect::<Vec<_>>()),
    )
}
