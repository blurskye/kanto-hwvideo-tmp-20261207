//! Owns MCP server connections, language-server configuration and bot messaging connectors.
//! `mcp::settings::McpSettings`, `mcp::streamable_http::Session`,
//! `lsp::register_server` and `communication::ConnectorRuntime` are the main entry points.
//! It does not implement model protocols or the agent loop; `providers` and `runs`
//! own those jobs.

pub mod communication;
pub mod lsp;
pub mod mcp;
