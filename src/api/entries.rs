use axum::extract::State;
use axum::response::IntoResponse;
use serde::Serialize;

use super::error::to_response;
use crate::db;

#[derive(Serialize)]
pub(crate) struct EntryView {
    id: String,
    name: String,
    current_build_id: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl From<db::models::Entry> for EntryView {
    fn from(e: db::models::Entry) -> Self {
        Self {
            id: e.id,
            name: e.name,
            current_build_id: e.current_build_id,
            created_at: e.created_at,
            updated_at: e.updated_at,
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
