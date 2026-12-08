//! How far an MCP server's tools have been checked, as the settings name it.

use kanto_contracts::mcp_settings::DiscoveryState;

/// The words for a server's discovery state.
pub fn discovery_label(state: DiscoveryState) -> &'static str {
    match state {
        DiscoveryState::Never => "Not checked",
        DiscoveryState::Pending => "Checking",
        DiscoveryState::Confirmed => "Confirmed",
        DiscoveryState::Unknown => "Unknown",
    }
}
