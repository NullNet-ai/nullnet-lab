-- A build queue makes "how long until this even starts" and "what's it
-- doing right now" real, visible questions — give builds the same
-- incremental-log UX every other job-tracked entity already has
-- (nodes.log, golden_templates.log, entries.deploy_log).
ALTER TABLE builds ADD COLUMN log TEXT NOT NULL DEFAULT '';
