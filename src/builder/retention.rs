//! Build deletion and retention — deleting one build (row + step history +
//! packaged artifact files, when nothing else still needs them) and
//! keeping only a bounded number of finished builds around, oldest ones
//! pruned automatically once each new build finishes.

use crate::db::Db;
use crate::db::enums::BuildStatus;

/// `NULLNET_MAX_BUILDS`-configured cap on how many finished builds to keep
/// before `prune_old_builds` starts deleting the oldest ones — defaults to
/// a generous number so a fresh deployment never surprises an operator by
/// deleting history they didn't expect.
fn max_builds() -> usize {
    std::env::var("NULLNET_MAX_BUILDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20)
}

/// `true` while `status` means the build is still queued or actually
/// running — never a candidate for deletion, manual or automatic.
pub(crate) fn is_active(status: &str) -> bool {
    status == BuildStatus::Pending.as_str() || status == BuildStatus::Building.as_str()
}

/// `true` if any Topology currently points its `current_build_id` at
/// `build_id` — checked by both the manual `DELETE /api/builds/{id}`
/// endpoint and `prune_old_builds`, so a build in active use is never
/// deleted out from under its Topology, automatically or otherwise.
pub(crate) async fn is_in_use(db: &Db, build_id: &str) -> anyhow::Result<bool> {
    let topologies = db.topologies().list().await?;
    Ok(topologies
        .iter()
        .any(|t| t.current_build_id.as_deref() == Some(build_id)))
}

/// Deletes one build: its `build_steps` rows (`ON DELETE CASCADE`), the
/// `builds` row itself, and — only if no other build row still points at
/// the same `artifact_path` (see `BuildRepository::
/// artifact_path_used_elsewhere`'s doc comment for why that check exists)
/// — its packaged binaries on disk. Idempotent: deleting an already-gone
/// build is `Ok(())`, not an error. Callers are expected to have already
/// checked `is_active`/`is_in_use` themselves — this applies no guards of
/// its own, so it can be reused by both the manual endpoint (which needs
/// to return a specific 409 reason) and the automatic sweep (which just
/// skips a build outright rather than erroring).
pub(crate) async fn delete_build(db: &Db, build_id: &str) -> anyhow::Result<()> {
    let Some(build) = db.builds().get(build_id).await? else {
        return Ok(());
    };

    if let Some(path) = &build.artifact_path
        && !db
            .builds()
            .artifact_path_used_elsewhere(path, build_id)
            .await?
    {
        match std::fs::remove_dir_all(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }

    db.builds().delete(build_id).await
}

/// Runs after every build finishes (see `builder::queue::run_build_job`):
/// keeps at most [`max_builds`] builds around, deleting the oldest ones
/// first, skipping any still in flight or currently in use by a Topology —
/// those don't count against the cap and are simply left in place, so the
/// real kept count can exceed the configured cap if enough builds are
/// protected. Best-effort: one failed deletion (e.g. a permissions problem
/// removing artifact files) is skipped rather than aborting the whole
/// sweep, and the whole thing is itself best-effort from the caller's
/// side (`let _ = ...`), the same as every other end-of-job bookkeeping
/// step in `run_build_job`.
pub(crate) async fn prune_old_builds(db: &Db) -> anyhow::Result<()> {
    prune_old_builds_to(db, max_builds()).await
}

/// The actual sweep, taking the cap as a plain argument rather than
/// reading [`max_builds`] itself — lets tests exercise the pruning logic
/// deterministically, without mutating the process-wide env var a
/// concurrently-running test could also be reading.
async fn prune_old_builds_to(db: &Db, max: usize) -> anyhow::Result<()> {
    let builds = db.builds().list().await?; // newest first
    if builds.len() <= max {
        return Ok(());
    }

    let topologies = db.topologies().list().await?;
    let protected: std::collections::HashSet<&str> = topologies
        .iter()
        .filter_map(|t| t.current_build_id.as_deref())
        .collect();

    for build in builds.into_iter().skip(max) {
        if is_active(&build.status) || protected.contains(build.id.as_str()) {
            continue;
        }
        let _ = delete_build(db, &build.id).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn test_db() -> Db {
        crate::crypto::init_from_env().ok();
        let path = std::env::temp_dir().join(format!(
            "nullnet-lab-retention-test-{}.db",
            uuid::Uuid::new_v4()
        ));
        Db::open(path.to_str().unwrap()).await.unwrap()
    }

    /// Deleting a build with no artifact at all — just the row (and its
    /// steps, which cascade) go away.
    #[tokio::test]
    async fn delete_build_removes_the_row_and_its_steps() {
        let db = test_db().await;
        let build = db.builds().create("main").await.unwrap();
        db.build_steps()
            .create_pending(&build.id, 0, "clone")
            .await
            .unwrap();

        delete_build(&db, &build.id).await.unwrap();

        assert!(db.builds().get(&build.id).await.unwrap().is_none());
        assert_eq!(
            db.build_steps()
                .list_for_build(&build.id)
                .await
                .unwrap()
                .len(),
            0
        );
    }

    /// Deleting an already-gone build is a no-op, not an error — the
    /// automatic sweep and a manual double-delete both rely on this.
    #[tokio::test]
    async fn delete_build_is_idempotent() {
        let db = test_db().await;
        delete_build(&db, "does-not-exist").await.unwrap();
    }

    /// A build whose artifact directory is real, and shared with no other
    /// build, has that directory removed from disk along with its row.
    #[tokio::test]
    async fn delete_build_removes_its_own_unshared_artifact_directory() {
        let db = test_db().await;
        let dir = std::env::temp_dir().join(format!(
            "nullnet-lab-retention-artifact-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("nullnet-server"), "binary").unwrap();

        let build = db.builds().create("main").await.unwrap();
        db.builds()
            .set_status(
                &build.id,
                BuildStatus::Success,
                Some("deadbeef"),
                Some(dir.to_str().unwrap()),
                None,
            )
            .await
            .unwrap();

        delete_build(&db, &build.id).await.unwrap();

        assert!(!dir.exists());
        assert!(db.builds().get(&build.id).await.unwrap().is_none());
    }

    /// Two builds that both cache-hit the same artifact directory: deleting
    /// one must remove only its row, never the shared files the other
    /// build (possibly a Topology's current one) still depends on.
    #[tokio::test]
    async fn delete_build_leaves_a_shared_artifact_directory_alone() {
        let db = test_db().await;
        let dir = std::env::temp_dir().join(format!(
            "nullnet-lab-retention-shared-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let build_a = db.builds().create("main").await.unwrap();
        let build_b = db.builds().create("main").await.unwrap();
        for build in [&build_a, &build_b] {
            db.builds()
                .set_status(
                    &build.id,
                    BuildStatus::Success,
                    Some("deadbeef"),
                    Some(dir.to_str().unwrap()),
                    None,
                )
                .await
                .unwrap();
        }

        delete_build(&db, &build_a.id).await.unwrap();

        assert!(dir.exists(), "shared artifact dir must survive");
        assert!(db.builds().get(&build_a.id).await.unwrap().is_none());
        assert!(db.builds().get(&build_b.id).await.unwrap().is_some());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A build a Topology currently points at is reported as in-use; one
    /// that no Topology references is not.
    #[tokio::test]
    async fn is_in_use_reflects_a_topologys_current_build() {
        let db = test_db().await;
        let build = db.builds().create("main").await.unwrap();
        db.builds()
            .set_status(
                &build.id,
                BuildStatus::Success,
                Some("deadbeef"),
                None,
                None,
            )
            .await
            .unwrap();
        assert!(!is_in_use(&db, &build.id).await.unwrap());

        let topology = db.topologies().create("dev").await.unwrap();
        db.topologies()
            .set_current_build(&topology.id, &build.id)
            .await
            .unwrap();
        assert!(is_in_use(&db, &build.id).await.unwrap());
    }

    /// The core retention behavior: with a cap smaller than the number of
    /// builds, the oldest ones beyond the cap are deleted — except one
    /// that's still active (never a deletion candidate) and one that's a
    /// Topology's current build (protected), both of which survive even
    /// though they're older than the cap allows.
    #[tokio::test]
    async fn prune_deletes_oldest_beyond_the_cap_but_skips_active_and_in_use_builds() {
        let db = test_db().await;
        let topology = db.topologies().create("dev").await.unwrap();

        // Oldest first, matching how they'll be created (list() orders
        // newest-first, so these end up last in that ordering).
        let mut builds = Vec::new();
        for _ in 0..5 {
            let b = db.builds().create("main").await.unwrap();
            db.builds()
                .set_status(&b.id, BuildStatus::Success, Some("deadbeef"), None, None)
                .await
                .unwrap();
            builds.push(b);
            // `created_at` has one-second resolution — force distinct
            // timestamps so `list()`'s ordering is deterministic.
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        }
        // builds[0] is oldest, builds[4] is newest.
        db.topologies()
            .set_current_build(&topology.id, &builds[0].id)
            .await
            .unwrap();
        db.builds()
            .set_status(&builds[1].id, BuildStatus::Building, None, None, None)
            .await
            .unwrap();

        prune_old_builds_to(&db, 2).await.unwrap();

        let remaining: std::collections::HashSet<_> = db
            .builds()
            .list()
            .await
            .unwrap()
            .into_iter()
            .map(|b| b.id)
            .collect();

        // builds[2] is the only one old enough to prune and neither
        // active nor protected.
        assert!(
            !remaining.contains(&builds[2].id),
            "unprotected old build should be pruned"
        );
        assert!(
            remaining.contains(&builds[0].id),
            "in-use build must survive"
        );
        assert!(
            remaining.contains(&builds[1].id),
            "active build must survive"
        );
        assert!(remaining.contains(&builds[3].id), "within the cap");
        assert!(remaining.contains(&builds[4].id), "within the cap");
    }
}
