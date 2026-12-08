//! Device-local desktop preferences, loaded at startup and applied to all windows.
use futures_channel::{mpsc, oneshot};
use futures_util::StreamExt;
use gpui::{App, Context, Global};
use kanto_contracts::{
    device_preferences::{
        CodemodeCallView, NotificationPreferences, SendShortcut, StartupMachine, ThinkingView,
        ToolCallView,
    },
    runs::access::AccessScope,
};
use kanto_frontend_shared::{
    device_preferences::move_notification_approval,
    presentation::appearance::{is_scale, CODE_SIZES, DEFAULT_CODE_SIZE, DEFAULT_SCALE},
};
use kanto_platform::private_file::{
    lock_private, read_private, try_lock_private, was_published, write_private,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{Map, Value};
#[cfg(target_os = "linux")]
use std::sync::atomic::AtomicBool;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock, RwLock,
    },
};

const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    Light,
    Dark,
    #[default]
    #[serde(other)]
    System,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionChoice {
    On,
    Off,
    #[default]
    #[serde(other)]
    System,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum OpenWith {
    NewChat,
    Dashboard,
    #[default]
    #[serde(other)]
    LastChat,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum Palette {
    Ocean,
    Grove,
    Ember,
    Iris,
    Rose,
    #[default]
    #[serde(other)]
    Kanto,
}
impl Palette {
    pub const ALL: [Self; 6] = [
        Self::Kanto,
        Self::Ocean,
        Self::Grove,
        Self::Ember,
        Self::Iris,
        Self::Rose,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Kanto => "Kanto",
            Self::Ocean => "Ocean",
            Self::Grove => "Grove",
            Self::Ember => "Ember",
            Self::Iris => "Iris",
            Self::Rose => "Rose",
        }
    }
    pub fn accent(self, dark: bool) -> u32 {
        match (self, dark) {
            (Self::Kanto, _) => 0x2f80ed,
            (Self::Ocean, false) => 0x0a84c6,
            (Self::Ocean, true) => 0x4db7e8,
            (Self::Grove, false) => 0x1f8a5b,
            (Self::Grove, true) => 0x4cc38a,
            (Self::Ember, false) => 0xc8571f,
            (Self::Ember, true) => 0xf08a4b,
            (Self::Iris, false) => 0x7a4fd6,
            (Self::Iris, true) => 0xa98bf0,
            (Self::Rose, false) => 0xc9356f,
            (Self::Rose, true) => 0xef6fa0,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum DiffColors {
    Colorblind,
    HighContrast,
    #[default]
    #[serde(other)]
    Default,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Prefs {
    #[serde(deserialize_with = "default_field")]
    pub theme: ThemeChoice,
    #[serde(deserialize_with = "default_field")]
    pub interface_scale: u16,
    #[serde(deserialize_with = "default_field")]
    pub code_size: u16,
    #[serde(deserialize_with = "default_field")]
    pub reduced_motion: MotionChoice,
    #[serde(deserialize_with = "default_field")]
    pub send_shortcut: SendShortcut,
    #[serde(deserialize_with = "default_field")]
    pub composer_bottom: bool,
    #[serde(deserialize_with = "enabled_field")]
    pub paste_files: bool,
    #[serde(deserialize_with = "default_field")]
    pub open_with: OpenWith,
    #[serde(deserialize_with = "default_field")]
    pub access: AccessScope,
    #[serde(deserialize_with = "enabled_field")]
    pub confirm_delete: bool,
    /// The sidebar's bots keep their order instead of moving the one you last wrote to first.
    #[serde(deserialize_with = "default_field")]
    pub bots_in_place: bool,
    #[serde(deserialize_with = "default_field")]
    pub tool_calls: ToolCallView,
    #[serde(deserialize_with = "default_field")]
    pub thinking: ThinkingView,
    #[serde(deserialize_with = "default_field")]
    pub codemode_calls: CodemodeCallView,
    #[serde(deserialize_with = "enabled_field")]
    pub response_stats: bool,
    #[serde(deserialize_with = "default_field")]
    pub show_context: bool,
    #[serde(deserialize_with = "default_field")]
    pub notifications: NotificationPreferences,
    #[serde(deserialize_with = "default_field")]
    pub notifications_allowed: bool,
    #[serde(deserialize_with = "default_field")]
    pub theme_light: Palette,
    #[serde(deserialize_with = "default_field")]
    pub theme_dark: Palette,
    #[serde(deserialize_with = "default_field")]
    pub diff_colors: DiffColors,
    #[serde(deserialize_with = "default_field")]
    pub compact_density: bool,
    #[serde(deserialize_with = "default_field")]
    pub wide_chat: bool,
    /// Setup has shown on this machine, finished or skipped. An upgraded install starts without
    /// it, so it sees setup once.
    #[serde(deserialize_with = "default_field")]
    pub setup_seen: bool,
}
// Decode each field independently so one bad value doesn't discard the rest of the file.
fn default_field<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(serde_json::from_value(serde_json::Value::deserialize(deserializer)?).unwrap_or_default())
}

fn enabled_field<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_bool()
        .unwrap_or(true))
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            interface_scale: DEFAULT_SCALE,
            code_size: DEFAULT_CODE_SIZE,
            reduced_motion: MotionChoice::System,
            send_shortcut: SendShortcut::Enter,
            composer_bottom: false,
            paste_files: true,
            open_with: OpenWith::LastChat,
            access: AccessScope::WorkspaceWrite,
            confirm_delete: true,
            bots_in_place: false,
            tool_calls: ToolCallView::default(),
            thinking: ThinkingView::default(),
            codemode_calls: CodemodeCallView::default(),
            response_stats: true,
            show_context: false,
            notifications: NotificationPreferences::default(),
            notifications_allowed: false,
            theme_light: Palette::Kanto,
            theme_dark: Palette::Kanto,
            diff_colors: DiffColors::Default,
            compact_density: false,
            wide_chat: false,
            setup_seen: false,
        }
    }
}
static PREFS: OnceLock<RwLock<Prefs>> = OnceLock::new();
static GENERATION: AtomicU64 = AtomicU64::new(0);
// Until Linux reports its setting, don't animate the first window.
static SYSTEM_REDUCES_MOTION: AtomicBool = AtomicBool::new(cfg!(target_os = "linux"));
fn store() -> &'static RwLock<Prefs> {
    PREFS.get_or_init(|| RwLock::new(Prefs::default()))
}
pub fn current() -> Prefs {
    *store().read().unwrap()
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SaveError {
    Storage,
    QuietHours,
}

pub fn send_shortcut() -> SendShortcut {
    current().send_shortcut
}
pub fn scale_factor() -> f32 {
    f32::from(current().interface_scale) / 100.
}
pub fn reduces_motion() -> bool {
    match current().reduced_motion {
        MotionChoice::On => true,
        MotionChoice::Off => false,
        #[cfg(target_os = "linux")]
        MotionChoice::System => SYSTEM_REDUCES_MOTION.load(Ordering::Relaxed),
        #[cfg(not(target_os = "linux"))]
        MotionChoice::System => false,
    }
}
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}
type Edit = Box<dyn FnOnce(&mut Prefs) + Send>;
type Close = Box<dyn FnOnce(&mut App)>;

