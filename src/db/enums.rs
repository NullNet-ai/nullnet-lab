use std::str::FromStr;

/// Declares a small Rust enum stored as `TEXT` in SQLite, with `as_str`/
/// `FromStr` conversions — every bounded status/role column in this schema
/// uses one of these rather than a raw `String` at the call site.
macro_rules! text_enum {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum $name {
            $($variant),+
        }

        impl $name {
            pub(crate) fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl FromStr for $name {
            type Err = anyhow::Error;

            fn from_str(s: &str) -> anyhow::Result<Self> {
                match s {
                    $($text => Ok(Self::$variant),)+
                    other => anyhow::bail!("unknown {} value: {other}", stringify!($name)),
                }
            }
        }
    };
}

// Preparing: row created, clone/boot in progress — not usable yet.
// Idle: up and healthy, no Topology assigned.
// Occupied: up and healthy, assigned to a Topology. Always derive this via
//   `active_status_for` rather than constructing it directly — it must
//   agree with whether `topology_id` is actually set, or the two can drift
//   out of sync.
// Offline: powered off (via an explicit stop, or a failed provisioning
//   run leaving the VM off).
// Error: a provisioning or power step failed — see the row's `error_message`.
text_enum!(NodeStatus {
    Preparing => "preparing",
    Idle => "idle",
    Occupied => "occupied",
    Offline => "offline",
    Error => "error",
});

/// The right status for a node that just came up (finished provisioning,
/// or was started/restarted) — `Occupied` if `topology_id` is set, `Idle`
/// otherwise. Centralizes this so "is this node occupied" always agrees
/// with `topology_id` instead of being a second, independently-set flag that
/// could drift out of sync with it.
pub(crate) fn active_status_for(topology_id: Option<&str>) -> NodeStatus {
    if topology_id.is_some() {
        NodeStatus::Occupied
    } else {
        NodeStatus::Idle
    }
}

text_enum!(BuildStatus {
    Pending => "pending",
    Building => "building",
    Success => "success",
    Failed => "failed",
});

// One row per build step (clone, checkout, each cargo command, package…),
// replacing the old flat `builds.log` blob. `LocalBuilder::build` (see
// `builder::local::create_pending_steps`) pre-creates every step of a
// build's full pipeline as `Pending` up front, before any of them
// actually run, so the Builds UI can show the whole pipeline (like a
// GitHub Actions job does) instead of only steps already under way. A
// step's `started_at`/`finished_at` are only ever set once it actually
// transitions past `Pending` — see `db::models::BuildStep`.
text_enum!(BuildStepStatus {
    Pending => "pending",
    Running => "running",
    Success => "success",
    Failed => "failed",
});

text_enum!(GoldenTemplateStatus {
    Pending => "pending",
    Provisioning => "provisioning",
    Ready => "ready",
    Failed => "failed",
});

// `topologies.deploy_status` itself is nullable — `None` means "never
// deployed", a state this enum doesn't need a variant for, unlike
// Node/GoldenTemplate rows which only ever exist once their own job is
// already running.
text_enum!(DeployStatus {
    Deploying => "deploying",
    Success => "success",
    Failed => "failed",
});

// Pending: created, never applied. Applying: an apply/update job is
// currently running for this stack. Running: the last apply/update
// succeeded. Failed: the last apply/update failed (see the row's
// `error_message`). Like `Node`/`GoldenTemplate`, a stack row only ever
// exists once created, so there's no "never applied at all" `None` state to
// carve out the way `DeployStatus` needs on `Topology`.
text_enum!(StackStatus {
    Pending => "pending",
    Applying => "applying",
    Running => "running",
    Failed => "failed",
});
