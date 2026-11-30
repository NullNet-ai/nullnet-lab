pub(crate) mod artifact;
mod git;
mod preflight;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context;
use async_trait::async_trait;

use super::Builder;
use crate::capability;
use crate::db::Db;
use crate::db::enums::{BuildStatus, BuildStepStatus};
use crate::db::models::BuildStep;

pub(crate) struct LocalBuilderConfig {
    pub(crate) repo_url: String,
    pub(crate) workspace_dir: PathBuf,
    pub(crate) artifacts_dir: PathBuf,
}

impl LocalBuilderConfig {
    /// Reads `NULLNET_REPO_URL`/`NULLNET_WORKSPACE_DIR`/`NULLNET_ARTIFACTS_DIR`,
    /// defaulting to the upstream repo and local `workspace/`/`artifacts/` dirs.
    pub(crate) fn from_env() -> Self {
        Self {
            repo_url: super::repo_url(),
            workspace_dir: std::env::var("NULLNET_WORKSPACE_DIR")
                .unwrap_or_else(|_| "workspace/nullnet".to_string())
                .into(),
            artifacts_dir: std::env::var("NULLNET_ARTIFACTS_DIR")
                .unwrap_or_else(|_| "artifacts".to_string())
                .into(),
        }
    }
}

/// Builds a complete nullnet (client+ebpf, server, proxy) on *this* machine,
/// reusing `cargo xtask build` and plain `cargo build -p ...` exactly as
/// nullnet's own CI/setup scripts do — no build steps are reimplemented here.
pub(crate) struct LocalBuilder {
    config: LocalBuilderConfig,
    stop: crate::stop::Stop,
}

impl LocalBuilder {
    pub(crate) fn new(config: LocalBuilderConfig) -> Self {
        Self {
            config,
            stop: Default::default(),
        }
    }

    pub(crate) fn with_stop(mut self, stop: crate::stop::Stop) -> Self {
        self.stop = stop;
        self
    }
}

/// The three cargo commands run for one build, in order — the same ones
/// `setup-client.sh`/`setup-server.sh`/`setup-proxy.sh` each run, just
/// against one shared checkout. Named here rather than derived from
/// `args` so the Builds UI shows a human-readable step instead of a raw
/// argv — see `create_pending_steps`, where these names become steps 4-6
/// of the pipeline.
const CARGO_STEPS: &[(&str, &[&str])] = &[
    (
        "cargo xtask build --release (client + ebpf)",
        &["xtask", "build", "--release"],
    ),
    (
        "cargo build --locked -p nullnet-server --release",
        &["build", "--locked", "-p", "nullnet-server", "--release"],
    ),
    (
        "cargo build --locked -p nullnet-proxy --release",
        &["build", "--locked", "-p", "nullnet-proxy", "--release"],
    ),
];

