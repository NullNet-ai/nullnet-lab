use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;

use crate::{builder, capability, db};

#[derive(serde::Serialize)]
pub(crate) struct BuilderConfigResponse {
    kind: Option<String>,
    known_kinds: &'static [&'static str],
}

pub(crate) async fn get_builder_config(State(db): State<db::Db>) -> impl IntoResponse {
    match db.builder_config().get().await {
        Ok(kind) => Json(BuilderConfigResponse {
            kind,
            known_kinds: builder::KNOWN_KINDS,
        })
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct SetBuilderConfigRequest {
    kind: String,
}

/// Saves the operator's one-time builder choice. Validates `kind` against
/// [`builder::from_kind`], then this machine against *that* builder's own
/// [`capability::check`] — both before persisting, so neither a bad kind nor
/// a machine too small for it ever gets written. The latter matters because
/// the hard gate otherwise only re-runs at the next startup: picking a
/// builder this machine can't meet would only fail then, by which point
/// Nullnet-Lab refuses to start at all — including the UI's own "change"
/// control — so there'd be no way back short of editing the database by
/// hand. Rejecting it here instead keeps that mistake impossible to make.
pub(crate) async fn set_builder_config(
    State(db): State<db::Db>,
    Json(body): Json<SetBuilderConfigRequest>,
) -> impl IntoResponse {
    let new_builder = match builder::from_kind(&body.kind) {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };

    let report = capability::check(&new_builder.hardware_minimums());
    if !report.ok {
        let message = format!(
            "this machine does not meet the '{}' builder's minimum requirements: {}",
            body.kind,
            report.reasons.join("; ")
        );
        return (StatusCode::BAD_REQUEST, message).into_response();
    }

    match db.builder_config().set(&body.kind).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
