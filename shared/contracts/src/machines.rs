//! Safe machine/pairing projections. Device credentials are never part of these DTOs.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineConnectionInfo {
    pub endpoint_id: String,
    pub address: String,
    pub protocol_version: u16,
}

/// Lifetime in seconds of a one-time pairing offer issued by a machine.
pub const PAIRING_OFFER_LIFETIME_SECONDS: i64 = 900;

pub const SETUP_PAIRING_CODE_TTL_SECONDS: i64 = 600;
pub const SETUP_PAIRING_CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// A one-use setup code for the selected runtime, not a device credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPairingCode {
    pub code: String,
    pub expires_at: i64,
}

// An intentionally copyable, short-lived invitation, not a stored device credential.
// No Debug implementation: normal diagnostic formatting must not expose the ticket.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingOffer {
    pub ticket: String,
    pub expires_at: i64,
    pub endpoint_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    pub endpoint_id: String,
    pub enabled: bool,
    pub last_seen_at: i64,
    /// Unix seconds when it was paired.
    pub paired_at: i64,
}

/// A machine the app can show: the one serving it, then the ones it paired with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownMachine {
    /// The saved pairing; absent for the machine serving this app.
    pub id: Option<String>,
    pub name: String,
    /// "linux", "macos", "windows", … once it has been reached.
    pub os: Option<String>,
    pub online: bool,
    /// Unix seconds of the last time it answered; absent if it never has.
    pub last_seen_at: Option<i64>,
}

/// A device display name is metadata, never an account name or credential.
pub fn parse_device_name(input: &str) -> Option<&str> {
    let name = input.trim();
    (!name.is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control))
        .then_some(name)
}

/// Remote onboarding projections. Tickets stay opaque to the browser; parsing,
/// endpoint identity and credential storage stay in the Iroh-native backend.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IrohTicketInspection {
    pub server_name: String,
    pub endpoint_id: String,
    pub endpoint_fingerprint: String,
    pub purpose: String,
    pub expires_at: i64,
    pub owner_configured: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ClaimRemoteOwnerRequest {
    pub ticket: String,
    pub username: String,
    pub password: String,
    pub device_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteServerProfile {
    pub id: String,
    pub label: String,
    pub endpoint_id: String,
    pub endpoint_fingerprint: String,
    pub device_id: String,
    pub user_id: String,
    pub role: String,
}

/// A machine this client has paired with, as stored on the device.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedMachine {
    pub profile: RemoteServerProfile,
    pub is_default: bool,
}