struct Saves {
    send: mpsc::UnboundedSender<(Edit, oneshot::Sender<Result<(), SaveError>>)>,
    pending: usize,
    close: Option<Close>,
}
impl Global for Saves {}

/// Keep the window open until the queued saves finish successfully.
pub(crate) fn defer_close(cx: &mut App, close: impl FnOnce(&mut App) + 'static) -> bool {
    let saves = cx.global_mut::<Saves>();
    if saves.pending == 0 {
        return false;
    }
    saves.close = Some(Box::new(close));
    true
}

/// Queue a patch in click order. File I/O never holds the in-memory preferences lock.
pub fn set<T: 'static>(
    cx: &mut Context<T>,
    change: impl FnOnce(&mut Prefs) + Send + 'static,
    done: impl FnOnce(&mut T, Result<(), SaveError>, &mut Context<T>) + 'static,
) {
    let (reply, result) = oneshot::channel();
    let saves = cx.global_mut::<Saves>();
    if saves.send.unbounded_send((Box::new(change), reply)).is_ok() {
        saves.pending += 1;
    }
    cx.spawn(async move |this, cx| {
        let result = result.await.unwrap_or(Err(SaveError::Storage));
        this.update(cx, |view, cx| done(view, result, cx)).ok();
    })
    .detach();
}
/// Returns whether the system reported a setting, so the caller can redraw.
#[cfg(target_os = "linux")]
pub async fn load_system_motion() -> bool {
    let mut command = tokio::process::Command::new("gsettings");
    command
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(2), command.output()).await;
    let Ok(Ok(output)) = output else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let reduced = match output.stdout.trim_ascii() {
        b"false" => true,
        b"true" => false,
        _ => return false,
    };
    SYSTEM_REDUCES_MOTION.store(reduced, Ordering::Relaxed);
    true
}

