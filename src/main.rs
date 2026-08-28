mod builder;
mod capability;
mod crypto;
mod db;
mod static_files;

use anyhow::Context;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use static_files::static_handler;

const DEFAULT_DATABASE_URL: &str = "nullnet-lab.db";

async fn health() -> &'static str {
    "ok"
}

#[derive(serde::Serialize)]
struct BuilderConfigResponse {
    kind: Option<String>,
    known_kinds: &'static [&'static str],
}

async fn get_builder_config(State(db): State<db::Db>) -> impl IntoResponse {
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
struct SetBuilderConfigRequest {
    kind: String,
}

/// Saves the operator's one-time builder choice. Validates `kind` against
/// [`builder::from_kind`] before persisting, so a bad value never gets
/// written and only surfaces as a 400 here, not a confusing failure later.
async fn set_builder_config(
    State(db): State<db::Db>,
    Json(body): Json<SetBuilderConfigRequest>,
) -> impl IntoResponse {
    if let Err(e) = builder::from_kind(&body.kind) {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    match db.builder_config().set(&body.kind).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    crypto::init_from_env().context("LAB_ENCRYPTION_KEY")?;

    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string());
    let db = db::Db::open(&database_url).await?;

    // Which builder (if any) the operator has chosen decides how strict the
    // hardware gate is: a local builder needs to be able to compile
    // nullnet; nothing chosen yet just needs to run this small server.
    let configured_builder = builder::from_db(&db).await?;
    let minimums = configured_builder
        .as_ref()
        .map(|b| b.hardware_minimums())
        .unwrap_or(capability::BASELINE);

    let hw_report = capability::check(&minimums);
    print_hardware_report(&hw_report);
    if !hw_report.ok {
        anyhow::bail!(
            "this machine does not meet the configured builder's minimum requirements — refusing to start"
        );
    }

    match &configured_builder {
        Some(b) => print_software_gate(b.as_ref()),
        None => println!(
            "no builder configured yet — choose one (POST /api/builder-config) to enable building nullnet"
        ),
    }

    let entries = db.entries().list().await?;
    println!(
        "nullnet-lab: database ready at {database_url} ({} entr{} known)",
        entries.len(),
        if entries.len() == 1 { "y" } else { "ies" }
    );

    let app = Router::new()
        .route("/api/health", get(health))
        .route(
            "/api/builder-config",
            get(get_builder_config).post(set_builder_config),
        )
        .fallback(static_handler)
        .with_state(db);

    // Unspecified (0.0.0.0), not loopback — matches nullnet-server's own
    // bind address. Loopback-only would be unreachable from outside a
    // container's network namespace (or another host on the LAN), which
    // defeats port-mapping a Docker-run nullnet-lab entirely.
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8085")
        .await
        .context("failed to bind 0.0.0.0:8085")?;
    println!("nullnet-lab listening on http://0.0.0.0:8085");
    axum::serve(listener, app).await?;
    Ok(())
}

fn print_hardware_report(report: &capability::Report) {
    let s = &report.stats;
    println!(
        "capability check: {:.1} GB RAM, {:.1} GB free disk, {} CPU core(s)",
        s.total_ram_gb, s.free_disk_gb, s.cpu_cores
    );
    if report.ok {
        println!("hardware gate: ok");
    } else {
        println!("hardware gate: FAILED — this machine is too small:");
        for reason in &report.reasons {
            println!("  - {reason}");
        }
    }
}

fn print_software_gate(active_builder: &dyn builder::Builder) {
    let missing = active_builder.preflight();
    if missing.is_empty() {
        println!(
            "software gate: ok (build capability unlocked, builder = {})",
            active_builder.kind()
        );
    } else {
        println!(
            "software gate: build capability LOCKED (builder = {}) — missing:",
            active_builder.kind()
        );
        for item in &missing {
            println!("  - {item}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn health_returns_ok() {
        let app = Router::new().route("/api/health", get(health));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
}
