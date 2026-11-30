// This data layer was built ahead of the orchestration code that will call
// most of it. `builder_config`, `topologies().list()`, `backends().list()`,
// `backends().create()`, `backends().delete()`, `builds().list()`,
// `nodes().list()`, `nodes().count_by_backend()` and all of
// `golden_templates()` already have real callers (main.rs's startup gate,
// the read-only overview API, `api::backends`'s create/delete/
// golden-template-job handlers); the rest — `get`/`credential` on
// `backends`, `create`/`get`/`delete`/per-row mutation on every other
// repository, and all of `secrets` — is still only exercised by
// `db/tests.rs`, pending Phase 5+'s node-lifecycle work. Re-check before
// removing this once those get real callers too.
#![allow(dead_code)]

mod backends;
mod build_steps;
mod builder_config;
mod builds;
pub(crate) mod enums;
mod golden_templates;
pub(crate) mod models;
pub(crate) mod nodes;
mod schema;
pub(crate) mod secrets;
mod stacks;
#[cfg(test)]
mod tests;
mod topologies;

use diesel::Connection;
use diesel::sqlite::SqliteConnection;
use diesel_async::sync_connection_wrapper::SyncConnectionWrapper;
use diesel_async::{AsyncConnection, RunQueryDsl};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use std::sync::Arc;
use tokio::sync::Mutex;

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("src/db/migrations");

type AsyncSqlite = SyncConnectionWrapper<SqliteConnection>;

/// A single shared async SQLite connection, serialized behind a mutex —
/// mirrors nullnet-server's own `Db`, which uses the same "no pool, one
/// writer at a time" shape rather than a connection pool.
#[derive(Clone)]
pub(crate) struct Db {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl Db {
    pub(crate) async fn open(database_url: &str) -> anyhow::Result<Self> {
        if let Some(parent) = std::path::Path::new(database_url).parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Migrations run through a plain synchronous connection:
        // diesel_migrations' `MigrationHarness` is only implemented for
        // synchronous `diesel::Connection`s.
        let url = database_url.to_owned();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let mut conn = SqliteConnection::establish(&url)?;
            conn.run_pending_migrations(MIGRATIONS)
                .map_err(|e| anyhow::anyhow!("running migrations: {e}"))?;
            Ok(())
        })
        .await??;

        let mut conn = AsyncSqlite::establish(database_url).await?;
        // one writer at a time (serialized by the mutex above) + concurrent readers
        diesel::sql_query("PRAGMA journal_mode = WAL;")
            .execute(&mut conn)
            .await?;
        // SQLite ignores FK constraints per-connection unless told otherwise;
        // nodes'/secrets' ON DELETE CASCADE depends on this being set.
        diesel::sql_query("PRAGMA foreign_keys = ON;")
            .execute(&mut conn)
            .await?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub(crate) async fn ci_preset_id(&self) -> anyhow::Result<Option<String>> {
        use diesel::{OptionalExtension, QueryDsl};
        Ok(schema::ci_preset::table
            .select(schema::ci_preset::topology_id)
            .first(&mut *self.conn.lock().await)
            .await
            .optional()?)
    }

    pub(crate) async fn select_ci_preset(&self, id: &str) -> anyhow::Result<()> {
        diesel::sql_query("INSERT INTO ci_preset(singleton,topology_id) VALUES(1,?) ON CONFLICT(singleton) DO UPDATE SET topology_id=excluded.topology_id")
            .bind::<diesel::sql_types::Text,_>(id).execute(&mut *self.conn.lock().await).await?;
        Ok(())
    }

    pub(crate) fn backends(&self) -> backends::BackendRepository {
        backends::BackendRepository::new(self.conn.clone())
    }

    pub(crate) fn builder_config(&self) -> builder_config::BuilderConfigRepository {
        builder_config::BuilderConfigRepository::new(self.conn.clone())
    }

    pub(crate) fn builds(&self) -> builds::BuildRepository {
        builds::BuildRepository::new(self.conn.clone())
    }

    pub(crate) fn build_steps(&self) -> build_steps::BuildStepRepository {
        build_steps::BuildStepRepository::new(self.conn.clone())
    }

    pub(crate) fn topologies(&self) -> topologies::TopologyRepository {
        topologies::TopologyRepository::new(self.conn.clone())
    }

    pub(crate) fn golden_templates(&self) -> golden_templates::GoldenTemplateRepository {
        golden_templates::GoldenTemplateRepository::new(self.conn.clone())
    }

    pub(crate) fn nodes(&self) -> nodes::NodeRepository {
        nodes::NodeRepository::new(self.conn.clone())
    }

    pub(crate) fn secrets(&self) -> secrets::SecretRepository {
        secrets::SecretRepository::new(self.conn.clone())
    }

    pub(crate) fn stacks(&self) -> stacks::StackRepository {
        stacks::StackRepository::new(self.conn.clone())
    }
}

/// Unix seconds, for `created_at`/`updated_at` columns.
pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
