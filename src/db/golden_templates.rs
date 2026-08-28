use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::enums::GoldenTemplateStatus;
use super::models::{GoldenTemplate, GoldenTemplateUpdate, NewGoldenTemplate};
use super::schema::golden_templates::dsl;
use super::{AsyncSqlite, now};

pub(crate) struct GoldenTemplateRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl GoldenTemplateRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    /// Creates the `pending` row a freshly-added backend's provisioning job
    /// updates as it runs. One per backend — `backend_id` is `UNIQUE`, so a
    /// second call for the same backend is a caller bug, not something this
    /// handles gracefully.
    pub(crate) async fn create(&self, backend_id: &str) -> anyhow::Result<GoldenTemplate> {
        let id = Uuid::new_v4().to_string();
        let ts = now();
        let new = NewGoldenTemplate {
            id: &id,
            backend_id,
            status: GoldenTemplateStatus::Pending.as_str(),
            created_at: ts,
            updated_at: ts,
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::golden_templates)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        dsl::golden_templates
            .filter(dsl::id.eq(&id))
            .select(GoldenTemplate::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn get_by_backend(
        &self,
        backend_id: &str,
    ) -> anyhow::Result<Option<GoldenTemplate>> {
        let mut conn = self.conn.lock().await;
        dsl::golden_templates
            .filter(dsl::backend_id.eq(backend_id))
            .select(GoldenTemplate::as_select())
            .get_result(&mut *conn)
            .await
            .optional()
            .map_err(Into::into)
    }

    pub(crate) async fn set_status(
        &self,
        id: &str,
        status: GoldenTemplateStatus,
        error_message: Option<&str>,
    ) -> anyhow::Result<()> {
        let update = GoldenTemplateUpdate {
            status: Some(status.as_str()),
            error_message,
            updated_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::golden_templates.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn set_vmid(&self, id: &str, vmid: i64) -> anyhow::Result<()> {
        let update = GoldenTemplateUpdate {
            vmid: Some(vmid),
            updated_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::golden_templates.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Appends one line to the step log — read-modify-write under the same
    /// connection lock every other write here goes through, so two log
    /// lines for the same job can never race each other and clobber one
    /// another (there's only ever one provisioning task per row anyway, but
    /// this makes that an invariant rather than an assumption).
    pub(crate) async fn append_log(&self, id: &str, line: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        let current: String = dsl::golden_templates
            .filter(dsl::id.eq(id))
            .select(dsl::log)
            .get_result(&mut *conn)
            .await?;
        let new_log = if current.is_empty() {
            line.to_string()
        } else {
            format!("{current}\n{line}")
        };
        let update = GoldenTemplateUpdate {
            log: Some(&new_log),
            updated_at: Some(now()),
            ..Default::default()
        };
        diesel::update(dsl::golden_templates.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }
}
