//! Browser viewer and controller for one workspace Browser tab. The runtime owns the
//! browser, its grants and input leases. This feature shows accepted views and the
//! picture, keeps the browser's audio playing while hidden, and sends typed
//! requests. A signed-in desktop app starts the default profile ahead of use.
mod adblock;
mod files;
mod input;
mod operations;
mod settings;
mod state;
mod view;
mod viewer;
mod warm;

pub(crate) use settings::{DesktopBrowserSettings, PhoneBrowserSettings};
pub(crate) use view::{external_page_url, provide_recent, BrowserPane};
pub(crate) use warm::WarmBrowser;