#[async_trait]
impl Builder for LocalBuilder {
    fn kind(&self) -> &'static str {
        "local"
    }

    /// Initial estimates — revisit as we get more real build resource-usage
    /// data. nullnet's own workspace `Cargo.toml` sets `lto = true` on the
    /// release profile, which makes linking a full nullnet-server/
    /// nullnet-proxy/nullnet-client build (diesel, aws-sdk-route53,
    /// pingora, rustls, ...) especially memory- and disk-hungry. The RAM
    /// floor is set from an actual data point, not a guess: Phase 2's real
    /// end-to-end build (`nullnet-server` + `nullnet-proxy`, release, LTO
    /// on) completed successfully on a 7.4 GB machine, so 8 GB would have
    /// rejected a machine already proven capable.
    fn hardware_minimums(&self) -> capability::Minimums {
        capability::Minimums {
            ram_gb: 6.0,
            disk_gb: 20.0,
            cpu_cores: 2,
        }
    }

    fn preflight(&self) -> Vec<String> {
        preflight::check()
    }

    /// Runs a complete build for `git_ref`, updating `build_id`'s row in
    /// `db` as it progresses. Every step of the pipeline (clone/fetch,
    /// resolve ref, check the artifact cache, clean+checkout, each cargo
    /// command, package) is created `Pending` up front, before any of
    /// them run (`create_pending_steps`) — the Builds UI can then show
    /// the whole pipeline immediately, like a GitHub Actions job does,
    /// instead of only steps already under way. Each then transitions
    /// through `run_pending_step` as it's actually reached, carrying its
    /// own captured stdout+stderr; any step still `Pending` once the
    /// build ends was never reached (an earlier one failed first, or a
    /// cache hit skipped the rest) and reads as "skipped" rather than
    /// "queued" — the frontend's call, not tracked here.
    ///
    /// Every git/cargo call here is genuinely blocking (`std::process::
    /// Command::output()`, no `.await` in between) — each runs inside
    /// `run_pending_step`'s own `spawn_blocking`, so a build (which can
    /// run for many minutes) doesn't tie up a tokio worker thread as if
    /// it were real async work.
    async fn build(&self, db: &Db, build_id: &str, git_ref: &str) -> anyhow::Result<()> {
        let missing = self.preflight();
        if !missing.is_empty() {
            let message = format!("missing prerequisites:\n- {}", missing.join("\n- "));
            db.builds()
                .set_status(build_id, BuildStatus::Failed, None, None, Some(&message))
                .await?;
            anyhow::bail!(message);
        }

        let workspace = self.config.workspace_dir.clone();
        let artifacts_dir = self.config.artifacts_dir.clone();
        let repo_url = self.config.repo_url.clone();

        let steps = create_pending_steps(db, build_id, git_ref).await?;

        {
            let workspace = workspace.clone();
            run_pending_step(db, &steps[0], move || {
                let cloned = git::ensure_cloned(&repo_url, &workspace)?;
                let fetched = git::fetch(&workspace)?;
                Ok(((), format!("{cloned}\n{fetched}")))
            })
            .await?;
        }

        let git_ref_owned = git_ref.to_string();
        let commit_sha = {
            let workspace = workspace.clone();
            run_pending_step(db, &steps[1], move || {
                let sha = git::resolve_commit(&workspace, &git_ref_owned)?;
                let output = format!("resolved '{git_ref_owned}' to {sha}");
                Ok((sha, output))
            })
            .await?
        };

        let key = cache_key(&commit_sha);
        let cached = artifacts_dir.join(&key);
        let is_cached = artifact::is_complete(&cached);

        {
            let cached_path = path_string(&cached);
            run_pending_step(db, &steps[2], move || {
                let output = if is_cached {
                    format!(
                        "found a cached artifact at {cached_path} — reusing it, no rebuild needed"
                    )
                } else {
                    "no cached artifact for this commit — building fresh".to_string()
                };
                Ok(((), output))
            })
            .await?;
        }

        if is_cached {
            db.builds()
                .set_status(
                    build_id,
                    BuildStatus::Success,
                    Some(&commit_sha),
                    Some(&path_string(&cached)),
                    None,
                )
                .await?;
            return Ok(());
        }

        db.builds()
            .set_status(
                build_id,
                BuildStatus::Building,
                Some(&commit_sha),
                None,
                None,
            )
            .await?;

        {
            let workspace = workspace.clone();
            let sha = commit_sha.clone();
            if let Err(e) = run_pending_step(db, &steps[3], move || {
                // Clean before checkout, every build, no exceptions —
                // removes `target/` and every other untracked leftover
                // (including whatever a previous interrupted/corrupted
                // build left behind) so a build never inherits state from
                // one that came before it. See `git::clean`'s doc comment.
                let cleaned = git::clean(&workspace)?;
                let checked_out = git::checkout(&workspace, &sha)?;
                Ok(((), format!("{cleaned}\n{checked_out}")))
            })
            .await
            {
                return fail(db, build_id, &commit_sha, e).await;
            }
        }

        for (i, (_, args)) in CARGO_STEPS.iter().enumerate() {
            let workspace = workspace.clone();
            let stop = self.stop.clone();
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let result = run_pending_step(db, &steps[4 + i], move || {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let output = run_cargo_with_retry(&workspace, &args, &stop)?;
                Ok(((), output))
            })
            .await;
            if let Err(e) = result {
                return fail(db, build_id, &commit_sha, e).await;
            }
        }

        let artifact_path = {
            let workspace = workspace.clone();
            let key = key.clone();
            let artifacts_dir = artifacts_dir.clone();
            match run_pending_step(db, &steps[7], move || {
                let path = artifact::package(&workspace, &artifacts_dir, &key)?;
                let output = format!("packaged into {}", path_string(&path));
                Ok((path, output))
            })
            .await
            {
                Ok(path) => path,
                Err(e) => return fail(db, build_id, &commit_sha, e).await,
            }
        };
        db.builds()
            .set_status(
                build_id,
                BuildStatus::Success,
                Some(&commit_sha),
                Some(&path_string(&artifact_path)),
                None,
            )
            .await?;
        Ok(())
    }
}

