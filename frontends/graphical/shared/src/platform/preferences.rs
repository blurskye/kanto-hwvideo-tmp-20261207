//! Bounded, atomically saved device-local records. Features own their formats.
pub(crate) const MAX_BYTES: usize = 4096;
#[derive(Clone, Copy)]
pub(crate) enum Preference {
    General,
    Appearance,
    Shortcuts,
    FavoriteModels,
    Developer,
    TranscriptVisibility,
    Workspace,
    Editor,
    RecentPages,
}
impl Preference {
    #[cfg(target_arch = "wasm32")]
    fn limit(self) -> usize {
        match self {
            Self::RecentPages => 64 * 1024,
            _ => MAX_BYTES,
        }
    }
    #[cfg(target_arch = "wasm32")]
    fn key(self) -> &'static str {
        match self {
            Self::General => "kanto.general",
            Self::Appearance => "kanto.appearance",
            Self::Shortcuts => "kanto.shortcuts",
            Self::FavoriteModels => "kanto.favorite-models",
            Self::Developer => "kanto.developer",
            Self::TranscriptVisibility => "kanto.transcript-visibility",
            Self::Workspace => "kanto.workspace-layout",
            Self::Editor => "kanto.editor-layout",
            Self::RecentPages => "kanto.browser-recent",
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Result<web_sys::Storage, String> {
    web_sys::window()
        .ok_or("No browser window.")?
        .local_storage()
        .map_err(|_| "Device storage access was denied.".to_owned())?
        .ok_or_else(|| "Device storage is unavailable.".to_owned())
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn load(record: Preference) -> Result<Option<String>, String> {
    let value = storage()?
        .get_item(record.key())
        .map_err(|_| "Could not read device preferences.".to_owned())?;
    if value.as_ref().is_some_and(|raw| raw.len() > record.limit()) {
        return Err("Saved device preferences exceed 4 KiB.".into());
    }
    Ok(value)
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn save(record: Preference, value: String) -> Result<(), String> {
    if value.len() > record.limit() {
        return Err("Device preferences exceed 4 KiB.".into());
    }
    storage()?
        .set_item(record.key(), &value)
        .map_err(|_| "Couldn't save device settings. The previous setting was kept.".into())
}

/// The chat background picture was removed; drop the one an older build saved.
#[cfg(target_arch = "wasm32")]
pub(crate) fn remove_chat_background() {
    if let Ok(storage) = storage() {
        let _ = storage.remove_item("kanto.chat-background");
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn remove_chat_background() {}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn load(_: Preference) -> Result<Option<String>, String> {
    Ok(None)
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn save(_: Preference, _: String) -> Result<(), String> {
    Err("Device preferences cannot be saved by the server renderer.".into())
}
