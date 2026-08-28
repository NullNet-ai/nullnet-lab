use axum::extract::State;
use axum::response::IntoResponse;
use serde::Serialize;

use super::error::to_response;
use crate::db;

#[derive(Serialize)]
pub(crate) struct NodeView {
    id: String,
    backend_id: String,
    entry_id: String,
    name: String,
    role: String,
    status: String,
    remote_ref: Option<String>,
    ip: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl From<db::models::Node> for NodeView {
    fn from(n: db::models::Node) -> Self {
        Self {
            id: n.id,
            backend_id: n.backend_id,
            entry_id: n.entry_id,
            name: n.name,
            role: n.role,
            status: n.status,
            remote_ref: n.remote_ref,
            ip: n.ip,
            created_at: n.created_at,
            updated_at: n.updated_at,
        }
    }
}

/// All nodes across every Entry — there's no per-Entry scoping in this
/// read-only overview API (yet).
pub(crate) async fn list_nodes(State(db): State<db::Db>) -> impl IntoResponse {
    to_response(
        db.nodes()
            .list()
            .await
            .map(|rows| rows.into_iter().map(NodeView::from).collect::<Vec<_>>()),
    )
}
