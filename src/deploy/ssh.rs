//! Shells out to the system `ssh`/`scp` binaries to reach a node, rather
//! than embedding an SSH client library — this is a lab tool that controls
//! its own runtime image (see `Dockerfile`'s `openssh-client` package), so
//! that's simpler and matches this codebase's existing convention of
//! shelling out to external tools (`git`, `cargo`, `genisoimage`) rather
//! than vendoring their logic.

use std::path::{Path, PathBuf};

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Writes a decrypted private key to a `0600` scratch file for the
/// lifetime of one deploy step against one node, and removes it on drop —
/// the key only ever needs to exist on disk for as long as the `ssh`/`scp`
/// invocations using it are running.
pub(crate) struct TempKeyFile {
    path: PathBuf,
}

impl TempKeyFile {
    pub(crate) async fn write(private_key_openssh: &str) -> anyhow::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("nullnet-lab-deploy-key-{}", uuid::Uuid::new_v4()));
        tokio::fs::write(&path, private_key_openssh).await?;
        // ssh refuses to use a key file whose permissions are too open.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).await?;
        }
        Ok(Self { path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempKeyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// These are freshly cloned VMs Phase 5 just booted — there's no known host
/// key to trust yet, so host key checking is off by design (same trust
/// model as injecting our own generated key via cloud-init in the first
/// place: the node is only ever reachable because we just created it).
const SSH_OPTS: &[&str] = &[
    "-o",
    "StrictHostKeyChecking=no",
    "-o",
    "UserKnownHostsFile=/dev/null",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveInterval=10",
    "-o",
    "ServerAliveCountMax=3",
];

pub(crate) fn command(ip: &str, key_path: &Path, command: &str) -> Command {
    let mut ssh = Command::new("ssh");
    ssh.kill_on_drop(true)
        .args(SSH_OPTS)
        .arg("-i")
        .arg(key_path)
        .arg(format!("root@{ip}"))
        .arg(command);
    ssh
}

/// Runs `command` on `ip` as root over SSH (cloud-init pins `ciuser=root`
/// on every node, see `backend::proxmox::node::configure_clone`), returning
/// stdout.
pub(crate) async fn exec(ip: &str, key_path: &Path, command: &str) -> anyhow::Result<String> {
    let output = self::command(ip, key_path, command).output().await?;
    if !output.status.success() {
        anyhow::bail!(
            "ssh to {ip} ({command:?}) failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Copies a local file to `remote_path` on `ip` as root over SCP.
pub(crate) async fn upload(
    ip: &str,
    key_path: &Path,
    local: &Path,
    remote_path: &str,
) -> anyhow::Result<()> {
    let output = Command::new("scp")
        .args(SSH_OPTS)
        .arg("-i")
        .arg(key_path)
        .arg(local)
        .arg(format!("root@{ip}:{remote_path}"))
        .output()
        .await?;
    if !output.status.success() {
        anyhow::bail!(
            "scp {} to {ip}:{remote_path} failed: {}",
            local.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Writes `content` to `remote_path` on `ip` directly, without a local temp
/// file — for rendered text (`.env` files) that only ever exists in memory.
/// Piped through `ssh ... 'cat > path'` rather than a temp file + `upload`,
/// since there's nothing on disk to clean up either way.
pub(crate) async fn write_remote_file(
    ip: &str,
    key_path: &Path,
    remote_path: &str,
    content: &str,
) -> anyhow::Result<()> {
    let mut child = Command::new("ssh")
        .args(SSH_OPTS)
        .arg("-i")
        .arg(key_path)
        .arg(format!("root@{ip}"))
        .arg(format!("cat > {remote_path}"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(content.as_bytes())
        .await?;
    // `stdin` above is a temporary dropped at the end of that statement,
    // which closes the pipe — the remote `cat` needs that EOF to finish.
    let output = child.wait_with_output().await?;
    if !output.status.success() {
        anyhow::bail!(
            "writing {remote_path} on {ip} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}
