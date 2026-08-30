use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::enums::BuildStatus;
use super::models::{Build, BuildUpdate, NewBuild};
use super::schema::builds::dsl;
use super::{AsyncSqlite, now};

pub(crate) struct BuildRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl BuildRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    pub(crate) async fn create(&self, git_ref: &str) -> anyhow::Result<Build> {
        let id = Uuid::new_v4().to_string();
        let ts = now();
        let new = NewBuild {
            id: &id,
            git_ref,
            status: BuildStatus::Pending.as_str(),
            created_at: ts,
            updated_at: ts,
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::builds)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        dsl::builds
            .filter(dsl::id.eq(&id))
            .select(Build::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn get(&self, id: &str) -> anyhow::Result<Option<Build>> {
        let mut conn = self.conn.lock().await;
        dsl::builds
            .filter(dsl::id.eq(id))
            .select(Build::as_select())
            .get_result(&mut *conn)
            .await
            .optional()
            .map_err(Into::into)
    }

    /// Newest first — the Builds tab (and every list backing it) reads
    /// this as a Jenkins-style build history, not an arbitrary table.
    pub(crate) async fn list(&self) -> anyhow::Result<Vec<Build>> {
        let mut conn = self.conn.lock().await;
        dsl::builds
            .select(Build::as_select())
            .order(dsl::created_at.desc())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn set_status(
        &self,
        id: &str,
        status: BuildStatus,
        commit_sha: Option<&str>,
        artifact_path: Option<&str>,
        error_message: Option<&str>,
    ) -> anyhow::Result<()> {
        let update = BuildUpdate {
            commit_sha,
            status: Some(status.as_str()),
            artifact_path,
            updated_at: Some(now()),
            error_message,
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::builds.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Deletes this build's row — `build_steps.build_id` is `ON DELETE
    /// CASCADE`, so its whole step history goes with it. Doesn't touch
    /// anything on disk; see `builder::retention::delete_build`, the only
    /// caller, for the artifact-file side of a build deletion.
    pub(crate) async fn delete(&self, id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::delete(dsl::builds.filter(dsl::id.eq(id)))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// `true` if some *other* build row still has this exact
    /// `artifact_path` — the artifact cache is keyed by commit+rustc+
    /// target (see `builder::local::cache_key`), so a cache hit means
    /// several builds legitimately share one packaged directory. Checked
    /// before deleting a build's artifact files, so deleting one build
    /// never deletes files another still-existing build (possibly a
    /// Topology's current one) depends on.
    pub(crate) async fn artifact_path_used_elsewhere(
        &self,
        artifact_path: &str,
        exclude_id: &str,
    ) -> anyhow::Result<bool> {
        let mut conn = self.conn.lock().await;
        let count: i64 = dsl::builds
            .filter(dsl::artifact_path.eq(artifact_path))
            .filter(dsl::id.ne(exclude_id))
            .count()
            .get_result(&mut *conn)
            .await?;
        Ok(count > 0)
    }
}
