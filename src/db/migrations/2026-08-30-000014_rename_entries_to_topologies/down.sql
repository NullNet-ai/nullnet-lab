ALTER TABLE secrets RENAME COLUMN topology_id TO entry_id;
ALTER TABLE nodes RENAME COLUMN topology_id TO entry_id;
ALTER TABLE topologies RENAME TO entries;