/// The full pipeline of one `LocalBuilder` build, in execution order —
/// created `Pending` up front (see `db::enums::BuildStepStatus`'s doc
/// comment for why) so `build()`'s `run_pending_step` calls each just
/// advance an already-existing row instead of creating it. Every name
/// here is static except step 1, built from `git_ref` — unlike the
/// commit sha it resolves to, `git_ref` is a build's own input, already
/// known before anything runs. `build()` indexes into the returned
/// `Vec` by position, so this order must exactly match the order it
/// calls `run_pending_step` in.
async fn create_pending_steps(
    db: &Db,
    build_id: &str,
    git_ref: &str,
) -> anyhow::Result<Vec<BuildStep>> {
    let mut names = vec![
        "clone/fetch checkout".to_string(),
        format!("resolve git ref '{git_ref}'"),
        "check artifact cache".to_string(),
        "clean workspace + checkout".to_string(),
    ];
    names.extend(CARGO_STEPS.iter().map(|(name, _)| name.to_string()));
    names.push("package artifact".to_string());

    let mut steps = Vec::with_capacity(names.len());
    for (seq, name) in names.iter().enumerate() {
        steps.push(
            db.build_steps()
                .create_pending(build_id, seq as i32, name)
                .await?,
        );
    }
    Ok(steps)
}

/// Runs one already-`Pending` build step end to end: flips it to
/// `Running` (setting `started_at` now), runs `f` on tokio's blocking-
/// task pool, then finalizes it `Success`/`Failed` with whatever text `f`
/// produced — its captured command output on success, or the failure's
/// own message on error (best-effort: a failure to even *record* that is
/// swallowed, since the build's own failure is what actually matters and
/// is still propagated below). Returns `f`'s value on success so a step
/// that produces data a later step needs (`resolve_commit`'s sha,
/// `package`'s path) still hands it back to the caller like a plain
/// function call would.
async fn run_pending_step<F, T>(db: &Db, step: &BuildStep, f: F) -> anyhow::Result<T>
where
    F: FnOnce() -> anyhow::Result<(T, String)> + Send + 'static,
    T: Send + 'static,
{
    db.build_steps().start(&step.id).await?;
    match blocking(f).await {
        Ok((value, output)) => {
            db.build_steps()
                .finish(&step.id, BuildStepStatus::Success, &output)
                .await?;
            Ok(value)
        }
        Err(e) => {
            let _ = db
                .build_steps()
                .finish(&step.id, BuildStepStatus::Failed, &e.to_string())
                .await;
            Err(e)
        }
    }
}

/// Runs a blocking closure on tokio's blocking-task pool, flattening the
/// `JoinError` (only possible if the closure panics — this codebase has no
/// other caller that needs to distinguish that from the closure's own
/// `Err`) into the same `anyhow::Result` the closure itself returns.
async fn blocking<F, T>(f: F) -> anyhow::Result<T>
where
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| anyhow::anyhow!("build step panicked: {e}"))?
}

