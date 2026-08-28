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

    Ok(dest)
}

/// `true` once every expected binary already exists in `dir` — a complete
/// cached artifact that doesn't need rebuilding.
pub(crate) fn is_complete(dir: &Path) -> bool {
    BINARIES.iter().all(|name| dir.join(name).is_file())
}
