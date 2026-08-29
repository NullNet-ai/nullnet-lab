ALTER TABLE entries DROP COLUMN deploy_status;
ALTER TABLE entries DROP COLUMN deploy_log;
ALTER TABLE entries DROP COLUMN deploy_error;
ALTER TABLE entries DROP COLUMN deployed_at;
ALTER TABLE entries DROP COLUMN ca_cert_pem_enc;

ALTER TABLE secrets DROP COLUMN admin_username;
ALTER TABLE secrets DROP COLUMN admin_password_enc;