#[cfg(target_os = "linux")]
pub(crate) fn watch_system_motion(cx: &mut gpui::App) {
    use futures_util::StreamExt as _;
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt as _, BufReader};

    const KEY: [&str; 2] = ["org.gnome.desktop.interface", "enable-animations"];
    let (sender, mut changes) = futures_channel::mpsc::unbounded();
    let watch = crate::net::spawn(cx, async move {
        let monitor = tokio::process::Command::new("gsettings")
            .arg("monitor")
            .args(KEY)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn();
        let reduced = tokio::process::Command::new("gsettings")
            .arg("get")
            .args(KEY)
            .kill_on_drop(true)
            .output()
            .await
            .is_ok_and(|output| output.status.success() && output.stdout.trim_ascii() == b"false");
        let _ = sender.unbounded_send(reduced);
        let Ok(mut monitor) = monitor else {
            return;
        };
        if let Some(stdout) = monitor.stdout.take() {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let reduced = match line.trim() {
                    "enable-animations: false" => true,
                    "enable-animations: true" => false,
                    _ => continue,
                };
                if sender.unbounded_send(reduced).is_err() {
                    break;
                }
            }
        }
    });
    cx.spawn(async move |cx| {
        let _watch = watch;
        while let Some(reduced) = changes.next().await {
            if SYSTEM_REDUCES_MOTION.swap(reduced, Ordering::Relaxed) != reduced
                && current().reduced_motion == MotionChoice::System
            {
                let _ = cx.update(|cx| cx.refresh_windows());
            }
        }
    })
    .detach();
}

fn start_saves(cx: &mut App) {
    let (send, mut receive) = mpsc::unbounded();
    cx.set_global(Saves {
        send,
        pending: 0,
        close: None,
    });
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        while let Some((change, reply)) = receive.next().await {
            let result = executor
                .spawn(async move { write_prefs(&file().ok_or(SaveError::Storage)?, change) })
                .await;
            let _ = cx.update(|cx| {
                if let Ok(saved) = &result {
                    *store().write().unwrap() = *saved;
                    GENERATION.fetch_add(1, Ordering::Relaxed);
                    cx.refresh_windows();
                }
                let failed = result.is_err();
                let _ = reply.send(result.map(|_| ()));
                let saves = cx.global_mut::<Saves>();
                saves.pending -= 1;
                if failed {
                    // Stay open so the save error can be shown.
                    saves.close = None;
                } else if saves.pending == 0 {
                    if let Some(close) = saves.close.take() {
                        close(cx);
                    }
                }
            });
        }
    })
    .detach();
}

fn write_prefs(path: &Path, change: impl FnOnce(&mut Prefs)) -> Result<Prefs, SaveError> {
    std::fs::create_dir_all(path.parent().ok_or(SaveError::Storage)?)
        .map_err(|_| SaveError::Storage)?;
    let _lock = lock_private(&path.with_extension("lock")).map_err(|_| SaveError::Storage)?;
    let mut saved = read_pref_document(path)?
        .map(|mut value| {
            move_notification_approval(&mut value);
            decode_prefs(value)
        })
        .transpose()?
        .unwrap_or_default();
    change(&mut saved);
    if saved
        .notifications
        .quiet_hours
        .is_some_and(|hours| !hours.valid())
    {
        return Err(SaveError::QuietHours);
    }
    let raw = serde_json::to_vec(&saved).map_err(|_| SaveError::Storage)?;
    write_setting_file(path, &raw).map_err(|_| SaveError::Storage)?;
    Ok(saved)
}

/// A published replacement is visible now even if its durability could not be confirmed.
pub(crate) fn write_setting_file(path: &Path, raw: &[u8]) -> Result<(), String> {
    match write_private(path, raw) {
        Ok(()) => Ok(()),
        Err(error) if was_published(&error) => {
            eprintln!("{error}");
            Ok(())
        }
        Err(error) => Err(error.to_string()),
    }
}

