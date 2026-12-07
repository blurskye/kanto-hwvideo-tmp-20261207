//! Presentation inputs for the one retained composer, not another draft store.
use crate::components::mobile::DrawerPage;
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct PhoneComposer {
    pub height: Signal<f64>,
    pub open: Signal<bool>,
    pub page: Signal<DrawerPage>,
}
