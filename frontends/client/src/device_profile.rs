//! This-browser profile on the selected runtime.
use crate::connection::ClientError;
use kanto_contracts::device_profile::{BrowserDeviceProfile, SaveBrowserDeviceProfile};
use std::future::Future;

pub trait DeviceProfileConnection {
    fn read_browser_device_profile(
        &self,
        device_key: &str,
    ) -> impl Future<Output = Result<BrowserDeviceProfile, ClientError>>;

    fn save_browser_device_profile(
        &self,
        request: SaveBrowserDeviceProfile,
    ) -> impl Future<Output = Result<BrowserDeviceProfile, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> DeviceProfileConnection
    for crate::service::ServiceConnection<T>
{
    async fn read_browser_device_profile(
        &self,
        device_key: &str,
    ) -> Result<BrowserDeviceProfile, ClientError> {
        if !kanto_contracts::device_profile::valid_browser_device_key(device_key) {
            return Err(ClientError::InvalidRequest);
        }
        let view: BrowserDeviceProfile = self
            .json(
                "/api/app/device-profile/read",
                serde_json::json!({ "device_key": device_key }),
            )
            .await?;
        if view.revision < 0 || (view.revision == 0 && view != BrowserDeviceProfile::default()) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }

    async fn save_browser_device_profile(
        &self,
        request: SaveBrowserDeviceProfile,
    ) -> Result<BrowserDeviceProfile, ClientError> {
        let revision = request
            .expected_revision
            .checked_add(1)
            .filter(|value| *value > 0)
            .ok_or(ClientError::InvalidRequest)?;
        let view: BrowserDeviceProfile = self
            .json(
                "/api/app/device-profile/save",
                serde_json::json!({ "request": request }),
            )
            .await?;
        if view.revision != revision
            || view.name != request.name.trim()
            || view.picture != request.picture
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
}

/// Call after hydration. Shared by same-origin tabs and survives sign-out.
#[cfg(all(feature = "browser-client", target_arch = "wasm32"))]
pub fn browser_device_key() -> Result<String, ClientError> {
    use kanto_contracts::device_profile::valid_browser_device_key;
    use std::fmt::Write as _;

    const STORAGE_KEY: &str = "kanto.browser-device.v1";
    let unavailable = |_| ClientError::InvalidRequest;
    let window = web_sys::window().ok_or(ClientError::InvalidRequest)?;
    let storage = window
        .local_storage()
        .map_err(unavailable)?
        .ok_or(ClientError::InvalidRequest)?;
    if let Some(key) = storage
        .get_item(STORAGE_KEY)
        .map_err(unavailable)?
        .filter(|key| valid_browser_device_key(key))
    {
        return Ok(key);
    }
    let mut bytes = [0; 16];
    window
        .crypto()
        .map_err(unavailable)?
        .get_random_values_with_u8_array(&mut bytes)
        .map_err(unavailable)?;
    let mut key = String::with_capacity(32);
    for byte in bytes {
        write!(key, "{byte:02x}").expect("writing to a String is infallible");
    }
    storage.set_item(STORAGE_KEY, &key).map_err(unavailable)?;
    Ok(key)
}
