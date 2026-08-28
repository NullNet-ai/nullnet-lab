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

/// Plaintext secret material for one Entry. Only the encrypted form is ever
/// persisted — this is handed back so a later phase can drop it straight
/// into a node's `.env`.
pub(crate) struct EntrySecrets {
    pub(crate) jwt_signing_key: String,
    pub(crate) mfa_encryption_key: String,
    pub(crate) cert_encryption_key: String,
}

impl SecretRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    /// Generates fresh key material for `entry_id` and stores it encrypted.
    /// Never shared across Entries — each call mints its own keys.
    pub(crate) async fn generate_for_entry(&self, entry_id: &str) -> anyhow::Result<EntrySecrets> {
        let jwt_signing_key = crypto::random_hex_32();
        let mfa_encryption_key = crypto::random_hex_32();
        let cert_encryption_key = crypto::random_hex_32();

        let cipher = crypto::cipher();
        let jwt_signing_key_enc = cipher.encrypt(&jwt_signing_key)?;
        let mfa_encryption_key_enc = cipher.encrypt(&mfa_encryption_key)?;
        let cert_encryption_key_enc = cipher.encrypt(&cert_encryption_key)?;
        let new = NewSecret {
            entry_id,
            jwt_signing_key_enc: &jwt_signing_key_enc,
            mfa_encryption_key_enc: &mfa_encryption_key_enc,
            cert_encryption_key_enc: &cert_encryption_key_enc,
            created_at: now(),
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::secrets)
            .values(&new)
            .execute(&mut *conn)
            .await?;

        Ok(EntrySecrets {
            jwt_signing_key,
            mfa_encryption_key,
            cert_encryption_key,
        })
    }

    /// Fetches and decrypts the stored secrets for `entry_id`, if any.
    pub(crate) async fn get_for_entry(
        &self,
        entry_id: &str,
    ) -> anyhow::Result<Option<EntrySecrets>> {
        let row: Option<Secret> = {
            let mut conn = self.conn.lock().await;
            dsl::secrets
                .filter(dsl::entry_id.eq(entry_id))
                .select(Secret::as_select())
                .get_result(&mut *conn)
                .await
                .optional()?
        };

        let Some(row) = row else {
            return Ok(None);
        };
        let cipher = crypto::cipher();
        Ok(Some(EntrySecrets {
            jwt_signing_key: cipher.decrypt(&row.jwt_signing_key_enc)?,
            mfa_encryption_key: cipher.decrypt(&row.mfa_encryption_key_enc)?,
            cert_encryption_key: cipher.decrypt(&row.cert_encryption_key_enc)?,
        }))
    }
}
