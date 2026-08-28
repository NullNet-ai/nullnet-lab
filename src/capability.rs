//! Machine hardware capability check. Deliberately has no knowledge of the
//! `builder` module: `check` takes whatever [`Minimums`] the caller
//! (main.rs, informed by whichever `Builder` is configured, or
//! [`BASELINE`] if none is yet) decides apply. There used to be a sibling
//! "software" capability check here (git/cargo/protoc/nightly/bpf-linker/
//! node+npm) — that moved to `builder::local::preflight`, since every item
//! on that list was specific to building nullnet *locally*, never a
//! Nullnet-Lab-wide concern the way "does this machine have enough RAM to
//! run at all" is.

use std::path::Path;

use sysinfo::{Disks, System};

/// The resource floor a specific `Builder` needs to actually operate — a
/// local builder needs to be able to compile nullnet itself; a remote
/// builder just needs this process to run. Each `Builder` impl supplies its
/// own via `Builder::hardware_minimums`.
pub(crate) struct Minimums {
    pub(crate) ram_gb: f64,
    pub(crate) disk_gb: f64,
    pub(crate) cpu_cores: usize,
}

/// Enough to run Nullnet-Lab's own small server — used before the operator
/// has chosen a builder yet, so first-run doesn't get held to a local
/// build's much higher requirements before it's even known that's wanted.
pub(crate) const BASELINE: Minimums = Minimums {
    ram_gb: 1.0,
    disk_gb: 2.0,
    cpu_cores: 1,
};

pub(crate) struct Stats {
    pub(crate) total_ram_gb: f64,
    pub(crate) free_disk_gb: f64,
    pub(crate) cpu_cores: usize,
}

pub(crate) struct Report {
    pub(crate) stats: Stats,
    pub(crate) ok: bool,
    pub(crate) reasons: Vec<String>,
}

/// The hard gate: below `minimums`, Nullnet-Lab refuses to start at all
/// (unlike the software gate, there's nothing to "just go install").
pub(crate) fn check(minimums: &Minimums) -> Report {
    let stats = collect(Path::new("."));
    let (ok, reasons) = evaluate(&stats, minimums);
    Report { stats, ok, reasons }
}

fn collect(disk_path: &Path) -> Stats {
    let mut sys = System::new();
    sys.refresh_memory();

    let total_ram_gb = bytes_to_gb(sys.total_memory());
    let cpu_cores = std::thread::available_parallelism()
        .map(std::num::NonZero::get)
        .unwrap_or(1);
    let free_disk_gb = bytes_to_gb(free_space_for(disk_path));

    Stats {
        total_ram_gb,
        free_disk_gb,
        cpu_cores,
    }
}

/// Free space on whichever mounted disk actually contains `path` — not just
/// the disk with the most free space, which could be unrelated to where the
/// workspace/artifacts actually get written.
fn free_space_for(path: &Path) -> u64 {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let disks = Disks::new_with_refreshed_list();
    disks
        .iter()
        .filter(|d| target.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(sysinfo::Disk::available_space)
        .unwrap_or(0)
}

fn bytes_to_gb(bytes: u64) -> f64 {
    bytes as f64 / 1024.0 / 1024.0 / 1024.0
}

fn evaluate(stats: &Stats, minimums: &Minimums) -> (bool, Vec<String>) {
    let mut reasons = Vec::new();

    if stats.total_ram_gb < minimums.ram_gb {
        reasons.push(format!(
            "only {:.1} GB RAM (need at least {:.0} GB)",
            stats.total_ram_gb, minimums.ram_gb
        ));
    }
    if stats.free_disk_gb < minimums.disk_gb {
        reasons.push(format!(
            "only {:.1} GB free disk space (need at least {:.0} GB)",
            stats.free_disk_gb, minimums.disk_gb
        ));
    }
    if stats.cpu_cores < minimums.cpu_cores {
        reasons.push(format!(
            "only {} CPU core(s) (need at least {})",
            stats.cpu_cores, minimums.cpu_cores
        ));
    }

    (reasons.is_empty(), reasons)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_MINIMUMS: Minimums = Minimums {
        ram_gb: 6.0,
        disk_gb: 20.0,
        cpu_cores: 2,
    };

    #[test]
    fn evaluate_passes_above_thresholds() {
        let stats = Stats {
            total_ram_gb: 16.0,
            free_disk_gb: 50.0,
            cpu_cores: 4,
        };
        let (ok, reasons) = evaluate(&stats, &TEST_MINIMUMS);
        assert!(ok);
        assert!(reasons.is_empty());
    }

    #[test]
    fn evaluate_flags_each_dimension_independently() {
        let stats = Stats {
            total_ram_gb: 2.0,
            free_disk_gb: 5.0,
            cpu_cores: 1,
        };
        let (ok, reasons) = evaluate(&stats, &TEST_MINIMUMS);
        assert!(!ok);
        assert_eq!(reasons.len(), 3);
    }

    #[test]
    fn evaluate_flags_only_the_failing_dimension() {
        let stats = Stats {
            total_ram_gb: 16.0,
            free_disk_gb: 1.0,
            cpu_cores: 4,
        };
        let (ok, reasons) = evaluate(&stats, &TEST_MINIMUMS);
        assert!(!ok);
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("disk"));
    }
}
