use std::path::Path;

use sysinfo::{Disks, System};

// Initial estimates — revisit as we get more real build resource-usage
// data. nullnet's own workspace `Cargo.toml` sets `lto = true` on the
// release profile, which makes linking a full nullnet-server/nullnet-proxy/
// nullnet-client build (diesel, aws-sdk-route53, pingora, rustls, ...)
// especially memory- and disk-hungry. RAM floor is set from an actual data
// point, not a guess: Phase 2's real end-to-end build (`nullnet-server` +
// `nullnet-proxy`, release, LTO on) completed successfully on a 7.4 GB
// machine, so 8 GB would have rejected a machine already proven capable.
const MIN_RAM_GB: f64 = 6.0;
const MIN_DISK_GB: f64 = 20.0;
const MIN_CPU_CORES: usize = 2;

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

/// The hard gate: below these thresholds, Nullnet-Lab refuses to start at
/// all (unlike the software gate, there's nothing to "just go install").
pub(crate) fn check() -> Report {
    let stats = collect(Path::new("."));
    let (ok, reasons) = evaluate(&stats);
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

fn evaluate(stats: &Stats) -> (bool, Vec<String>) {
    let mut reasons = Vec::new();

    if stats.total_ram_gb < MIN_RAM_GB {
        reasons.push(format!(
            "only {:.1} GB RAM (need at least {MIN_RAM_GB:.0} GB — nullnet's release builds use LTO and are memory-hungry)",
            stats.total_ram_gb
        ));
    }
    if stats.free_disk_gb < MIN_DISK_GB {
        reasons.push(format!(
            "only {:.1} GB free disk space (need at least {MIN_DISK_GB:.0} GB for the workspace checkout + build artifacts)",
            stats.free_disk_gb
        ));
    }
    if stats.cpu_cores < MIN_CPU_CORES {
        reasons.push(format!(
            "only {} CPU core(s) (need at least {MIN_CPU_CORES})",
            stats.cpu_cores
        ));
    }

    (reasons.is_empty(), reasons)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluate_passes_above_thresholds() {
        let stats = Stats {
            total_ram_gb: 16.0,
            free_disk_gb: 50.0,
            cpu_cores: 4,
        };
        let (ok, reasons) = evaluate(&stats);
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
        let (ok, reasons) = evaluate(&stats);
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
        let (ok, reasons) = evaluate(&stats);
        assert!(!ok);
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("disk"));
    }
}
