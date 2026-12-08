//! Command lane selection shared by the tool gate and the engine.
use kanto_contracts::runs::access::AccessScope;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Linux,
    MacOs,
    Windows,
    Other,
}

impl Platform {
    pub(crate) const CURRENT: Self = if cfg!(target_os = "linux") {
        Self::Linux
    } else if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(windows) {
        Self::Windows
    } else {
        Self::Other
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommandLane {
    Host,
    Bubblewrap,
    Seatbelt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SandboxUnavailable(Platform);

impl std::fmt::Display for SandboxUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            Platform::Windows => "Commands need Auto-review or Full access on Windows for now.",
            _ => "Commands need Auto-review or Full access on this machine.",
        })
    }
}

impl std::error::Error for SandboxUnavailable {}

/// Choose the default sandbox for restricted commands. Explicit bot engines
/// are selected separately on Linux.
pub(crate) fn select(
    platform: Platform,
    access: Option<AccessScope>,
    explicit_bot_engine: bool,
) -> Result<CommandLane, SandboxUnavailable> {
    if !matches!(
        access,
        Some(AccessScope::ReadOnly | AccessScope::WorkspaceWrite)
    ) {
        return Ok(CommandLane::Host);
    }
    match platform {
        Platform::Linux if !explicit_bot_engine => Ok(CommandLane::Bubblewrap),
        Platform::Linux => Ok(CommandLane::Host),
        Platform::MacOs => Ok(CommandLane::Seatbelt),
        _ => Err(SandboxUnavailable(platform)),
    }
}
