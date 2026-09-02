use diesel::prelude::*;

use super::schema::{
    backends, build_steps, builder_config, builds, golden_templates, nodes, secrets, stacks,
    topologies,
};

#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = backends)]
#[diesel(primary_key(id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct Backend {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) api_url: String,
    pub(crate) credential_enc: String,
    pub(crate) config: String,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = backends)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewBackend<'a> {
    pub(crate) id: &'a str,
    pub(crate) name: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) api_url: &'a str,
    pub(crate) credential_enc: &'a str,
    pub(crate) config: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = builds)]
#[diesel(primary_key(id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct Build {
    pub(crate) id: String,
    pub(crate) git_ref: String,
    pub(crate) commit_sha: Option<String>,
    pub(crate) status: String,
    pub(crate) artifact_path: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    pub(crate) error_message: Option<String>,
}

#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = builds)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewBuild<'a> {
    pub(crate) id: &'a str,
    pub(crate) git_ref: &'a str,
    pub(crate) status: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Partial update: every field is `Option`, and diesel's `AsChangeset` skips
/// any column whose field is `None` — callers only pass what changed.
#[derive(AsChangeset, Debug, Clone, Default)]
#[diesel(table_name = builds)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct BuildUpdate<'a> {
    pub(crate) commit_sha: Option<&'a str>,
    pub(crate) status: Option<&'a str>,
    pub(crate) artifact_path: Option<&'a str>,
    pub(crate) updated_at: Option<i64>,
    pub(crate) error_message: Option<&'a str>,
}

/// One row per build step (clone, checkout, each cargo command, package…) —
/// see `db::build_steps`/`builder::local`'s `run_step`, which is the only
/// writer. Ordered within a build by `seq`, assigned at creation time in
/// execution order.
#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = build_steps)]
#[diesel(primary_key(id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct BuildStep {
    pub(crate) id: String,
    pub(crate) build_id: String,
    pub(crate) seq: i32,
    pub(crate) name: String,
    pub(crate) status: String,
    pub(crate) output: String,
    pub(crate) started_at: Option<i64>,
    pub(crate) finished_at: Option<i64>,
}

/// Always inserted `Pending` with `started_at: None` — see
/// `builder::local::create_pending_steps`, the only caller. `started_at`
/// is set later, via `BuildStepUpdate`, once the step actually starts.
#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = build_steps)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewBuildStep<'a> {
    pub(crate) id: &'a str,
    pub(crate) build_id: &'a str,
    pub(crate) seq: i32,
    pub(crate) name: &'a str,
    pub(crate) status: &'a str,
}

/// Partial update, same shape as `BuildUpdate` — used for both of a step's
/// two transitions: `Pending` -> `Running` (`status` + `started_at`), then
/// `Running` -> `Success`/`Failed` (`status` + `output` + `finished_at`).
/// Never touches `name`/`seq`.
#[derive(AsChangeset, Debug, Clone, Default)]
#[diesel(table_name = build_steps)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct BuildStepUpdate<'a> {
    pub(crate) status: Option<&'a str>,
    pub(crate) started_at: Option<i64>,
    pub(crate) output: Option<&'a str>,
    pub(crate) finished_at: Option<i64>,
}

#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = topologies)]
#[diesel(primary_key(id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct Topology {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) current_build_id: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    /// `None` until a deploy is ever triggered — same "never started" vs.
    /// "started, here's its state" distinction `NodeStatus`/
    /// `GoldenTemplateStatus` don't need, since a node/golden-template row
    /// only ever exists once its own job is already running.
    pub(crate) deploy_status: Option<String>,
    pub(crate) deploy_log: String,
    pub(crate) deploy_error: Option<String>,
    pub(crate) deployed_at: Option<i64>,
    /// The CA `nullnet-server` generates on its own first boot, fetched
    /// once and cached here (encrypted) so a redeploy doesn't need to
    /// re-fetch it — nullnet-lab never generates this itself.
    pub(crate) ca_cert_pem_enc: Option<String>,
    /// Per-Topology overrides for `deploy::env_template`'s otherwise-hardcoded
    /// `NET_TYPE`/port-allowlist defaults — `None` means "use the default",
    /// not "deploy with nothing set".
    pub(crate) net_type: Option<String>,
    pub(crate) ingress_tcp_ports: Option<String>,
    pub(crate) ingress_udp_ports: Option<String>,
    pub(crate) egress_tcp_ports: Option<String>,
    pub(crate) egress_udp_ports: Option<String>,
}

