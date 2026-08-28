// This module is Phase 2's build runner. Nothing in the production binary
// calls it yet — there's no HTTP trigger until later phases wire one up —
// so it's exercised by `builder/tests.rs` only. Re-check before removing
// this once a real caller lands.
#![allow(dead_code)]

mod artifact;
mod git;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::capability;
use crate::db::Db;
use crate::db::enums::BuildStatus;

pub(crate) struct BuildConfig {
    pub(crate) repo_url: String,
    pub(crate) workspace_dir: PathBuf,
    pub(crate) artifacts_dir: PathBuf,
}

impl BuildConfig {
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

/// Builds a complete nullnet (client+ebpf, server, proxy) from a git ref,
/// reusing `cargo xtask build` and plain `cargo build -p ...` exactly as
/// nullnet's own CI/setup scripts do — no build steps are reimplemented here.
pub(crate) struct BuildRunner {
    config: BuildConfig,
}

impl BuildRunner {
    pub(crate) fn new(config: BuildConfig) -> Self {
        Self { config }
    }

    /// Runs a complete build for `git_ref`, updating `build_id`'s row in
    /// `db` as it progresses. Reuses a cached artifact if one already exists
    /// for this (commit, rustc version, target triple).
    pub(crate) async fn run(&self, db: &Db, build_id: &str, git_ref: &str) -> anyhow::Result<()> {
        let missing = capability::software::check();
        if !missing.is_empty() {
            let message = format!("missing prerequisites:\n- {}", missing.join("\n- "));
            db.builds()
                .set_status(build_id, BuildStatus::Failed, None, None, Some(&message))
                .await?;
            anyhow::bail!(message);
        }

        git::ensure_cloned(&self.config.repo_url, &self.config.workspace_dir)?;
        git::fetch(&self.config.workspace_dir)?;
        let commit_sha = git::resolve_commit(&self.config.workspace_dir, git_ref)?;
        let key = cache_key(&commit_sha);
        let cached = self.config.artifacts_dir.join(&key);

        if artifact::is_complete(&cached) {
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

        git::checkout(&self.config.workspace_dir, &commit_sha)?;

        if let Err(e) = self.build_all() {
            let message = e.to_string();
            db.builds()
                .set_status(
                    build_id,
                    BuildStatus::Failed,
                    Some(&commit_sha),
                    None,
                    Some(&message),
                )
                .await?;
            return Err(e);
        }

        let artifact_path =
            artifact::package(&self.config.workspace_dir, &self.config.artifacts_dir, &key)?;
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

    /// `cargo xtask build` (client + ebpf) then the two plain-cargo builds —
    /// the same three commands `setup-client.sh`/`setup-server.sh`/
    /// `setup-proxy.sh` run, just against one shared checkout.
    fn build_all(&self) -> anyhow::Result<()> {
        run_cargo(&self.config.workspace_dir, &["xtask", "build", "--release"])?;
        run_cargo(
            &self.config.workspace_dir,
            &["build", "-p", "nullnet-server", "--release"],
        )?;
        run_cargo(
            &self.config.workspace_dir,
            &["build", "-p", "nullnet-proxy", "--release"],
        )?;
        Ok(())
    }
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
/// happens when one of those actually changed.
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
