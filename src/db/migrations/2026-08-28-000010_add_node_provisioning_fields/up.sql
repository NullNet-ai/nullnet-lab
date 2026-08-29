-- Node provisioning (cloned from a backend's golden template, see
-- backend::proxmox::node) needs the same "background job the operator polls"
-- shape golden_templates already has (log/error_message), plus somewhere to
-- keep the per-node SSH keypair injected via cloud-init: the public half
-- goes on the clone, the private half (encrypted, same convention as
-- backends.credential_enc) is what Phase 6's deploy step will need to
-- actually reach the node later. `remote_ref` (already on this table) holds
-- the backend-specific handle — for Proxmox, the VMID as text.
ALTER TABLE nodes ADD COLUMN ssh_public_key TEXT;
ALTER TABLE nodes ADD COLUMN ssh_private_key_enc TEXT;
ALTER TABLE nodes ADD COLUMN log TEXT NOT NULL DEFAULT '';
ALTER TABLE nodes ADD COLUMN error_message TEXT;
