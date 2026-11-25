pub(crate) mod git_refs;
mod local;
pub(crate) mod queue;
pub(crate) mod retention;

pub(crate) use local::artifact;
pub(crate) use local::{LocalBuilder, LocalBuilderConfig};

use async_trait::async_trait;

use crate::capability;
use crate::db::Db;

/// The repo every builder kind builds from. Read directly here rather than
/// through a chosen `Builder` — `git_refs::list` (backing the UI's git-ref
/// picker, `GET /api/git-refs`) needs it even before an operator has picked
/// a builder kind, and `LocalBuilderConfig::from_env` reads the exact same
/// env var/default for the same repo.
pub(crate) fn repo_url() -> String {
    std::env::var("NULLNET_REPO_URL")
        .unwrap_or_else(|_| "https://github.com/NullNet-ai/nullnet.git".to_string())
}

/// Abstraction over "a thing that can build nullnet from a git ref."
/// Today only [`LocalBuilder`] exists (builds on this machine); a future
/// remote builder (SSH to a build host, a build farm, ...) is a new struct
/// implementing this same trait in its own submodule, added as a new arm in
/// [`from_kind`] — everything else (the `Build` DB row, the capability
/// gate, callers) stays unchanged.
#[async_trait]
pub(crate) trait Builder: Send + Sync {
    /// Short, human-readable identifier (for logging/status/persistence),
    /// e.g. "local".
    fn kind(&self) -> &'static str;

    /// The resource floor *this* builder needs — a local builder must be
    /// able to compile nullnet itself; a remote builder just needs this
    /// process to run, so it can declare something close to
    /// [`capability::BASELINE`] instead.
    fn hardware_minimums(&self) -> capability::Minimums;

    /// Missing software prerequisites for *this* builder specifically
    /// (empty = ready to build).
    fn preflight(&self) -> Vec<String>;

    /// How many builds this builder kind can genuinely run at once —
    /// intrinsic to *how* it works, not an operator setting: `LocalBuilder`
    /// shares one mutable git checkout (`workspace_dir`) across every
    /// build, so it can only ever run one at a time; a future remote/
    /// build-farm builder dispatching to independent hosts could safely
    /// declare more. The build queue (`builder::queue`) sizes its
    /// concurrency limiter from this, once, at startup.
    fn max_concurrent_builds(&self) -> usize {
        1
    }

    /// Runs a complete build for `git_ref`, updating `build_id`'s row in
    /// `db` as it progresses.
    async fn build(&self, db: &Db, build_id: &str, git_ref: &str) -> anyhow::Result<()>;
}

/// All builder kinds known today. Kept next to `from_kind` so the two
/// can't drift apart.
pub(crate) const KNOWN_KINDS: &[&str] = &["local"];

/// Constructs a `Builder` for a specific `kind` string (as persisted via
/// [`crate::db::Db::builder_config`], or as chosen through the setup UI).
pub(crate) fn from_kind(kind: &str) -> anyhow::Result<Box<dyn Builder>> {
    match kind {
        "local" => Ok(Box::new(LocalBuilder::new(LocalBuilderConfig::from_env()))),
        other => anyhow::bail!("unknown builder kind '{other}' (known: {KNOWN_KINDS:?})"),
    }
}

/// Resolves the operator's persisted builder choice, if they've made one —
/// `None` means first run / not configured yet, which the capability gate
/// treats as "use the lenient baseline, nothing to build yet."
pub(crate) async fn from_db(db: &Db) -> anyhow::Result<Option<Box<dyn Builder>>> {
    match db.builder_config().get().await? {
        Some(kind) => from_kind(&kind).map(Some),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_kind_accepts_local_and_rejects_unknown() {
        assert_eq!(from_kind("local").unwrap().kind(), "local");
        assert!(from_kind("remote-ssh").is_err());
    }

    /// `LocalBuilder` shares one mutable git checkout across every build —
    /// it must not override this default up to something that would let
    /// the build queue run more than one build against it at once.
    #[test]
    fn local_builder_only_supports_one_build_at_a_time() {
        assert_eq!(from_kind("local").unwrap().max_concurrent_builds(), 1);
    }
}
