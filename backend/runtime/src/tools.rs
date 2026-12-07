//! Owns tool definitions, declared-tool checks, dispatch and tool-result formatting.
//! `registry::definitions` builds the available tools, and `orchestrator::execute`
//! checks and routes each call to its owner. `invocation` runs the steps that native
//! and MCP calls share once a call is accepted.
//! It does not supervise subprocesses or decide saved access settings;
//! `execution` and `policy` own those jobs.

pub(crate) mod ask_user;
pub mod codemode;
pub mod dispatch;
pub mod exported;
pub mod generate_media;
pub(crate) mod installed;
pub(crate) mod invocation;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod jobs;
pub(crate) mod namespaces;
pub mod orchestrator;
pub mod presentation;
pub mod project;
pub mod registry;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod reviewer;
pub(crate) mod schedule_outcome;
pub(crate) mod search;
pub(crate) mod show;
pub mod web_fetch;
pub mod web_search;
