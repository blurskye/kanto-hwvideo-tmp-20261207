//! This phone's own settings. They are saved in the app's data folder and never
//! sent to a machine. The offered choices and limits come from the shared
//! presentation module.

use crate::api::{
    AppearanceOptions, DevicePreferences, PhoneChatWidth, PhoneCodemodeCallView,
    PhoneModelSelection, PhoneMotion, PhoneSendShortcut, PhoneStartupDestination, PhoneTheme,
    PhoneThinkingView, PhoneToolCallView,
};
use crate::machines::describe;
use kanto_client::machines_client;
use kanto_frontend_shared::presentation::appearance::{
    is_scale, CODE_SIZES, DEFAULT_CODE_SIZE, DEFAULT_SCALE, SCALES,
};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};

const FILE: &str = "device-preferences.json";
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const INVALID_FILE: &str = "invalid_phone_preferences";
const READ_FAILURE: &str = "Saved phone settings couldn't be read.";
const SAVE_FAILURE: &str = "Couldn't save phone settings.";
static PREFERENCES_FILE: Mutex<()> = Mutex::new(());

impl Default for DevicePreferences {
    fn default() -> Self {
        Self {
            show_stats: false,
            show_context_injection: false,
            theme: PhoneTheme::System,
            scale: DEFAULT_SCALE,
            code_size: DEFAULT_CODE_SIZE,
            code_font: None,
            code_wrap: None,
            motion: PhoneMotion::System,
            tool_calls: PhoneToolCallView::Minimal,
            thinking: PhoneThinkingView::Full,
            expand_reasoning: false,
            confirm_delete: true,
            chat_width: PhoneChatWidth::Reading,
            codemode_calls: PhoneCodemodeCallView::Tools,
            send_shortcut: PhoneSendShortcut::ControlEnter,
            clipboard_copy: true,
            paste_files: None,
            theme_light: None,
            theme_dark: None,
            diff_colors: None,
            compact: None,
            audio_input: None,
            audio_output: None,
            notifications: None,
            startup_destination: PhoneStartupDestination::LastChat,
            last_chats: None,
            model_favorites: None,
        }
    }
}

impl Default for crate::api::PhoneNotifications {
    fn default() -> Self {
        Self {
            completion: false,
            bot_ask: true,
            question: false,
            failure: false,
            quota: false,
            schedule: false,
            reset_expiry: false,
            sound: false,
            quiet_start: None,
            quiet_end: None,
        }
    }
}

pub(crate) fn appearance_options() -> AppearanceOptions {
    AppearanceOptions {
        scales: SCALES.to_vec(),
        code_size_min: *CODE_SIZES.start(),
        code_size_max: *CODE_SIZES.end(),
    }
}

pub(crate) fn load() -> Result<DevicePreferences, String> {
    let _file = PREFERENCES_FILE
        .lock()
        .map_err(|_| READ_FAILURE.to_owned())?;
    let path = path()?;
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DevicePreferences::default());
        }
        Err(_) => return Err(READ_FAILURE.to_owned()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| READ_FAILURE.to_owned())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(INVALID_FILE.to_owned());
    }
    let raw = std::str::from_utf8(&bytes).map_err(|_| INVALID_FILE.to_owned())?;
    match upgrade(raw).map_err(|_| INVALID_FILE.to_owned())? {
        Some(next) => {
            let value = parse(next.as_bytes())?;
            // An unwritable file should not hide otherwise readable choices.
            let _ = replace(&path, next.as_bytes());
            Ok(value)
        }
        None => parse(&bytes),
    }
}

pub(crate) fn save(value: &DevicePreferences) -> Result<(), String> {
    let bytes = encode(value)?;
    let _file = PREFERENCES_FILE
        .lock()
        .map_err(|_| SAVE_FAILURE.to_owned())?;
    replace(&path()?, &bytes)
}

fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    // Write beside the file and rename, so an interrupted save leaves the old value.
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(|_| SAVE_FAILURE.to_owned())?;
    std::fs::rename(&temporary, path).map_err(|_| SAVE_FAILURE.to_owned())
}

/// Reads a saved record. A missing field takes its default. A value outside the
/// offered choices is refused rather than shown.
fn parse(bytes: &[u8]) -> Result<DevicePreferences, String> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(INVALID_FILE.to_owned());
    }
    let value = serde_json::from_slice(bytes).map_err(|_| INVALID_FILE.to_owned())?;
    if valid(&value) {
        Ok(value)
    } else {
        Err(INVALID_FILE.to_owned())
    }
}

