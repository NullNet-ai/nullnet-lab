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
use axum::routing::{delete, get};

use crate::db;
use crate::static_files::static_handler;

pub(crate) fn router(db: db::Db) -> Router {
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
        .route("/api/entries", get(entries::list_entries))
        .route("/api/builds", get(builds::list_builds))
        .route("/api/nodes", get(nodes::list_nodes))
        .fallback(static_handler)
        .with_state(db)
}
