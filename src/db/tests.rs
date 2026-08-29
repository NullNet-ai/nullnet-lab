use uuid::Uuid;

use super::Db;
use super::enums::{BuildStatus, NodeRole, NodeStatus};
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
        .create(&backend.id, &entry.id, "server-1", NodeRole::Server)
        .await
        .unwrap();
    assert_eq!(node.status, "pending");

    db.nodes()
        .set_status(&node.id, NodeStatus::Running, None)
        .await
        .unwrap();
    db.nodes().set_remote_ref(&node.id, "103").await.unwrap();
    db.nodes().set_ip(&node.id, "10.0.0.5").await.unwrap();
    let nodes = db.nodes().list_by_entry(&entry.id).await.unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].status, "running");
    assert_eq!(nodes[0].ip.as_deref(), Some("10.0.0.5"));

    // ON DELETE CASCADE: deleting the entry removes its nodes.
    db.entries().delete(&entry.id).await.unwrap();
    assert!(db.nodes().get(&node.id).await.unwrap().is_none());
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
        .create(&backend.id, &entry.id, "server-1", NodeRole::Server)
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
