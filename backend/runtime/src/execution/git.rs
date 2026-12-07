//! Local Git repository discovery and Linux workbench.
mod repository;
#[cfg(target_os = "linux")]
pub mod workbench;

pub(crate) use repository::linked_checkout;
