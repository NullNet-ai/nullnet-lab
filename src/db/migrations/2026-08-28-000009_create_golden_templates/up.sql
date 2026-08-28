-- One golden VM template per backend, provisioned automatically in the
-- background right after the backend is added (api::backends::create_backend
-- spawns the job; it never blocks the add-backend request itself). `log`
-- accumulates one line per provisioning step so a failure is diagnosable
-- without re-running anything; `vmid` is only set once the template
-- actually exists on the backend, and `status` moves
-- pending -> provisioning -> ready|failed and never resets on its own.
CREATE TABLE golden_templates (
    id            TEXT NOT NULL PRIMARY KEY,
    backend_id    TEXT NOT NULL UNIQUE REFERENCES backends(id) ON DELETE CASCADE,
    status        TEXT NOT NULL,
    vmid          BIGINT,
    log           TEXT NOT NULL DEFAULT '',
    error_message TEXT,
    created_at    BIGINT NOT NULL,
    updated_at    BIGINT NOT NULL
);
