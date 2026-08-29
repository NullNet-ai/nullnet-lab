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
    assert!(db.entries().list().await.unwrap().is_empty());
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
async fn entry_build_and_node_relationships() {
    let db = temp_db().await;

    let backend = db
        .backends()
        .create("pve", "proxmox", "https://pve.local", "tok", "{}")
        .await
        .unwrap();
    let entry = db.entries().create("dev-topology").await.unwrap();
    let build = db.builds().create("main").await.unwrap();

    db.entries()
        .set_current_build(&entry.id, &build.id)
        .await
        .unwrap();
    let entry = db.entries().get(&entry.id).await.unwrap().unwrap();
    assert_eq!(entry.current_build_id.as_deref(), Some(build.id.as_str()));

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
        .create(&backend.id, Some(&entry.id), "server-1", true, false)
        .await
        .unwrap();
    assert_eq!(node.status, "preparing");
    assert!(node.runs_server);
    assert!(!node.runs_proxy);

    // Occupied, not Idle — computed from `entry_id` being set, per
    // `active_status_for`, not tracked as a separate flag.
    db.nodes()
        .set_status(
            &node.id,
            super::enums::active_status_for(node.entry_id.as_deref()),
            None,
        )
        .await
        .unwrap();
    db.nodes().set_remote_ref(&node.id, "103").await.unwrap();
    db.nodes().set_ip(&node.id, "10.0.0.5").await.unwrap();
    let nodes = db.nodes().list_by_entry(&entry.id).await.unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].status, "occupied");
    assert_eq!(nodes[0].ip.as_deref(), Some("10.0.0.5"));

    // ON DELETE SET NULL: deleting the entry frees the node back to the
    // pool instead of destroying it — it's a backend's resource, not the
    // Entry's.
    db.entries().delete(&entry.id).await.unwrap();
    let node = db.nodes().get(&node.id).await.unwrap().unwrap();
    assert_eq!(node.entry_id, None);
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
    let entry = db.entries().create("dev-topology").await.unwrap();

    assert_eq!(db.nodes().count_by_backend(&backend.id).await.unwrap(), 0);

    let node = db
        .nodes()
        .create(&backend.id, Some(&entry.id), "server-1", true, false)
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
async fn entry_secrets_are_generated_encrypted_and_recoverable() {
    let db = temp_db().await;
    let entry = db.entries().create("secure-topology").await.unwrap();

    let generated = db.secrets().generate_for_entry(&entry.id).await.unwrap();
    assert_eq!(generated.jwt_signing_key.len(), 64);
    assert_eq!(generated.mfa_encryption_key.len(), 64);
    assert_eq!(generated.cert_encryption_key.len(), 64);
    assert_ne!(generated.jwt_signing_key, generated.mfa_encryption_key);
    assert_ne!(generated.mfa_encryption_key, generated.cert_encryption_key);

    let fetched = db
        .secrets()
        .get_for_entry(&entry.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fetched.jwt_signing_key, generated.jwt_signing_key);
    assert_eq!(fetched.mfa_encryption_key, generated.mfa_encryption_key);
    assert_eq!(fetched.cert_encryption_key, generated.cert_encryption_key);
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

    let all_migrations =
        MigrationSource::<diesel::sqlite::Sqlite>::migrations(&super::MIGRATIONS).unwrap();
    for _ in 0..all_migrations.len() - 1 {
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
    // TEXT NOT NULL.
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
    // pre-rework row) — only its nullability/FK action changed, not its
    // value for rows that already had one.
    assert!(rows.iter().all(|r| r.entry_id == "e1"));

    let _ = std::fs::remove_file(&path);
}
