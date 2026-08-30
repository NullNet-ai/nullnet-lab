-- Replaces `builds.log` (one flat append-only text blob) with a real
-- per-step table, so the Builds UI can show each step of a build as its
-- own card — status, duration, and its own captured output — instead of
-- one undifferentiated log dump.
CREATE TABLE build_steps (
    id          TEXT PRIMARY KEY NOT NULL,
    build_id    TEXT NOT NULL REFERENCES builds(id) ON DELETE CASCADE,
    seq         INTEGER NOT NULL,
    name        TEXT NOT NULL,
    status      TEXT NOT NULL,
    output      TEXT NOT NULL DEFAULT '',
    started_at  BIGINT NOT NULL,
    finished_at BIGINT
);
CREATE INDEX build_steps_build_id_idx ON build_steps (build_id);

ALTER TABLE builds DROP COLUMN log;
