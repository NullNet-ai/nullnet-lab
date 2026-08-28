-- Singleton row (enforced by the CHECK) holding the operator's one-time
-- choice of which Builder implementation to use.
CREATE TABLE builder_config (
    id         INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    kind       TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
