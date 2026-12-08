//! One Rust grid/input implementation shared by the Terminal tab and editor
//! bottom slot. Parent retains one TerminalStore and mounts one active surface.
mod input;
mod state;
mod transport;
mod view;
pub(crate) use state::{terminal_scope, TerminalScope, TerminalStore};
pub(crate) use view::TerminalPane;
