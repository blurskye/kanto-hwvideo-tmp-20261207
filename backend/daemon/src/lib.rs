//! Daemon composition root: installed lifecycle, canonical resources and
//! optional server presentation.
//!
//! API owns authenticated routes and request-scoped resources; this owner
//! creates the executor, canonical store and background dispatcher exactly once
//! and supplies them to ingress. No frontend or API module opens storage.

/// Canonical store, dispatcher and Iroh/ticket startup for managed hosting.
pub mod installation;
pub mod lifecycle;
mod model_serving;
pub mod presentation;

pub use lifecycle::{launch, launch_ssr, run};
