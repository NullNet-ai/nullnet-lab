CREATE TABLE nodes (
    id         TEXT NOT NULL PRIMARY KEY,
    backend_id TEXT NOT NULL REFERENCES backends(id) ON DELETE CASCADE,
    entry_id   TEXT NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    role       TEXT NOT NULL,
    status     TEXT NOT NULL,
    remote_ref TEXT,
    ip         TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
