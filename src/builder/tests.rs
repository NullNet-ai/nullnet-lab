use std::path::{Path, PathBuf};
use std::process::Command;

use uuid::Uuid;

use super::{cache_key, git};

fn temp_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "nullnet-lab-builder-test-{name}-{}",
        Uuid::new_v4()
    ))
}

/// Builds a tiny throwaway git repo with two commits and a tag on the
/// first — enough to exercise ref resolution without the network or the
/// real (much larger, toolchain-dependent) nullnet repo.
fn init_source_repo() -> PathBuf {
    let dir = temp_dir("source");
    std::fs::create_dir_all(&dir).unwrap();
    run(&dir, &["init", "--initial-branch=main"]);
    run(&dir, &["config", "user.email", "test@example.com"]);
    run(&dir, &["config", "user.name", "test"]);
    std::fs::write(dir.join("README.md"), "v1").unwrap();
    run(&dir, &["add", "."]);
    run(&dir, &["commit", "-m", "first"]);
    run(&dir, &["tag", "v1.0.0"]);
    std::fs::write(dir.join("README.md"), "v2").unwrap();
    run(&dir, &["add", "."]);
    run(&dir, &["commit", "-m", "second"]);
    dir
}

fn run(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn head_sha(dir: &Path) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[test]
fn resolves_branch_tag_and_raw_sha() {
    let source = init_source_repo();
    let head = head_sha(&source);

    let workspace = temp_dir("workspace");
    git::ensure_cloned(source.to_str().unwrap(), &workspace).unwrap();
    git::fetch(&workspace).unwrap();

    assert_eq!(git::resolve_commit(&workspace, "main").unwrap(), head);
    assert_eq!(git::resolve_commit(&workspace, &head).unwrap(), head);

    // v1.0.0 tags the *first* commit, not HEAD.
    let v1 = git::resolve_commit(&workspace, "v1.0.0").unwrap();
    assert_ne!(v1, head);

    git::checkout(&workspace, &v1).unwrap();
    assert_eq!(
        std::fs::read_to_string(workspace.join("README.md")).unwrap(),
        "v1"
    );

    git::checkout(&workspace, &head).unwrap();
    assert_eq!(
        std::fs::read_to_string(workspace.join("README.md")).unwrap(),
        "v2"
    );
}

#[test]
fn resolve_commit_rejects_unknown_ref() {
    let source = init_source_repo();
    let workspace = temp_dir("workspace-bad");
    git::ensure_cloned(source.to_str().unwrap(), &workspace).unwrap();
    assert!(git::resolve_commit(&workspace, "does-not-exist").is_err());
}

#[test]
fn ensure_cloned_is_idempotent() {
    let source = init_source_repo();
    let workspace = temp_dir("workspace-idempotent");
    git::ensure_cloned(source.to_str().unwrap(), &workspace).unwrap();
    // second call must be a no-op, not an error (e.g. "destination exists")
    git::ensure_cloned(source.to_str().unwrap(), &workspace).unwrap();
}

#[test]
fn cache_key_changes_with_commit_but_not_arbitrarily() {
    let a = cache_key("abc123");
    let b = cache_key("def456");
    assert_ne!(a, b);
    assert!(a.starts_with("abc123-"));
    assert_eq!(a, cache_key("abc123"));
}

/// Real build of the real nullnet-server/nullnet-proxy against this
/// machine's actual local `nullnet` checkout (a fast local-path clone, not
/// a network fetch). Excluded from the normal run — like nullnet-client's
/// own `--ignored` conntrack test — because it needs the real toolchain and
/// takes minutes: `cargo test -- --ignored real_build`.
#[test]
#[ignore = "clones+builds the real local nullnet repo; slow, needs the real toolchain"]
fn real_build_of_server_and_proxy_against_local_nullnet_checkout() {
    let repo = "/mnt/c/Users/anton/OneDrive/Desktop/dna/nullnet";
    let workspace = temp_dir("real-nullnet");
    git::ensure_cloned(repo, &workspace).unwrap();
    git::fetch(&workspace).unwrap();
    let sha = git::resolve_commit(&workspace, "main").unwrap();
    git::checkout(&workspace, &sha).unwrap();

    super::run_cargo(&workspace, &["build", "-p", "nullnet-server", "--release"]).unwrap();
    super::run_cargo(&workspace, &["build", "-p", "nullnet-proxy", "--release"]).unwrap();

    assert!(workspace.join("target/release/nullnet-server").is_file());
    assert!(workspace.join("target/release/nullnet-proxy").is_file());
}
