//! The scoped MCP tool route used by provider sessions: a per-run bearer
//! capability, the route's tool catalog and its authority checks.
//! `http::Registry::authorize_mcp` checks requests; run status belongs to `runs`.

/// The route's per-run registry and MCP server.
pub mod http;
pub(crate) mod plugin;

use anyhow::{ensure, Result};
use serde_json::Value;

pub(crate) fn id(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control),
        "Session identity is missing or invalid."
    );
    Ok(())
}

pub(crate) fn rpc_id(value: &Value) -> Result<()> {
    ensure!(
        value.as_u64().is_some() || value.as_str().is_some_and(|s| id(s).is_ok()),
        "Request identity is invalid."
    );
    Ok(())
}
