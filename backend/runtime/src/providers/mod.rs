//! Owns provider adapters, model discovery, account routing, usage and inference or media requests.
//! `accounts::observation`, `inference::client::send_chat` and
//! `operations::media::MediaEffects` are main entry points for models and requests.
//! It does not run the agent's tool loop; `runs` owns execution. `harness_mcp`
//! owns the scoped MCP tool route used by Claude Agent SDK provider sessions.

// Shared surface for adapter modules: contracts data plus the runtime-owned
// protocol, adapter and data modules.
pub use crate::providers::adapter::*;
pub use crate::providers::protocols::*;
pub use kanto_contracts::providers::catalog::*;
pub use kanto_contracts::providers::metadata::*;
pub use kanto_contracts::providers::operations::*;
pub use kanto_contracts::providers::wire::*;
pub use kanto_contracts::providers::{SpeedVariant, ThinkingVariant};

pub mod accounts;
pub mod adapter;
pub mod adapters;
pub mod api_key;
pub mod catalog;
pub mod configured;
pub mod data;
pub mod discovery;
pub mod inference;
pub mod multipart;
mod oauth_callback;
pub mod operations;
pub mod payg;
pub mod pools;
pub mod protocols;
pub mod quota;
pub mod resets;
mod response_budget;
pub mod session;
pub mod usage_reporting;

pub mod tool_sources;
pub mod wire;

// Catalogs often omit limits; bound local compaction/accounting without inventing wire limits.
pub(crate) const DEFAULT_CONTEXT_WINDOW: u64 = 128_000;
