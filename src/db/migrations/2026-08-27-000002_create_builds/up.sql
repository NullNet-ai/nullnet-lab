CREATE TABLE builds (
    id            TEXT NOT NULL PRIMARY KEY,
    git_ref       TEXT NOT NULL,
    commit_sha    TEXT,
    status        TEXT NOT NULL,
    artifact_path TEXT,
    created_at    BIGINT NOT NULL,
    updated_at    BIGINT NOT NULL
);
