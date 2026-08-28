use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::models::{Entry, NewEntry};
use super::schema::entries::dsl;
use super::{AsyncSqlite, now};

pub(crate) struct EntryRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl EntryRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    pub(crate) async fn create(&self, name: &str) -> anyhow::Result<Entry> {
        let id = Uuid::new_v4().to_string();
        let ts = now();
        let new = NewEntry {
            id: &id,
            name,
            created_at: ts,
            updated_at: ts,
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::entries)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        dsl::entries
            .filter(dsl::id.eq(&id))
            .select(Entry::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn get(&self, id: &str) -> anyhow::Result<Option<Entry>> {
        let mut conn = self.conn.lock().await;
        dsl::entries
            .filter(dsl::id.eq(id))
            .select(Entry::as_select())
            .get_result(&mut *conn)
            .await
            .optional()
            .map_err(Into::into)
    }

    pub(crate) async fn list(&self) -> anyhow::Result<Vec<Entry>> {
        let mut conn = self.conn.lock().await;
        dsl::entries
            .select(Entry::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn set_current_build(&self, id: &str, build_id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::entries.filter(dsl::id.eq(id)))
            .set((
                dsl::current_build_id.eq(build_id),
                dsl::updated_at.eq(now()),
            ))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn delete(&self, id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::delete(dsl::entries.filter(dsl::id.eq(id)))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }
}
