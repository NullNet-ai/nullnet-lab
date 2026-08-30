use std::sync::Arc;

use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::enums::BuildStepStatus;
use super::models::{BuildStep, BuildStepUpdate, NewBuildStep};
use super::schema::build_steps::dsl;
use super::{AsyncSqlite, now};

/// One row per step of one build — see `builder::local::run_step`, the
/// only writer. A step's row is only ever created once it actually starts
/// running (there's no queued/pending state of its own to represent), and
/// is updated exactly once more, to `Success` or `Failed`, when it finishes.
pub(crate) struct BuildStepRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl BuildStepRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    pub(crate) async fn start(&self, build_id: &str, seq: i32, name: &str) -> anyhow::Result<BuildStep> {
        let id = Uuid::new_v4().to_string();
        let ts = now();
        let new = NewBuildStep {
            id: &id,
            build_id,
            seq,
            name,
            status: BuildStepStatus::Running.as_str(),
            started_at: ts,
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
