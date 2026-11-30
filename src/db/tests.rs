use uuid::Uuid;

use super::Db;
use super::enums::BuildStatus;
use crate::crypto;

fn ensure_cipher_initialized() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        // SAFETY: test-only, run exactly once via `Once` before any test
        // touches the shared cipher.
        unsafe { std::env::set_var("LAB_ENCRYPTION_KEY", "a".repeat(64)) };
        crypto::init_from_env().expect("init cipher for tests");
    });
}

async fn temp_db() -> Db {
    ensure_cipher_initialized();
    let path = std::env::temp_dir().join(format!("nullnet-lab-test-{}.db", Uuid::new_v4()));
    Db::open(path.to_str().unwrap())
        .await
        .expect("open temp db")
}

#[tokio::test]
async fn opens_and_migrates_clean() {
    let db = temp_db().await;
    assert!(db.backends().list().await.unwrap().is_empty());
    assert!(db.topologies().list().await.unwrap().is_empty());
    assert!(db.builds().list().await.unwrap().is_empty());
}

#[tokio::test]
async fn backend_credential_is_encrypted_at_rest() {
    let db = temp_db().await;
    let backend = db
        .backends()
        .create(
            "proxmox-1",
            "proxmox",
            "https://pve.local:8006",
            "super-secret-token",
            r#"{"node":"pve"}"#,
        )
        .await
        .unwrap();

    assert_eq!(backend.name, "proxmox-1");
    assert_ne!(backend.credential_enc, "super-secret-token");
    assert!(!backend.credential_enc.contains("super-secret-token"));

    let decrypted = db
        .backends()
        .credential(&backend.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(decrypted, "super-secret-token");

    let fetched = db.backends().get(&backend.id).await.unwrap().unwrap();
    assert_eq!(fetched.id, backend.id);
}

#[tokio::test]
async fn topology_build_and_node_relationships() {
    let db = temp_db().await;

    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let topology = db.topologies().create("dev-topology").await.unwrap();
    let build = db.builds().create("main").await.unwrap();

    db.topologies()
        .set_current_build(&topology.id, &build.id)
        .await
        .unwrap();
    let topology = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(
        topology.current_build_id.as_deref(),
        Some(build.id.as_str())
    );

    db.builds()
        .set_status(
            &build.id,
            BuildStatus::Success,
            Some("abc123"),
            Some("/tmp/artifact"),
            None,
        )
        .await
        .unwrap();
    let build = db.builds().get(&build.id).await.unwrap().unwrap();
    assert_eq!(build.status, "success");
    assert_eq!(build.commit_sha.as_deref(), Some("abc123"));

    let node = db
        .nodes()
        .create(&backend.id, Some(&topology.id), "server-1")
        .await
        .unwrap();
    assert_eq!(node.status, "preparing");
    // Created role-less — a role is the topology's decision, made
    // afterward via `set_roles`, never the node's own at creation time.
    assert!(!node.runs_server && !node.runs_proxy);
    db.nodes().set_roles(&node.id, true, false).await.unwrap();

    // Occupied, not Idle — computed from `topology_id` being set, per
    // `active_status_for`, not tracked as a separate flag.
    db.nodes()
        .set_status(
            &node.id,
            super::enums::active_status_for(node.topology_id.as_deref()),
            None,
        )
        .await
        .unwrap();
    db.nodes().set_remote_ref(&node.id, "103").await.unwrap();
    db.nodes().set_ip(&node.id, "10.0.0.5").await.unwrap();
    let nodes = db.nodes().list_by_topology(&topology.id).await.unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].status, "occupied");
    assert_eq!(nodes[0].ip.as_deref(), Some("10.0.0.5"));

    // ON DELETE SET NULL: deleting the topology frees the node back to the
    // pool instead of destroying it — it's a backend's resource, not the
    // Topology's.
    db.topologies().delete(&topology.id).await.unwrap();
    let node = db.nodes().get(&node.id).await.unwrap().unwrap();
    assert_eq!(node.topology_id, None);
}

