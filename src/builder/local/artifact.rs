use std::path::{Path, PathBuf};

const BINARIES: [&str; 3] = ["nullnet-client", "nullnet-server", "nullnet-proxy"];

/// Copies the three release binaries and their systemd unit files out of
/// `workspace/target/release` into `artifacts_dir/<cache_key>/`, returning
/// that directory — "the resulting binaries + resources" for one build.
pub(crate) fn package(
    workspace: &Path,
    artifacts_dir: &Path,
    cache_key: &str,
) -> anyhow::Result<PathBuf> {
    let dest = artifacts_dir.join(cache_key);
    std::fs::create_dir_all(&dest)?;

    for name in BINARIES {
        std::fs::copy(workspace.join("target/release").join(name), dest.join(name))?;
    }
    for name in BINARIES {
        let unit = format!("{name}.service");
        std::fs::copy(
            workspace.join("members").join(name).join(&unit),
            dest.join(&unit),
        )?;
    }

    // Older refs use shell helpers. Ship the runtime files from the selected revision.
    let client = workspace.join("members/nullnet-client");
    let mut tar = std::process::Command::new("tar");
    let archive = dest.join("client-runtime.tar");
    tar.arg("-cf")
        .arg(archive.with_extension("tmp"))
        .arg("-C")
        .arg(&client);
    for name in [
        "vxlan_scripts",
        "nullnet-networkmanager.conf",
        "nullnet-udev.rules",
        "unique-host.sh",
    ] {
        if client.join(name).exists() {
            tar.arg(name);
        }
    }
    // --files-from also permits an empty archive for revisions without helpers.
    anyhow::ensure!(
        tar.args(["--files-from", "/dev/null"]).status()?.success(),
        "could not package client runtime files"
    );
    std::fs::rename(archive.with_extension("tmp"), archive)?;
    Ok(dest)
}

/// Check the complete deployment bundle before reusing it or contacting nodes.
pub(crate) fn is_complete(dir: &Path) -> bool {
    dir.join("client-runtime.tar").is_file()
        && BINARIES
            .iter()
            .all(|name| dir.join(name).is_file() && dir.join(format!("{name}.service")).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_pairs_client_files_with_the_selected_revision() {
        let root =
            std::env::temp_dir().join(format!("nullnet-lab-artifact-{}", uuid::Uuid::new_v4()));
        let release = root.join("target/release");
        std::fs::create_dir_all(&release).unwrap();
        for name in BINARIES {
            let member = root.join("members").join(name);
            std::fs::create_dir_all(&member).unwrap();
            std::fs::write(release.join(name), name).unwrap();
            std::fs::write(member.join(format!("{name}.service")), "unit").unwrap();
        }
        let client = root.join("members/nullnet-client");
        for file in ["nullnet-networkmanager.conf", "nullnet-udev.rules", ".env"] {
            std::fs::write(client.join(file), file).unwrap();
        }
        let bundle = package(&root, &root.join("artifacts"), "current").unwrap();
        let listing = std::process::Command::new("tar")
            .arg("-tf")
            .arg(bundle.join("client-runtime.tar"))
            .output()
            .unwrap();
        assert!(listing.status.success());
        assert_eq!(
            String::from_utf8(listing.stdout).unwrap(),
            "nullnet-networkmanager.conf\nnullnet-udev.rules\n"
        );
        assert!(is_complete(&bundle));
        std::fs::remove_file(bundle.join("nullnet-client.service")).unwrap();
        assert!(!is_complete(&bundle));
        std::fs::remove_dir_all(root).unwrap();
    }
}