#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = topologies)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewTopology<'a> {
    pub(crate) id: &'a str,
    pub(crate) name: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Partial update: every field is `Option`, and diesel's `AsChangeset` skips
/// any column whose field is `None` — callers only pass what changed. Used
/// by `PATCH /api/topologies/{id}` for both the rename and config-override
/// bullets of Phase 7 (both are "edit some fields on this Topology", no
/// reason to split them into two endpoints/changesets).
#[derive(AsChangeset, Debug, Clone, Default)]
#[diesel(table_name = topologies)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct TopologyUpdate<'a> {
    pub(crate) name: Option<&'a str>,
    pub(crate) net_type: Option<&'a str>,
    pub(crate) ingress_tcp_ports: Option<&'a str>,
    pub(crate) ingress_udp_ports: Option<&'a str>,
    pub(crate) egress_tcp_ports: Option<&'a str>,
    pub(crate) egress_udp_ports: Option<&'a str>,
    pub(crate) updated_at: Option<i64>,
}

#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = nodes)]
#[diesel(primary_key(id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct Node {
    pub(crate) id: String,
    pub(crate) backend_id: String,
    /// `None` until assigned to a Topology — a node is a resource pooled on a
    /// backend first, occupied by a Topology only once actually assigned.
    pub(crate) topology_id: Option<String>,
    pub(crate) name: String,
    /// Independent, not mutually exclusive — a single node can genuinely
    /// run both a server and a proxy at once. Every node always also runs
    /// nullnet-client; that's universal, so it isn't its own column.
    pub(crate) runs_server: bool,
    pub(crate) runs_proxy: bool,
    pub(crate) status: String,
    pub(crate) remote_ref: Option<String>,
    pub(crate) ip: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    pub(crate) ssh_public_key: Option<String>,
    pub(crate) ssh_private_key_enc: Option<String>,
    pub(crate) log: String,
    pub(crate) error_message: Option<String>,
}

#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = nodes)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewNode<'a> {
    pub(crate) id: &'a str,
    pub(crate) backend_id: &'a str,
    pub(crate) topology_id: Option<&'a str>,
    pub(crate) name: &'a str,
    pub(crate) runs_server: bool,
    pub(crate) runs_proxy: bool,
    pub(crate) status: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

#[derive(AsChangeset, Debug, Clone, Default)]
#[diesel(table_name = nodes)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NodeUpdate<'a> {
    pub(crate) status: Option<&'a str>,
    pub(crate) remote_ref: Option<&'a str>,
    pub(crate) ip: Option<&'a str>,
    pub(crate) updated_at: Option<i64>,
    pub(crate) ssh_public_key: Option<&'a str>,
    pub(crate) ssh_private_key_enc: Option<&'a str>,
    pub(crate) log: Option<&'a str>,
    pub(crate) error_message: Option<&'a str>,
    /// Only `NodeRepository::set_roles` ever constructs a `NodeUpdate` with
    /// these populated, and it always sets both together — same "`None`
    /// means don't touch this column" convention as every other field
    /// here, just with `bool` instead of `&str`.
    pub(crate) runs_server: Option<bool>,
    pub(crate) runs_proxy: Option<bool>,
}

#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = secrets)]
#[diesel(primary_key(topology_id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct Secret {
    pub(crate) topology_id: String,
    pub(crate) jwt_signing_key_enc: String,
    pub(crate) mfa_encryption_key_enc: String,
    pub(crate) cert_encryption_key_enc: String,
    pub(crate) created_at: i64,
    /// Login username for the Topology's bootstrapped nullnet-server admin
    /// account — `auth/bootstrap.rs` has no "admin/admin" fallback, so this
    /// has to be real and actually deployed via `ADMIN_BOOTSTRAP_USERNAME`.
    pub(crate) admin_username: String,
    /// `None` for Topologies created before this column existed — Phase 6's
    /// deploy step generates and persists one lazily the first time it
    /// needs it, rather than requiring a migration backfill.
    pub(crate) admin_password_enc: Option<String>,
}

