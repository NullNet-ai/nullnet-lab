-- `LocalBuilder::build` now pre-creates a build's full step pipeline as
-- `Pending` up front (so the Builds UI can show steps not yet reached, not
-- just ones already under way) — a step that hasn't started yet has no
-- `started_at` of its own. SQLite can't relax a NOT NULL constraint in
-- place, so this is a full table rebuild (same pattern as
-- 2026-08-29-000011's `nodes` rebuild).
CREATE TABLE build_steps_new (
    id          TEXT PRIMARY KEY NOT NULL,
    build_id    TEXT NOT NULL REFERENCES builds(id) ON DELETE CASCADE,
    seq         INTEGER NOT NULL,
    name        TEXT NOT NULL,
    status      TEXT NOT NULL,
    output      TEXT NOT NULL DEFAULT '',
    started_at  BIGINT,
    finished_at BIGINT
);
INSERT INTO build_steps_new SELECT * FROM build_steps;
DROP TABLE build_steps;
ALTER TABLE build_steps_new RENAME TO build_steps;
CREATE INDEX build_steps_build_id_idx ON build_steps (build_id);
