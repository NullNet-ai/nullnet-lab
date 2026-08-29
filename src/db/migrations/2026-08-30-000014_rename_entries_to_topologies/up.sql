-- Renaming the domain concept from "Entry" to "Topology" (an Entry was
-- always a topology — a build + an assigned set of nodes — so the old name
-- was actively confusing once builds became shareable across multiple
-- Entries). Code-only rename otherwise; SQLite auto-updates the FK
-- definitions on `nodes`/`secrets` that reference this table by name.
ALTER TABLE entries RENAME TO topologies;
ALTER TABLE nodes RENAME COLUMN entry_id TO topology_id;
ALTER TABLE secrets RENAME COLUMN entry_id TO topology_id;
