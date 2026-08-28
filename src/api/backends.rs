use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use crate::backend::{self, BackendStatus};
use crate::{crypto, db};

/// Public view of a `Backend` row. Deliberately excludes `credential_enc`
/// and the raw `config` string — that's an encrypted secret and must never
/// leave the process, even read-only and even encrypted.
#[derive(Serialize)]
pub(crate) struct BackendView {
    id: String,
    name: String,
    kind: String,
    api_url: String,
    created_at: i64,
    updated_at: i64,
    /// Checked live on every request (not trusted from a stored column) —
    /// same convention as `/api/capability`.
    status: BackendStatus,
}

impl BackendView {
    fn new(b: db::models::Backend, status: BackendStatus) -> Self {
        Self {
            id: b.id,
            name: b.name,
            kind: b.kind,
            api_url: b.api_url,
            created_at: b.created_at,
            updated_at: b.updated_at,
            status,
        }
    }
}

pub(crate) async fn list_backends(State(db): State<db::Db>) -> impl IntoResponse {
    let rows = match db.backends().list().await {
        Ok(rows) => rows,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    let mut views = Vec::with_capacity(rows.len());
    for row in rows {
        let status = live_status(&row).await;
        views.push(BackendView::new(row, status));
    }
    Json(views).into_response()
}

#[derive(Deserialize)]
pub(crate) struct CreateBackendRequest {
    name: String,
    kind: String,
    api_url: String,
    /// Kind-specific secret (Proxmox's `user@realm!tokenid=secret` API
    /// token) — encrypted before it ever touches the DB, never returned.
    credential: String,
    /// Kind-specific non-secret settings (Proxmox's `{"node": "..."}`) as a
    /// raw JSON value, so a new backend kind never needs an API/schema
    /// change here — only `backend::from_kind` needs to learn its shape.
    #[serde(default)]
    config: serde_json::Value,
}

/// Registers a backend. Validates by actually constructing the adapter and
/// checking connectivity before persisting anything — same "reject the
/// pick, don't just report it" pattern as `builder_config::set_builder_config`
/// — so a bad host/token/config never silently ends up in the DB.
pub(crate) async fn create_backend(
    State(db): State<db::Db>,
    Json(body): Json<CreateBackendRequest>,
) -> impl IntoResponse {
    let config = body.config.to_string();

    let adapter = match backend::from_kind(&body.kind, &body.api_url, &body.credential, &config) {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };

    let status = match adapter.status().await {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("could not verify backend: {e}"),
            )
                .into_response();
        }
    };
    if status.state != backend::BackendState::Online {
        let reason = status.error.unwrap_or_else(|| "not reachable".to_string());
        return (
            StatusCode::BAD_REQUEST,
            format!("backend did not come back online: {reason}"),
        )
            .into_response();
    }

    match db
        .backends()
        .create(
            &body.name,
            &body.kind,
            &body.api_url,
            &body.credential,
            &config,
        )
        .await
    {
        Ok(row) => (StatusCode::CREATED, Json(BackendView::new(row, status))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Best-effort live status for one backend row — construction/connectivity
/// failures become a non-`Online` status carrying the failure reason, never
/// a 500: one broken backend must not break the whole listing.
async fn live_status(row: &db::models::Backend) -> BackendStatus {
    let credential = match crypto::cipher().decrypt(&row.credential_enc) {
        Ok(c) => c,
        Err(e) => {
            return BackendStatus::not_online(
                backend::BackendState::Error,
                format!("could not decrypt stored credential: {e}"),
            );
        }
    };

    match backend::from_kind(&row.kind, &row.api_url, &credential, &row.config) {
        Ok(adapter) => adapter.status().await.unwrap_or_else(|e| {
            BackendStatus::not_online(backend::BackendState::Error, e.to_string())
        }),
        Err(e) => BackendStatus::not_online(backend::BackendState::Error, e.to_string()),
    }
}
