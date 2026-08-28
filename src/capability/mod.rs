// `build_locked` has no caller yet — Phase 4's UI is meant to surface it,
// per the plan. Re-check before removing this once that lands.
#![allow(dead_code)]

pub(crate) mod hardware;
pub(crate) mod software;

/// Result of the full startup capability check: a hard hardware gate
/// (refuses to start at all below it) and a soft software-prerequisite gate
/// (locks build capability, but Nullnet-Lab still runs). See README.md's
/// "Machine capability gate" section.
pub(crate) struct Report {
    pub(crate) hardware: hardware::Report,
    pub(crate) missing_software: Vec<String>,
}

impl Report {
    pub(crate) fn hardware_ok(&self) -> bool {
        self.hardware.ok
    }

    pub(crate) fn build_locked(&self) -> bool {
        !self.missing_software.is_empty()
    }

    pub(crate) fn print(&self) {
        let s = &self.hardware.stats;
        println!(
            "capability check: {:.1} GB RAM, {:.1} GB free disk, {} CPU core(s)",
            s.total_ram_gb, s.free_disk_gb, s.cpu_cores
        );

        if self.hardware.ok {
            println!("hardware gate: ok");
        } else {
            println!("hardware gate: FAILED — this machine is too small to run Nullnet-Lab:");
            for reason in &self.hardware.reasons {
                println!("  - {reason}");
            }
        }

        if self.missing_software.is_empty() {
            println!("software gate: ok (build capability unlocked)");
        } else {
            println!("software gate: build capability LOCKED — missing:");
            for item in &self.missing_software {
                println!("  - {item}");
            }
        }
    }
}

/// Runs both gates. Cheap enough to call again on demand (e.g. from a
/// future UI refresh) rather than only once at startup — installing a
/// missing prerequisite shouldn't require restarting Nullnet-Lab to notice.
pub(crate) fn check() -> Report {
    Report {
        hardware: hardware::check(),
        missing_software: software::check(),
    }
}
