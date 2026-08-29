//! HTTP surface: one module per resource (mirrors `db`'s per-table layout),
//! assembled into a single router here. Everything today is read-only except
//! the builder-config picker and registering/removing a backend — the rest
//! of the CRUD surface (edit backends, create/edit Entries, trigger
//! deploys, ...) is still Phase 9's to earn.

mod backends;
mod builder_config;
mod builds;
mod capability;
mod entries;
mod error;
mod health;
mod nodes;

use axum::Router;
use axum::extract::FromRef;
use axum::routing::{delete, get, patch, post};

use crate::builder::queue::BuildQueueHandle;
use crate::db;
use crate::static_files::static_handler;

/// Shared axum state. Almost everything only ever needs `Db` (extracted via
/// `State<db::Db>`, unchanged for every handler below via the `FromRef`
/// impls beneath) — `golden_template_jobs` exists solely so
/// `backends::{create,delete}_backend` can register/cancel a backend's
/// in-flight golden-template task, see `backends::GoldenTemplateJobs`.
/// `build_jobs`/`build_queue` come in from `main.rs` rather than being
/// constructed here, since the build queue's worker task must be spawned
/// exactly once (see `builder::queue::spawn`), not per-router-build.
#[derive(Clone)]
struct AppState {
    db: db::Db,
    golden_template_jobs: backends::GoldenTemplateJobs,
    node_jobs: nodes::NodeJobs,
    build_jobs: entries::BuildJobs,
    build_queue: BuildQueueHandle,
    deploy_jobs: entries::DeployJobs,
}

impl FromRef<AppState> for db::Db {
    fn from_ref(state: &AppState) -> Self {
        state.db.clone()
    }
}

impl FromRef<AppState> for backends::GoldenTemplateJobs {
    fn from_ref(state: &AppState) -> Self {
        state.golden_template_jobs.clone()
    }
}

impl FromRef<AppState> for nodes::NodeJobs {
    fn from_ref(state: &AppState) -> Self {
        state.node_jobs.clone()
    }
}

impl FromRef<AppState> for entries::BuildJobs {
    fn from_ref(state: &AppState) -> Self {
        state.build_jobs.clone()
    }
}

impl FromRef<AppState> for BuildQueueHandle {
    fn from_ref(state: &AppState) -> Self {
        state.build_queue.clone()
    }
}

impl FromRef<AppState> for entries::DeployJobs {
    fn from_ref(state: &AppState) -> Self {
        state.deploy_jobs.clone()
    }
}

pub(crate) fn router(
    db: db::Db,
    build_jobs: entries::BuildJobs,
    build_queue: BuildQueueHandle,
) -> Router {
    let state = AppState {
        db,
        golden_template_jobs: backends::GoldenTemplateJobs::new(),
        node_jobs: nodes::NodeJobs::new(),
        build_jobs,
        build_queue,
        deploy_jobs: entries::DeployJobs::new(),
    };
    Router::new()
        .route("/api/health", get(health::health))
        .route(
            "/api/builder-config",
            get(builder_config::get_builder_config).post(builder_config::set_builder_config),
        )
        .route("/api/capability", get(capability::get_capability))
        .route(
            "/api/backends",
            get(backends::list_backends).post(backends::create_backend),
        )
        .route("/api/backends/{id}", delete(backends::delete_backend))
        .route(
            "/api/backends/{id}/golden-template",
            get(backends::get_golden_template),
        )
        .route(
            "/api/entries",
            get(entries::list_entries).post(entries::create_entry),
        )
        .route("/api/entries/{id}/build", post(entries::trigger_build))
        .route("/api/entries/{id}/deploy", post(entries::trigger_deploy))
        .route("/api/builds", get(builds::list_builds))
        .route(
            "/api/nodes",
            get(nodes::list_nodes).post(nodes::create_node),
        )
        .route("/api/nodes/{id}", delete(nodes::delete_node))
        .route("/api/nodes/{id}/power", post(nodes::set_node_power))
        .route("/api/nodes/{id}/entry", patch(nodes::assign_node_entry))
        .fallback(static_handler)
        .with_state(state)
}
