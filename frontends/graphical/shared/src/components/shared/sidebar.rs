use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;

use crate::features::conversations::state::SidebarChat;

mod account;
pub(crate) mod organize;
mod reorder;
mod style;
#[cfg(test)]
pub(crate) use account::tests::{OpenMachineDialog, CAN_RENDER_MACHINE_DIALOG};
pub(crate) use account::{provide as provide_account, AccountHost, MachineRow};
pub(crate) use style::ShellParityStyle;
pub(crate) mod browse;
pub(crate) mod project_tree;
pub(crate) mod rise;
pub(crate) mod tabs;
use organize::ChatRow;
pub(crate) use organize::{row_time, DropArea, OrganizationStatus, RowMark, WideRows};
pub(crate) mod unread;
/// The row marks (spinner, needs-you dot, failed, usage limit) and the unread pill.
pub(crate) const MARKS_STYLE: &str = include_str!("sidebar/marks.css");
pub(crate) use reorder::{DragScroll, ReorderList};
