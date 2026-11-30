//! HTTP surface: one module per resource (mirrors `db`'s per-table layout),
//! assembled into a single router here. Backends are still create/delete
//! only (no edit) — everything else has a real mutation surface as of
//! Phase 7: Topologies (create/rename/config-override/delete, build
//! reselect, trigger deploy) and nodes (create/delete, role edit, Topology
//! (re)assignment, power control).

mod backends;
mod builder_config;
mod builds;
mod capability;
mod devmesh;
mod error;
mod health;
mod nodes;
mod stacks;
mod topologies;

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
    build_jobs: topologies::BuildJobs,
    build_queue: BuildQueueHandle,
    deploy_jobs: topologies::DeployJobs,
    stack_jobs: stacks::StackJobs,
    mesh_jobs: devmesh::MeshJobs,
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

impl FromRef<AppState> for topologies::BuildJobs {
    fn from_ref(state: &AppState) -> Self {
        state.build_jobs.clone()
    }
}

impl FromRef<AppState> for BuildQueueHandle {
    fn from_ref(state: &AppState) -> Self {
        state.build_queue.clone()
    }
}

impl FromRef<AppState> for topologies::DeployJobs {
    fn from_ref(state: &AppState) -> Self {
        state.deploy_jobs.clone()
    }
}

impl FromRef<AppState> for devmesh::MeshJobs {
    fn from_ref(state: &AppState) -> Self {
        state.mesh_jobs.clone()
    }
}

impl FromRef<AppState> for stacks::StackJobs {
    fn from_ref(state: &AppState) -> Self {
        state.stack_jobs.clone()
    }
}

pub(crate) fn router(
    db: db::Db,
    build_jobs: topologies::BuildJobs,
    build_queue: BuildQueueHandle,
) -> Router {
    let state = AppState {
        db,
        golden_template_jobs: backends::GoldenTemplateJobs::new(),
        node_jobs: nodes::NodeJobs::new(),
        build_jobs,
        build_queue,
        deploy_jobs: topologies::DeployJobs::new(),
        stack_jobs: stacks::StackJobs::new(),
        mesh_jobs: Default::default(),
    };
    Router::new()
        .route("/api/ci", get(devmesh::ci_status))
        .route("/api/ci/runs/{run_id}/stop", post(devmesh::ci_stop))
        .route("/api/ci/settings", post(devmesh::settings))
        .route("/api/ci/{action}", post(devmesh::ci_start))
        .route(
            "/api/topologies/{id}/development-mesh",
            get(devmesh::status),
        )
        .route(
            "/api/topologies/{id}/development-mesh/inventory",
            get(devmesh::inventory),
        )
        .route(
            "/api/topologies/{id}/development-mesh/{action}",
            post(devmesh::start),
        )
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
            "/api/topologies",
            get(topologies::list_topologies).post(topologies::create_topology),
        )
        .route(
            "/api/topologies/{id}",
            patch(topologies::update_topology).delete(topologies::delete_topology),
        )
        .route(
            "/api/topologies/{id}/build",
            post(topologies::trigger_build).patch(topologies::set_topology_build),
        )
        .route(
            "/api/topologies/{id}/deploy",
            post(topologies::trigger_deploy),
        )
        .route(
            "/api/builds",
            get(builds::list_builds).post(builds::create_build),
        )
        .route(
            "/api/builds/{id}",
            get(builds::get_build).delete(builds::delete_build),
        )
        .route("/api/git-refs", get(builds::list_git_refs))
        .route(
            "/api/nodes",
            get(nodes::list_nodes).post(nodes::create_node),
        )
        .route(
            "/api/nodes/check-reachability",
            post(nodes::check_reachability),
        )
        .route("/api/nodes/{id}", delete(nodes::delete_node))
        .route("/api/nodes/{id}/power", post(nodes::set_node_power))
        .route(
            "/api/nodes/{id}/topology",
            patch(nodes::assign_node_topology),
        )
        .route("/api/nodes/{id}/roles", patch(nodes::set_node_roles))
        .route(
            "/api/nodes/{id}/containers",
            get(nodes::get_node_containers),
        )
        .route(
            "/api/nodes/{id}/containers/{container}/restart",
            post(nodes::restart_node_container),
        )
        .route(
            "/api/nodes/{id}/logs/{service}",
            get(nodes::get_node_service_log),
        )
        .route(
            "/api/stacks",
            get(stacks::list_stacks).post(stacks::create_stack),
        )
        .route(
            "/api/stacks/{id}",
            patch(stacks::patch_stack).delete(stacks::delete_stack),
        )
        .route("/api/stacks/{id}/apply", post(stacks::apply_stack))
        .route("/api/stacks/{id}/update", post(stacks::update_stack))
        .fallback(static_handler)
        .with_state(state)
}
