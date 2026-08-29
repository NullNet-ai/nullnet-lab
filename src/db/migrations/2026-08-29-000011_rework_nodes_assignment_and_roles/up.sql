-- Nodes no longer require an Entry up front: a node is now a reusable
-- resource pooled on a backend (create it, it becomes `idle`), only
-- `occupied` once actually assigned to an Entry. Deleting an Entry now
-- frees its nodes back to the pool (`SET NULL`) instead of destroying them
-- (`CASCADE`) — they're a backend's resource, not the Entry's.
--
-- `role` (a single value: server|proxy|client) is replaced by two
-- independent flags: every node always runs nullnet-client (universal,
-- so not worth a column), and a node can be `runs_server`, `runs_proxy`,
-- both at once, or neither — these were never mutually exclusive in
-- reality (a single node can run both a server and a proxy).
--
-- `status` values move from pending/provisioning/running/stopped/error/
-- destroyed to preparing/idle/occupied/offline/error — `idle`/`occupied`
-- are meant to reflect "is an Entry assigned", not a separately-tracked
-- flag that could drift out of sync with `entry_id`.
--
-- SQLite can't relax a NOT NULL constraint or change a FK's ON DELETE
-- action in place, so this is a full table rebuild.
CREATE TABLE nodes_new (
    id                  TEXT NOT NULL PRIMARY KEY,
    backend_id          TEXT NOT NULL REFERENCES backends(id) ON DELETE CASCADE,
    entry_id            TEXT REFERENCES entries(id) ON DELETE SET NULL,
    name                TEXT NOT NULL,
    runs_server         BOOLEAN NOT NULL DEFAULT 0,
    runs_proxy          BOOLEAN NOT NULL DEFAULT 0,
    status              TEXT NOT NULL,
    remote_ref          TEXT,
    ip                  TEXT,
    created_at          BIGINT NOT NULL,
    updated_at          BIGINT NOT NULL,
    ssh_public_key       TEXT,
    ssh_private_key_enc  TEXT,
    log                 TEXT NOT NULL DEFAULT '',
    error_message       TEXT
);

INSERT INTO nodes_new (
    id, backend_id, entry_id, name, runs_server, runs_proxy, status,
    remote_ref, ip, created_at, updated_at, ssh_public_key,
    ssh_private_key_enc, log, error_message
)
SELECT
    id, backend_id, entry_id, name,
    CASE WHEN role = 'server' THEN 1 ELSE 0 END,
    CASE WHEN role = 'proxy' THEN 1 ELSE 0 END,
    CASE status
        WHEN 'pending' THEN 'preparing'
        WHEN 'provisioning' THEN 'preparing'
        WHEN 'running' THEN 'idle'
        WHEN 'stopped' THEN 'offline'
        WHEN 'destroyed' THEN 'offline'
        ELSE status
    END,
    remote_ref, ip, created_at, updated_at, ssh_public_key,
    ssh_private_key_enc, log, error_message
FROM nodes;

DROP TABLE nodes;
ALTER TABLE nodes_new RENAME TO nodes;
