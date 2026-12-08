//! Persistence for `agent_runs`, `agent_run_events` and `chat_context_usage`.
//! The run domain decides lifecycle meaning and orchestration; these functions
//! perform the concrete bindings, conditional writes and row decoding.

pub mod admission;
pub mod cancellation;
pub mod chat_admission;
pub mod children;
pub(crate) mod connector_admission;
pub(crate) mod submissions;
#[cfg(any(test, feature = "test-support"))]
pub use submissions::fixture;
pub(crate) mod bot_asks;
pub mod context_usage;
pub(crate) mod engine_mcp;
pub(crate) mod engine_observation;
pub mod events;
pub mod history;
pub mod inspection;
pub mod lifecycle;
pub(crate) mod observation;
pub(crate) mod original_authority;
pub(crate) mod project_chats;
pub(crate) mod provider_sessions;
pub(crate) mod questions;
pub mod reasoning;
pub(crate) mod resume;
pub(crate) mod retry;
pub(crate) mod root_reports;
pub mod workers;

#[cfg(test)]
mod tests;

pub use admission::{agent_run_execution, load_agent_run, rebind_queued_run};
pub use cancellation::descendant_agent_runs;
pub(crate) use cancellation::request_agent_run_cancellation_in;
pub use context_usage::{load_chat_context_usage, persist_context_usage};
#[cfg(any(test, feature = "test-support"))]
pub use events::agent_events_after;
pub use events::{append_agent_event, count_completed_turns};
pub use inspection::inspect_agent_run;
#[cfg(test)]
pub use lifecycle::finish_agent_run;
pub use lifecycle::{agent_run_status, update_agent_run_phase, update_agent_run_status};
pub use workers::{latest_root_run, worker_rows, WorkerRow};
