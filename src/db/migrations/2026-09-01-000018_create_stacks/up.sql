-- Compose stacks are scoped to the Topology, not any one Node — mirrors
-- nodes.runs_server/runs_proxy per-node role assignment: a Topology can own
-- multiple stacks, each pinned to at most one of its currently assigned
-- nodes. node_id is nullable exactly like nodes.topology_id (an unpinned
-- stack has nowhere to run yet, same as an unassigned node has no Topology
-- yet). name is unique per-topology only — it doubles as the on-node
-- directory/project name (see deploy::stacks::stack_dir).
CREATE TABLE stacks (
    id            TEXT PRIMARY KEY NOT NULL,
    topology_id   TEXT NOT NULL REFERENCES topologies(id) ON DELETE CASCADE,
    node_id       TEXT REFERENCES nodes(id) ON DELETE SET NULL,
    name          TEXT NOT NULL,
    compose_yaml  TEXT NOT NULL DEFAULT '',
    status        TEXT NOT NULL,
    log           TEXT NOT NULL DEFAULT '',
    error_message TEXT,
    applied_at    BIGINT,
    created_at    BIGINT NOT NULL,
    updated_at    BIGINT NOT NULL,
    UNIQUE(topology_id, name)
);
CREATE INDEX stacks_topology_id_idx ON stacks (topology_id);
CREATE INDEX stacks_node_id_idx ON stacks (node_id);
