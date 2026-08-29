use axum::Json;
use axum::extract::State;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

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
