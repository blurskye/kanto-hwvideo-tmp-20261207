//! Owns agent-run preparation, the native agent loop, workers, cancellation and saved run events.
//! `admission::admit_agent_chat` prepares a run, `coordinator::run` executes it,
//! and `service::inspect` reads its recorded state.
//! It does not decode HTTP requests or implement provider wire protocols; the
//! API handles requests and `providers` handles model communication.

pub mod admission;
pub mod bot_asks;
pub mod cancellation;
pub mod children;
pub mod compaction;
pub mod context;
pub mod coordinator;
pub mod events;
pub mod execution;
pub(crate) mod failure;
pub mod history;
pub mod lifecycle;
pub mod observation;
pub(crate) mod project_agent;
mod prompt_reminders;
pub mod questions;
pub mod root_reports;
pub mod service;
pub mod tail;
pub mod usage;
pub mod workers;

#[cfg(test)]
mod events_tests;
#[cfg(test)]
mod regression_tests;
