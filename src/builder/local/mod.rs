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
    /// `db` as it progresses. Reuses a cached artifact if one already exists
    /// for this (commit, rustc version, target triple).
    async fn build(&self, db: &Db, build_id: &str, git_ref: &str) -> anyhow::Result<()> {
        let missing = self.preflight();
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
