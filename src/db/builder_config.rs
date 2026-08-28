use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;

use super::models::{BuilderConfigRow, NewBuilderConfigRow};
use super::schema::builder_config::dsl;
use super::{AsyncSqlite, now};

/// The fixed id of the one-and-only row this table ever holds.
const SINGLETON_ID: i32 = 1;

pub(crate) struct BuilderConfigRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl BuilderConfigRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    /// The operator's persisted builder kind, if they've chosen one yet.
    pub(crate) async fn get(&self) -> anyhow::Result<Option<String>> {
        let mut conn = self.conn.lock().await;
        dsl::builder_config
            .find(SINGLETON_ID)
            .select(BuilderConfigRow::as_select())
            .get_result(&mut *conn)
            .await
            .optional()
            .map(|row| row.map(|r| r.kind))
            .map_err(Into::into)
    }

    /// Sets (or replaces) the persisted builder kind. Delete-then-insert
    /// rather than a real upsert — this is a singleton config row with no
    /// concurrent-writer concerns beyond the connection mutex already
    /// serializing everything, so the simpler approach is enough.
    pub(crate) async fn set(&self, kind: &str) -> anyhow::Result<()> {
        let ts = now();
        let new = NewBuilderConfigRow {
            id: SINGLETON_ID,
            kind,
            created_at: ts,
            updated_at: ts,
        };

        let mut conn = self.conn.lock().await;
        diesel::delete(dsl::builder_config)
            .execute(&mut *conn)
            .await?;
        diesel::insert_into(dsl::builder_config)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }
}
