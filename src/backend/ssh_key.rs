//! Per-node SSH keypair generation. Not Proxmox-specific — any backend kind
//! provisioning a node needs a way for nullnet-lab to reach it afterward
//! (Phase 6's deploy step), so this lives at `backend::` level rather than
//! under `backend::proxmox`, even though today's only caller is
//! `proxmox::node`.

use ssh_key::{Algorithm, LineEnding, PrivateKey};

/// A freshly generated ed25519 keypair, OpenSSH-encoded. `public_openssh` is
/// what gets injected into a clone's cloud-init `sshkeys=`;
/// `private_openssh` is what `db::nodes::set_ssh_key` encrypts before
/// storing — never logged, never returned from an API.
pub(crate) struct GeneratedKeypair {
    pub(crate) public_openssh: String,
    pub(crate) private_openssh: String,
}

/// ed25519 over RSA: shorter keys, faster to generate, and every
/// `qemu-guest-agent`-having target this ever needs to reach is a Linux
/// cloud image whose `sshd` supports it by default.
pub(crate) fn generate() -> anyhow::Result<GeneratedKeypair> {
    let key = PrivateKey::random(&mut rand_core::OsRng, Algorithm::Ed25519)
        .map_err(|e| anyhow::anyhow!("failed to generate SSH keypair: {e}"))?;
    let public_openssh = key
        .public_key()
        .to_openssh()
        .map_err(|e| anyhow::anyhow!("failed to encode SSH public key: {e}"))?;
    let private_openssh = key
        .to_openssh(LineEnding::LF)
        .map_err(|e| anyhow::anyhow!("failed to encode SSH private key: {e}"))?
        .to_string();
    Ok(GeneratedKeypair {
        public_openssh,
        private_openssh,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_a_distinct_ed25519_keypair_each_time() {
        let a = generate().unwrap();
        let b = generate().unwrap();
        assert!(a.public_openssh.starts_with("ssh-ed25519 "));
        assert!(a.private_openssh.contains("BEGIN OPENSSH PRIVATE KEY"));
        assert_ne!(a.public_openssh, b.public_openssh);
        assert_ne!(a.private_openssh, b.private_openssh);
    }
}
