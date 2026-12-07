mod phone;
use super::{
    bindings::{editable, MAX_BINDINGS},
    Bindings, Chord, Shortcuts,
};
use crate::{
    models::AppState,
    primitives::controls::{Button, Div, Input, Section},
};
use dioxus::prelude::*;
use kanto_frontend_shared::commands::shortcuts::{
    shortcut_spec, ShortcutAction, ShortcutPlatform, NAVIGATION_SHORTCUTS, SHORTCUTS,
};

#[derive(Clone, Copy, PartialEq)]
struct EditTarget {
    action: ShortcutAction,
    index: Option<usize>,
    remove: bool,
}

#[component]
pub(crate) fn ShortcutSettingsPanel(
    app: Signal<AppState>,
    #[props(default)] compact: bool,
) -> Element {
    if compact {
        return rsx! { phone::PhoneShortcutSettingsPanel { app } };
    }
    rsx! { DesktopShortcutSettingsPanel { app } }
}

#[component]
fn DesktopShortcutSettingsPanel(app: Signal<AppState>) -> Element {
    let shortcuts = use_context::<Shortcuts>();
    let mut query = use_signal(String::new);
    let mut editing = use_signal(|| None::<EditTarget>);
    let mut resetting = use_signal(|| false);
    let platform = crate::platform::input::shortcut_platform();
    let map = shortcuts.value.read().clone();
    let unavailable = !*shortcuts.ready.read() || *shortcuts.saving.read();
    let needle = query().trim().to_lowercase();
    let visible = desktop_settings_catalog()
        .copied()
        .filter(|spec| matches_search(spec, display_title(spec.action), &map, platform, &needle))
        .collect::<Vec<_>>();
    let groups: Vec<&'static str> = GROUPS
        .into_iter()
        .filter(|group| {
            visible
                .iter()
                .any(|spec| display_group(spec.action) == *group)
        })
        .collect();
    let last = groups.last().copied();
    let addable = desktop_settings_catalog().any(|spec| {
        editable(spec.action) && map.chords(spec.action, platform).len() < MAX_BINDINGS
    });
    let leader = map
        .chords(ShortcutAction::Leader, platform)
        .into_iter()
        .next();

    rsx! {
        h1 { "Keyboard shortcuts" }
        Div { class: "shortcut-search",
            span { class: "shortcut-search-icon", aria_hidden: "true", ShortcutIcon { kind: "search" } }
            Input { class: "shortcut-search-input", r#type: "search", aria_label: "Search keyboard shortcuts", placeholder: "Search keybindings", value: "{query}",
                oninput: move |event: FormEvent| query.set(event.value()),
            }
        }
        // As the mock: a section head and a card per group, "Add keybinding"
        // closing the last card, and "Restore defaults" as its own row at the end.
        Section { class: "shortcut-list", aria_label: "Keyboard shortcuts on this device", aria_busy: *shortcuts.saving.read(),
            if visible.is_empty() { p { class: "kanto-search-empty", role: "status", "No matching shortcuts." } }
            for group in groups {
                section { key: "{group}", class: "shortcut-group", aria_labelledby: "shortcut-group-{group_id(group)}",
                    h2 { id: "shortcut-group-{group_id(group)}", class: "shortcut-group-title", if group.is_empty() { "Leader key" } else { "{group}" } }
                    div { class: "settings-card",
            for spec in visible.iter().copied().filter(|spec| display_group(spec.action) == group) {
                Div { key: "{spec.action.id()}", id: "shortcut-{spec.action.id()}", tabindex: "-1", class: "shortcut-setting-row",
                    Div { class: "shortcut-copy", title: spec.description,
                        h3 { "{display_title(spec.action)}" }
                        if let Some(when) = shown_when(spec.action) {
                            p { class: "shortcut-when", "{when}" }
                        }
                    }
                    Div { class: "shortcut-bindings",
                        for (index, chord) in map.chords(spec.action, platform).into_iter().enumerate() {
                            Div { key: "{chord.label(platform)}", class: "shortcut-binding",
                                span { class: "shortcut-keys", aria_label: chord.label(platform),
                                    for key in chord.label(platform).split('+') { kbd { class: "shortcut-pill", "{key}" } }
                                }
                                if editable(spec.action) {
                                    Button { class: "shortcut-icon-button", r#type: "button", aria_label: if spec.action == ShortcutAction::Leader && index == 0 { "Edit Leader key".to_owned() } else { format!("Edit {} for {}", chord.label(platform), spec.title) }, title: "Edit shortcut", disabled: unavailable,
                                        onclick: move |_| editing.set(Some(EditTarget { action: spec.action, index: Some(index), remove: false })), ShortcutIcon { kind: "edit" }
                                    }
                                    if index == 0 && map.chords(spec.action, platform).len() < MAX_BINDINGS {
                                        Button { class: "shortcut-icon-button shortcut-add", r#type: "button", aria_label: "Add another shortcut for {spec.title}", title: "Add another shortcut", disabled: unavailable,
                                            onclick: move |_| editing.set(Some(EditTarget { action: spec.action, index: None, remove: false })), ShortcutIcon { kind: "add" }
                                        }
                                    }
                                    Button { class: "shortcut-icon-button shortcut-remove", r#type: "button", aria_label: "Remove {chord.label(platform)} for {spec.title}", title: "Remove shortcut", disabled: unavailable,
                                        onclick: move |_| editing.set(Some(EditTarget { action: spec.action, index: Some(index), remove: true })), ShortcutIcon { kind: "remove" } span { "Remove" }
                                    }
                                } else { span { class: "shortcut-built-in", title: "Escape always closes the top surface before stopping a run", "Default" } }
                            }
                        }
                        if map.chords(spec.action, platform).is_empty() {
                            Div { class: "shortcut-binding",
                                // A single-key command: the leader, then its key.
                                if let (Some(chord), Some(key)) = (leader.clone(), spec.action.leader_key()) {
                                    span { class: "shortcut-keys", aria_label: "{chord.label(platform)} then {key}",
                                        for part in chord.label(platform).split('+') { kbd { class: "shortcut-pill", "{part}" } }
                                    }
                                    span { class: "shortcut-or", "then" }
                                    span { class: "shortcut-keys",
                                        for part in leader_keys(key, platform) { kbd { class: "shortcut-pill", "{part}" } }
                                    }
                                } else {
                                    span { class: "shortcut-unassigned", "Unassigned" }
                                }
                                Button { class: "shortcut-icon-button", r#type: "button", aria_label: "Assign shortcut for {spec.title}", title: "Assign shortcut", disabled: unavailable,
                                    onclick: move |_| editing.set(Some(EditTarget { action: spec.action, index: None, remove: false })), ShortcutIcon { kind: "edit" }
                                }
                            }
                        }
                    }
                }
            }
                        if Some(group) == last {
                            crate::features::settings::kit::SkAddRow { label: "Add keybinding", disabled: unavailable || !addable,
                                on_click: move |_| {
                                    if let Some(spec) = desktop_settings_catalog().find(|spec| editable(spec.action) && shortcuts.value.peek().chords(spec.action, platform).len() < MAX_BINDINGS) {
                                        editing.set(Some(EditTarget { action: spec.action, index: None, remove: false }));
                                    }
                                } }
                        }
        }
            } }
            section { aria_label: "Restore",
                div { class: "settings-card",
                    crate::features::settings::kit::SkRow { title: "Restore defaults", meta: "Put every shortcut back the way it shipped",
                        disabled: unavailable, onclick: move |_| resetting.set(true) }
                }
            }
        }
        crate::primitives::motion::Presented { open: editing().is_some(),
        if let Some(target) = editing() {
            ShortcutEditor { key: "{target.action.id()}-{target.index:?}-{target.remove}", target, shortcuts, platform, on_close: move |_| editing.set(None) }
        }
        }
        crate::primitives::motion::Presented { open: resetting(),
        if resetting() {
            RestoreShortcuts { shortcuts, platform, on_close: move |_| resetting.set(false) }
        }
        }
    }
}