pub fn init(cx: &mut App) {
    let saved = file().and_then(|path| match read_prefs(&path) {
        Ok(saved) => saved,
        Err(_) => {
            eprintln!("Couldn't load desktop settings.");
            None
        }
    });
    *store().write().unwrap() = saved.unwrap_or_default();
    start_saves(cx);
    // The chat background picture was removed; drop the one an older build saved.
    if let Some(path) = file() {
        let _ = std::fs::remove_file(path.with_file_name("desktop-background.json"));
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, SaveError> {
    read_private(path, MAX_BYTES)
        .map_err(|_| SaveError::Storage)?
        .map(|raw| serde_json::from_slice(&raw).map_err(|_| SaveError::Storage))
        .transpose()
}

fn read_pref_document(path: &Path) -> Result<Option<Value>, SaveError> {
    // Decode the object first so repeated keys keep their last value.
    Ok(read_json::<Map<String, Value>>(path)?.map(Value::Object))
}

fn decode_prefs(value: Value) -> Result<Prefs, SaveError> {
    serde_json::from_value::<Prefs>(value)
        .map(Prefs::normalized)
        .map_err(|_| SaveError::Storage)
}

fn read_prefs(path: &Path) -> Result<Option<Prefs>, SaveError> {
    let Some(mut value) = read_pref_document(path)? else {
        return Ok(None);
    };
    if !move_notification_approval(&mut value) {
        return decode_prefs(value).map(Some);
    }

    let saved = decode_prefs(value)?;
    // Startup must not wait for a writer. Keep the validated choices even if
    // a write-back isn't possible; the next load or settings edit can retry.
    Ok(Some(
        try_upgrade_prefs(path).ok().flatten().unwrap_or(saved),
    ))
}

fn try_upgrade_prefs(path: &Path) -> Result<Option<Prefs>, SaveError> {
    let _lock = try_lock_private(&path.with_extension("lock")).map_err(|_| SaveError::Storage)?;
    let Some(mut current) = read_pref_document(path)? else {
        return Ok(None);
    };
    // Re-read under the lock and persist only the rename.
    let upgraded = move_notification_approval(&mut current);
    let replacement = upgraded
        .then(|| serde_json::to_vec(&current))
        .transpose()
        .map_err(|_| SaveError::Storage)?;
    let saved = decode_prefs(current)?;
    if let Some(raw) = replacement {
        if let Err(error) = write_setting_file(path, &raw) {
            eprintln!("Couldn't upgrade desktop settings: {error}");
        }
    }
    Ok(Some(saved))
}

impl Prefs {
    fn normalized(mut self) -> Self {
        if !is_scale(self.interface_scale) {
            self.interface_scale = DEFAULT_SCALE;
        }
        if !CODE_SIZES.contains(&self.code_size) {
            self.code_size = DEFAULT_CODE_SIZE;
        }
        if self
            .notifications
            .quiet_hours
            .is_some_and(|hours| !hours.valid())
        {
            self.notifications.quiet_hours = None;
        }
        self
    }
}

pub(super) fn file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("kanto/desktop-settings.json"))
}

/// Paired references use the profile ID; local references use a verified installation key.
pub(crate) type LastChats = Vec<(Option<String>, i64)>;

