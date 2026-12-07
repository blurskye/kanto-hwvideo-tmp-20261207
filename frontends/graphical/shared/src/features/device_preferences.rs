//! One mounted device owner; scoped preference saves never own composer buffers.
use crate::{
    models::AppState,
    platform::device_preferences::{self as store, Record},
};
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};
use kanto_contracts::device_preferences::*;

/// Assembly advertises only callsites actually wired to the gate helpers below.
#[derive(Clone, Copy, Default)]
pub(crate) struct DeviceConsumers {
    pub startup_machine: bool,
    pub send_shortcut: bool,
    pub tool_calls: bool,
    pub thinking: bool,
    pub codemode_calls: bool,
    pub paste_attachments: bool,
    pub clipboard_copy: bool,
}
#[derive(Clone, Copy)]
pub(crate) struct StartupChoices(pub Signal<Vec<(String, String)>>);

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct DeviceExperience {
    pub value: Signal<DevicePreferences>,
    pub ready: Signal<bool>,
    pub saving: Signal<bool>,
    pub error: Signal<Option<String>>,
    pub failed_setting: Signal<Option<DeviceSetting>>,
    pub(crate) load_failure: Signal<Option<LoadFailure>>,
    raw: Signal<Option<String>>,
    owner: ScopeId,
    acquisition_permits: Signal<Vec<crate::platform::notifications::Permit>>,
    authority: Option<crate::features::authority_retirement::RootAuthority>,
}
#[derive(Clone, Debug)]
pub(crate) enum Change {
    General(GeneralPreferences),
    Chat(ChatPreferences),
    Notifications(NotificationPreferences),
}
impl Change {
    fn apply(self, value: &mut DevicePreferences) {
        match self {
            Self::General(v) => value.general = v,
            Self::Chat(v) => value.chat = v,
            Self::Notifications(v) => value.notifications = v,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceSetting {
    StartupMachine,
    SendShortcut,
    ToolCalls,
    Thinking,
    CodemodeCalls,
    PasteAttachments,
    ClipboardCopy,
    Notification(NotificationKind),
    Sound,
    QuietSchedule,
    QuietStart,
    QuietEnd,
}

impl DeviceSetting {
    fn changed(old: &DevicePreferences, next: &DevicePreferences) -> Option<Self> {
        use DeviceSetting::*;
        let (a, b) = (old.chat, next.chat);
        let (n, m) = (old.notifications, next.notifications);
        [
            (old.general != next.general, StartupMachine),
            (a.send_shortcut != b.send_shortcut, SendShortcut),
            (a.tool_calls != b.tool_calls, ToolCalls),
            (a.thinking != b.thinking, Thinking),
            (a.codemode_calls != b.codemode_calls, CodemodeCalls),
            (a.paste_attachments != b.paste_attachments, PasteAttachments),
            (a.clipboard_copy != b.clipboard_copy, ClipboardCopy),
            (
                n.completion != m.completion,
                Notification(NotificationKind::Completion),
            ),
            (
                n.bot_ask != m.bot_ask,
                Notification(NotificationKind::BotAsk),
            ),
            (
                n.question != m.question,
                Notification(NotificationKind::Question),
            ),
            (
                n.failure != m.failure,
                Notification(NotificationKind::Failure),
            ),
            (n.quota != m.quota, Notification(NotificationKind::LowQuota)),
            (
                n.schedule != m.schedule,
                Notification(NotificationKind::Schedule),
            ),
            (
                n.reset_expiry != m.reset_expiry,
                Notification(NotificationKind::ResetExpiry),
            ),
            (n.sound != m.sound, Sound),
            (
                n.quiet_hours.is_some() != m.quiet_hours.is_some(),
                QuietSchedule,
            ),
            (
                n.quiet_hours
                    .zip(m.quiet_hours)
                    .is_some_and(|(a, b)| a.start_minute != b.start_minute),
                QuietStart,
            ),
            (
                n.quiet_hours
                    .zip(m.quiet_hours)
                    .is_some_and(|(a, b)| a.end_minute != b.end_minute),
                QuietEnd,
            ),
        ]
        .into_iter()
        .find_map(|(changed, setting)| changed.then_some(setting))
    }
}

fn selected(state: &AppState) -> (super::draft::Edit, super::draft::Edit) {
    (
        state.auth.selection_epoch.clone(),
        state.runtime.selection_epoch.clone(),
    )
}

// Restart an interrupted initial read for the newly selected account or machine,
// not for unrelated app changes or on a timer.
pub(crate) fn use_read_selection(
    app: Option<Signal<AppState>>,
) -> Memo<Option<(super::draft::Edit, super::draft::Edit)>> {
    use_memo(move || app.map(|app| selected(&app.read())))
}

// One read attempt and one safe retry, both tied to the original selection.
pub(crate) fn read_is_current(app: Option<Signal<AppState>>) -> impl Fn() -> bool {
    let authority = try_consume_context::<crate::features::authority_retirement::RootAuthority>();
    let root = authority.and_then(|a| a.capture().ok());
    let captured = app.map(|app| selected(&app.peek()));
    move || {
        (authority.is_none() || root.as_ref().is_some_and(|root| root.current()))
            && app.is_none_or(|app| app.try_peek().is_ok_and(|s| Some(selected(&s)) == captured))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum LoadFailure {
    Unavailable,
    Invalid(String),
}

async fn load_saved(
    current: &impl Fn() -> bool,
) -> Result<(DevicePreferences, Option<String>), LoadFailure> {
    // Retry storage errors, not bytes we already read and know are invalid.
    let raw = super::appearance::retry_device_read(|| async {
        if !current() {
            return Err(LoadFailure::Unavailable);
        }
        store::load(Record::Preferences)
            .await
            .map_err(|_| LoadFailure::Unavailable)
    })
    .await;
    decode_saved(raw)
}

pub(crate) fn decode_saved(
    raw: Result<Option<String>, LoadFailure>,
) -> Result<(DevicePreferences, Option<String>), LoadFailure> {
    let Some(saved) = raw? else {
        return Ok((DevicePreferences::default(), None));
    };
    let Ok(value) = serde_json::from_str::<DevicePreferences>(&saved) else {
        return Err(LoadFailure::Invalid(saved));
    };
    if value.validate().is_err() {
        return Err(LoadFailure::Invalid(saved));
    }
    Ok((value, Some(saved)))
}

fn use_device_state() -> DeviceExperience {
    let authority = try_consume_context::<crate::features::authority_retirement::RootAuthority>();
    use_context_provider(|| DeviceExperience {
        value: Signal::new(DevicePreferences::default()),
        ready: Signal::new(false),
        saving: Signal::new(false),
        error: Signal::new(None),
        failed_setting: Signal::new(None),
        load_failure: Signal::new(None),
        raw: Signal::new(None),
        owner: current_scope_id(),
        acquisition_permits: Signal::new(Vec::new()),
        authority,
    })
}
pub(crate) fn provide(app: Signal<AppState>) -> DeviceExperience {
    let device = use_device_state();
    use_drop(move || device.revoke_acquisitions());
    #[cfg(target_arch = "wasm32")]
    {
        let mut changed = use_signal(|| false);
        let mut listener = use_signal(|| None);
        use_effect(move || {
            listener.set(store::observe_preferences(move || changed.set(true)));
        });
        use_effect(move || {
            // Leave the change queued if a local save or read is still finishing.
            if changed() && !(device.saving)() {
                changed.set(false);
                let raw =
                    store::load_browser(Record::Preferences).map_err(|_| LoadFailure::Unavailable);
                device.accept_read(app, decode_saved(raw));
            }
        });
    }
    let selection = use_read_selection(Some(app));
    use_effect(move || {
        let _ = selection();
        if *device.ready.peek() || *device.saving.peek() || device.failed_setting.peek().is_some() {
            return;
        }
        let current = read_is_current(Some(app));
        spawn(async move {
            let result = load_saved(&current).await;
            if current() {
                device.accept_read(app, result);
            }
        });
    });
    device
}
impl DeviceExperience {
    fn accept_read(
        mut self,
        mut app: Signal<AppState>,
        result: Result<(DevicePreferences, Option<String>), LoadFailure>,
    ) {
        self.revoke_acquisitions();
        match result {
            Ok((value, raw)) => {
                apply_chat_defaults(&mut app.write(), value.chat);
                self.value.set(value);
                self.raw.set(raw);
                self.ready.set(true);
                self.load_failure.set(None);
            }
            Err(failure) => {
                self.ready.set(false);
                self.load_failure.set(Some(failure));
            }
        }
    }

    pub(crate) fn value(self) -> DevicePreferences {
        (self.value)()
    }
    /// Parent also calls synchronously before session/runtime retirement. A held
    /// native callback cannot outlive its acknowledged choices or owner.
    pub(crate) fn revoke_acquisitions(mut self) {
        if let Ok(permits) = self.acquisition_permits.try_peek() {
            for permit in permits.iter() {
                permit.revoke();
            }
        }
        if self.acquisition_permits.try_peek().is_ok() {
            self.acquisition_permits.set(Vec::new());
        }
    }
    /// Bounded live physical-effect custody. Save ACK, unknown save, explicit
    /// session retirement and root disposal revoke callbacks already queued on
    /// another native thread. Callers revoke when their last effect finishes.
    pub(crate) fn effect_permit(mut self) -> Option<crate::platform::notifications::Permit> {
        if !self.authority.is_some_and(|authority| authority.current())
            || !self.ready.try_peek().is_ok_and(|ready| *ready)
        {
            return None;
        }
        self.acquisition_permits.write().retain(|p| p.current());
        if self.acquisition_permits.peek().len() >= 8 {
            return None;
        }
        let permit = crate::platform::notifications::Permit::default();
        self.acquisition_permits.write().push(permit.clone());
        Some(permit)
    }
    pub(crate) fn change(self, app: Signal<AppState>, expected_revision: u64, change: Change) {
        self.change_after_save(app, expected_revision, change, || {});
    }

    pub(crate) fn change_after_save(
        self,
        app: Signal<AppState>,
        expected_revision: u64,
        change: Change,
        saved: impl FnOnce() + 'static,
    ) {
        let mut next = self.value.peek().clone();
        if !*self.ready.peek() || *self.saving.peek() || next.revision != expected_revision {
            return;
        }
        change.apply(&mut next);
        if next == *self.value.peek() {
            return;
        }
        next.revision = next_revision(next.revision);
        let previous = self.raw.peek().clone();
        let encoded = serde_json::to_string(&next);
        self.persist_at(app, next, None, saved, async move {
            let encoded = encoded.map_err(|_| "Device choices could not be encoded.".to_owned())?;
            store::save(Record::Preferences, previous, encoded).await
        });
    }
    #[cfg(test)]
    fn persist(
        self,
        app: Signal<AppState>,
        next: DevicePreferences,
        write: impl std::future::Future<Output = Result<(), String>> + 'static,
    ) {
        self.persist_at(app, next, None, || {}, write);
    }

    fn persist_at(
        mut self,
        mut app: Signal<AppState>,
        next: DevicePreferences,
        setting: Option<DeviceSetting>,
        saved: impl FnOnce() + 'static,
        write: impl std::future::Future<Output = Result<(), String>> + 'static,
    ) {
        if !*self.ready.peek()
            || *self.saving.peek()
            || next_revision(self.value.peek().revision) != next.revision
        {
            return;
        }
        let setting = setting.or_else(|| DeviceSetting::changed(&self.value.peek(), &next));
        if let Err(e) = next.validate() {
            self.failed_setting.set(setting);
            self.error.set(Some(e.into()));
            crate::features::notice::show(app, crate::features::appearance::SAVE_ERROR);
            return;
        }
        self.saving.set(true);
        self.error.set(None);
        self.failed_setting.set(None);
        crate::features::notice::withdraw(app, crate::features::appearance::SAVE_ERROR);
        let revision = self.value.peek().revision;
        Runtime::current().spawn(self.owner, async move {
            let result = write.await;
            if self.value.try_peek().is_err() || self.value.peek().revision != revision {
                return;
            }
            self.saving.set(false);
            match result {
                Ok(()) => {
                    self.revoke_acquisitions();
                    apply_chat_defaults(&mut app.write(), next.chat);
                    self.raw.set(serde_json::to_string(&next).ok());
                    self.value.set(next);
                    saved();
                }
                Err(e) => {
                    self.revoke_acquisitions();
                    self.error.set(Some(e));
                    self.failed_setting.set(setting);
                    self.ready.set(false);
                    crate::features::notice::show(app, crate::features::appearance::SAVE_ERROR);
                }
            }
        });
    }
    /// A user-confirmed reset may replace only the exact invalid saved record.
    pub(crate) fn reset_invalid(mut self, app: Signal<AppState>) {
        if *self.ready.peek() || *self.saving.peek() {
            return;
        }
        let Some(LoadFailure::Invalid(previous)) = self.load_failure.peek().clone() else {
            return;
        };
        let current = read_is_current(Some(app));
        if !current() {
            return;
        }
        self.saving.set(true);
        Runtime::current().spawn(self.owner, async move {
            let value = DevicePreferences::default();
            let result = match serde_json::to_string(&value) {
                Ok(raw) => store::save(Record::Preferences, Some(previous), raw.clone())
                    .await
                    .map(|()| (value, Some(raw)))
                    .map_err(|_| LoadFailure::Unavailable),
                Err(_) => Err(LoadFailure::Unavailable),
            };
            self.saving.set(false);
            if current() {
                self.accept_read(app, result);
            }
        });
    }

    /// Read again after a failed load or an unconfirmed save. Never repeats a write.
    pub(crate) fn reconcile(mut self, app: Signal<AppState>, view: Option<Signal<()>>) {
        if *self.saving.peek() {
            return;
        }
        let selection_current = read_is_current(Some(app));
        let current =
            move || selection_current() && view.is_none_or(|view| view.try_peek().is_ok());
        self.saving.set(true);
        Runtime::current().spawn(self.owner, async move {
            let result = load_saved(&current).await;
            self.saving.set(false);
            if current() {
                // A background refresh must not dismiss a local save failure.
                if view.is_some() && result.is_ok() {
                    self.error.set(None);
                    self.failed_setting.set(None);
                }
                self.accept_read(app, result);
            }
        });
    }
}

fn next_revision(revision: u64) -> u64 {
    // The exact saved bytes still guard the write when the revision rolls over.
    revision.checked_add(1).unwrap_or(1)
}

fn apply_chat_defaults(state: &mut AppState, choices: ChatPreferences) {
    state.chat.thinking = choices.thinking;
    state.chat.codemode_calls = choices.codemode_calls;
    if state.chat.tool_calls != choices.tool_calls {
        state.chat.tool_calls = choices.tool_calls;
        reset_tool_disclosure(&mut state.chat);
    }
}
/// A new tool view drops the calls and runs the reader opened one by one.
pub(crate) fn reset_tool_disclosure(chat: &mut crate::features::conversations::state::ChatState) {
    chat.opened_tool_runs.clear();
    chat.tool_overrides.clear();
    chat.tool_toggle_epoch = chat.tool_toggle_epoch.wrapping_add(1);
}
/// Composer callsites use this before preventing the platform's newline. Does
/// not mutate input or emulate editing; IME and native Undo stay authoritative.
pub(crate) fn submit_key(event: &KeyboardEvent, choices: ChatPreferences) -> bool {
    let modifiers = match choices.send_shortcut {
        SendShortcut::Enter => Modifiers::empty(),
        SendShortcut::ControlEnter => Modifiers::CONTROL,
    };
    super::draft::enter_key(event, modifiers)
}
/// An unconfirmed saved send preference cannot turn Enter into an accidental
/// submission. Leave native newline editing alone until this root has loaded.
pub(crate) fn submit_key_current(event: &KeyboardEvent) -> bool {
    let choices = match try_consume_context::<DeviceExperience>() {
        Some(device) if *device.ready.peek() => device.value.peek().chat,
        Some(_) => return false,
        None => return false,
    };
    submit_key(event, choices)
}
pub(crate) fn chat_choices() -> ChatPreferences {
    try_consume_context::<DeviceExperience>()
        .filter(|v| *v.ready.peek())
        .map(|v| v.value.peek().chat)
        .unwrap_or_default()
}
pub(crate) fn paste_attachments_allowed() -> bool {
    try_consume_context::<DeviceExperience>()
        .is_some_and(|v| *v.ready.peek() && v.value.peek().chat.paste_attachments)
}
pub(crate) fn clipboard_copy_allowed() -> bool {
    try_consume_context::<DeviceExperience>()
        .is_some_and(|v| *v.ready.peek() && v.value.peek().chat.clipboard_copy)
}
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_read_keeps_the_last_choices_and_records_the_load_failure() {
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            let mut device = use_device_state();
            let mut saved = DevicePreferences::default();
            saved.general.startup_machine = StartupMachine::Pinned("saved".into());
            device.value.set(saved.clone());
            device.accept_read(app, Err(LoadFailure::Unavailable));
            assert_eq!(*device.value.peek(), saved);
            assert!(!*device.ready.peek());
            assert!(matches!(
                device.load_failure.peek().as_ref(),
                Some(LoadFailure::Unavailable)
            ));
            assert!(device.error.peek().is_none() && device.failed_setting.peek().is_none());
            assert!(matches!(
                &*device.load_failure.peek(),
                Some(LoadFailure::Unavailable)
            ));
            rsx! {}
        }
        VirtualDom::new(scene).rebuild_in_place();
    }

    #[test]
    fn presentation_consumption_preserves_every_composer_byte_and_activity() {
        let mut state = AppState::default();
        state.chat.input = "Ω\r\n你好\n\n".into();
        state.chat.draft_activity.composition(true);
        let activity = state.chat.draft_activity.clone();
        let epoch = state.chat.attachment_epoch;
        apply_chat_defaults(
            &mut state,
            ChatPreferences {
                thinking: ThinkingView::Compressed,
                ..Default::default()
            },
        );
        assert_eq!(state.chat.input, "Ω\r\n你好\n\n");
        assert_eq!(state.chat.draft_activity, activity);
        assert_eq!(state.chat.attachment_epoch, epoch);
        assert_eq!(state.chat.thinking, ThinkingView::Compressed);
    }
    #[test]
    fn a_new_tool_view_drops_calls_opened_one_by_one() {
        use kanto_contracts::device_preferences::{CodemodeCallView, ToolCallView};
        let mut state = AppState::default();
        state.chat.tool_overrides.insert(3, (0, true));
        state.chat.opened_tool_runs.insert(3);
        let same = ChatPreferences {
            codemode_calls: CodemodeCallView::Script,
            ..Default::default()
        };
        apply_chat_defaults(&mut state, same);
        assert_eq!(state.chat.codemode_calls, CodemodeCallView::Script);
        assert_eq!(
            state.chat.tool_overrides.len(),
            1,
            "an unchanged view keeps them"
        );
        apply_chat_defaults(
            &mut state,
            ChatPreferences {
                tool_calls: ToolCallView::Compressed,
                ..same
            },
        );
        assert_eq!(state.chat.tool_calls, ToolCallView::Compressed);
        assert!(state.chat.tool_overrides.is_empty() && state.chat.opened_tool_runs.is_empty());
        assert_eq!(state.chat.tool_toggle_epoch, 1);
    }
    #[test]
    fn section_changes_cannot_overwrite_unrelated_sections() {
        let mut prefs = DevicePreferences::default();
        prefs.general.startup_machine = StartupMachine::Pinned("saved".into());
        let general = prefs.general.clone();
        let notifications = prefs.notifications;
        Change::Chat(ChatPreferences {
            thinking: ThinkingView::Compressed,
            ..Default::default()
        })
        .apply(&mut prefs);
        assert_eq!(prefs.general, general);
        assert_eq!(prefs.notifications, notifications);
    }
}
