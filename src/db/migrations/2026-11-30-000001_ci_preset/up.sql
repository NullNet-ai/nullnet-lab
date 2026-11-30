CREATE TABLE ci_preset (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    topology_id TEXT NOT NULL REFERENCES topologies(id) ON DELETE CASCADE
);