pub(crate) fn last_chats() -> LastChats {
    file()
        .and_then(|path| std::fs::read(path.with_file_name("last-chats.json")).ok())
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

pub(crate) fn save_last_chats(chats: &LastChats) -> Result<(), SaveError> {
    let path = file()
        .ok_or(SaveError::Storage)?
        .with_file_name("last-chats.json");
    std::fs::create_dir_all(path.parent().ok_or(SaveError::Storage)?)
        .map_err(|_| SaveError::Storage)?;
    let raw = serde_json::to_vec(chats).map_err(|_| SaveError::Storage)?;
    write_setting_file(&path, &raw).map_err(|_| SaveError::Storage)
}

/// The desktop pin is device-local and independent of the shell's default machine.
pub(crate) fn startup_machine() -> StartupMachine {
    file()
        .and_then(
            |path| match read_json(&path.with_file_name("startup-machine.json")) {
                Ok(machine) => machine,
                Err(_) => {
                    eprintln!("Couldn't load the startup machine.");
                    None
                }
            },
        )
        .unwrap_or_default()
}

pub(super) fn set_startup_machine(machine: &StartupMachine) -> Result<(), SaveError> {
    let path = file()
        .ok_or(SaveError::Storage)?
        .with_file_name("startup-machine.json");
    let parent = path.parent().ok_or(SaveError::Storage)?;
    std::fs::create_dir_all(parent).map_err(|_| SaveError::Storage)?;
    let raw = serde_json::to_vec(machine).map_err(|_| SaveError::Storage)?;
    write_setting_file(&path, &raw).map_err(|_| SaveError::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Prefs {
        serde_json::from_str::<Prefs>(raw).unwrap().normalized()
    }

    #[test]
    fn failed_write_returns_no_preferences_to_publish() {
        let path = std::env::current_exe()
            .unwrap()
            .join("desktop-settings.json");
        assert_eq!(
            write_prefs(&path, |prefs| prefs.theme = ThemeChoice::Dark),
            Err(SaveError::Storage)
        );
    }

    #[test]
    fn invalid_and_repeated_fields_do_not_block_loading_or_saving_preferences() {
        let dir = std::env::temp_dir().join(format!(
            "kanto-desktop-prefs-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("desktop-settings.json");
        std::fs::write(
            &path,
            br#"{"theme":"light","interface_scale":70000,"theme":"dark","confirm_delete":"invalid","wide_chat":"invalid"}"#,
        )
        .unwrap();
        let loaded = read_prefs(&path).unwrap().unwrap();
        assert_eq!(loaded.theme, ThemeChoice::Dark);
        assert_eq!(loaded.interface_scale, DEFAULT_SCALE);
        assert!(loaded.confirm_delete);
        assert!(!loaded.wide_chat);

        let saved = write_prefs(&path, |prefs| prefs.wide_chat = true).unwrap();
        assert_eq!(
            saved,
            Prefs {
                wide_chat: true,
                ..loaded
            }
        );
        assert_eq!(read_prefs(&path), Ok(Some(saved)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loading_old_notification_settings_upgrades_the_file_without_an_edit() {
        let dir = std::env::temp_dir().join(format!(
            "kanto-desktop-notification-upgrade-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("desktop-settings.json");
        let old = serde_json::json!({
            "theme": "dark",
            "notifications": { "approval": true, "bot_ask": false },
            "wide_chat": true,
        });
        write_setting_file(&path, &serde_json::to_vec(&old).unwrap()).unwrap();
        let lock = lock_private(&path.with_extension("lock")).unwrap();
        let while_locked = read_prefs(&path).unwrap().unwrap();
        assert_eq!(read_pref_document(&path).unwrap().unwrap(), old);
        drop(lock);
        let saved = read_prefs(&path).unwrap().unwrap();
        assert_eq!(while_locked, saved);
        assert_eq!(saved.theme, ThemeChoice::Dark);
        assert!(saved.wide_chat);
        assert!(!saved.notifications.bot_ask);
        assert_eq!(
            read_pref_document(&path).unwrap().unwrap(),
            serde_json::json!({
                "theme": "dark", "notifications": { "bot_ask": false }, "wide_chat": true,
            })
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_choices_round_trip_and_unknown_values_fall_back() {
        let saved = Prefs {
            theme: ThemeChoice::Dark,
            interface_scale: 125,
            code_size: 14,
            reduced_motion: MotionChoice::Off,
            send_shortcut: SendShortcut::ControlEnter,
            composer_bottom: true,
            open_with: OpenWith::Dashboard,
            access: AccessScope::FullAccess,
            confirm_delete: false,
            theme_light: Palette::Ocean,
            theme_dark: Palette::Rose,
            diff_colors: DiffColors::Colorblind,
            compact_density: true,
            wide_chat: true,
            ..Prefs::default()
        };
        assert_eq!(parse(&serde_json::to_string(&saved).unwrap()), saved);
        assert_eq!(
            parse(r#"{"theme":"neon","interface_scale":37,"code_size":99}"#),
            Prefs::default()
        );
    }
    #[test]
    fn notification_and_general_choices_round_trip() {
        let mut saved = Prefs::default();
        saved.tool_calls = ToolCallView::Compressed;
        saved.thinking = ThinkingView::Compact;
        saved.codemode_calls = CodemodeCallView::Script;
        saved.response_stats = false;
        saved.bots_in_place = true;
        saved.show_context = true;
        saved.notifications.completion = true;
        saved.notifications.bot_ask = false;
        saved.notifications.sound = true;
        saved.notifications.quiet_hours = Some(kanto_contracts::device_preferences::QuietHours {
            start_minute: 1320,
            end_minute: 420,
        });
        assert_eq!(parse(&serde_json::to_string(&saved).unwrap()), saved);
        let normalized = parse(
            r#"{"accent":16777216,"notifications":{"quiet_hours":{"start_minute":0,"end_minute":0}},"allow_copy":false}"#,
        );
        assert_eq!(normalized.notifications.quiet_hours, None);
    }
}
