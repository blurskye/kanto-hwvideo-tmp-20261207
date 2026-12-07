#[path = "mobile/agents/main.rs"]
mod agents;
#[path = "mobile/attachments/main.rs"]
mod attachments;
#[path = "mobile/composer/main.rs"]
pub(crate) mod composer;
#[path = "mobile/settings/main.rs"]
pub(crate) mod settings;
#[path = "mobile/sheet.rs"]
pub(crate) mod sheet;
#[path = "mobile/shell/main.rs"]
pub(crate) mod shell;
#[path = "mobile/sidebar/main.rs"]
mod sidebar;
#[path = "mobile/top_bar/main.rs"]
mod top_bar;

pub(crate) use agents::MobileAgentDrawer;
// Narrow Web/Desktop composers reuse the same nested pages, not another service.
pub(crate) use composer::{page_height, ComposerDrawer, DrawerPage, PhoneAccess};

fn focus_mobile_surface(id: &'static str) {
    crate::primitives::focus::request(id);
}
