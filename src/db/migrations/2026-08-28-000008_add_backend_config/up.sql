-- Non-secret, kind-specific settings (e.g. Proxmox's node name). Kept
-- separate from `credential_enc`, which stays purely for the actual secret
-- (an API token, encrypted) so a future backend kind's non-secret config
-- never has to be smuggled into an encrypted blob just to have somewhere to
-- live.
ALTER TABLE backends ADD COLUMN config TEXT NOT NULL DEFAULT '{}';
