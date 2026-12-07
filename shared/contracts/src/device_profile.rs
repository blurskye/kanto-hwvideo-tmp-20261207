//! Profile for one browser installation, separate from transport pairing.
use serde::{Deserialize, Serialize};

/// A random 128-bit identifier held in browser storage. It is not sign-in
/// authority; the server always scopes it to the verified account.
pub fn valid_browser_device_key(key: &str) -> bool {
    key.len() == 32
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct BrowserDeviceProfile {
    /// Zero means this browser has no saved profile yet.
    pub revision: i64,
    pub name: String,
    /// Validated saved-avatar data URL, or no picture.
    pub picture: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SaveBrowserDeviceProfile {
    pub device_key: String,
    pub expected_revision: i64,
    pub name: String,
    pub picture: Option<String>,
}
