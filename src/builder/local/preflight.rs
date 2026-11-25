//! `LocalBuilder`'s software prerequisites — specific to building nullnet
//! on *this* machine, not a Nullnet-Lab-wide concern, which is why it lives
//! here rather than in the top-level `capability` module (a remote builder
//! would have an entirely different, and likely much shorter, list).

use std::process::Command;

/// Checks every external prerequisite a complete local nullnet build needs.
/// Returns a human-readable list of what's missing — empty means go ahead.
/// This *is* `LocalBuilder::preflight`; unlike the hardware gate, every item
/// here is something the operator can go install, and nothing here blocks
/// Nullnet-Lab itself from starting.
pub(crate) fn check() -> Vec<String> {
    let mut missing = Vec::new();

    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        missing.push("an x86_64 Linux builder to produce binaries for the amd64 lab nodes".into());
    }
    if !on_path("tar") {
        missing.push("tar (needed to package client runtime files)".into());
    }
    if !on_path("git") {
        missing.push("git (needed to fetch nullnet)".to_string());
    }
    if !on_path("cargo") {
        missing
            .push("cargo (needed to build nullnet at all) — install Rust via rustup".to_string());
    }
    if !on_path("protoc") {
        missing.push(
            "protoc (needed by nullnet-grpc-lib's build.rs) — see nullnet/SETUP.md's protoc install step"
                .to_string(),
        );
    }
    if !on_path("node") || !on_path("npm") {
        missing.push("node/npm (needed to build nullnet-server's embedded UI)".to_string());
    }
    if !nightly_with_rust_src() {
        missing.push(
            "a `nightly` rustup toolchain with `rust-src` (needed by ebpf/) — `rustup toolchain install nightly --component rust-src`"
                .to_string(),
        );
    }
    if !on_path("bpf-linker") {
        missing.push(
            "bpf-linker (needed to link the eBPF program) — `cargo install cargo-binstall && cargo binstall -y bpf-linker`"
                .to_string(),
        );
    }

    missing
}

fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file()))
}

fn nightly_with_rust_src() -> bool {
    let has_nightly = Command::new("rustup")
        .args(["toolchain", "list"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|line| line.trim_start().starts_with("nightly"))
        })
        .unwrap_or(false);

    has_nightly
        && Command::new("rustup")
            .args(["component", "list", "--toolchain", "nightly"])
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|line| line.starts_with("rust-src") && line.contains("(installed)"))
            })
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_path_finds_a_real_binary() {
        // `sh` is a safe bet on any Unix box this runs on.
        assert!(on_path("sh"));
    }

    #[test]
    fn on_path_rejects_nonsense() {
        assert!(!on_path("nullnet-lab-definitely-not-a-real-binary-xyz"));
    }
}
