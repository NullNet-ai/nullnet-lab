//! Serializes builds through a single persistent worker task, sized by the
//! configured builder's own `Builder::max_concurrent_builds()` — needed
//! because `LocalBuilder` shares one mutable git checkout across every
//! build (see `local::git::checkout`'s `--force --detach` in place); two
//! builds running concurrently against it can silently produce a binary
//! that's a mix of two commits. `api::topologies::trigger_build` submits here
//! instead of spawning its own task directly.
//!
//! This is this codebase's first persistent background task — every other
//! job (`api::nodes::NodeJobs`, `api::backends::GoldenTemplateJobs`,
//! `api::topologies::DeployJobs`) is a one-shot task spawned per request, with
//! no queueing. `BuildStatus::Pending` already means "queued" (set the
//! instant a `Build` row is created, before this queue even sees it) — no
//! new status was needed, just a mechanism that makes that window real.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use tokio::sync::{Semaphore, mpsc};

use super::Builder;
use crate::db::Db;
use crate::db::enums::BuildStatus;
use anyhow::Context;

/// Tracks each in-flight (queued-or-running) build by a job key — a
/// presence set, not an `AbortHandle` registry like `api::nodes::
/// NodeJobs`/`api::backends::GoldenTemplateJobs`: with no `DELETE /api/
/// topologies/{id}` endpoint yet, nothing ever needs to cancel a build, only
/// ask "is one already in flight for this key" (the `409` guard in
/// `api::topologies::trigger_build`). For a Topology-scoped build the key is
/// the Topology's id, so a second trigger for the same Topology is rejected
/// while one's in flight; a standalone build (`api::builds::create_build`,
/// not tied to any Topology) has no such race to guard against, so it keys
/// on the new Build's own id instead, which is always unique and thus never
/// rejects anything — see `BuildTask::job_key`. `register` is called at
/// *submit* time (right after `db.builds().create`), not once the worker
/// actually starts the build, so two rapid triggers can't both queue before
/// the flag is set. Revisit as a real registry if/when Topology deletion
/// needs to cancel a queued-but-not-yet-started build.
#[derive(Clone, Default)]
pub(crate) struct BuildJobs {
    running: Arc<Mutex<HashSet<String>>>,
}

impl BuildJobs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn register(&self, job_key: String) {
        self.running.lock().unwrap().insert(job_key);
    }

    fn remove(&self, job_key: &str) {
        self.running.lock().unwrap().remove(job_key);
    }

    pub(crate) fn is_running(&self, job_key: &str) -> bool {
        self.running.lock().unwrap().contains(job_key)
    }
}

pub(crate) struct BuildTask {
    /// The `BuildJobs` dedupe key this task was registered under — see
    /// `BuildJobs`'s doc comment for what it is in each case. Cleared from
    /// `BuildJobs` once this task finishes, regardless of outcome.
    pub(crate) job_key: String,
    /// `None` for a standalone build — `run_build_job` then skips pointing
    /// any Topology's `current_build_id` at the result. A `Build` row
    /// itself has no `topology_id` column (see `db::models::Build`), so a
    /// build has never actually needed a Topology to exist; only this
    /// link, made explicit here, is optional.
    pub(crate) topology_id: Option<String>,
    pub(crate) build_id: String,
    pub(crate) git_ref: String,
}

/// A `Clone`-able handle for submitting builds to the queue — the
/// `mpsc::Sender` itself already is, this just gives the "submit" verb a
/// name at call sites instead of a bare `.send(...).await`.
#[derive(Clone)]
pub(crate) struct BuildQueueHandle {
    tx: mpsc::Sender<BuildTask>,
    permits: Arc<Semaphore>,
}

