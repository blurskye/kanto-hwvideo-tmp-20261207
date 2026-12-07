//! Background refreshes do not interrupt the shell.
use dioxus::prelude::*;

#[derive(Clone, Copy)]
pub(crate) struct RefreshStatus {
    pub error: Signal<Option<String>>,
    pub retry: Option<Callback<()>>,
}