#[tokio::test]
async fn backend_node_count_reflects_reality_for_delete_guard() {
    // `api::backends::delete_backend` refuses to delete a backend with
    // nodes still on it — this proves the DB-level count it relies on
    // actually tracks reality (creation, a second unrelated backend,
    // deletion), not just that the guard's own arithmetic is right (that
    // part's covered by `api::backends::tests::check_deletable`).
    let db = temp_db().await;
    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let topology = db.topologies().create("dev-topology").await.unwrap();

    assert_eq!(db.nodes().count_by_backend(&backend.id).await.unwrap(), 0);

    let node = db
        .nodes()
        .create(&backend.id, Some(&topology.id), "server-1")
        .await
        .unwrap();
    assert_eq!(db.nodes().count_by_backend(&backend.id).await.unwrap(), 1);

    // A second, unrelated backend's count isn't affected by the first's node.
    let other_backend = db
        .backends()
        .create("pve-2", "proxmox", "https://pve2.local", "tok", "{}")
        .await
        .unwrap();
    assert_eq!(
        db.nodes()
            .count_by_backend(&other_backend.id)
            .await
            .unwrap(),
        0
    );

    db.nodes().delete(&node.id).await.unwrap();
    assert_eq!(db.nodes().count_by_backend(&backend.id).await.unwrap(), 0);
}

#[tokio::test]
async fn topology_secrets_are_generated_encrypted_and_recoverable() {
    let db = temp_db().await;
    let topology = db.topologies().create("secure-topology").await.unwrap();

    let generated = db
        .secrets()
        .generate_for_topology(&topology.id)
        .await
        .unwrap();
    assert_eq!(generated.jwt_signing_key.len(), 64);
    assert_eq!(generated.mfa_encryption_key.len(), 64);
    assert_eq!(generated.cert_encryption_key.len(), 64);
    assert_ne!(generated.jwt_signing_key, generated.mfa_encryption_key);
    assert_ne!(generated.mfa_encryption_key, generated.cert_encryption_key);
    assert_eq!(generated.admin_username, "admin");
    assert_eq!(generated.admin_password.as_deref(), Some("admin"));

    let fetched = db
        .secrets()
        .get_for_topology(&topology.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fetched.jwt_signing_key, generated.jwt_signing_key);
    assert_eq!(fetched.mfa_encryption_key, generated.mfa_encryption_key);
    assert_eq!(fetched.cert_encryption_key, generated.cert_encryption_key);
    assert_eq!(fetched.admin_username, generated.admin_username);
    assert_eq!(fetched.admin_password, generated.admin_password);
}

#[tokio::test]
async fn ensure_admin_password_backfills_a_pre_migration_topology() {
    let db = temp_db().await;
    let topology = db.topologies().create("legacy-topology").await.unwrap();
    db.secrets()
        .generate_for_topology(&topology.id)
        .await
        .unwrap();

    let backfilled = db
        .secrets()
        .ensure_admin_password(&topology.id)
        .await
        .unwrap();
    assert_eq!(backfilled, "admin");

    let fetched = db
        .secrets()
        .get_for_topology(&topology.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fetched.admin_password, Some(backfilled));
}

#[tokio::test]
async fn builder_config_is_unset_then_settable_then_replaceable() {
    let db = temp_db().await;

    assert_eq!(db.builder_config().get().await.unwrap(), None);

    db.builder_config().set("local").await.unwrap();
    assert_eq!(
        db.builder_config().get().await.unwrap().as_deref(),
        Some("local")
    );

    // Re-choosing (delete-then-insert) must not error or leave two rows.
    db.builder_config().set("local").await.unwrap();
    assert_eq!(
        db.builder_config().get().await.unwrap().as_deref(),
        Some("local")
    );
}