impl BuildQueueHandle {
    pub(crate) async fn build_for_ci(
        &self,
        db: &Db,
        id: &str,
        git_ref: &str,
        stop: &crate::stop::Stop,
    ) -> anyhow::Result<crate::db::models::Build> {
        if let Some(path) = std::env::var_os("LAB_CI_BUNDLE") {
            let dir = std::path::PathBuf::from(path).canonicalize()?;
            anyhow::ensure!(
                git_ref.len() == 40
                    && git_ref.bytes().all(|b| b.is_ascii_hexdigit())
                    && dir.file_name().and_then(|s| s.to_str()) == Some(git_ref)
                    && super::artifact::is_complete(&dir),
                "Prepared release does not match the requested commit"
            );
            let build = db.builds().create(git_ref).await?;
            db.builds()
                .set_status(
                    &build.id,
                    BuildStatus::Success,
                    Some(git_ref),
                    Some(dir.to_str().context("Invalid bundle path")?),
                    None,
                )
                .await?;
            db.topologies().set_current_build(id, &build.id).await?;
            return db
                .builds()
                .get(&build.id)
                .await?
                .context("Missing prepared build");
        }
        use super::Builder;
        let builder =
            super::LocalBuilder::new(super::LocalBuilderConfig::from_env()).with_stop(stop.clone());
        let report = crate::capability::check(&builder.hardware_minimums());
        anyhow::ensure!(report.ok, "CI host: {}", report.reasons.join(", "));
        let _permit = stop
            .during(async { Ok(self.permits.acquire().await?) })
            .await?;
        let build = db.builds().create(git_ref).await?;
        if let Err(error) = builder.build(db, &build.id, git_ref).await {
            db.builds()
                .set_status(
                    &build.id,
                    BuildStatus::Failed,
                    None,
                    None,
                    Some(&error.to_string()),
                )
                .await?;
            return Err(error);
        }
        let build = db
            .builds()
            .get(&build.id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Build record missing"))?;
        anyhow::ensure!(
            build.status == BuildStatus::Success.as_str(),
            "{}",
            build.error_message.as_deref().unwrap_or("Build failed")
        );
        db.topologies().set_current_build(id, &build.id).await?;
        super::retention::prune_old_builds(db).await?;
        Ok(build)
    }

    /// Non-blocking in practice — the channel is generously bounded (§
    /// `spawn`), so a caller (an HTTP handler) never waits on a full queue.
    pub(crate) async fn submit(&self, task: BuildTask) {
        // The only way this can fail is if the worker task itself panicked
        // and dropped the receiver — nothing a caller can do about that
        // beyond what's already true of every other job type here (a
        // process-level bug, not a per-request error to surface).
        let _ = self.tx.send(task).await;
    }
}

/// Spawns the queue's worker task once and returns the two handles callers
/// need: `BuildJobs` for the per-Topology "already running" guard, and
/// `BuildQueueHandle` to submit new builds. `builder` sizes the worker's
/// concurrency limiter once, at startup — matching how the hardware/
/// software gate in `main.rs` is also a startup-time-only read of the
/// configured builder; changing the builder kind via `/api/builder-config`
/// while running won't retroactively resize this until a restart.
pub(crate) fn spawn(db: Db, builder: Option<Box<dyn Builder>>) -> (BuildJobs, BuildQueueHandle) {
    let jobs = BuildJobs::new();
    let concurrency = builder.as_ref().map_or(1, |b| b.max_concurrent_builds());
    let (tx, rx) = mpsc::channel(64);

    let permits = Arc::new(Semaphore::new(concurrency));
    tokio::spawn(run_queue(db, rx, jobs.clone(), permits.clone()));

    (jobs, BuildQueueHandle { tx, permits })
}

async fn run_queue(
    db: Db,
    mut rx: mpsc::Receiver<BuildTask>,
    jobs: BuildJobs,
    semaphore: Arc<Semaphore>,
) {
    while let Some(task) = rx.recv().await {
        // `unwrap` is safe: this semaphore is never closed while this loop
        // (which alone holds the only `Arc` clones handed out) is running.
        let permit = semaphore.clone().acquire_owned().await.unwrap();
        let db = db.clone();
        let jobs_for_task = jobs.clone();
        tokio::spawn(async move {
            let _permit = permit; // held until this task finishes
            run_build_job(
                &db,
                task.topology_id.as_deref(),
                &task.build_id,
                &task.git_ref,
            )
            .await;
            jobs_for_task.remove(&task.job_key);
        });
    }
}

/// Runs one build (`run_build_job_inner`), then — regardless of how it
/// turned out — sweeps old builds down to the configured retention cap
/// (`retention::prune_old_builds`). Pruning belongs here rather than
/// inside `run_build_job_inner` itself so every exit path (no builder
/// configured, the build failing outright, succeeding with or without a
/// Topology to link) gets it without repeating the call at each `return`.
async fn run_build_job(db: &Db, topology_id: Option<&str>, build_id: &str, git_ref: &str) {
    run_build_job_inner(db, topology_id, build_id, git_ref).await;
    let _ = super::retention::prune_old_builds(db).await;
}

/// Unchanged from `api::topologies`'s original per-request version — only
/// *where* it's called from changed (the queue's worker, not a direct
/// `tokio::spawn` in the HTTP handler) — plus `topology_id` now being
/// optional, for a standalone build with nothing to point at on success.
async fn run_build_job_inner(db: &Db, topology_id: Option<&str>, build_id: &str, git_ref: &str) {
    let b = match super::from_db(db).await {
        Ok(Some(b)) => b,
        Ok(None) => {
            let _ = db
                .builds()
                .set_status(
                    build_id,
                    BuildStatus::Failed,
                    None,
                    None,
                    Some("no builder kind chosen"),
                )
                .await;
            return;
        }
        Err(e) => {
            let _ = db
                .builds()
                .set_status(
                    build_id,
                    BuildStatus::Failed,
                    None,
                    None,
                    Some(&e.to_string()),
                )
                .await;
            return;
        }
    };

    if let Err(e) = b.build(db, build_id, git_ref).await {
        let _ = db
            .builds()
            .set_status(
                build_id,
                BuildStatus::Failed,
                None,
                None,
                Some(&e.to_string()),
            )
            .await;
        return;
    }

    // `Builder::build` already recorded success/failure on the build row
    // itself; only actually link it to the Topology on success, and only
    // if there's a Topology to link it to at all.
    let Some(topology_id) = topology_id else {
        return;
    };
    match db.builds().get(build_id).await {
        Ok(Some(row)) if row.status == BuildStatus::Success.as_str() => {
            let _ = db
                .topologies()
                .set_current_build(topology_id, build_id)
                .await;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn test_db() -> Db {
        crate::crypto::init_from_env().ok();
        let path = std::env::temp_dir().join(format!(
            "nullnet-lab-queue-test-{}.db",
            uuid::Uuid::new_v4()
        ));
        Db::open(path.to_str().unwrap()).await.unwrap()
    }

    /// No builder is configured in this test's DB, so every submitted
    /// build fails fast with a known message — that's exactly what makes
    /// this a good test of the queue's *dispatch* itself (every submission
    /// actually gets drained and run, not just the first one) and of
    /// `BuildJobs`'s register/is_running/remove lifecycle, without needing
    /// a real git checkout or toolchain. The queue's concurrency limiting
    /// is a plain `tokio::sync::Semaphore` used in the standard acquire-
    /// before-spawn/hold-for-task-duration pattern — not separately proven
    /// here with a fake slow builder, since that primitive's own behavior
    /// isn't this codebase's to re-verify.
    #[tokio::test]
    async fn queue_processes_every_submitted_build_and_clears_its_job_flag() {
        let db = test_db().await;
        let topology = db.topologies().create("dev").await.unwrap();
        let (jobs, queue) = spawn(db.clone(), None);

        let mut topology_ids = Vec::new();
        for i in 0..3 {
            let build = db.builds().create("main").await.unwrap();
            let topology_id = format!("{}-{i}", topology.id);
            jobs.register(topology_id.clone());
            queue
                .submit(BuildTask {
                    job_key: topology_id.clone(),
                    topology_id: Some(topology_id.clone()),
                    build_id: build.id,
                    git_ref: "main".to_string(),
                })
                .await;
            topology_ids.push(topology_id);
        }

        // No completion signal to await directly (the queue is fire-and-
        // forget from a caller's perspective, matching every other job
        // type in this codebase) — poll with a generous timeout instead of
        // one fixed sleep, so this isn't flaky under heavy parallel-test
        // CPU contention.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while topology_ids.iter().any(|id| jobs.is_running(id)) {
            assert!(
                std::time::Instant::now() < deadline,
                "queue did not process every submitted build in time"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let builds = db.builds().list().await.unwrap();
        assert_eq!(builds.len(), 3);
        assert!(builds.iter().all(|b| b.status == "failed"));
        assert!(
            builds
                .iter()
                .all(|b| b.error_message.as_deref() == Some("no builder kind chosen"))
        );
        // The wait loop above already proved every job flag cleared —
        // nothing further to assert here.
    }
}
