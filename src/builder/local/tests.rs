use std::path::{Path, PathBuf};
use std::process::Command;

use uuid::Uuid;

use super::{cache_key, git};
use crate::db::Db;

async fn test_db() -> Db {
    crate::crypto::init_from_env().ok();
    let path = std::env::temp_dir().join(format!(
        "nullnet-lab-builder-step-test-{}.db",
        Uuid::new_v4()
    ));
    Db::open(path.to_str().unwrap()).await.unwrap()
}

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

/// `git::clean` — the "always build from scratch" step run before every
/// checkout — removes untracked files, gitignored ones included (a
/// `target/` dir is exactly this: real, but never tracked), while leaving
/// tracked content alone.
#[test]
fn clean_removes_untracked_and_gitignored_leftovers_but_not_tracked_files() {
    let source = init_source_repo();
    let workspace = temp_dir("workspace-clean");
    git::ensure_cloned(source.to_str().unwrap(), &workspace).unwrap();

    std::fs::write(workspace.join(".gitignore"), "target/\n").unwrap();
    std::fs::create_dir_all(workspace.join("target/release")).unwrap();
    std::fs::write(workspace.join("target/release/stale-binary"), "old").unwrap();
    std::fs::write(workspace.join("untracked-scratch-file"), "junk").unwrap();

    git::clean(&workspace).unwrap();

    assert!(!workspace.join("target").exists());
    assert!(!workspace.join("untracked-scratch-file").exists());
    // .gitignore itself is untracked too (never committed by
    // `init_source_repo`) — cleaned along with everything else.
    assert!(!workspace.join(".gitignore").exists());
    // Tracked content is completely unaffected.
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
    let repo = std::env::var("NULLNET_REPO_URL").unwrap_or_else(|_| "../nullnet".into());
    let workspace = temp_dir("real-nullnet");
    git::ensure_cloned(&repo, &workspace).unwrap();
    git::fetch(&workspace).unwrap();
    let sha = git::resolve_commit(&workspace, "main").unwrap();
    git::checkout(&workspace, &sha).unwrap();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    super::run_cargo(
        &workspace,
        &["build", "-p", "nullnet-server", "--release"],
        &Default::default(),
    )
    .unwrap();
    super::run_cargo(
        &workspace,
        &["build", "-p", "nullnet-proxy", "--release"],
        &Default::default(),
    )
    .unwrap();

    assert!(workspace.join("target/release/nullnet-server").is_file());
    assert!(workspace.join("target/release/nullnet-proxy").is_file());
}

