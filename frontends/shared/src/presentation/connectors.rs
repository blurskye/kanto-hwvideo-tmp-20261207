//! How a bot connector's status reads on a phone-sized settings list.

use kanto_contracts::connectors::ConnectorStatus;

/// The words for a connector's status.
pub fn status_label(status: ConnectorStatus) -> &'static str {
    match status {
        ConnectorStatus::Saved => "Saved",
        ConnectorStatus::Starting => "Starting",
        ConnectorStatus::Connected => "Connected",
        ConnectorStatus::Paused => "Paused",
        ConnectorStatus::Disconnected => "Disconnected",
        ConnectorStatus::ReconnectRequired => "Reconnect required",
        ConnectorStatus::Retired => "Removed",
    }
}
