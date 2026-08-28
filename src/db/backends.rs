use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::models::{Backend, NewBackend};
use super::schema::backends::dsl;
use super::{AsyncSqlite, now};
use crate::crypto;

pub(crate) struct BackendRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl BackendRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    /// Creates a backend, encrypting `credential` (e.g. a Proxmox API
    /// token) at rest. `config` is plaintext, kind-specific *non-secret*
    /// settings (e.g. Proxmox's node name) as a JSON string — never a place
    /// for anything sensitive, that's what `credential` is for.
    pub(crate) async fn create(
        &self,
        name: &str,
        kind: &str,
        api_url: &str,
        credential: &str,
        config: &str,
    ) -> anyhow::Result<Backend> {
        let id = Uuid::new_v4().to_string();
        let credential_enc = crypto::cipher().encrypt(credential)?;
        let ts = now();
        let new = NewBackend {
            id: &id,
            name,
            kind,
            api_url,
            credential_enc: &credential_enc,
            config,
            created_at: ts,
            updated_at: ts,
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::backends)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        dsl::backends
            .filter(dsl::id.eq(&id))
            .select(Backend::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn get(&self, id: &str) -> anyhow::Result<Option<Backend>> {
        let mut conn = self.conn.lock().await;
        dsl::backends
            .filter(dsl::id.eq(id))
            .select(Backend::as_select())
            .get_result(&mut *conn)
            .await
            .optional()
            .map_err(Into::into)
    }

    pub(crate) async fn list(&self) -> anyhow::Result<Vec<Backend>> {
        let mut conn = self.conn.lock().await;
        dsl::backends
            .select(Backend::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn delete(&self, id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::delete(dsl::backends.filter(dsl::id.eq(id)))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Decrypts and returns the stored credential for `id`, if it exists.
    pub(crate) async fn credential(&self, id: &str) -> anyhow::Result<Option<String>> {
        let Some(backend) = self.get(id).await? else {
            return Ok(None);
        };
        Ok(Some(crypto::cipher().decrypt(&backend.credential_enc)?))
    }
}
