#[path = "desktop/chat/main.rs"]
pub(crate) mod chat;
#[path = "desktop/composer/main.rs"]
pub(crate) mod composer;
pub(crate) mod navigation;
#[path = "desktop/settings/main.rs"]
pub(crate) mod settings;
mod shell;
#[path = "desktop/sidebar/main.rs"]
pub(crate) mod sidebar;
#[path = "desktop/top_bar/main.rs"]
pub(crate) mod top_bar;

/// Shared rail geometry for desktop navigation and popup room calculations.
pub(crate) const SIDEBAR_WIDTH: f64 = 320.0;

pub(crate) use shell::DesktopShell;