#[component]
fn RestoreShortcuts(
    shortcuts: Shortcuts,
    platform: ShortcutPlatform,
    on_close: EventHandler<()>,
) -> Element {
    let mut submitted = use_signal(|| false);
    let failed = use_signal(|| false);
    let notices = crate::features::notice::use_notices();
    use_effect(move || {
        if submitted() && !*shortcuts.saving.read() && !failed() {
            on_close.call(());
        }
    });
    rsx! {
        crate::features::settings_controls::SettingsModal {
            title: "Restore all shortcuts?", subtitle: "Your custom shortcuts are replaced.", open: true, on_close,
            footer: rsx! {
                Button { class: "settings-release-action", autofocus: true, onclick: move |_| on_close.call(()), "Cancel" }
                Button { class: "settings-release-action settings-primary", disabled: !*shortcuts.ready.read() || *shortcuts.saving.read(),
                    onclick: move |_| submitted.set(shortcuts.change(Bindings::default(), platform, notices, failed)),
                    "Restore"
                }
            },
        }
    }
}

fn matches_search(
    spec: &kanto_frontend_shared::commands::shortcuts::ShortcutSpec,
    title: &str,
    map: &Bindings,
    platform: ShortcutPlatform,
    needle: &str,
) -> bool {
    needle.is_empty()
        || format!(
            "{} {} {} {}",
            title,
            spec.description,
            spec.category,
            map.chords(spec.action, platform)
                .iter()
                .map(|chord| chord.label(platform))
                .collect::<Vec<_>>()
                .join(" ")
        )
        .to_lowercase()
        .contains(needle)
}

