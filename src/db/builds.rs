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

    pub(crate) async fn list(&self) -> anyhow::Result<Vec<Build>> {
        let mut conn = self.conn.lock().await;
        dsl::builds
            .select(Build::as_select())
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
            log: None,
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::builds.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Appends one line to the build's step log — same read-modify-write-
    /// under-lock shape as `nodes::append_log`/`topologies::append_deploy_log`.
    pub(crate) async fn append_log(&self, id: &str, line: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        let current: String = dsl::builds
            .filter(dsl::id.eq(id))
            .select(dsl::log)
            .get_result(&mut *conn)
            .await?;
        let new_log = if current.is_empty() {
            line.to_string()
        } else {
            format!("{current}\n{line}")
        };
        let update = BuildUpdate {
            log: Some(&new_log),
            updated_at: Some(now()),
            ..Default::default()
        };
        diesel::update(dsl::builds.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }
}