fn encode(value: &DevicePreferences) -> Result<Vec<u8>, String> {
    if !valid(value) {
        return Err(SAVE_FAILURE.to_owned());
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| SAVE_FAILURE.to_owned())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(SAVE_FAILURE.to_owned());
    }
    Ok(bytes)
}

fn valid(value: &DevicePreferences) -> bool {
    let valid_chats = value.last_chats.as_ref().is_none_or(|chats| {
        let mut ids = std::collections::HashSet::new();
        chats.iter().all(|chat| {
            chat.chat_id > 0 && !chat.machine_id.trim().is_empty() && ids.insert(&chat.machine_id)
        })
    });
    let valid_favorites = value.model_favorites.as_ref().is_none_or(|favorites| {
        let mut exact = std::collections::HashSet::new();
        favorites.len() <= 128
            && favorites.iter().all(|favorite| {
                let valid_id = |id: &str| id.len() <= 1024 && !id.trim().is_empty();
                exact.insert(favorite)
                    && match favorite {
                        PhoneModelSelection::Direct {
                            provider_id,
                            account_id,
                            model_id,
                            ..
                        } => valid_id(provider_id) && valid_id(account_id) && valid_id(model_id),
                        PhoneModelSelection::PoolAlias {
                            pool_id,
                            alias_id,
                            revision,
                        } => valid_id(pool_id) && valid_id(alias_id) && *revision >= 0,
                    }
            })
    });
    let valid_route = |route: Option<&str>| {
        route.is_none_or(|id| {
            !id.trim().is_empty()
                && id.len() <= 1024
                && id.chars().count() <= 256
                && !id.chars().any(char::is_control)
        })
    };
    valid_route(value.audio_input.as_deref())
        && valid_route(value.audio_output.as_deref())
        && valid_chats
        && valid_favorites
        && is_scale(value.scale)
        && CODE_SIZES.contains(&value.code_size)
        && value.theme_light.is_none_or(|v| v < 6)
        && value.theme_dark.is_none_or(|v| v < 6)
        && value.diff_colors.is_none_or(|v| v < 3)
        && value
            .notifications
            .is_none_or(|v| match (v.quiet_start, v.quiet_end) {
                (None, None) => true,
                (Some(start), Some(end)) => start < 1440 && end < 1440 && start != end,
                _ => false,
            })
}

/// Keys of the chat background picture older builds saved here; the feature was removed.
const REMOVED_BACKGROUND: [&str; 3] = ["background", "background_opacity", "background_effect"];

/// Returns replacement JSON only for a record an older build wrote: the notification
/// approval under its old key, or a saved chat background, which is dropped once.
fn upgrade(raw: &str) -> serde_json::Result<Option<String>> {
    use kanto_frontend_shared::device_preferences::upgrade_saved_notification_approval;

    let moved = upgrade_saved_notification_approval(raw)?;
    let current = moved.as_deref().unwrap_or(raw);
    // Writers emit the keys literally; ordinary loads stay on the typed path.
    if !current.contains("\"background") {
        return Ok(moved);
    }
    let mut document: serde_json::Value = serde_json::from_str(current)?;
    let Some(record) = document.as_object_mut() else {
        return Ok(moved);
    };
    let mut removed = false;
    for key in REMOVED_BACKGROUND {
        removed |= record.remove(key).is_some();
    }
    if !removed {
        return Ok(moved);
    }
    serde_json::to_string(&document).map(Some)
}

