-- Best-effort reverse: a row with no `entry_id` and no real `role` has no
-- faithful pre-migration equivalent (the old schema required both), so this
-- picks a reasonable default (empty entry_id, 'client' role) rather than
-- failing outright. Not expected to be exercised in practice.
CREATE TABLE nodes_old (
    id           TEXT NOT NULL PRIMARY KEY,
    backend_id   TEXT NOT NULL REFERENCES backends(id) ON DELETE CASCADE,
    entry_id     TEXT NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    role         TEXT NOT NULL,
    status       TEXT NOT NULL,
    remote_ref   TEXT,
    ip           TEXT,
    created_at   BIGINT NOT NULL,
    updated_at   BIGINT NOT NULL,
    ssh_public_key      TEXT,
    ssh_private_key_enc TEXT,
    log          TEXT NOT NULL DEFAULT '',
    error_message TEXT
);

INSERT INTO nodes_old (
    id, backend_id, entry_id, name, role, status, remote_ref, ip,
    created_at, updated_at, ssh_public_key, ssh_private_key_enc, log,
    error_message
)
SELECT
    id, backend_id, COALESCE(entry_id, ''), name,
    CASE
        WHEN runs_server THEN 'server'
        WHEN runs_proxy THEN 'proxy'
        ELSE 'client'
    END,
    CASE status
        WHEN 'preparing' THEN 'pending'
        WHEN 'idle' THEN 'running'
        WHEN 'occupied' THEN 'running'
        WHEN 'offline' THEN 'stopped'
        ELSE status
    END,
    remote_ref, ip, created_at, updated_at, ssh_public_key,
    ssh_private_key_enc, log, error_message
FROM nodes;

DROP TABLE nodes;
ALTER TABLE nodes_old RENAME TO nodes;
