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

text_enum!(NodeRole {
    Server => "server",
    Proxy => "proxy",
    Client => "client",
});

text_enum!(NodeStatus {
    Pending => "pending",
    Provisioning => "provisioning",
    Running => "running",
    Stopped => "stopped",
    Error => "error",
    Destroyed => "destroyed",
});

text_enum!(BuildStatus {
    Pending => "pending",
    Building => "building",
    Success => "success",
    Failed => "failed",
});

text_enum!(GoldenTemplateStatus {
    Pending => "pending",
    Provisioning => "provisioning",
    Ready => "ready",
    Failed => "failed",
});
