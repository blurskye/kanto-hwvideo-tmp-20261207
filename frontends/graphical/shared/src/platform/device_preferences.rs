//! Independent device records in browser storage. Never touches profiles or pairing.
#[derive(Clone, Copy)]
pub(crate) enum Record {
    Preferences,
    NotificationReceipts,
    UpdateIntent,
    /// "true" once setup was finished or skipped on this device.
    SetupSeen,
}
#[cfg(target_arch = "wasm32")]
impl Record {
    fn name(self) -> &'static str {
        match self {
            Self::Preferences => "device-experience.json",
            Self::NotificationReceipts => "notification-receipts.json",
            Self::UpdateIntent => "update-intent.json",
            Self::SetupSeen => "setup-seen.json",
        }
    }

    fn browser_key(self) -> String {
        format!("kanto.{}", self.name())
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) struct PreferenceListener {
    window: web_sys::Window,
    callback: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::StorageEvent)>,
}

#[cfg(target_arch = "wasm32")]
impl Drop for PreferenceListener {
    fn drop(&mut self) {
        use wasm_bindgen::JsCast;

        let _ = self
            .window
            .remove_event_listener_with_callback("storage", self.callback.as_ref().unchecked_ref());
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn observe_preferences(
    mut changed: impl FnMut() + 'static,
) -> Option<PreferenceListener> {
    use wasm_bindgen::{closure::Closure, JsCast};
    use web_sys::StorageEvent;

    let window = web_sys::window()?;
    let storage = window.local_storage().ok()??;
    let key = Record::Preferences.browser_key();
    let callback = Closure::<dyn FnMut(StorageEvent)>::new(move |event: StorageEvent| {
        if event.storage_area().as_ref() == Some(&storage)
            && event.key().is_none_or(|changed_key| changed_key == key)
        {
            changed();
        }
    });
    window
        .add_event_listener_with_callback("storage", callback.as_ref().unchecked_ref())
        .ok()?;
    Some(PreferenceListener { window, callback })
}

#[cfg(target_arch = "wasm32")]
const LIMIT: usize = 16384;
#[cfg(target_arch = "wasm32")]
const FAILURE: &str = "Couldn't confirm the save. Reload before trying again.";

pub(crate) async fn load(record: Record) -> Result<Option<String>, String> {
    #[cfg(target_arch = "wasm32")]
    return load_browser(record);
    #[cfg(not(target_arch = "wasm32"))]
    read(record).await
}

#[cfg(target_arch = "wasm32")]
fn upgraded_preferences(record: Record, raw: &str) -> Option<String> {
    use kanto_contracts::device_preferences::DevicePreferences;
    use kanto_frontend_shared::device_preferences::upgrade_saved_notification_approval;

    if !matches!(record, Record::Preferences) {
        return None;
    }
    // Leave bad bytes untouched for the settings decoder and its Reset action.
    let next = upgrade_saved_notification_approval(raw).ok()??;
    let value: DevicePreferences = serde_json::from_str(&next).ok()?;
    value.validate().ok()?;
    Some(next)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn load_browser(record: Record) -> Result<Option<String>, String> {
    let storage = web_sys::window()
        .ok_or("No device window.")?
        .local_storage()
        .map_err(|_| FAILURE)?
        .ok_or(FAILURE)?;
    let key = record.browser_key();
    let Some(raw) = storage.get_item(&key).map_err(|_| FAILURE)? else {
        return Ok(None);
    };
    if raw.len() > LIMIT {
        return Err("Saved device settings are too large to read.".into());
    }
    if let Some(next) = upgraded_preferences(record, &raw) {
        replace_browser(&storage, &key, Some(&raw), &next)?;
        return Ok(Some(next));
    }
    Ok(Some(raw))
}
#[cfg(target_arch = "wasm32")]
pub(crate) async fn save(
    record: Record,
    previous: Option<String>,
    next: String,
) -> Result<(), String> {
    let storage = web_sys::window()
        .ok_or("No device window.")?
        .local_storage()
        .map_err(|_| FAILURE)?
        .ok_or(FAILURE)?;
    replace_browser(&storage, &record.browser_key(), previous.as_deref(), &next)
}

#[cfg(target_arch = "wasm32")]
fn replace_browser(
    storage: &web_sys::Storage,
    key: &str,
    previous: Option<&str>,
    next: &str,
) -> Result<(), String> {
    if next.len() > LIMIT {
        return Err(FAILURE.into());
    }
    // The synchronous compare/write never yields a Rust task.
    if storage.get_item(key).map_err(|_| FAILURE)?.as_deref() != previous {
        return Err("Device settings changed in another window. Your edits were kept.".into());
    }
    storage.set_item(key, next).map_err(|_| FAILURE.into())
}

#[cfg(not(target_arch = "wasm32"))]
async fn read(_: Record) -> Result<Option<String>, String> {
    Err("The server renderer cannot read this device's preferences.".into())
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn save(_: Record, _: Option<String>, _: String) -> Result<(), String> {
    Err("The server renderer cannot save this device's preferences.".into())
}