fn settings_catalog(
) -> impl Iterator<Item = &'static kanto_frontend_shared::commands::shortcuts::ShortcutSpec> {
    std::iter::once(shortcut_spec(ShortcutAction::Leader))
        .chain(SHORTCUTS.iter())
        .filter(|spec| spec.action != ShortcutAction::SearchProjects)
}

/// The desktop page lists every command, single-key ones too (mock
/// `commands`). Main chat keeps its key but has no row, as in the mock.
fn desktop_settings_catalog(
) -> impl Iterator<Item = &'static kanto_frontend_shared::commands::shortcuts::ShortcutSpec> {
    settings_catalog().chain(NAVIGATION_SHORTCUTS.iter().filter(|spec| {
        !matches!(
            spec.action,
            ShortcutAction::Leader | ShortcutAction::MainChat
        )
    }))
}

/// The desktop groups in order; "" is the Leader key's own group.
const GROUPS: [&str; 10] = [
    "",
    "General",
    "Navigation",
    "Chat",
    "Transcript",
    "Focus",
    "Tabs",
    "Website",
    "Editor",
    "Subagents",
];

fn group_id(group: &str) -> String {
    if group.is_empty() {
        "leader".into()
    } else {
        group.to_lowercase()
    }
}

fn display_group(action: ShortcutAction) -> &'static str {
    match action {
        ShortcutAction::Leader => "",
        ShortcutAction::CommandPalette
        | ShortcutAction::NewChat
        | ShortcutAction::AddProject
        | ShortcutAction::ToggleSidebar
        | ShortcutAction::OpenSettings
        | ShortcutAction::ShowShortcuts => "General",
        _ if shortcut_spec(action).category == "Runtime" => "Chat",
        _ => shortcut_spec(action).category,
    }
}
fn display_title(action: ShortcutAction) -> &'static str {
    match action {
        ShortcutAction::CommandPalette => "All commands",
        ShortcutAction::ToggleSidebar => "Sidebar",
        ShortcutAction::OpenSettings => "Settings",
        ShortcutAction::ShowShortcuts => "All shortcuts",
        ShortcutAction::SelectThinking => "Choose effort",
        ShortcutAction::ToggleReasoning => "Show thinking",
        _ if shortcut_spec(action).title == "Choose Main agent" => "Choose main agent",
        _ => shortcut_spec(action).title,
    }
}
/// The line under a row's title: none for Close, a single-key command or
/// one that always works.
fn shown_when(action: ShortcutAction) -> Option<&'static str> {
    let single_key = shortcut_spec(action).app_bindings.is_empty() && action.leader_key().is_some();
    let when = when_label(action);
    (action != ShortcutAction::SurfaceClose && !single_key && when != "Always").then_some(when)
}
/// Leader keys are caps; a capital letter is Shift plus the letter.
fn leader_keys(key: &str, platform: ShortcutPlatform) -> Vec<String> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), None) if letter.is_ascii_uppercase() => vec![
            if platform == ShortcutPlatform::MacOs {
                "⇧"
            } else {
                "Shift"
            }
            .into(),
            letter.to_string(),
        ],
        _ => vec![key.to_uppercase()],
    }
}
fn when_label(action: ShortcutAction) -> &'static str {
    match action {
        ShortcutAction::SurfaceClose => "Something is open",
        ShortcutAction::RunStop => "A run is going",
        _ if super::bindings::available_while_typing(action) => "Always",
        _ => "Not typing",
    }
}

