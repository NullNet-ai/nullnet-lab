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
/// [`builder::from_kind`], then this machine against *that* builder's own
/// [`capability::check`] — both before persisting, so neither a bad kind nor
/// a machine too small for it ever gets written. The latter matters because
/// the hard gate otherwise only re-runs at the next startup: picking a
/// builder this machine can't meet would only fail then, by which point
/// Nullnet-Lab refuses to start at all — including the UI's own "change"
/// control — so there'd be no way back short of editing the database by
/// hand. Rejecting it here instead keeps that mistake impossible to make.
async fn set_builder_config(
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

#[derive(serde::Serialize)]
struct HardwareReportResponse {
    total_ram_gb: f64,
    free_disk_gb: f64,
    cpu_cores: usize,
    ok: bool,
    reasons: Vec<String>,
}

#[derive(serde::Serialize)]
struct SoftwareGateResponse {
    builder: String,
    ok: bool,
    missing: Vec<String>,
}

#[derive(serde::Serialize)]
struct CapabilityResponse {
    hardware: HardwareReportResponse,
    /// `None` when no builder is configured yet — there's nothing to run a
    /// software gate against (the hardware gate still applies, scaled to
    /// [`capability::BASELINE`] in that case).
    software: Option<SoftwareGateResponse>,
}

/// Live capability check — recomputed on every request (not cached from
/// startup), same as the startup gate: RAM/disk/CPU can be worth re-checking
/// without a restart, and `preflight()` reflects whatever's on `PATH` right
/// now.
async fn get_capability(State(db): State<db::Db>) -> impl IntoResponse {
    let configured_builder = match builder::from_db(&db).await {
        Ok(b) => b,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    let minimums = configured_builder
        .as_ref()
        .map(|b| b.hardware_minimums())
        .unwrap_or(capability::BASELINE);
    let report = capability::check(&minimums);

    let software = configured_builder.as_ref().map(|b| {
        let missing = b.preflight();
        SoftwareGateResponse {
            builder: b.kind().to_string(),
            ok: missing.is_empty(),
            missing,
        }
    });

    Json(CapabilityResponse {
        hardware: HardwareReportResponse {
            total_ram_gb: report.stats.total_ram_gb,
            free_disk_gb: report.stats.free_disk_gb,
            cpu_cores: report.stats.cpu_cores,
            ok: report.ok,
            reasons: report.reasons,
        },
        software,
    })
    .into_response()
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
        .route("/api/capability", get(get_capability))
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
