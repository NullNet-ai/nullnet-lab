use axum::extract::State;
use axum::response::IntoResponse;
use serde::Serialize;

use super::error::to_response;
use crate::db;

/// Public view of a `Node` row. Deliberately excludes `ssh_private_key_enc`
/// — that's an encrypted secret Phase 6's deploy step will need, and must
/// never leave the process even encrypted, same rule as
/// `backend::BackendView` and `credential_enc`. `ssh_public_key` is fine to
/// expose — it's not sensitive, and showing it lets an operator drop it
/// somewhere else if they ever need to reach the node directly.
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
    ssh_public_key: Option<String>,
    log: String,
    error_message: Option<String>,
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
            ssh_public_key: n.ssh_public_key,
            log: n.log,
            error_message: n.error_message,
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