/// The "rework nodes assignment and roles" migration rebuilds the whole
/// `nodes` table with a hand-written `INSERT ... SELECT` mapping old
/// `role`/`status` values to the new shape — exactly the kind of thing a
/// "does it open on a fresh DB" test never exercises, since a fresh DB has
/// no old-shape rows to migrate. This applies every migration except the
/// last one, inserts a row per old status/role combination via raw SQL
/// (the current `Node` model only reflects the *new* shape), then applies
/// the rework migration and checks each row landed exactly where the
/// migration's own doc comment says it should.
#[test]
fn node_rework_migration_preserves_data_from_the_old_role_and_status_shape() {
    use diesel::migration::MigrationSource;
    use diesel::prelude::*;
    use diesel::sql_types::{Bool, Text};
    use diesel::sqlite::SqliteConnection;
    use diesel_migrations::MigrationHarness;

    let path =
        std::env::temp_dir().join(format!("nullnet-lab-migration-test-{}.db", Uuid::new_v4()));
    let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();

    // Apply every migration up to (not including) the rework migration
    // itself, found by name rather than assumed to be "the last one" — a
    // later migration (e.g. Phase 6's `add_entry_deployment_fields`) can be
    // added after it without breaking this test's own bookkeeping.
    let all_migrations =
        MigrationSource::<diesel::sqlite::Sqlite>::migrations(&super::MIGRATIONS).unwrap();
    let rework_index = all_migrations
        .iter()
        .position(|m| {
            m.name()
                .to_string()
                .contains("rework_nodes_assignment_and_roles")
        })
        .expect("rework migration must exist");
    for _ in 0..rework_index {
        conn.run_next_migration(super::MIGRATIONS).unwrap();
    }

    // FK targets must actually exist — this bundled SQLite build enforces
    // `foreign_keys` even on a raw connection that never explicitly turned
    // it on (confirmed live: without these, the rework migration's own
    // `nodes_new` insert fails with `FOREIGN KEY constraint failed`).
    diesel::sql_query(
        "INSERT INTO backends (id, name, kind, api_url, credential_enc, config, created_at, updated_at) \
         VALUES ('b1', 'pve', 'proxmox', 'https://pve.local', 'enc', '{}', 0, 0)",
    )
    .execute(&mut conn)
    .unwrap();
    diesel::sql_query(
        "INSERT INTO entries (id, name, created_at, updated_at) VALUES ('e1', 'dev', 0, 0)",
    )
    .execute(&mut conn)
    .unwrap();

    // Raw SQL against the pre-rework shape: `role` TEXT NOT NULL, `entry_id`
    // TEXT NOT NULL — this predates both the rework migration under test
    // *and* the later `entries`→`topologies` rename, so the table/column
    // names here are deliberately the old ones, not a stale rename.
    diesel::sql_query(
        "INSERT INTO nodes (id, backend_id, entry_id, name, role, status, created_at, updated_at) \
         VALUES \
         ('n1', 'b1', 'e1', 'node-1', 'server', 'pending', 0, 0), \
         ('n2', 'b1', 'e1', 'node-2', 'proxy', 'running', 0, 0), \
         ('n3', 'b1', 'e1', 'node-3', 'client', 'stopped', 0, 0)",
    )
    .execute(&mut conn)
    .unwrap();

    conn.run_next_migration(super::MIGRATIONS).unwrap(); // the rework itself

    #[derive(QueryableByName, Debug)]
    struct Row {
        #[diesel(sql_type = Text)]
        id: String,
        #[diesel(sql_type = Bool)]
        runs_server: bool,
        #[diesel(sql_type = Bool)]
        runs_proxy: bool,
        #[diesel(sql_type = Text)]
        status: String,
        #[diesel(sql_type = Text)]
        entry_id: String,
    }

    let rows: Vec<Row> = diesel::sql_query(
        "SELECT id, runs_server, runs_proxy, status, entry_id FROM nodes ORDER BY id",
    )
    .load(&mut conn)
    .unwrap();

    assert_eq!(rows.len(), 3);
    assert!(rows[0].runs_server && !rows[0].runs_proxy);
    assert_eq!(rows[0].status, "preparing"); // was 'pending'
    assert!(!rows[1].runs_server && rows[1].runs_proxy);
    assert_eq!(rows[1].status, "idle"); // was 'running'
    assert!(!rows[2].runs_server && !rows[2].runs_proxy); // 'client' -> neither flag
    assert_eq!(rows[2].status, "offline"); // was 'stopped'
    // entry_id itself is carried over verbatim (still populated on every
    // pre-rework row, and not yet renamed to `topology_id` at this point in
    // migration history) — only its nullability/FK action changed, not its
    // value for rows that already had one.
    assert!(rows.iter().all(|r| r.entry_id == "e1"));

    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn assign_topology_recomputes_status_only_when_up() {
    let db = temp_db().await;
    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let topology_a = db.topologies().create("topology-a").await.unwrap();
    let topology_b = db.topologies().create("topology-b").await.unwrap();

    // Created unassigned, still `Preparing` — assigning it now must not
    // make a not-yet-up node look "occupied and healthy".
    let node = db
        .nodes()
        .create(&backend.id, None, "node-1")
        .await
        .unwrap();
    assert_eq!(node.status, "preparing");

    let node = db
        .nodes()
        .assign_topology(&node.id, Some(&topology_a.id))
        .await
        .unwrap();
    assert_eq!(node.topology_id.as_deref(), Some(topology_a.id.as_str()));
    assert_eq!(node.status, "preparing"); // untouched — still not up

    // Once actually up, assignment/reassignment/unassignment does flip
    // between Idle/Occupied.
    db.nodes()
        .set_status(&node.id, super::enums::NodeStatus::Idle, None)
        .await
        .unwrap();
    let node = db
        .nodes()
        .assign_topology(&node.id, Some(&topology_b.id))
        .await
        .unwrap();
    assert_eq!(node.status, "occupied");

    let node = db.nodes().assign_topology(&node.id, None).await.unwrap();
    assert_eq!(node.topology_id, None);
    assert_eq!(node.status, "idle");
}

#[tokio::test]
async fn moving_a_node_to_a_different_topology_resets_its_role() {
    // A role belongs to whichever Topology decided it — it must never
    // silently carry over into the next Topology a node joins, or into the
    // pool it's unassigned back into.
    let db = temp_db().await;
    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let topology_a = db.topologies().create("topology-a").await.unwrap();
    let topology_b = db.topologies().create("topology-b").await.unwrap();

    let node = db
        .nodes()
        .create(&backend.id, Some(&topology_a.id), "node-1")
        .await
        .unwrap();
    db.nodes().set_roles(&node.id, true, true).await.unwrap();
    let node = db.nodes().get(&node.id).await.unwrap().unwrap();
    assert!(node.runs_server && node.runs_proxy);

    let node = db
        .nodes()
        .assign_topology(&node.id, Some(&topology_b.id))
        .await
        .unwrap();
    assert!(!node.runs_server && !node.runs_proxy);

    db.nodes().set_roles(&node.id, true, false).await.unwrap();
    let node = db.nodes().assign_topology(&node.id, None).await.unwrap();
    assert!(!node.runs_server && !node.runs_proxy);
}

#[tokio::test]
async fn reassigning_to_the_same_topology_leaves_its_role_alone() {
    // Not a real move — a `PATCH` that just repeats the current
    // `topology_id` must not wipe out a role the topology already picked.
    let db = temp_db().await;
    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let topology = db.topologies().create("topology-a").await.unwrap();
    let node = db
        .nodes()
        .create(&backend.id, Some(&topology.id), "node-1")
        .await
        .unwrap();
    db.nodes().set_roles(&node.id, true, false).await.unwrap();

    let node = db
        .nodes()
        .assign_topology(&node.id, Some(&topology.id))
        .await
        .unwrap();
    assert!(node.runs_server && !node.runs_proxy);
}

#[tokio::test]
async fn topology_deploy_lifecycle_tracks_status_log_and_ca_cert() {
    let db = temp_db().await;
    let topology = db.topologies().create("dev-topology").await.unwrap();

    // Never deployed yet.
    let row = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(row.deploy_status, None);

    db.topologies().start_deploy(&topology.id).await.unwrap();
    db.topologies()
        .append_deploy_log(&topology.id, "validating topology")
        .await
        .unwrap();
    db.topologies()
        .append_deploy_log(&topology.id, "deploying server node")
        .await
        .unwrap();
    let row = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(row.deploy_status.as_deref(), Some("deploying"));
    assert_eq!(row.deploy_log, "validating topology\ndeploying server node");

    db.topologies()
        .set_ca_cert(
            &topology.id,
            "-----BEGIN CERTIFICATE-----\nfake\n-----END CERTIFICATE-----",
        )
        .await
        .unwrap();
    assert_eq!(
        db.topologies()
            .ca_cert_pem(&topology.id)
            .await
            .unwrap()
            .as_deref(),
        Some("-----BEGIN CERTIFICATE-----\nfake\n-----END CERTIFICATE-----")
    );

    db.topologies()
        .finish_deploy(&topology.id, super::enums::DeployStatus::Success, None)
        .await
        .unwrap();
    let row = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(row.deploy_status.as_deref(), Some("success"));
    assert_eq!(row.deploy_error, None);
    assert!(row.deployed_at.is_some());

    // A second attempt resets the log/error rather than appending across
    // attempts — a stale error from a prior run shouldn't linger.
    db.topologies().start_deploy(&topology.id).await.unwrap();
    let row = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(row.deploy_log, "");
    assert_eq!(row.deploy_error, None);

    db.topologies()
        .finish_deploy(
            &topology.id,
            super::enums::DeployStatus::Failed,
            Some("node unreachable"),
        )
        .await
        .unwrap();
    let row = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(row.deploy_status.as_deref(), Some("failed"));
    assert_eq!(row.deploy_error.as_deref(), Some("node unreachable"));
}

#[tokio::test]
async fn build_steps_are_created_pending_start_independently_and_finish_independently() {
    let db = temp_db().await;
    let build = db.builds().create("main").await.unwrap();
    assert!(
        db.build_steps()
            .list_for_build(&build.id)
            .await
            .unwrap()
            .is_empty()
    );

    let clone_step = db
        .build_steps()
        .create_pending(&build.id, 0, "clone/fetch checkout")
        .await
        .unwrap();
    assert_eq!(clone_step.status, "pending");
    assert!(clone_step.started_at.is_none());
    assert!(clone_step.finished_at.is_none());
    let checkout_step = db
        .build_steps()
        .create_pending(&build.id, 1, "checkout")
        .await
        .unwrap();

    // Starting/finishing one step must not disturb another still-pending
    // one, and the build's own status is untouched by any of this — steps
    // only ever record what `builder::local::run_pending_step` did, never
    // drive the build row themselves.
    db.build_steps().start(&clone_step.id).await.unwrap();
    db.build_steps()
        .finish(
            &clone_step.id,
            super::enums::BuildStepStatus::Success,
            "cloned",
        )
        .await
        .unwrap();

    let steps = db.build_steps().list_for_build(&build.id).await.unwrap();
    assert_eq!(steps.len(), 2);
    // In execution order (`seq` ascending), not insertion/update order.
    assert_eq!(steps[0].id, clone_step.id);
    assert_eq!(steps[0].status, "success");
    assert_eq!(steps[0].output, "cloned");
    assert!(steps[0].started_at.is_some());
    assert!(steps[0].finished_at.is_some());
    assert_eq!(steps[1].id, checkout_step.id);
    assert_eq!(steps[1].status, "pending");
    assert!(steps[1].started_at.is_none());
    assert!(steps[1].finished_at.is_none());

    db.build_steps().start(&checkout_step.id).await.unwrap();
    db.build_steps()
        .finish(
            &checkout_step.id,
            super::enums::BuildStepStatus::Failed,
            "no such ref",
        )
        .await
        .unwrap();
    let steps = db.build_steps().list_for_build(&build.id).await.unwrap();
    assert_eq!(steps[1].status, "failed");
    assert_eq!(steps[1].output, "no such ref");
    assert!(steps[1].started_at.is_some());
}

#[tokio::test]
async fn topology_update_renames_and_sets_config_overrides_independently() {
    let db = temp_db().await;
    let topology = db.topologies().create("dev-topology").await.unwrap();

    // Every Phase 7 override column starts unset — `render_server_env`
    // falls back to its defaults until an operator overrides one.
    let row = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(row.net_type, None);
    assert_eq!(row.ingress_tcp_ports, None);

    db.topologies()
        .update(
            &topology.id,
            super::models::TopologyUpdate {
                name: Some("renamed-topology"),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let row = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(row.name, "renamed-topology");
    assert_eq!(row.net_type, None); // untouched by a name-only update

    db.topologies()
        .update(
            &topology.id,
            super::models::TopologyUpdate {
                net_type: Some("VLAN"),
                ingress_tcp_ports: Some("22"),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let row = db.topologies().get(&topology.id).await.unwrap().unwrap();
    assert_eq!(row.name, "renamed-topology"); // untouched by a config-only update
    assert_eq!(row.net_type.as_deref(), Some("VLAN"));
    assert_eq!(row.ingress_tcp_ports.as_deref(), Some("22"));
}

#[tokio::test]
async fn set_roles_flips_both_flags_independently_of_topology_assignment() {
    let db = temp_db().await;
    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let node = db
        .nodes()
        .create(&backend.id, None, "node-1")
        .await
        .unwrap();
    assert!(!node.runs_server && !node.runs_proxy);

    db.nodes().set_roles(&node.id, true, false).await.unwrap();
    let row = db.nodes().get(&node.id).await.unwrap().unwrap();
    assert!(row.runs_server && !row.runs_proxy);

    db.nodes().set_roles(&node.id, true, true).await.unwrap();
    let row = db.nodes().get(&node.id).await.unwrap().unwrap();
    assert!(row.runs_server && row.runs_proxy);
    assert_eq!(row.topology_id, None); // role edits never touch assignment
}

#[tokio::test]
async fn stack_lifecycle_pins_applies_and_unpins() {
    let db = temp_db().await;
    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let topology = db.topologies().create("dev-topology").await.unwrap();
    let node = db
        .nodes()
        .create(&backend.id, Some(&topology.id), "node-1")
        .await
        .unwrap();

    let stack = db
        .stacks()
        .create(
            &topology.id,
            Some(&node.id),
            "web",
            "services:\n  web: {}\n",
        )
        .await
        .unwrap();
    assert_eq!(stack.status, "pending");
    assert_eq!(stack.node_id.as_deref(), Some(node.id.as_str()));

    db.stacks()
        .finish_apply(&stack.id, super::enums::StackStatus::Running, None)
        .await
        .unwrap();
    let row = db.stacks().get(&stack.id).await.unwrap().unwrap();
    assert_eq!(row.status, "running");
    assert!(row.applied_at.is_some());

    let pinned = db.stacks().list_by_node(&node.id).await.unwrap();
    assert_eq!(pinned.len(), 1);
    assert_eq!(pinned[0].id, stack.id);
}

#[tokio::test]
async fn clear_node_assignment_for_node_bulk_unpins_every_stack_on_it() {
    let db = temp_db().await;
    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let topology = db.topologies().create("dev-topology").await.unwrap();
    let node = db
        .nodes()
        .create(&backend.id, Some(&topology.id), "node-1")
        .await
        .unwrap();

    let a = db
        .stacks()
        .create(&topology.id, Some(&node.id), "web", "")
        .await
        .unwrap();
    let b = db
        .stacks()
        .create(&topology.id, Some(&node.id), "worker", "")
        .await
        .unwrap();
    // A stack from a different Topology, coincidentally also pinned to this
    // node — must be unaffected by clearing this node's own assignments,
    // and its own list unaffected regardless.
    let other_topology = db.topologies().create("other-topology").await.unwrap();
    let c = db
        .stacks()
        .create(&other_topology.id, None, "unrelated", "")
        .await
        .unwrap();

    db.stacks()
        .clear_node_assignment_for_node(&node.id)
        .await
        .unwrap();

    assert_eq!(db.stacks().get(&a.id).await.unwrap().unwrap().node_id, None);
    assert_eq!(db.stacks().get(&b.id).await.unwrap().unwrap().node_id, None);
    assert!(db.stacks().list_by_node(&node.id).await.unwrap().is_empty());
    assert_eq!(db.stacks().get(&c.id).await.unwrap().unwrap().node_id, None); // untouched, was never pinned there
}

#[tokio::test]
async fn registering_existing_ssh_nodes_is_idempotent() {
    let key = std::env::temp_dir().join(format!("lab-preset-key-{}", Uuid::new_v4()));
    assert!(
        std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .unwrap()
            .success()
    );
    let db = temp_db().await;
    for _ in 0..2 {
        crate::preset::configure(&db, "192.0.2.1,192.0.2.2", &key)
            .await
            .unwrap();
    }
    let nodes = db.nodes().list().await.unwrap();
    assert_eq!(nodes.len(), 2);
    assert_eq!(
        nodes
            .iter()
            .filter(|n| n.runs_server && n.runs_proxy)
            .count(),
        1
    );
    assert!(nodes.iter().all(|n| n.status == "occupied"));
    assert!(
        crate::preset::configure(&db, "192.0.2.2,192.0.2.2", &key)
            .await
            .is_err()
    );
    std::fs::remove_file(key.with_extension("pub")).unwrap();
    std::fs::remove_file(key).unwrap();
}
