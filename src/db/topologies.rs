use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::enums::DeployStatus;
use super::models::{NewTopology, Topology, TopologyUpdate};
use super::schema::topologies::dsl;
use super::{AsyncSqlite, now};
use crate::crypto;

pub(crate) struct TopologyRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl TopologyRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    pub(crate) async fn create(&self, name: &str) -> anyhow::Result<Topology> {
        let id = Uuid::new_v4().to_string();
        let ts = now();
        let new = NewTopology {
            id: &id,
            name,
            created_at: ts,
            updated_at: ts,
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::topologies)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        dsl::topologies
            .filter(dsl::id.eq(&id))
            .select(Topology::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn get(&self, id: &str) -> anyhow::Result<Option<Topology>> {
        let mut conn = self.conn.lock().await;
        dsl::topologies
            .filter(dsl::id.eq(id))
            .select(Topology::as_select())
            .get_result(&mut *conn)
            .await
            .optional()
            .map_err(Into::into)
    }

    pub(crate) async fn list(&self) -> anyhow::Result<Vec<Topology>> {
        let mut conn = self.conn.lock().await;
        dsl::topologies
            .select(Topology::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    /// Partial update — `name` and/or any config override. Every field in
    /// `update` is independently optional (see `TopologyUpdate`), so a
    /// rename and a config-override edit can share this one method/endpoint
    /// rather than needing two.
    pub(crate) async fn update(&self, id: &str, update: TopologyUpdate<'_>) -> anyhow::Result<()> {
        let update = TopologyUpdate {
            updated_at: Some(now()),
            ..update
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::topologies.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn set_current_build(&self, id: &str, build_id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::topologies.filter(dsl::id.eq(id)))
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
        diesel::delete(dsl::topologies.filter(dsl::id.eq(id)))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Marks the start of a new deploy attempt — resets `deploy_log`/
    /// `deploy_error` rather than appending across attempts, since a stale
    /// error or log from a previous (possibly failed) deploy shouldn't
    /// linger once a new one is under way.
    pub(crate) async fn start_deploy(&self, id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::topologies.filter(dsl::id.eq(id)))
            .set((
                dsl::deploy_status.eq(DeployStatus::Deploying.as_str()),
                dsl::deploy_log.eq(""),
                dsl::deploy_error.eq(None::<&str>),
                dsl::updated_at.eq(now()),
            ))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Appends one line to the deploy log — same read-modify-write-under-
    /// lock shape as `nodes::append_log`.
    pub(crate) async fn append_deploy_log(&self, id: &str, line: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        let current: String = dsl::topologies
            .filter(dsl::id.eq(id))
            .select(dsl::deploy_log)
            .get_result(&mut *conn)
            .await?;
        let new_log = if current.is_empty() {
            line.to_string()
        } else {
            format!("{current}\n{line}")
        };
        diesel::update(dsl::topologies.filter(dsl::id.eq(id)))
            .set((dsl::deploy_log.eq(new_log), dsl::updated_at.eq(now())))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Records the outcome of a deploy attempt — `deployed_at` only moves
    /// forward on `Success`, so it always reflects the last time this Topology
    /// was actually, successfully deployed.
    pub(crate) async fn finish_deploy(
        &self,
        id: &str,
        status: DeployStatus,
        error_message: Option<&str>,
    ) -> anyhow::Result<()> {
        let ts = now();
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::topologies.filter(dsl::id.eq(id)))
            .set((
                dsl::deploy_status.eq(status.as_str()),
                dsl::deploy_error.eq(error_message),
                dsl::updated_at.eq(ts),
            ))
            .execute(&mut *conn)
            .await?;
        if matches!(status, DeployStatus::Success) {
            diesel::update(dsl::topologies.filter(dsl::id.eq(id)))
                .set(dsl::deployed_at.eq(ts))
                .execute(&mut *conn)
                .await?;
        }
        Ok(())
    }

    /// Stores the CA `nullnet-server` generated on its own first boot
    /// (encrypted) — fetched once per Topology, reused on redeploy.
    pub(crate) async fn set_ca_cert(&self, id: &str, ca_cert_pem: &str) -> anyhow::Result<()> {
        let ca_cert_pem_enc = crypto::cipher().encrypt(ca_cert_pem)?;
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::topologies.filter(dsl::id.eq(id)))
            .set((
                dsl::ca_cert_pem_enc.eq(&ca_cert_pem_enc),
                dsl::updated_at.eq(now()),
            ))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Decrypts and returns this Topology's cached CA cert, if a deploy has
    /// ever fetched one.
    pub(crate) async fn ca_cert_pem(&self, id: &str) -> anyhow::Result<Option<String>> {
        let Some(topology) = self.get(id).await? else {
            return Ok(None);
        };
        topology
            .ca_cert_pem_enc
            .as_deref()
            .map(|enc| crypto::cipher().decrypt(enc))
            .transpose()
    }
}
