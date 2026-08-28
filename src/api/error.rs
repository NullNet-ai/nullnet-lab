use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

/// Turns a handler's `anyhow::Result<T>` into `200 Json(T)` or a `500`
/// carrying the error's message — the shape every plain read-only handler
/// in this module needs, so it's factored out here instead of repeated at
/// every call site.
pub(super) fn to_response<T: Serialize>(result: anyhow::Result<T>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