#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = secrets)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewSecret<'a> {
    pub(crate) topology_id: &'a str,
    pub(crate) jwt_signing_key_enc: &'a str,
    pub(crate) mfa_encryption_key_enc: &'a str,
    pub(crate) cert_encryption_key_enc: &'a str,
    pub(crate) created_at: i64,
    pub(crate) admin_username: &'a str,
    pub(crate) admin_password_enc: &'a str,
}

#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = builder_config)]
#[diesel(primary_key(id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct BuilderConfigRow {
    pub(crate) id: i32,
    pub(crate) kind: String,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = builder_config)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewBuilderConfigRow<'a> {
    pub(crate) id: i32,
    pub(crate) kind: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// One docker-compose stack, owned by a Topology and pinned to at most one
/// of its currently assigned nodes — see the migration's own doc comment
/// (`2026-09-01-000018_create_stacks`) for why this belongs to the Topology
/// rather than the Node.
#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = stacks)]
#[diesel(primary_key(id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct Stack {
    pub(crate) id: String,
    pub(crate) topology_id: String,
    /// `None` until pinned to one of the Topology's nodes — see
    /// `StackRepository::assign_node`, the only way this ever changes.
    pub(crate) node_id: Option<String>,
    pub(crate) name: String,
    pub(crate) compose_yaml: String,
    pub(crate) status: String,
    pub(crate) log: String,
    pub(crate) error_message: Option<String>,
    /// Only moves forward on a successful apply/update — see
    /// `StackRepository::finish_apply`.
    pub(crate) applied_at: Option<i64>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = stacks)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewStack<'a> {
    pub(crate) id: &'a str,
    pub(crate) topology_id: &'a str,
    pub(crate) node_id: Option<&'a str>,
    pub(crate) name: &'a str,
    pub(crate) compose_yaml: &'a str,
    pub(crate) status: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Partial update: every field is `Option`, and diesel's `AsChangeset` skips
/// any column whose field is `None` — callers only pass what changed.
/// `node_id` is deliberately not here — it sometimes needs to be explicitly
/// nulled (unpinning a stack), which this "`None` = don't touch" convention
/// can't express, so it gets its own `StackRepository::assign_node` setter
/// instead (same reason `nodes.topology_id` isn't in `NodeUpdate`).
#[derive(AsChangeset, Debug, Clone, Default)]
#[diesel(table_name = stacks)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct StackUpdate<'a> {
    pub(crate) compose_yaml: Option<&'a str>,
    pub(crate) status: Option<&'a str>,
    pub(crate) log: Option<&'a str>,
    pub(crate) error_message: Option<&'a str>,
    pub(crate) applied_at: Option<i64>,
    pub(crate) updated_at: Option<i64>,
}

#[derive(Queryable, Selectable, Identifiable, Debug, Clone)]
#[diesel(table_name = golden_templates)]
#[diesel(primary_key(id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct GoldenTemplate {
    pub(crate) id: String,
    pub(crate) backend_id: String,
    pub(crate) status: String,
    pub(crate) vmid: Option<i64>,
    pub(crate) log: String,
    pub(crate) error_message: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

#[derive(Insertable, Debug, Clone)]
#[diesel(table_name = golden_templates)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct NewGoldenTemplate<'a> {
    pub(crate) id: &'a str,
    pub(crate) backend_id: &'a str,
    pub(crate) status: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Partial update: every field is `Option`, and diesel's `AsChangeset` skips
/// any column whose field is `None` — callers only pass what changed.
#[derive(AsChangeset, Debug, Clone, Default)]
#[diesel(table_name = golden_templates)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct GoldenTemplateUpdate<'a> {
    pub(crate) status: Option<&'a str>,
    pub(crate) vmid: Option<i64>,
    pub(crate) log: Option<&'a str>,
    pub(crate) error_message: Option<&'a str>,
    pub(crate) updated_at: Option<i64>,
}
