CREATE TABLE build_steps_old (
    id          TEXT PRIMARY KEY NOT NULL,
    build_id    TEXT NOT NULL REFERENCES builds(id) ON DELETE CASCADE,
    seq         INTEGER NOT NULL,
    name        TEXT NOT NULL,
    status      TEXT NOT NULL,
    output      TEXT NOT NULL DEFAULT '',
    started_at  BIGINT NOT NULL,
    finished_at BIGINT
);
INSERT INTO build_steps_old
SELECT id, build_id, seq, name, status, output, COALESCE(started_at, 0), finished_at
FROM build_steps;
DROP TABLE build_steps;
ALTER TABLE build_steps_old RENAME TO build_steps;
CREATE INDEX build_steps_build_id_idx ON build_steps (build_id);
