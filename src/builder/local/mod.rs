mod artifact;
mod git;
mod preflight;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::process::Command;

use async_trait::async_trait;

use super::Builder;
use crate::capability;
use crate::db::Db;
use crate::db::enums::BuildStatus;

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
            repo_url: std::env::var("NULLNET_REPO_URL")
                .unwrap_or_else(|_| "https://github.com/NullNet-ai/nullnet.git".to_string()),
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
}

impl LocalBuilder {
    pub(crate) fn new(config: LocalBuilderConfig) -> Self {
        Self { config }
    }
}

/// The three commands run for one build, in order — the same ones
/// `setup-client.sh`/`setup-server.sh`/`setup-proxy.sh` each run, just
/// against one shared checkout. Paired with a log line so a queued build's
/// live log shows real progress, not just a single "building" status for
/// however many minutes the whole thing takes.
const CARGO_STEPS: &[(&str, &[&str])] = &[
    (
        "running cargo xtask build --release (client + ebpf)",
        &["xtask", "build", "--release"],
    ),
    (
        "running cargo build -p nullnet-server --release",
        &["build", "-p", "nullnet-server", "--release"],
    ),
    (
        "running cargo build -p nullnet-proxy --release",
        &["build", "-p", "nullnet-proxy", "--release"],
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
    /// `db` as it progresses (both `status` and, at each step boundary, an
    /// incremental log line). Reuses a cached artifact if one already
    /// exists for this (commit, rustc version, target triple).
    ///
    /// Every git/cargo call here is genuinely blocking (`std::process::
    /// Command::status()`/`output()`, no `.await` in between) — each is run
    /// inside its own `tokio::task::spawn_blocking` rather than directly in
    /// this `async fn`'s body, so a build (which can run for many minutes)
    /// doesn't tie up a tokio worker thread as if it were real async work.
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

        db.builds()
            .append_log(build_id, "cloning/fetching the nullnet checkout")
            .await?;
        {
            let workspace = workspace.clone();
            blocking(move || {
                git::ensure_cloned(&repo_url, &workspace)?;
                git::fetch(&workspace)
            })
            .await?;
        }

        db.builds()
            .append_log(build_id, &format!("resolving git ref '{git_ref}'"))
            .await?;
        let git_ref_owned = git_ref.to_string();
        let commit_sha = {
            let workspace = workspace.clone();
            blocking(move || git::resolve_commit(&workspace, &git_ref_owned)).await?
        };

        let key = cache_key(&commit_sha);
        let cached = artifacts_dir.join(&key);

        if artifact::is_complete(&cached) {
            db.builds()
                .append_log(
                    build_id,
                    "found a cached artifact for this commit — skipping the build",
                )
                .await?;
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

        db.builds()
            .append_log(build_id, &format!("checking out {commit_sha}"))
            .await?;
        {
            let workspace = workspace.clone();
            let sha = commit_sha.clone();
            if let Err(e) = blocking(move || git::checkout(&workspace, &sha)).await {
                return fail(db, build_id, &commit_sha, e).await;
            }
        }

        for (message, args) in CARGO_STEPS {
            db.builds().append_log(build_id, message).await?;
            let workspace = workspace.clone();
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let result = blocking(move || {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                run_cargo(&workspace, &args)
            })
            .await;
            if let Err(e) = result {
                return fail(db, build_id, &commit_sha, e).await;
            }
        }

        db.builds()
            .append_log(build_id, "packaging the build artifact")
            .await?;
        let artifact_path = {
            let workspace = workspace.clone();
            match blocking(move || artifact::package(&workspace, &artifacts_dir, &key)).await {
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

/// Records a build's failure (status + the same message as its last log
/// line) and returns it as the `Err` this function's callers propagate.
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

fn run_cargo(workspace: &Path, args: &[&str]) -> anyhow::Result<()> {
    let status = Command::new("cargo")
        .current_dir(workspace)
        .args(args)
        .status()?;
    anyhow::ensure!(status.success(), "cargo {} failed", args.join(" "));
    Ok(())
}

/// Cache key: commit + rustc version + target triple, so a rebuild only
/// happens when one of those actually changed. Specific to building on this
/// machine — a future remote builder would key its own cache differently.
pub(crate) fn cache_key(commit_sha: &str) -> String {
    format!("{commit_sha}-{}-{}", rustc_version(), target_triple())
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
