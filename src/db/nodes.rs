use std::str::FromStr;
use std::sync::Arc;

use diesel::prelude::*;
use diesel::result::OptionalExtension;
use diesel_async::RunQueryDsl;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::enums::{NodeStatus, active_status_for};
use super::models::{NewNode, Node, NodeUpdate};
use super::schema::nodes::dsl;
use super::{AsyncSqlite, now};
use crate::crypto;

pub(crate) struct NodeRepository {
    conn: Arc<Mutex<AsyncSqlite>>,
}

impl NodeRepository {
    pub(crate) fn new(conn: Arc<Mutex<AsyncSqlite>>) -> Self {
        Self { conn }
    }

    /// `topology_id` is optional — a node is a resource pooled on a backend
    /// first, not owned by a Topology from creation; leave it `None` to add
    /// it to the pool unassigned, or pass one to assign it immediately.
    ///
    /// Always created role-less (`runs_server`/`runs_proxy` both `false`) —
    /// a role is a Topology's decision about one of its own nodes, not a
    /// property of the node itself (see `assign_topology`, which resets it
    /// right back to this the moment the node leaves that decision behind);
    /// `set_roles` is the only way to give it one, and only once it's
    /// actually assigned somewhere.
    pub(crate) async fn create(
        &self,
        backend_id: &str,
        topology_id: Option<&str>,
        name: &str,
    ) -> anyhow::Result<Node> {
        let id = Uuid::new_v4().to_string();
        let ts = now();
        let new = NewNode {
            id: &id,
            backend_id,
            topology_id,
            name,
            runs_server: false,
            runs_proxy: false,
            status: NodeStatus::Preparing.as_str(),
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

    pub(crate) async fn list_by_topology(&self, topology_id: &str) -> anyhow::Result<Vec<Node>> {
        let mut conn = self.conn.lock().await;
        dsl::nodes
            .filter(dsl::topology_id.eq(topology_id))
            .select(Node::as_select())
            .load(&mut *conn)
            .await
            .map_err(Into::into)
    }

    /// All nodes across every Topology — for the read-only overview API, which
    /// has no per-Topology scoping (yet).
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

    /// Moves `status` forward (and, only on failure, records why) — never
    /// touches `remote_ref`/`ip`/the SSH keypair, which each have their own
    /// setter below and change at a different point in the provisioning
    /// flow.
    pub(crate) async fn set_status(
        &self,
        id: &str,
        status: NodeStatus,
        error_message: Option<&str>,
    ) -> anyhow::Result<()> {
        let update = NodeUpdate {
            status: Some(status.as_str()),
            error_message,
            updated_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::nodes.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Records the backend-specific handle (for Proxmox: the cloned VM's
    /// VMID, as text) as soon as it's allocated — mirrors
    /// `golden_templates`' early `set_vmid`, so a node cancelled or failed
    /// mid-provisioning still leaves behind exactly what needs tearing down.
    pub(crate) async fn set_remote_ref(&self, id: &str, remote_ref: &str) -> anyhow::Result<()> {
        let update = NodeUpdate {
            remote_ref: Some(remote_ref),
            updated_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::nodes.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Records the node's discovered IP (via the golden template's own
    /// baked-in `qemu-guest-agent`, once the clone has booted).
    pub(crate) async fn set_ip(&self, id: &str, ip: &str) -> anyhow::Result<()> {
        let update = NodeUpdate {
            ip: Some(ip),
            updated_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::nodes.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Stores this node's SSH keypair — the public half is injected into the
    /// clone via cloud-init, the private half (already encrypted by the
    /// caller, same convention as `backends.credential_enc`) is what a later
    /// deploy step needs to actually reach the node.
    pub(crate) async fn set_ssh_key(
        &self,
        id: &str,
        public_key: &str,
        private_key_enc: &str,
    ) -> anyhow::Result<()> {
        let update = NodeUpdate {
            ssh_public_key: Some(public_key),
            ssh_private_key_enc: Some(private_key_enc),
            updated_at: Some(now()),
            ..Default::default()
        };
        let mut conn = self.conn.lock().await;
        diesel::update(dsl::nodes.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Appends one line to the step log — same read-modify-write-under-lock
    /// shape as `golden_templates::append_log`, for the same reason (one
    /// provisioning task per row, but this makes that an invariant rather
    /// than an assumption).
    pub(crate) async fn append_log(&self, id: &str, line: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().await;
        let current: String = dsl::nodes
            .filter(dsl::id.eq(id))
            .select(dsl::log)
            .get_result(&mut *conn)
            .await?;
        let new_log = if current.is_empty() {
            line.to_string()
        } else {
            format!("{current}\n{line}")
        };
        let update = NodeUpdate {
            log: Some(&new_log),
            updated_at: Some(now()),
            ..Default::default()
        };
        diesel::update(dsl::nodes.filter(dsl::id.eq(id)))
            .set(&update)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Decrypts and returns this node's stored SSH private key, if
    /// provisioning ever got far enough to generate one.
    pub(crate) async fn ssh_private_key(&self, id: &str) -> anyhow::Result<Option<String>> {
        let Some(node) = self.get(id).await? else {
            return Ok(None);
        };
        node.ssh_private_key_enc
            .as_deref()
            .map(|enc| crypto::cipher().decrypt(enc))
            .transpose()
    }

    /// Flips `runs_server`/`runs_proxy` on an already-created node — Phase 5
    /// only let these be set at `create` time. Callers (`api::nodes::
    /// set_node_roles`) are responsible for the "exactly one server + one
    /// proxy per Topology" check *before* calling this; this method itself
    /// just writes whatever it's given.
    pub(crate) async fn set_roles(
        &self,
        id: &str,
        runs_server: bool,
        runs_proxy: bool,
    ) -> anyhow::Result<()> {
        let update = NodeUpdate {
            runs_server: Some(runs_server),
            runs_proxy: Some(runs_proxy),
            updated_at: Some(now()),
            ..Default::default()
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

    /// Assigns (or unassigns, if `topology_id` is `None`) this node to an
    /// Topology after it already exists — Phase 5 only let `topology_id` be set
    /// at node-creation time. Only recomputes `status` via
    /// `active_status_for` when the node is currently `Idle`/`Occupied` (up
    /// either way) — a `Preparing`/`Offline`/`Error` node stays that way;
    /// assignment alone must never make an offline node look "occupied and
    /// healthy".
    ///
    /// Also resets `runs_server`/`runs_proxy` back to `false` whenever
    /// `topology_id` is actually *changing* (moving to a different Topology,
    /// or leaving to the pool) — a role belongs to whichever Topology
    /// decided it, so it must never silently carry over into the next one a
    /// node joins. Calling this again with the *same* `topology_id` (no
    /// real move) leaves whatever role it already has alone.
    pub(crate) async fn assign_topology(
        &self,
        id: &str,
        topology_id: Option<&str>,
    ) -> anyhow::Result<Node> {
        let mut conn = self.conn.lock().await;
        let current: Node = dsl::nodes
            .filter(dsl::id.eq(id))
            .select(Node::as_select())
            .get_result(&mut *conn)
            .await?;
        let currently_up = matches!(
            NodeStatus::from_str(&current.status),
            Ok(NodeStatus::Idle) | Ok(NodeStatus::Occupied)
        );
        let new_status = if currently_up {
            active_status_for(topology_id).as_str()
        } else {
            current.status.as_str()
        };
        let moving = current.topology_id.as_deref() != topology_id;
        diesel::update(dsl::nodes.filter(dsl::id.eq(id)))
            .set((
                dsl::topology_id.eq(topology_id),
                dsl::status.eq(new_status),
                dsl::updated_at.eq(now()),
                dsl::runs_server.eq(if moving { false } else { current.runs_server }),
                dsl::runs_proxy.eq(if moving { false } else { current.runs_proxy }),
            ))
            .execute(&mut *conn)
            .await?;
        dsl::nodes
            .filter(dsl::id.eq(id))
            .select(Node::as_select())
            .get_result(&mut *conn)
            .await
            .map_err(Into::into)
    }
}
