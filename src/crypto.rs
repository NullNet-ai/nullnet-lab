use aes_gcm::aead::{Aead, Generate, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::OnceLock;

/// Process-wide cipher used to encrypt Topology secrets (and backend
/// credentials) at rest, mirroring nullnet-server's `CERT_ENCRYPTION_KEY`
/// cipher (`crypto.rs`), but keyed by nullnet-lab's own `LAB_ENCRYPTION_KEY`
/// so it never shares blast radius with anything nullnet-server encrypts.
static CIPHER: OnceLock<Encryptor> = OnceLock::new();

/// AES-256-GCM encryptor. On-disk format is `base64(nonce[12] || ciphertext)`.
pub(crate) struct Encryptor {
    cipher: Aes256Gcm,
}

impl Encryptor {
    pub(crate) fn new(key: &[u8; 32]) -> Self {
        Self {
            cipher: Aes256Gcm::new(<&Key<Aes256Gcm>>::from(key)),
        }
    }

    pub(crate) fn encrypt(&self, plaintext: &str) -> anyhow::Result<String> {
        let nonce_bytes: [u8; 12] = Generate::generate();
        let mut combined = nonce_bytes.to_vec();
        combined.extend(
            self.cipher
                .encrypt(&Nonce::from(nonce_bytes), plaintext.as_bytes())
                .map_err(|e| anyhow::anyhow!("encryption failed: {e}"))?,
        );
        Ok(STANDARD.encode(combined))
    }

    pub(crate) fn decrypt(&self, encoded: &str) -> anyhow::Result<String> {
        let combined = STANDARD.decode(encoded.trim())?;
        anyhow::ensure!(
            combined.len() >= 12,
            "ciphertext too short to contain a nonce"
        );
        let (nonce_bytes, ciphertext) = combined.split_at(12);
        let nonce =
            Nonce::try_from(nonce_bytes).map_err(|_| anyhow::anyhow!("invalid nonce length"))?;
        let plaintext = self
            .cipher
            .decrypt(&nonce, ciphertext)
            .map_err(|e| anyhow::anyhow!("decryption failed: {e}"))?;
        Ok(String::from_utf8(plaintext)?)
    }
}

/// Read a 32-byte key from the env var `name` (32 raw bytes or 64 hex
/// chars) — same accepted formats as nullnet-server's `CERT_ENCRYPTION_KEY`
/// et al.
pub(crate) fn parse_key_from_env(name: &str) -> anyhow::Result<[u8; 32]> {
    let raw = std::env::var(name).map_err(|_| anyhow::anyhow!("{name} not set"))?;

    if raw.len() == 64 {
        decode_hex(&raw)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("{name}: hex must decode to exactly 32 bytes"))
    } else if raw.len() == 32 {
        raw.as_bytes()
            .try_into()
            .map_err(|_| anyhow::anyhow!("{name}: failed to read as 32-byte key"))
    } else {
        anyhow::bail!(
            "{name}: expected 32 raw chars or 64 hex chars, got {}",
            raw.len()
        )
    }
}

fn decode_hex(s: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        s.len().is_multiple_of(2),
        "hex string must have even length"
    );
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| anyhow::anyhow!(e)))
        .collect()
}

/// Initialize the global cipher from `LAB_ENCRYPTION_KEY`. Call once at
/// startup; fails fast if the key is missing/invalid.
pub(crate) fn init_from_env() -> anyhow::Result<()> {
    let key = parse_key_from_env("LAB_ENCRYPTION_KEY")?;
    let _ = CIPHER.set(Encryptor::new(&key));
    Ok(())
}

/// The global cipher. Panics if [`init_from_env`] was not called first.
pub(crate) fn cipher() -> &'static Encryptor {
    CIPHER.get().expect("lab cipher not initialized")
}

/// A fresh random 32-byte secret, hex-encoded — the format Topology secrets
/// (JWT signing key, MFA/cert encryption keys) are generated in, matching
/// the "32 raw bytes or 64 hex chars" convention they're read back as.
pub(crate) fn random_hex_32() -> String {
    let bytes: [u8; 32] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let cipher = Encryptor::new(&[7u8; 32]);
        let ciphertext = cipher.encrypt("hello secret").unwrap();
        assert_ne!(ciphertext, "hello secret");
        assert_eq!(cipher.decrypt(&ciphertext).unwrap(), "hello secret");
    }

    #[test]
    fn parse_key_from_env_accepts_hex_and_raw() {
        unsafe { std::env::set_var("NULLNET_LAB_TEST_KEY_HEX", "11".repeat(32)) };
        let key = parse_key_from_env("NULLNET_LAB_TEST_KEY_HEX").unwrap();
        assert_eq!(key, [0x11u8; 32]);

        unsafe { std::env::set_var("NULLNET_LAB_TEST_KEY_RAW", "x".repeat(32)) };
        let key = parse_key_from_env("NULLNET_LAB_TEST_KEY_RAW").unwrap();
        assert_eq!(key, [b'x'; 32]);
    }

    #[test]
    fn parse_key_from_env_rejects_wrong_length() {
        unsafe { std::env::set_var("NULLNET_LAB_TEST_KEY_BAD", "short") };
        assert!(parse_key_from_env("NULLNET_LAB_TEST_KEY_BAD").is_err());
    }

    #[test]
    fn random_hex_32_is_64_chars_and_varies() {
        let a = random_hex_32();
        let b = random_hex_32();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}
