//! Settings for this browser, not for another paired device.
use dioxus::prelude::*;
use kanto_contracts::device_profile::{BrowserDeviceProfile, SaveBrowserDeviceProfile};

#[post("/api/app/device-profile/read", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn read(device_key: String) -> Result<BrowserDeviceProfile, ServerFnError> {
    kanto_runtime::machines::browser_profile::read(&caller, &device_key)
        .await
        .map_err(public_error)
}

#[post("/api/app/device-profile/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save(
    request: SaveBrowserDeviceProfile,
) -> Result<BrowserDeviceProfile, ServerFnError> {
    kanto_runtime::machines::browser_profile::save(&caller, request)
        .await
        .map_err(public_error)
}

#[cfg(feature = "server")]
fn public_error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::{identity::caller::CallerRefusal, machines::browser_profile::Failure};

    let (code, message) = match error.downcast_ref::<Failure>() {
        Some(Failure::Invalid) => (400, error.to_string()),
        Some(Failure::Conflict) => (409, error.to_string()),
        Some(Failure::BrowserSessionRequired) => (403, error.to_string()),
        None if CallerRefusal::is_invalid(&error) => (401, "Device profile access expired.".into()),
        None => (503, "Couldn't confirm the device profile.".into()),
    };
    ServerFnError::ServerError {
        code,
        message,
        details: None,
    }
}
