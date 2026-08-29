use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use crate::backend::{self, BackendStatus};
use crate::{crypto, db};

/// Tracks each backend's in-flight golden-template background task by
/// `backend_id`, purely so `delete_backend` can cancel it — nothing here
/// persists, restarting nullnet-lab always starts with an empty registry
/// (any job still `pending`/`provisioning` after a restart is simply no
/// longer cancellable this way, same as it would be un-resumable either).
/// A plain `std::sync::Mutex` is enough: every operation is a quick
/// map insert/remove, never held across an `.await`.
#[derive(Clone, Default)]
pub(crate) struct GoldenTemplateJobs {
    handles: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
}

impl GoldenTemplateJobs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn register(&self, backend_id: String, handle: tokio::task::AbortHandle) {
        self.handles.lock().unwrap().insert(backend_id, handle);
    }

    fn remove(&self, backend_id: &str) {
        self.handles.lock().unwrap().remove(backend_id);
    }

    /// Aborts this backend's job if one is still running, and forgets it
    /// either way. A no-op if the job already finished (naturally removed
    /// itself) or never existed — `delete_backend` calls this unconditionally
    /// rather than checking first.
    fn abort(&self, backend_id: &str) {
        if let Some(handle) = self.handles.lock().unwrap().remove(backend_id) {
            handle.abort();
        }
    }
}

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
/// — so a bad host/token/config never silently ends up in the DB. Also
/// rejects registering the same real target twice under a different name
/// (see `backend::target_key`) — `api_url` alone isn't a reliable enough
/// check (e.g. a trailing slash would defeat a plain string compare), and a
/// per-name uniqueness constraint doesn't catch it at all.
pub(crate) async fn create_backend(
    State(db): State<db::Db>,
    State(jobs): State<GoldenTemplateJobs>,
    Json(body): Json<CreateBackendRequest>,
) -> impl IntoResponse {
    // Normalized once here (not just inside `target_key`) so the stored
    // `api_url` itself stays consistent across however the operator typed it.
    let api_url = body.api_url.trim().trim_end_matches('/').to_string();
    let config = body.config.to_string();

    let new_key = match backend::target_key(&body.kind, &api_url, &config) {
        Ok(k) => k,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let existing = match db.backends().list().await {
        Ok(rows) => rows,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    for row in &existing {
        if backend::target_key(&row.kind, &row.api_url, &row.config)
            .ok()
            .as_deref()
            == Some(&new_key)
        {
            return (
                StatusCode::CONFLICT,
                format!(
                    "a '{}' backend already points at this target: '{}'",
                    row.kind, row.name
                ),
            )
                .into_response();
        }
    }

    let adapter = match backend::from_kind(&body.kind, &api_url, &body.credential, &config) {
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

    let row = match db
        .backends()
        .create(&body.name, &body.kind, &api_url, &body.credential, &config)
        .await
    {
        Ok(row) => row,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    spawn_golden_template_job(
        db,
        jobs,
        row.id.clone(),
        body.kind,
        api_url,
        body.credential,
        config,
    );

    (StatusCode::CREATED, Json(BackendView::new(row, status))).into_response()
}

/// Kicks off golden-template provisioning in the background right after a
/// backend is added — never on the request that adds it, since a real run
/// (image download + a full package-install boot) can take many minutes.
/// The `golden_templates` row this creates is what `GET
/// /api/backends/{id}/golden-template` polls; failing to even create that
/// row is logged (via the returned error, swallowed here) rather than
/// failing backend creation itself — the backend is real and usable either
/// way, this is a follow-on convenience.
///
/// Registers the spawned task's `AbortHandle` in `jobs` under `backend_id`
/// so `delete_backend` can cancel it later if the backend is removed while
/// this is still running; the task removes its own entry again once it's
/// done on its own (success or failure) so the registry never accumulates
/// finished jobs. If it's cancelled instead, `delete_backend` removes the
/// entry itself as part of aborting it — either way nothing leaks.
fn spawn_golden_template_job(
    db: db::Db,
    jobs: GoldenTemplateJobs,
    backend_id: String,
    kind: String,
    api_url: String,
    credential: String,
    config: String,
) {
    let jobs_for_task = jobs.clone();
    let backend_id_for_task = backend_id.clone();
    let handle = tokio::spawn(async move {
        run_golden_template_job(
            &db,
            &backend_id_for_task,
            &kind,
            &api_url,
            &credential,
            &config,
        )
        .await;
        jobs_for_task.remove(&backend_id_for_task);
    });
    jobs.register(backend_id, handle.abort_handle());
}

async fn run_golden_template_job(
    db: &db::Db,
    backend_id: &str,
    kind: &str,
    api_url: &str,
    credential: &str,
    config: &str,
) {
    let template = match db.golden_templates().create(backend_id).await {
        Ok(t) => t,
        Err(_) => return, // no row to report against; nothing more we can do
    };

    let adapter = match backend::from_kind(kind, api_url, credential, config) {
        Ok(a) => a,
        Err(e) => {
            let _ = db
                .golden_templates()
                .set_status(
                    &template.id,
                    db::enums::GoldenTemplateStatus::Failed,
                    Some(&e.to_string()),
                )
                .await;
            return;
        }
    };

    if let Err(e) = adapter.provision_golden_template(db, &template.id).await {
        let _ = db
            .golden_templates()
            .set_status(
                &template.id,
                db::enums::GoldenTemplateStatus::Failed,
                Some(&e.to_string()),
            )
            .await;
    }
}

/// Deletes a backend — but refuses while any node still exists on it
/// (`nodes.backend_id` is `ON DELETE CASCADE`, so without this check the
/// delete would silently take every node record on this backend down with
/// it, rather than making the operator deal with them first).
pub(crate) async fn delete_backend(
    State(db): State<db::Db>,
    State(jobs): State<GoldenTemplateJobs>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let row = match db.backends().get(&id).await {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    let node_count = match db.nodes().count_by_backend(&id).await {
        Ok(n) => n,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    if let Err(message) = check_deletable(node_count) {
        return (StatusCode::CONFLICT, message).into_response();
    }

    // Cancel and best-effort clean up an in-flight golden-template job, if
    // any — otherwise it'd keep running against a backend that's about to
    // be deleted, and any half-built VM it created would be orphaned on the
    // real backend with nothing left in nullnet-lab to even show it exists.
    jobs.abort(&id);
    cleanup_in_flight_golden_template(&db, &row).await;

    match db.backends().delete(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// If `backend`'s golden-template job is still `pending`/`provisioning`
/// (i.e. wasn't already `ready`/`failed` before the delete request even
/// arrived), tears down whatever it may have created on the real backend so
/// far. Best-effort throughout — a job cancelled early may never have
/// gotten far enough to create anything (see `next_vmid`'s early
/// `set_vmid` in `golden_template::provision`), and one cancelled late may
/// already have cleaned up after itself; either way there's nothing worth
/// surfacing back to the delete request over it. The `golden_templates` row
/// itself needs no update — deleting the backend cascades it away next.
async fn cleanup_in_flight_golden_template(db: &db::Db, backend: &db::models::Backend) {
    let Ok(Some(template)) = db.golden_templates().get_by_backend(&backend.id).await else {
        return;
    };
    let Some(vmid) = template.vmid.filter(|_| is_in_flight(&template.status)) else {
        return;
    };
    let Ok(credential) = crypto::cipher().decrypt(&backend.credential_enc) else {
        return;
    };
    let Ok(adapter) = backend::from_kind(
        &backend.kind,
        &backend.api_url,
        &credential,
        &backend.config,
    ) else {
        return;
    };
    adapter.cleanup_golden_template(vmid).await;
}

/// Public view of a `golden_templates` row — status, step log, and (only
/// once failed) the reason, polled by the UI while a backend's template is
/// being provisioned.
#[derive(Serialize)]
pub(crate) struct GoldenTemplateView {
    status: String,
    vmid: Option<i64>,
    log: String,
    error_message: Option<String>,
    updated_at: i64,
}

impl From<db::models::GoldenTemplate> for GoldenTemplateView {
    fn from(t: db::models::GoldenTemplate) -> Self {
        Self {
            status: t.status,
            vmid: t.vmid,
            log: t.log,
            error_message: t.error_message,
            updated_at: t.updated_at,
        }
    }
}

/// `404` means no golden-template job was ever started for this backend
/// (e.g. it predates this feature) — distinct from a job that exists and is
/// simply still `pending`/`provisioning`.
pub(crate) async fn get_golden_template(
    State(db): State<db::Db>,
    Path(backend_id): Path<String>,
) -> impl IntoResponse {
    match db.golden_templates().get_by_backend(&backend_id).await {
        Ok(Some(row)) => Json(GoldenTemplateView::from(row)).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Whether a `golden_templates` row's `status` means its job might still be
/// running (and therefore worth cancelling/cleaning up on delete) — `ready`
/// and `failed` are both already-finished, nothing to cancel. Pulled out of
/// `cleanup_in_flight_golden_template` so this rule is unit-testable without
/// a DB; an unrecognized status is treated as not in flight rather than
/// panicking, since "don't try to clean up" is the safe default if this
/// column ever holds something this binary's own enum doesn't know.
fn is_in_flight(status: &str) -> bool {
    matches!(
        status.parse::<db::enums::GoldenTemplateStatus>(),
        Ok(db::enums::GoldenTemplateStatus::Pending
            | db::enums::GoldenTemplateStatus::Provisioning)
    )
}

/// Pulled out of `delete_backend` so the rule itself ("no nodes may still
/// reference this backend") is unit-testable without spinning up a DB/router.
fn check_deletable(node_count: i64) -> Result<(), String> {
    if node_count > 0 {
        let (noun, verb) = if node_count == 1 {
            ("node", "exists")
        } else {
            ("nodes", "exist")
        };
        Err(format!(
            "cannot delete: {node_count} {noun} still {verb} on this backend"
        ))
    } else {
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_and_provisioning_are_in_flight() {
        assert!(is_in_flight("pending"));
        assert!(is_in_flight("provisioning"));
    }

    #[test]
    fn ready_and_failed_are_not_in_flight() {
        assert!(!is_in_flight("ready"));
        assert!(!is_in_flight("failed"));
    }

    #[test]
    fn an_unrecognized_status_is_not_in_flight() {
        assert!(!is_in_flight("some-future-status-this-binary-predates"));
    }

    #[test]
    fn refuses_to_delete_a_backend_with_nodes_on_it() {
        let err = check_deletable(2).unwrap_err();
        assert!(err.contains("2 nodes"));
    }

    #[test]
    fn allows_deleting_a_backend_with_no_nodes() {
        assert!(check_deletable(0).is_ok());
    }

    #[test]
    fn singular_node_reads_naturally() {
        let err = check_deletable(1).unwrap_err();
        assert!(err.contains("1 node "));
    }
}