/// Records a build's failure (status + message) and returns it as the
/// `Err` this function's callers propagate. The failing step itself
/// already recorded its own `build_steps` row via `run_pending_step` —
/// this only ever sets the *build's* overall status.
async fn fail(db: &Db, build_id: &str, commit_sha: &str, e: anyhow::Error) -> anyhow::Result<()> {
    let message = e.to_string();
    db.builds()
        .set_status(
            build_id,
            BuildStatus::Failed,
            Some(commit_sha),
            None,
            Some(&message),
        )
        .await?;
    Err(e)
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Captures stdout+stderr instead of inheriting the parent process's (as
/// `.status()` would) — see `git::run_git`'s doc comment for why: this
/// text becomes the step's `output` in `build_steps` either way.
fn run_cargo(workspace: &Path, args: &[&str], stop: &crate::stop::Stop) -> anyhow::Result<String> {
    stop.check()?;
    let output = tokio::runtime::Handle::current().block_on(async {
        use std::process::Stdio;
        let child = tokio::process::Command::new("cargo").current_dir(workspace).args(args)
            .process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let pid = child.id().context("Missing cargo PID")?;
        let output = child.wait_with_output();
        tokio::pin!(output);
        tokio::select! {
            result = &mut output => Ok::<_, anyhow::Error>(result?),
            _ = stop.wait() => {
                let status = tokio::process::Command::new("/bin/kill").args(["-KILL","--",&format!("-{pid}")]).status().await?;
                let output = output.await?;
                anyhow::ensure!(status.success() || output.status.success(), "Could not stop compiler group");
                Err(crate::stop::Stopped.into())
            }
        }
    })?;
    let text = git::combined_output(&output);
    anyhow::ensure!(
        output.status.success(),
        "cargo {} failed:\n{text}",
        args.join(" ")
    );
    Ok(text)
}

/// `run_cargo`, but recovers once from a known false-failure: `ebpf/`'s own
/// `rust-toolchain.toml` pins an *unpinned* `channel = "nightly"` (not a
/// dated build) — by design, on nullnet's part, not ours — so rustup
/// re-checks upstream for a fresher nightly on every invocation and
/// silently updates in place whenever one has shipped since this image's
/// nightly toolchain was last installed. That in-place update needs to
/// rename files rustup dedupes (via hardlinks) between toolchain versions;
/// when the toolchain currently on disk was laid down at Docker image
/// *build* time (this image's read-only layer) and the update tries to
/// replace it at container *runtime* (the writable layer), that rename can
/// straddle the two layers, which Docker's overlay filesystem refuses with
/// `EXDEV` ("Invalid cross-device link") — not a real build failure, just
/// this container's storage driver rejecting a rename rustup expected to
/// succeed. Recovered by nuking and freshly reinstalling the nightly
/// toolchain (a full install never straddles layers — every file lands in
/// the writable layer in one transaction) and retrying the same cargo
/// invocation once. Any other failure (a real compile error, network down,
/// etc.) is returned as-is, un-retried.
///
/// TEMPORARY: this is a reactive workaround, not the real fix — see the
/// "Rustup Docker-overlay `EXDEV` failure" item in `TODO.md`'s "Standing
/// open items" for the durable fix (moving `RUSTUP_HOME` onto the
/// persisted `/data` volume so the rename can never cross a layer
/// boundary in the first place) and remove this once that's done.
fn run_cargo_with_retry(
    workspace: &Path,
    args: &[&str],
    stop: &crate::stop::Stop,
) -> anyhow::Result<String> {
    let first_attempt = match run_cargo(workspace, args, stop) {
        Ok(output) => return Ok(output),
        Err(e) => e,
    };
    if !is_stale_nightly_toolchain_rename_failure(&first_attempt.to_string()) {
        return Err(first_attempt);
    }

    let repair = repair_nightly_toolchain()?;
    match run_cargo(workspace, args, stop) {
        Ok(retried) => Ok(format!("{first_attempt}\n\n{repair}\n\n{retried}")),
        Err(e) => Err(anyhow::anyhow!(
            "{first_attempt}\n\n{repair}\n\nretried after reinstalling the nightly toolchain, but it failed again:\n{e}"
        )),
    }
}

/// Recognizes rustup's own diagnostic text for the failure `run_cargo_
/// with_retry` recovers from — printed to the same stdout/stderr `cargo`
/// itself writes to (cargo's `+toolchain` resolution transparently shells
/// out through rustup's proxy), so it's already present in `run_cargo`'s
/// captured output.
fn is_stale_nightly_toolchain_rename_failure(cargo_output: &str) -> bool {
    cargo_output.contains("Invalid cross-device link") && cargo_output.contains("rustup")
}

/// Uninstalls and freshly reinstalls the `nightly` toolchain — see
/// `run_cargo_with_retry`'s doc comment for why a full reinstall (as
/// opposed to whatever in-place update rustup itself would otherwise
/// attempt) is what actually recovers from the failure. Only `rust-src` is
/// requested explicitly, matching the Dockerfile's own original install —
/// `ebpf/rust-toolchain.toml` lists more (`clippy`, `rustfmt`, ...), but
/// rustup adds those automatically the next time cargo resolves that
/// toolchain file, the same as it did the first time this image ran.
fn repair_nightly_toolchain() -> anyhow::Result<String> {
    let uninstall = Command::new("rustup")
        .args(["toolchain", "uninstall", "nightly"])
        .output()?;
    let install = Command::new("rustup")
        .args(["toolchain", "install", "nightly", "--component", "rust-src"])
        .output()?;
    let text = format!(
        "reinstalling the nightly toolchain after a stale-toolchain rename failure:\n{}\n{}",
        git::combined_output(&uninstall),
        git::combined_output(&install)
    );
    anyhow::ensure!(
        install.status.success(),
        "failed to reinstall the nightly toolchain:\n{text}"
    );
    Ok(text)
}

/// Cache key: commit + rustc version + target triple, so a rebuild only
/// happens when one of those actually changed. Specific to building on this
/// machine — a future remote builder would key its own cache differently.
pub(crate) fn cache_key(commit_sha: &str) -> String {
    format!("{commit_sha}-v2-{}-{}", rustc_version(), target_triple())
}

fn rustc_version() -> String {
    Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().replace(' ', "_"))
        .unwrap_or_else(|| "unknown-rustc".to_string())
}

fn target_triple() -> String {
    Command::new("rustc")
        .args(["-vV"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        })
        .unwrap_or_else(|| "unknown-target".to_string())
}
