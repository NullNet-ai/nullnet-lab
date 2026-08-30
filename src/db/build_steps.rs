use std::sync::Arc;

use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::enums::BuildStepStatus;
use super::models::{BuildStep, BuildStepUpdate, NewBuildStep};
use super::schema::build_steps::dsl;
use super::{AsyncSqlite, now};

/// One row per step of one build — see `builder::local::create_pending_
/// steps`/`run_pending_step`, the only writers. Every step of a build's
/// full pipeline is created `Pending` up front (before any of them
/// actually run), then each transitions `Pending` -> `Running` (`start`)
/// -> `Success`/`Failed` (`finish`) in turn. A step still `Pending` once
/// its build reaches a terminal status was never reached at all — an
/// earlier step failed first, or (for `LocalBuilder`) a cache hit meant
/// the rest of the pipeline was never needed.
pub(crate) struct BuildStepRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl BuildStepRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    pub(crate) async fn create_pending(
        &self,
        build_id: &str,
        seq: i32,
        name: &str,
    ) -> anyhow::Result<BuildStep> {
        let id = Uuid::new_v4().to_string();
        let new = NewBuildStep {
            id: &id,
            build_id,
            seq,
            name,
            status: BuildStepStatus::Pending.as_str(),
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::build_steps)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        dsl::build_steps
            .filter(dsl::id.eq(&id))
            .select(BuildStep::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn start(&self, id: &str) -> anyhow::Result<()> {
        let update = BuildStepUpdate {
            status: Some(BuildStepStatus::Running.as_str()),
            started_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::build_steps.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn finish(
        &self,
        id: &str,
        status: BuildStepStatus,
        output: &str,
    ) -> anyhow::Result<()> {
        let update = BuildStepUpdate {
            status: Some(status.as_str()),
            output: Some(output),
            finished_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::build_steps.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// In execution order — the order a Jenkins/GitHub-Actions-style step
    /// list is read in, top to bottom.
    pub(crate) async fn list_for_build(&self, build_id: &str) -> anyhow::Result<Vec<BuildStep>> {
        let mut conn = self.conn.lock().await;
        dsl::build_steps
            .filter(dsl::build_id.eq(build_id))
            .select(BuildStep::as_select())
            .order(dsl::seq.asc())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }
}
