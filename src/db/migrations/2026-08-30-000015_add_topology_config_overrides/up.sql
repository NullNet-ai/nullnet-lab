-- Phase 7: per-Topology overrides for the values `env_template.rs` otherwise
-- hardcodes as V1 defaults (`NET_TYPE` + the four port-allowlist env vars).
-- All nullable: `render_server_env` falls back to today's defaults whenever
-- a given override is unset, so every existing Topology keeps behaving
-- exactly as before this migration.
ALTER TABLE topologies ADD COLUMN net_type TEXT;
ALTER TABLE topologies ADD COLUMN ingress_tcp_ports TEXT;
ALTER TABLE topologies ADD COLUMN ingress_udp_ports TEXT;
ALTER TABLE topologies ADD COLUMN egress_tcp_ports TEXT;
ALTER TABLE topologies ADD COLUMN egress_udp_ports TEXT;
