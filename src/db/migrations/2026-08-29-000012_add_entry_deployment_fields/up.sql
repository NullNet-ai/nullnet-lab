-- Phase 6: an Entry needs somewhere to track a deploy job (same
-- "background job the operator polls" shape nodes/golden_templates already
-- have: status/log/error_message), plus the CA cert nullnet-server
-- generates on its own first boot (nullnet-lab fetches it, never generates
-- it) and real admin-login credentials (auth/bootstrap.rs has no
-- admin/admin fallback — unset means zero users are ever created).
ALTER TABLE entries ADD COLUMN deploy_status TEXT;
ALTER TABLE entries ADD COLUMN deploy_log TEXT NOT NULL DEFAULT '';
ALTER TABLE entries ADD COLUMN deploy_error TEXT;
ALTER TABLE entries ADD COLUMN deployed_at BIGINT;
ALTER TABLE entries ADD COLUMN ca_cert_pem_enc TEXT;

ALTER TABLE secrets ADD COLUMN admin_username TEXT NOT NULL DEFAULT 'admin';
ALTER TABLE secrets ADD COLUMN admin_password_enc TEXT;