/// `run_pending_step` end to end, against the same throwaway repo the
/// ref-resolution tests above use — real git subprocesses, real captured
/// stdout+stderr, no toolchain needed (unlike a real cargo build, this
/// doesn't touch `bpf-linker`/nightly/protoc/node, so it runs everywhere
/// the rest of this suite does). Covers what `LocalBuilder::build` itself
/// isn't separately re-tested for: a step created `Pending` transitions
/// to `Running` (with `started_at` set) then `Success`/`Failed` (with
/// `finished_at` and real output set) — while still propagating a
/// failure to the caller exactly like a plain function call would — and
/// a step nothing ever runs stays `Pending` forever, with no timestamps
/// at all.
#[tokio::test]
async fn run_pending_step_transitions_from_pending_and_a_step_never_run_stays_pending() {
    let db = test_db().await;
    let build = db.builds().create("main").await.unwrap();
    let source = init_source_repo();
    let workspace = temp_dir("run-step-workspace");

    let clone_step = db
        .build_steps()
        .create_pending(&build.id, 0, "clone/fetch checkout")
        .await
        .unwrap();
    let resolve_step = db
        .build_steps()
        .create_pending(&build.id, 1, "resolve git ref 'main'")
        .await
        .unwrap();
    let fail_step = db
        .build_steps()
        .create_pending(&build.id, 2, "resolve git ref 'does-not-exist'")
        .await
        .unwrap();
    let _never_run_step = db
        .build_steps()
        .create_pending(&build.id, 3, "package artifact")
        .await
        .unwrap();
    assert_eq!(clone_step.status, "pending");
    assert!(clone_step.started_at.is_none());

    // Step 0: clone/fetch — succeeds, output is the real `git clone`/
    // `git fetch` text (whatever it prints on this git version).
    {
        let workspace = workspace.clone();
        let repo_url = source.to_str().unwrap().to_string();
        super::run_pending_step(&db, &clone_step, move || {
            let cloned = git::ensure_cloned(&repo_url, &workspace)?;
            let fetched = git::fetch(&workspace)?;
            Ok(((), format!("{cloned}\n{fetched}")))
        })
        .await
        .unwrap();
    }

    // Step 1: resolve ref — succeeds, hands its value (the sha) back to
    // the caller like a plain function call, while also recording it.
    let sha = {
        let workspace = workspace.clone();
        super::run_pending_step(&db, &resolve_step, move || {
            let sha = git::resolve_commit(&workspace, "main")?;
            let output = format!("resolved to {sha}");
            Ok((sha, output))
        })
        .await
        .unwrap()
    };
    assert!(!sha.is_empty());

    // Step 2: deliberately fails (unknown ref) — still recorded, as
    // Failed, and the error still propagates to the caller.
    let err = {
        let workspace = workspace.clone();
        super::run_pending_step(&db, &fail_step, move || -> anyhow::Result<((), String)> {
            let sha = git::resolve_commit(&workspace, "does-not-exist")?;
            Ok(((), sha))
        })
        .await
        .unwrap_err()
    };
    assert!(err.to_string().contains("could not resolve"));

    // `never_run_step` is deliberately never passed to `run_pending_step`
    // at all — nothing ever reaches it, e.g. because an earlier step
    // failed first.

    let steps = db.build_steps().list_for_build(&build.id).await.unwrap();
    assert_eq!(steps.len(), 4);

    assert_eq!(steps[0].name, "clone/fetch checkout");
    assert_eq!(steps[0].status, "success");
    assert!(steps[0].started_at.is_some());
    assert!(steps[0].finished_at.is_some());

    assert_eq!(steps[1].status, "success");
    assert_eq!(steps[1].output, format!("resolved to {sha}"));

    assert_eq!(steps[2].status, "failed");
    assert!(steps[2].output.contains("could not resolve"));

    assert_eq!(steps[3].status, "pending");
    assert!(steps[3].started_at.is_none());
    assert!(steps[3].finished_at.is_none());
}

/// The exact text an operator actually hit — rustup's own diagnostic
/// output, captured verbatim from a real failed build — must be recognized
/// as the recoverable case, and a real compile error must not be.
#[test]
fn recognizes_the_stale_nightly_toolchain_rename_failure_and_nothing_else() {
    let real_failure = "info: syncing channel updates for nightly-x86_64-unknown-linux-gnu\n\
        info: latest update on 2026-08-30 for version 1.100.0-nightly (fd7ed57df 2026-08-29)\n\
        info: removing previous version of component 'cargo'\n\
        info: rolling back changes\n\
        error: could not rename 'component' file from '/usr/local/rustup/toolchains/nightly-x86_64-unknown-linux-gnu/etc/bash_completion.d' to '/usr/local/rustup/tmp/uswgyqtknt4nk0gi_dir/bk': Invalid cross-device link (os error 18): Invalid cross-device link (os error 18)";
    assert!(super::is_stale_nightly_toolchain_rename_failure(
        real_failure
    ));

    let real_compile_error = "error[E0308]: mismatched types\n --> server/src/tls.rs:214:9\ncargo build -p nullnet-server --release failed";
    assert!(!super::is_stale_nightly_toolchain_rename_failure(
        real_compile_error
    ));
}

#[tokio::test]
async fn stopping_cargo_terminates_its_build_script() {
    use std::time::Duration;
    let dir = temp_dir("stop-compiler");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname='stop_test'\nversion='0.0.1'\nedition='2021'\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    std::fs::write(
        dir.join("build.rs"),
        r#"fn main() {
        std::fs::write("started", "").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(12));
        std::fs::write("finished", "").unwrap();
    }"#,
    )
    .unwrap();
    let stop = crate::stop::Stop::default();
    let task = tokio::task::spawn_blocking({
        let dir = dir.clone();
        let stop = stop.clone();
        move || {
            super::run_cargo(
                &dir,
                &["build", "--offline", "--target-dir", "target"],
                &stop,
            )
        }
    });
    tokio::time::timeout(Duration::from_secs(20), async {
        while !dir.join("started").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    stop.request();
    let err = tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(err.is::<crate::stop::Stopped>());
    assert!(!dir.join("finished").exists());
    std::fs::remove_dir_all(dir).unwrap();
}
