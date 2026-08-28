use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;

use crate::{builder, capability, db};

#[derive(serde::Serialize)]
pub(crate) struct HardwareReportResponse {
    total_ram_gb: f64,
    free_disk_gb: f64,
    cpu_cores: usize,
    ok: bool,
    reasons: Vec<String>,
}

#[derive(serde::Serialize)]
pub(crate) struct SoftwareGateResponse {
    builder: String,
    ok: bool,
    missing: Vec<String>,
}

#[derive(serde::Serialize)]
pub(crate) struct CapabilityResponse {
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
pub(crate) async fn get_capability(State(db): State<db::Db>) -> impl IntoResponse {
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
