CREATE TABLE secrets (
    entry_id                TEXT NOT NULL PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
    jwt_signing_key_enc     TEXT NOT NULL,
    mfa_encryption_key_enc  TEXT NOT NULL,
    cert_encryption_key_enc TEXT NOT NULL,
    created_at              BIGINT NOT NULL
);
