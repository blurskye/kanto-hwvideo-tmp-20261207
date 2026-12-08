//! Dust-style primitives for the next screen layout passes.
mod card;
mod controls;
mod footer;
mod pane;
mod row;
mod settings_rows;
mod text;

pub(super) use card::{trailing_line, Card};
pub(super) use controls::{chip, dropdown_value, segmented, toggle};
pub(super) use footer::{hint_footer, status_line};
pub(super) use pane::{pane, section_head, titled_pane, toast};
pub(super) use row::{list_row, setting_row};
pub(super) use settings_rows::SettingsRows;
pub(super) use text::{field_view, fit_text};

#[cfg(test)]
mod tests;

mod overlay;
pub(super) use overlay::{confirmation, picker, picker_budget, toast_stack};
