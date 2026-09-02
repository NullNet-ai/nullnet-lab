use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::enums::StackStatus;
use super::models::{NewStack, Stack, StackUpdate};
use super::schema::stacks::dsl;
use super::{AsyncSqlite, now};

pub(crate) struct StackRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl StackRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    /// `node_id` is optional at creation — a stack can be defined before
    /// deciding which of the Topology's nodes runs it, same as a Node can be
    /// created without a Topology yet. Always inserted `Pending`.
    pub(crate) async fn create(
        &self,
        topology_id: &str,
        node_id: Option<&str>,
        name: &str,
        compose_yaml: &str,
    ) -> anyhow::Result<Stack> {
        let id = Uuid::new_v4().to_string();
        let ts = now();
        let new = NewStack {
            id: &id,
            topology_id,
            node_id,
            name,
            compose_yaml,
            status: StackStatus::Pending.as_str(),
            created_at: ts,
            updated_at: ts,
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::stacks)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        dsl::stacks
            .filter(dsl::id.eq(&id))
            .select(Stack::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn get(&self, id: &str) -> anyhow::Result<Option<Stack>> {
        let mut conn = self.conn.lock().await;
        dsl::stacks
            .filter(dsl::id.eq(id))
            .select(Stack::as_select())
            .get_result(&mut *conn)
            .await
            .optional()
            .map_err(Into::into)
    }

    /// All stacks across every Topology — the read-only overview API has no
    /// per-Topology scoping (same shape as `nodes().list()`); the frontend
    /// filters by `topology_id` itself.
    pub(crate) async fn list(&self) -> anyhow::Result<Vec<Stack>> {
        let mut conn = self.conn.lock().await;
        dsl::stacks
            .select(Stack::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn list_by_topology(&self, topology_id: &str) -> anyhow::Result<Vec<Stack>> {
        let mut conn = self.conn.lock().await;
        dsl::stacks
            .filter(dsl::topology_id.eq(topology_id))
            .select(Stack::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    /// Every stack currently pinned to `node_id` — what `deploy::run`'s
    /// per-node loop reapplies, and what `deploy::teardown_node` tears down
    /// when this node leaves its Topology.
    pub(crate) async fn list_by_node(&self, node_id: &str) -> anyhow::Result<Vec<Stack>> {
        let mut conn = self.conn.lock().await;
        dsl::stacks
            .filter(dsl::node_id.eq(node_id))
            .select(Stack::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    /// Pins (or unpins, if `node_id` is `None`) this stack to one of its
    /// Topology's nodes — a dedicated setter rather than part of
    /// `StackUpdate`, since it sometimes needs to explicitly null the
    /// column (see `StackUpdate`'s doc comment).
    pub(crate) async fn assign_node(&self, id: &str, node_id: Option<&str>) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::stacks.filter(dsl::id.eq(id)))
            .set((dsl::node_id.eq(node_id), dsl::updated_at.eq(now())))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Bulk-unpins every stack currently pinned to `node_id` — called from
    /// `deploy::teardown_node` when a node leaves its Topology. Closes a gap
    /// the `node_id` FK's own `ON DELETE SET NULL` can't: reassigning a node
    /// away doesn't delete the node row, so that constraint never fires.
    pub(crate) async fn clear_node_assignment_for_node(&self, node_id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::stacks.filter(dsl::node_id.eq(node_id)))
            .set((dsl::node_id.eq(None::<&str>), dsl::updated_at.eq(now())))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn update_compose(&self, id: &str, compose_yaml: &str) -> anyhow::Result<()> {
        let update = StackUpdate {
            compose_yaml: Some(compose_yaml),
            updated_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::stacks.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn set_status(&self, id: &str, status: StackStatus) -> anyhow::Result<()> {
        let update = StackUpdate {
            status: Some(status.as_str()),
            updated_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::stacks.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Appends one line to the stack's log — same read-modify-write-under-
    /// lock shape as `nodes::append_log`/`topologies::append_deploy_log`.
    pub(crate) async fn append_log(&self, id: &str, line: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        let current: String = dsl::stacks
            .filter(dsl::id.eq(id))
            .select(dsl::log)
            .get_result(&mut *conn)
            .await?;
        let new_log = if current.is_empty() {
            line.to_string()
        } else {
            format!("{current}\n{line}")
        };
        diesel::update(dsl::stacks.filter(dsl::id.eq(id)))
            .set((dsl::log.eq(new_log), dsl::updated_at.eq(now())))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Records the outcome of an apply/update attempt — `applied_at` only
    /// moves forward on `Running`, same convention as
    /// `topologies::finish_deploy`'s `deployed_at`.
    pub(crate) async fn finish_apply(
        &self,
        id: &str,
        status: StackStatus,
        error_message: Option<&str>,
    ) -> anyhow::Result<()> {
        let ts = now();
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::stacks.filter(dsl::id.eq(id)))
            .set((
                dsl::status.eq(status.as_str()),
                dsl::error_message.eq(error_message),
                dsl::updated_at.eq(ts),
            ))
            .execute(&mut *conn)
            .await?;
        if matches!(status, StackStatus::Running) {
            diesel::update(dsl::stacks.filter(dsl::id.eq(id)))
                .set(dsl::applied_at.eq(ts))
                .execute(&mut *conn)
                .await?;
        }
        Ok(())
    }

    pub(crate) async fn delete(&self, id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::delete(dsl::stacks.filter(dsl::id.eq(id)))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }
}