#[component]
fn ShortcutEditor(
    target: EditTarget,
    shortcuts: Shortcuts,
    platform: ShortcutPlatform,
    on_close: EventHandler<()>,
) -> Element {
    let editor = use_binding_editor(target, shortcuts, platform, on_close);
    let BindingEditor {
        action,
        index,
        candidate,
        recording,
        error,
        ..
    } = editor;
    let title = display_title(action());
    let choices = desktop_settings_catalog()
        .filter(|spec| {
            editable(spec.action)
                && shortcuts.value.read().chords(spec.action, platform).len() < MAX_BINDINGS
        })
        .map(|spec| crate::components::shared::dropdown::DropdownOption {
            value: spec.action.id().into(),
            label: display_title(spec.action).into(),
        })
        .collect::<Vec<_>>();
    let busy = *shortcuts.saving.read();
    rsx! {
        crate::features::settings_controls::SettingsModal {
            title: if target.index.is_none() { "Add keybinding" } else { title }, open: true,
            hide_close: true,
            on_close,
            Div { class: "settings-shortcut-form",
                if target.index.is_none() {
                    label { class: "settings-provider-field", span { "Command" }
                        crate::components::shared::dropdown::Dropdown { value: action().id().to_owned(), options: choices, aria_label: "Command".to_owned(), searchable: true,
                            on_change: move |id: String| if let Some(spec) = desktop_settings_catalog().find(|spec| spec.action.id() == id) {
                                editor.select_command(spec.action);
                            }
                        }
                    }
                } else {
                    for (position, chord) in shortcuts.value.read().chords(action(), platform).into_iter().enumerate() {
                        Div { class: "settings-shortcut-binding",
                            Button { class: "settings-release-action", aria_pressed: index() == Some(position), onclick: move |_| { editor.select_binding(Some(position)); }, "{chord.label(platform)}" }
                            Button { class: "settings-release-action", disabled: busy, onclick: move |_| editor.remove(Some(position)), "Remove" }
                        }
                    }
                    if shortcuts.value.read().chords(action(), platform).len() < MAX_BINDINGS {
                        Button { class: "settings-release-action", onclick: move |_| { editor.select_binding(None); }, "Add shortcut" }
                    }
                }
                p { class: "sr-only", id: "shortcut-record-help", if target.index.is_none() { "Pick a command, then press the keys you want." } else { "Choose a binding, then press the keys you want." } }
                if recording() { Div { id: "shortcut-recorder", class: "shortcut-recorder", tabindex: "0", role: "button", autofocus: true, aria_label: "Record shortcut", aria_describedby: "shortcut-record-help",
                    onkeydown: move |event: KeyboardEvent| editor.record(event),
                    kbd { aria_live: "polite", if let Some(chord) = candidate() { "{chord.label(platform)}" } else { "Press shortcut…" } }
                }
                }
                if let Some(message) = error() { p { class: "mt-2 text-xs text-kanto-danger", role: "alert", "{message}" } }
                Div { class: "settings-modal-actions",
                    Button { class: "settings-release-action", onclick: move |_| on_close.call(()), "Cancel" }
                    Button { class: "sk-btn primary shortcut-save", disabled: busy || candidate().is_none(), onclick: move |_| editor.save(), if target.index.is_none() { "Add" } else { "Save" } }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct BindingEditor {
    shortcuts: Shortcuts,
    platform: ShortcutPlatform,
    action: Signal<ShortcutAction>,
    index: Signal<Option<usize>>,
    candidate: Signal<Option<Chord>>,
    recording: Signal<bool>,
    /// Why the recorded keys can't be used; shown under the recorder.
    error: Signal<Option<String>>,
    /// The last save didn't land, so the editor stays open.
    failed: Signal<bool>,
    notices: crate::features::notice::Notices,
    submitted: Signal<bool>,
}

fn use_binding_editor(
    target: EditTarget,
    mut shortcuts: Shortcuts,
    platform: ShortcutPlatform,
    on_close: EventHandler<()>,
) -> BindingEditor {
    let editor = BindingEditor {
        shortcuts,
        platform,
        action: use_signal(|| target.action),
        index: use_signal(|| target.index),
        candidate: use_signal(|| None::<Chord>),
        recording: use_signal(|| target.action != ShortcutAction::Leader || target.index.is_none()),
        error: use_signal(|| None::<String>),
        failed: use_signal(|| false),
        notices: crate::features::notice::use_notices(),
        submitted: use_signal(|| false),
    };
    use_hook(move || shortcuts.recording.set(true));
    use_drop(move || {
        if let Ok(mut recording) = shortcuts.recording.try_write() {
            *recording = false;
        }
    });
    use_effect(move || {
        if target.remove && !*editor.submitted.peek() && editor.error.peek().is_none() {
            editor.remove(target.index);
        }
    });
    use_effect(move || {
        if (editor.submitted)()
            && !(shortcuts.saving)()
            && (editor.error)().is_none()
            && !(editor.failed)()
        {
            on_close.call(());
        }
    });
    editor
}

impl BindingEditor {
    fn select_command(mut self, action: ShortcutAction) {
        self.action.set(action);
        self.index.set(None);
        self.candidate.set(None);
        self.error.set(None);
    }

    fn select_binding(mut self, index: Option<usize>) {
        self.index.set(index);
        self.candidate.set(None);
        self.error.set(None);
        self.recording.set(true);
        crate::primitives::focus::request("shortcut-recorder");
    }

    fn record(mut self, event: KeyboardEvent) {
        if matches!(event.key(), Key::Escape | Key::Tab) || event.code() == Code::Tab {
            return;
        }
        event.prevent_default();
        event.stop_propagation();
        if *self.shortcuts.saving.peek() {
            return;
        }
        if let Some(chord) = capture(&event) {
            self.submitted.set(false);
            match self.changed((self.index)(), Some(chord.clone())) {
                Ok(_) => {
                    self.candidate.set(Some(chord));
                    self.error.set(None);
                }
                Err(message) => {
                    self.candidate.set(None);
                    self.error.set(Some(message));
                }
            }
        }
    }

    fn changed(self, index: Option<usize>, chord: Option<Chord>) -> Result<Bindings, String> {
        self.shortcuts
            .value
            .peek()
            .changed((self.action)(), index, chord, self.platform)
    }

    fn submit(mut self, result: Result<Bindings, String>) {
        if *self.shortcuts.saving.peek() {
            return;
        }
        match result {
            Ok(map) => self.submitted.set(self.shortcuts.change(
                map,
                self.platform,
                self.notices,
                self.failed,
            )),
            Err(message) => self.error.set(Some(message)),
        }
    }

    fn save(self) {
        if let Some(chord) = (self.candidate)() {
            self.submit(self.changed((self.index)(), Some(chord)));
        }
    }

    fn remove(self, index: Option<usize>) {
        self.submit(self.changed(index, None));
    }

    fn restore(self) {
        let next = self
            .shortcuts
            .value
            .peek()
            .restored((self.action)(), self.platform);
        self.submit(next);
    }
}

fn capture(event: &KeyboardEvent) -> Option<Chord> {
    if event.is_composing() || event.is_auto_repeating() {
        return None;
    }
    let key = match event.key() {
        Key::Control
        | Key::Alt
        | Key::Shift
        | Key::Meta
        | Key::AltGraph
        | Key::Dead
        | Key::Unidentified
        | Key::Escape
        | Key::Tab => return None,
        Key::Character(key) => key.to_lowercase(),
        key => key.to_string(),
    };
    let modifiers = event.modifiers();
    Some(Chord {
        key,
        control: modifiers.contains(Modifiers::CONTROL),
        meta: modifiers.contains(Modifiers::META),
        alt: modifiers.contains(Modifiers::ALT),
        shift: modifiers.contains(Modifiers::SHIFT),
    })
}

#[component]
fn ShortcutIcon(kind: &'static str) -> Element {
    let path = match kind {
        "edit" => "m14 4 6 6M4 20l4-1L20 7a2.1 2.1 0 0 0-3-3L5 16z",
        "remove" => "M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7",
        "add" => "M12 5v14M5 12h14",
        "reset" => "M3 4v6h6M3 10a9 9 0 1 1 1 8",
        _ => "M21 21l-5-5M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0",
    };
    rsx! { svg { view_box: "0 0 24 24", "aria-hidden": "true", path { d: path } } }
}
