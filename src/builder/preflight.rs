use std::process::Command;

/// Checks every external prerequisite a complete nullnet build needs.
/// Returns a human-readable list of what's missing — empty means go ahead.
pub(crate) fn check() -> Vec<String> {
    let mut missing = Vec::new();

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