fn path() -> Result<PathBuf, String> {
    Ok(machines_client::data_dir().map_err(describe)?.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_field_takes_its_default_and_an_unoffered_value_is_refused() {
        let value = parse(br#"{"theme":"dark"}"#).unwrap();
        assert_eq!(value.theme, PhoneTheme::Dark);
        assert_eq!(value.startup_destination, PhoneStartupDestination::LastChat);
        assert!(parse(br#"{"startup_destination":"other"}"#).is_err());
        assert!(parse(br#"{"last_chats":[{"machine_id":"a","chat_id":0}]}"#).is_err());
        assert_eq!(value.scale, DEFAULT_SCALE);
        assert_eq!(value.thinking, PhoneThinkingView::Full);
        assert!(!value.expand_reasoning);
        assert!(value.confirm_delete);
        assert_eq!(value.chat_width, PhoneChatWidth::Reading);
        assert!(parse(br#"{"chat_width":"other"}"#).is_err());
        assert_eq!(value.tool_calls, PhoneToolCallView::Minimal);
        assert_eq!(value.codemode_calls, PhoneCodemodeCallView::Tools);
        assert!(parse(br#"{"scale":120}"#).is_err());
        assert!(parse(br#"{"code_size":30}"#).is_err());
    }

    #[test]
    fn a_saved_chat_background_is_dropped_once_and_the_rest_reads() {
        let raw = r#"{"theme":"dark","background":"data:image/png;base64,AAAA","background_opacity":30,"background_effect":"{}","notifications":{"approval":false}}"#;
        let next = upgrade(raw).unwrap().unwrap();
        for key in REMOVED_BACKGROUND {
            assert!(!next.contains(&format!("\"{key}\"")), "{next}");
        }
        let value = parse(next.as_bytes()).unwrap();
        assert_eq!(value.theme, PhoneTheme::Dark);
        assert!(!value.notifications.unwrap().bot_ask);
        assert_eq!(upgrade(&next).unwrap(), None);
        // Older builds wrote the empty choice too.
        let cleared = upgrade("{\n  \"background\": null,\n  \"compact\": true\n}")
            .unwrap()
            .unwrap();
        assert_eq!(parse(cleared.as_bytes()).unwrap().compact, Some(true));
        let current = encode(&DevicePreferences::default()).unwrap();
        assert_eq!(
            upgrade(std::str::from_utf8(&current).unwrap()).unwrap(),
            None
        );
    }

    #[test]
    fn changing_code_size_keeps_saved_font_and_wrap() {
        let mut value =
            parse(br#"{"theme":"dark","code_font":"JetBrains Mono","code_wrap":true}"#).unwrap();
        value.code_size = 16;
        let saved = parse(&encode(&value).unwrap()).unwrap();
        assert_eq!(
            saved.code_font,
            Some(crate::api::PhoneCodeFont::JetBrainsMono)
        );
        assert_eq!(saved.code_wrap, Some(true));
        assert_eq!(saved.theme, PhoneTheme::Dark);
    }

    #[test]
    fn audio_route_ids_round_trip_without_affecting_other_settings() {
        // A file saved before Developer mode and Accent color were removed still reads.
        let value = parse(
            br#"{"audio_input":"15:phone","audio_output":"8:headphones","developer_mode":true,"accent":3900150}"#,
        )
        .unwrap();
        let saved = parse(&encode(&value).unwrap()).unwrap();
        assert_eq!(saved.audio_input.as_deref(), Some("15:phone"));
        assert_eq!(saved.audio_output.as_deref(), Some("8:headphones"));
        assert!(parse(br#"{"audio_input":""}"#).is_err());
    }

    #[test]
    fn paste_files_round_trips_separately_from_copy() {
        let saved = parse(br#"{"paste_files":false,"clipboard_copy":true}"#).unwrap();
        let reloaded = parse(&encode(&saved).unwrap()).unwrap();
        assert_eq!(reloaded.paste_files, Some(false));
        assert!(reloaded.clipboard_copy);
        assert!(parse(br#"{"paste_files":"off"}"#).is_err());
    }

    #[test]
    fn a_saved_record_reads_back_the_same() {
        let value = DevicePreferences {
            theme: PhoneTheme::Light,
            scale: 125,
            code_size: 14,
            motion: PhoneMotion::Reduced,
            tool_calls: PhoneToolCallView::Compressed,
            thinking: PhoneThinkingView::Compact,
            expand_reasoning: true,
            confirm_delete: false,
            chat_width: PhoneChatWidth::Wide,
            codemode_calls: PhoneCodemodeCallView::Script,
            send_shortcut: PhoneSendShortcut::ControlEnter,
            clipboard_copy: false,
            startup_destination: PhoneStartupDestination::Dashboard,
            last_chats: Some(vec![crate::api::RememberedChat {
                machine_id: "paired-machine".into(),
                chat_id: 4,
            }]),
            model_favorites: Some(vec![PhoneModelSelection::Direct {
                provider_id: "provider".into(),
                account_id: "account".into(),
                model_id: "model".into(),
                protocol: crate::api::PhoneModelProtocol::OpenAiResponses,
            }]),
            show_stats: true,
            theme_light: Some(1),
            theme_dark: Some(5),
            compact: Some(true),
            notifications: Some(crate::api::PhoneNotifications {
                completion: true,
                quiet_start: Some(1320),
                quiet_end: Some(420),
                ..Default::default()
            }),
            ..DevicePreferences::default()
        };
        let bytes = encode(&value).unwrap();
        assert_eq!(parse(&bytes).unwrap(), value);
    }
}
