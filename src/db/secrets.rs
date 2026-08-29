use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;

use super::models::{NewSecret, Secret};
use super::schema::secrets::dsl;
use super::{AsyncSqlite, now};
use crate::crypto;

pub(crate) struct SecretRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

/// Plaintext secret material for one Topology. Only the encrypted form is ever
/// persisted — this is handed back so a later phase can drop it straight
/// into a node's `.env`.
pub(crate) struct TopologySecrets {
    pub(crate) jwt_signing_key: String,
    pub(crate) mfa_encryption_key: String,
    pub(crate) cert_encryption_key: String,
    pub(crate) admin_username: String,
    /// `None` for a Topology created before `admin_password_enc` existed and
    /// never deployed since — `deploy::run` generates and persists one via
    /// `ensure_admin_password` the first time it's actually needed.
    pub(crate) admin_password: Option<String>,
}

impl SecretRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    /// Generates fresh key material for `topology_id` and stores it encrypted.
    /// Never shared across Topologies — each call mints its own keys. Includes
    /// a real, random admin bootstrap password — `auth/bootstrap.rs` has no
    /// "admin/admin" fallback, so this has to be persisted, not left unset.
    pub(crate) async fn generate_for_topology(
        &self,
        topology_id: &str,
    ) -> anyhow::Result<TopologySecrets> {
        let jwt_signing_key = crypto::random_hex_32();
        let mfa_encryption_key = crypto::random_hex_32();
        let cert_encryption_key = crypto::random_hex_32();
        let admin_username = "admin".to_string();
        let admin_password = crypto::random_hex_32();

        let cipher = crypto::cipher();
        let jwt_signing_key_enc = cipher.encrypt(&jwt_signing_key)?;
        let mfa_encryption_key_enc = cipher.encrypt(&mfa_encryption_key)?;
        let cert_encryption_key_enc = cipher.encrypt(&cert_encryption_key)?;
        let admin_password_enc = cipher.encrypt(&admin_password)?;
        let new = NewSecret {
            topology_id,
            jwt_signing_key_enc: &jwt_signing_key_enc,
            mfa_encryption_key_enc: &mfa_encryption_key_enc,
            cert_encryption_key_enc: &cert_encryption_key_enc,
            created_at: now(),
            admin_username: &admin_username,
            admin_password_enc: &admin_password_enc,
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::secrets)
            .values(&new)
            .execute(&mut *conn)
            .await?;

        Ok(TopologySecrets {
            jwt_signing_key,
            mfa_encryption_key,
            cert_encryption_key,
            admin_username,
            admin_password: Some(admin_password),
        })
    }

    /// Fetches and decrypts the stored secrets for `topology_id`, if any.
    pub(crate) async fn get_for_topology(
        &self,
        topology_id: &str,
    ) -> anyhow::Result<Option<TopologySecrets>> {
        let row: Option<Secret> = {
            let mut conn = self.conn.lock().await;
            dsl::secrets
                .filter(dsl::topology_id.eq(topology_id))
                .select(Secret::as_select())
                .get_result(&mut *conn)
                .await
                .optional()?
        };

        let Some(row) = row else {
            return Ok(None);
        };
        let cipher = crypto::cipher();
        Ok(Some(TopologySecrets {
            jwt_signing_key: cipher.decrypt(&row.jwt_signing_key_enc)?,
            mfa_encryption_key: cipher.decrypt(&row.mfa_encryption_key_enc)?,
            cert_encryption_key: cipher.decrypt(&row.cert_encryption_key_enc)?,
            admin_username: row.admin_username,
            admin_password: row
                .admin_password_enc
                .as_deref()
                .map(|enc| cipher.decrypt(enc))
                .transpose()?,
        }))
    }

    /// Generates and persists an admin password for a Topology whose secrets
    /// predate `admin_password_enc` — a lazy backfill so pre-migration
    /// Topologies don't need a data migration, just get one the first time
    /// `deploy::run` actually needs it.
    pub(crate) async fn ensure_admin_password(&self, topology_id: &str) -> anyhow::Result<String> {
        let admin_password = crypto::random_hex_32();
        let admin_password_enc = crypto::cipher().encrypt(&admin_password)?;
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::secrets.filter(dsl::topology_id.eq(topology_id)))
            .set(dsl::admin_password_enc.eq(&admin_password_enc))
            .execute(&mut *conn)
            .await?;
        Ok(admin_password)
    }
}
