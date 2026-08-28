use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::enums::{NodeRole, NodeStatus};
use super::models::{NewNode, Node, NodeUpdate};
use super::schema::nodes::dsl;
use super::{AsyncSqlite, now};

pub(crate) struct NodeRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl NodeRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    pub(crate) async fn create(
        &self,
        backend_id: &str,
        entry_id: &str,
        name: &str,
        role: NodeRole,
    ) -> anyhow::Result<Node> {
        let id = Uuid::new_v4().to_string();
        let ts = now();
        let new = NewNode {
            id: &id,
            backend_id,
            entry_id,
            name,
            role: role.as_str(),
            status: NodeStatus::Pending.as_str(),
            created_at: ts,
            updated_at: ts,
        };

        let mut conn = self.conn.lock().await;
        diesel::insert_into(dsl::nodes)
            .values(&new)
            .execute(&mut *conn)
            .await?;
        dsl::nodes
            .filter(dsl::id.eq(&id))
            .select(Node::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn get(&self, id: &str) -> anyhow::Result<Option<Node>> {
        let mut conn = self.conn.lock().await;
        dsl::nodes
            .filter(dsl::id.eq(id))
            .select(Node::as_select())
            .get_result(&mut *conn)
            .await
            .optional()
            .map_err(Into::into)
    }

    pub(crate) async fn list_by_entry(&self, entry_id: &str) -> anyhow::Result<Vec<Node>> {
        let mut conn = self.conn.lock().await;
        dsl::nodes
            .filter(dsl::entry_id.eq(entry_id))
            .select(Node::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    /// All nodes across every Entry — for the read-only overview API, which
    /// has no per-Entry scoping (yet).
    pub(crate) async fn list(&self) -> anyhow::Result<Vec<Node>> {
        let mut conn = self.conn.lock().await;
        dsl::nodes
            .select(Node::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    /// How many nodes currently exist on `backend_id` — used to refuse
    /// deleting a backend that's still in use (see
    /// `api::backends::delete_backend`) rather than relying on
    /// `ON DELETE CASCADE` to silently take the nodes down with it.
    pub(crate) async fn count_by_backend(&self, backend_id: &str) -> anyhow::Result<i64> {
        let mut conn = self.conn.lock().await;
        dsl::nodes
            .filter(dsl::backend_id.eq(backend_id))
            .count()
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn set_status(
        &self,
        id: &str,
        status: NodeStatus,
        remote_ref: Option<&str>,
        ip: Option<&str>,
    ) -> anyhow::Result<()> {
        let update = NodeUpdate {
            status: Some(status.as_str()),
            remote_ref,
            ip,
            updated_at: Some(now()),
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::nodes.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn delete(&self, id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        diesel::delete(dsl::nodes.filter(dsl::id.eq(id)))
            .execute(&mut *conn)
            .await?;
        Ok(())
    }
}
