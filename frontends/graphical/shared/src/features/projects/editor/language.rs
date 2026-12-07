//! Revision-bound backend intelligence; never owns source, Undo, or disk save.
mod controller;
mod popups;
mod presentation;
mod problems;
mod state;
#[cfg(test)]
mod tests;
pub(super) use controller::{
    accept_completion, ask, cancel, clear_hover, close_popups, close_server_copy, move_completion,
    request_diagnostics, synchronize,
};
pub(super) use popups::{CompletionList, HoverPopup, Pointer};
pub(super) use presentation::{decorate, projected_window, StyledRun};
pub(super) use problems::ProblemsList;
pub(super) use state::LanguageState;
