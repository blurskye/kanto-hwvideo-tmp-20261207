//! Device-local binding editor; validation and dispatch share the web's binding map.
use super::{
    layout::{
        add_row, card, chevron, icon_button, note, row, row_text, section_title, shortcut_feedback,
        ShortcutFeedback,
    },
    prefs,
};
use crate::{
    composer::input::{InputEvent, TextInput},
    dropdown,
    theme::{px, Theme},
};
use gpui::{
    anchored, div, point, prelude::*, AnchoredPositionMode, AnyElement, Bounds, ClickEvent,
    Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, Pixels, Render, Window,
};
use kanto_frontend_shared::commands::shortcut_bindings::{
    available_while_typing, canonical_named_key, editable, Bindings, Chord, Resolution,
    ShortcutSequence, MAX_BINDINGS, MAX_BINDINGS_BYTES,
};
use kanto_frontend_shared::commands::shortcuts::{
    shortcut_catalog, shortcut_spec, EffectiveBinding, ShortcutAction, ShortcutContext,
    ShortcutPlatform, NAVIGATION_SHORTCUTS,
};
use std::{
    cell::Cell,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, OnceLock, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

const SAVE_FAILURE: &str = "Couldn't save the shortcut.";
const PLATFORM: ShortcutPlatform = ShortcutPlatform::WindowsLinux;
pub(super) const CHANGED: &str = "Keyboard shortcuts changed.";
const NO_FILE: &str = "Couldn't locate device shortcuts.";

type ShortcutSnapshot = Result<Bindings, LoadError>;

#[derive(Clone, PartialEq, Eq)]
enum LoadError {
    Invalid(String),
    Unreadable {
        message: String,
        file: Option<FileStamp>,
    },
}

impl LoadError {
    fn message(self) -> String {
        match self {
            Self::Invalid(message) | Self::Unreadable { message, .. } => message,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    readonly: bool,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            created: metadata.created().ok(),
            readonly: metadata.permissions().readonly(),
            #[cfg(unix)]
            identity: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
        })
    }
}

struct ShortcutStore {
    path: Result<Option<PathBuf>, &'static str>,
    current: RwLock<ShortcutSnapshot>,
}

impl ShortcutStore {
    fn new(path: Result<Option<PathBuf>, &'static str>) -> Self {
        let current = match &path {
            Ok(Some(path)) => read_snapshot(path),
            Ok(None) => Ok(Bindings::default()),
            Err(error) => Err(LoadError::Invalid((*error).to_owned())),
        };
        Self {
            path,
            current: RwLock::new(current),
        }
    }

    fn bindings(&self) -> Result<Bindings, String> {
        self.snapshot().map_err(LoadError::message)
    }

    fn snapshot(&self) -> ShortcutSnapshot {
        self.current.read().expect("shortcut store lock").clone()
    }

    fn save(&self, expected: ShortcutSnapshot, next: Bindings) -> Result<(), String> {
        next.validate(PLATFORM)?;
        let raw = serde_json::to_vec(&next).map_err(|error| error.to_string())?;
        if raw.len() > MAX_BINDINGS_BYTES {
            return Err("Saved shortcuts exceed 4 KiB.".into());
        }
        let Some(path) = self.path.as_ref().map_err(|error| *error)? else {
            let mut current = self.current.write().expect("shortcut store lock");
            if *current != expected {
                return Err(CHANGED.into());
            }
            *current = Ok(next);
            return Ok(());
        };
        fs::create_dir_all(path.parent().ok_or(NO_FILE)?).map_err(save_error)?;
        // Lock a separate, stable file: the keymap itself is replaced by rename.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .map_err(save_error)?;
        lock.lock().map_err(save_error)?;
        let current = read_snapshot(path);
        if current != expected {
            *self.current.write().expect("shortcut store lock") = current;
            return Err(CHANGED.into());
        }
        // A reset can replace a still-unreadable file only if we can compare its metadata.
        if let Err(LoadError::Unreadable {
            message,
            file: None,
        }) = current
        {
            return Err(message);
        }
        write_bindings(path, &raw).map_err(save_error)?;
        *self.current.write().expect("shortcut store lock") = Ok(next);
        Ok(())
    }
}

fn read_snapshot(path: &Path) -> ShortcutSnapshot {
    match read_bindings(path) {
        Ok(result) => result.map_err(LoadError::Invalid),
        Err(error) => Err(LoadError::Unreadable {
            message: format!("Couldn't load device shortcuts: {error}"),
            file: FileStamp::read(path),
        }),
    }
}

fn save_error(error: io::Error) -> String {
    format!("Couldn't save device shortcuts: {error}")
}

fn read_bindings(path: &Path) -> io::Result<Result<Bindings, String>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Ok(Bindings::default()));
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BINDINGS_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BINDINGS_BYTES {
        return Ok(Err("Saved shortcuts exceed 4 KiB.".into()));
    }
    Ok(std::str::from_utf8(&bytes)
        .map_err(|_| "Saved shortcuts are not valid UTF-8.".to_owned())
        .and_then(|raw| Bindings::parse(raw, PLATFORM)))
}

fn write_bindings(path: &Path, raw: &[u8]) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let temporary = path.with_extension(format!("{}.{}.tmp", std::process::id(), now.as_nanos()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = file.write_all(raw).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn store() -> &'static Arc<ShortcutStore> {
    static STORE: OnceLock<Arc<ShortcutStore>> = OnceLock::new();
    STORE.get_or_init(|| {
        Arc::new(ShortcutStore::new(
            prefs::file()
                .map(|path| Some(path.with_file_name("desktop-shortcuts.json")))
                .ok_or(NO_FILE),
        ))
    })
}

pub(super) fn bindings() -> Result<Bindings, String> {
    store().bindings()
}

pub(super) fn save(expected: Bindings, next: Bindings) -> Result<(), String> {
    store().save(Ok(expected), next)
}
pub(crate) fn shortcut_label(action: ShortcutAction) -> Option<String> {
    let bindings = bindings().unwrap_or_default();
    bindings.label(action, PLATFORM).or_else(|| {
        let key = action.leader_key()?;
        let leader = bindings.label(ShortcutAction::Leader, PLATFORM)?;
        Some(format!("{leader} then {key}"))
    })
}

pub(crate) fn resolve_sequence(
    sequence: &mut ShortcutSequence,
    event: &KeyDownEvent,
    context: ShortcutContext,
) -> Resolution {
    let map = bindings().unwrap_or_default();
    resolve_with(&map, sequence, event, context)
}

fn resolve_with(
    map: &Bindings,
    sequence: &mut ShortcutSequence,
    event: &KeyDownEvent,
    context: ShortcutContext,
) -> Resolution {
    let stroke = &event.keystroke;
    let m = stroke.modifiers;
    let key = match (stroke.key.as_str(), m.shift) {
        (";", true) => ":".into(),
        ("/", true) => "?".into(),
        ("g", true) => "G".into(),
        _ => key_name(&stroke.key),
    };
    // GPUI's physical key names are used for chords; printable shifted keys
    // are used only for the second key of a Leader sequence.
    let physical = key_name(&stroke.key);
    let event_key = if m.control || m.alt || m.platform {
        &physical
    } else {
        &key
    };
    let chord = EffectiveBinding {
        key: event_key,
        control: m.control,
        meta: m.platform,
        alt: m.alt,
        shift: m.shift,
    };
    // Workspace cancels on changes to the actual GPUI focus handle.
    let context = if map
        .resolve(
            PLATFORM,
            ShortcutContext::default(),
            &physical,
            m.control,
            m.platform,
            m.alt,
            m.shift,
        )
        .is_some_and(uses_composer_keys)
    {
        ShortcutContext {
            editable: false,
            ..context
        }
    } else {
        context
    };
    sequence.resolve(map, PLATFORM, context, 0, chord, dispatches)
}

pub(crate) fn resolve(event: &KeyDownEvent, context: ShortcutContext) -> Resolution {
    resolve_sequence(&mut ShortcutSequence::default(), event, context)
}

fn dispatches(action: ShortcutAction) -> bool {
    action == ShortcutAction::Leader || crate::navigation::Command::from_shortcut(action).is_some()
}

fn uses_composer_keys(action: ShortcutAction) -> bool {
    use ShortcutAction::*;
    matches!(
        action,
        SelectModel | SelectMainAgent | SelectThinking | ToggleReasoning
    )
}

fn desktop_actions() -> impl Iterator<Item = ShortcutAction> {
    shortcut_catalog()
        .map(|spec| spec.action)
        .filter(|action| *action != ShortcutAction::Leader)
        .filter(|action| *action == ShortcutAction::SurfaceClose || dispatches(*action))
}

/// The mock's desktop groups, in its order, after the Leader key.
const GROUPS: &[&str] = &[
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

fn key_name(key: &str) -> String {
    if let Some(name) = canonical_named_key(key) {
        return name.into();
    }
    match key {
        "escape" => "Escape",
        "space" => " ",
        "control" => "Control",
        "alt" => "Alt",
        "shift" => "Shift",
        "meta" | "super" => "Meta",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        _ => {
            return if key.starts_with('f') && key[1..].parse::<u8>().is_ok() {
                key.to_uppercase()
            } else {
                key.to_lowercase()
            }
        }
    }
    .into()
}
struct Editor {
    action: ShortcutAction,
    index: Option<usize>,
    base: Bindings,
    adding: bool,
    commands_open: bool,
    picked: bool,
    draft: Vec<Chord>,
}
pub struct ShortcutsPage {
    store: Arc<ShortcutStore>,
    search: Entity<TextInput>,
    command_search: Entity<TextInput>,
    command_trigger: FocusHandle,
    command_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    command_highlight: usize,
    command_focus_pending: bool,
    command_turn: crate::motion::Transition,
    editor: Option<Editor>,
    resetting: Option<ShortcutSnapshot>,
    error: Option<String>,
    recorder: FocusHandle,
    focus_pending: bool,
    saving: bool,
}
impl ShortcutsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with_store(store().clone(), cx)
    }

    fn with_store(store: Arc<ShortcutStore>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx, "Search keybindings", false, false));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let command_search =
            cx.new(|cx| TextInput::new(cx, "Search command…", false, false).tab_stop());
        cx.subscribe(&command_search, |this, _, event: &InputEvent, cx| {
            let map = this.store.bindings().unwrap_or_default();
            let options = command_options(&map, this.command_search.read(cx).text());
            match event {
                InputEvent::Changed => this.command_highlight = 0,
                InputEvent::Up => this.command_highlight = this.command_highlight.saturating_sub(1),
                InputEvent::Down => {
                    this.command_highlight =
                        (this.command_highlight + 1).min(options.len().saturating_sub(1))
                }
                InputEvent::Submit => {
                    if let Some(action) = options.get(this.command_highlight) {
                        this.pick_command(*action, cx);
                    }
                }
            }
            cx.notify();
        })
        .detach();
        Self {
            store,
            search,
            command_search,
            command_trigger: cx.focus_handle().tab_stop(true),
            command_bounds: Rc::new(Cell::new(None)),
            command_highlight: 0,
            command_focus_pending: false,
            command_turn: crate::motion::Transition::new(0., crate::motion::FAST),
            editor: None,
            resetting: None,
            error: None,
            recorder: cx.focus_handle().tab_stop(true),
            focus_pending: false,
            saving: false,
        }
    }
    fn open(&mut self, action: ShortcutAction, adding: bool, cx: &mut Context<Self>) {
        let current = self.store.bindings();
        if self.saving || (editable(action) && current.is_err()) {
            return;
        }
        let base = current.unwrap_or_default();
        let draft = base.chords(action, PLATFORM);
        self.editor = Some(Editor {
            action,
            index: if adding || draft.is_empty() {
                None
            } else {
                Some(0)
            },
            base,
            adding,
            commands_open: false,
            picked: !adding,
            draft,
        });
        self.error = None;
        self.focus_pending = true;
        cx.notify();
    }
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.editor.is_some() || self.resetting.is_some();
        if self.editor.as_ref().is_some_and(|e| e.commands_open) {
            self.close_commands(cx);
        } else if open {
            self.close(cx);
        }
        open
    }
    fn open_commands(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.commands_open = true;
        }
        self.command_search
            .update(cx, |input, cx| input.set_text("", cx));
        self.command_highlight = 0;
        self.focus_pending = false;
        self.command_focus_pending = true;
        cx.notify();
    }
    fn close_commands(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.commands_open = false;
        }
        self.command_focus_pending = true;
        cx.notify();
    }
    fn pick_command(&mut self, action: ShortcutAction, cx: &mut Context<Self>) {
        self.open(action, true, cx);
        if let Some(editor) = &mut self.editor {
            editor.picked = true;
        }
    }
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.editor = None;
        self.command_focus_pending = false;
        self.resetting = None;
        self.error = None;
        cx.notify();
    }
    fn save_editor(&mut self, cx: &mut Context<Self>) {
        if !self.can_save() {
            return;
        }
        let Some(editor) = &self.editor else { return };
        let expected = Ok(editor.base.clone());
        let result = editor
            .base
            .with_chords(editor.action, editor.draft.clone(), PLATFORM);
        self.persist(expected, result, cx);
    }

    fn can_save(&self) -> bool {
        !self.saving
            && self.editor.as_ref().is_some_and(|editor| {
                editor.picked && editor.draft != editor.base.chords(editor.action, PLATFORM)
            })
    }

    fn persist(
        &mut self,
        expected: ShortcutSnapshot,
        result: Result<Bindings, String>,
        cx: &mut Context<Self>,
    ) {
        if self.saving {
            return;
        }
        let map = match result {
            Ok(map) => map,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.saving = true;
        self.error = None;
        cx.notify();
        let store = self.store.clone();
        let save = cx
            .background_executor()
            .spawn(async move { store.save(expected, map) });
        cx.spawn(async move |this, cx| {
            let result = save.await;
            this.update(cx, |page, cx| page.saved(result, cx)).ok();
        })
        .detach();
    }

    fn saved(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.saving = false;
        match result {
            Ok(()) => {
                self.close(cx);
                cx.refresh_windows();
            }
            Err(error) => {
                if error == CHANGED {
                    crate::toast::show(format!("{error} Open them again."), cx);
                } else {
                    crate::toast::show(SAVE_FAILURE, cx);
                }
                cx.notify();
            }
        }
    }

    fn command_menu(
        &self,
        bounds: Bounds<Pixels>,
        map: &Bindings,
        theme: Theme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let options = command_options(map, self.command_search.read(cx).text());
        let width = bounds.size.width.max(px(340.));
        let viewport = window.viewport_size();
        let below = viewport.height - bounds.bottom() - px(12.);
        let above = bounds.top() - px(12.);
        let up = below < px(220.) && above > below;
        let room = if up { above } else { below };
        let list_height = (px(330.)).min(room.max(px(160.)) - px(24.));
        let height = (px(28. * options.len() as f32 + 28. + 33. + 10.)).min(list_height + px(43.));
        let left = bounds
            .left()
            .min(viewport.width - width - px(12.))
            .max(px(12.));
        let top = if up {
            bounds.top() - height - px(5.)
        } else {
            bounds.bottom() + px(5.)
        };
        let mut rows = div()
            .id("shortcut-command-options")
            .max_h(list_height)
            .overflow_y_scroll();
        if !options.is_empty() {
            rows = rows.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.muted)
                    .child("Options"),
            );
        }
        for (index, action) in options.iter().copied().enumerate() {
            let selected = self
                .editor
                .as_ref()
                .is_some_and(|e| e.picked && e.action == action);
            rows = rows.child(
                shortcut_feedback(
                    div()
                        .id(("shortcut-command-choice", index))
                        .w_full()
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(4.))
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::NORMAL)
                        .child(crate::icons::icon(
                            crate::icons::KIT_LAYERS,
                            px(14.),
                            theme.muted,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(title(action)),
                        )
                        .child(
                            note(group(action), theme)
                                .text_size(px(12.))
                                .whitespace_nowrap(),
                        )
                        .when(selected, |s| {
                            s.child(crate::icons::icon(
                                crate::icons::KIT_CHECK,
                                px(14.),
                                theme.text,
                            ))
                        }),
                    if self.command_highlight == index {
                        theme.hover
                    } else {
                        gpui::transparent_black()
                    },
                    theme.hover,
                )
                .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                    if this.command_highlight != index {
                        this.command_highlight = index;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.pick_command(action, cx);
                    cx.stop_propagation();
                })),
            );
        }
        if options.is_empty() {
            rows = rows.child(note("No results found.", theme).p(px(16.)));
        }
        let menu = dropdown::surface(theme)
            .id("shortcut-command-menu")
            .w(width)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_commands(cx);
                    cx.stop_propagation();
                }
            }))
            .child(dropdown::search(self.command_search.clone(), theme))
            .child(rows);
        // The dialog already owns the deferred layer. Keep the input in that
        // layer's normal child tree, rather than a separate deferred sibling.
        anchored()
            .position_mode(AnchoredPositionMode::Window)
            .position(point(px(0.), px(0.)))
            .child(
                div()
                    .w(viewport.width)
                    .h(viewport.height)
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.close_commands(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(div().absolute().left(left).top(top).child(menu)),
            )
            .into_any_element()
    }
    fn capture(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.close(cx);
            cx.stop_propagation();
            return;
        }
        if self.saving {
            cx.stop_propagation();
            return;
        }
        if event.keystroke.key == "tab" || event.is_held {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        if !editor.picked || !editable(editor.action) {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let chord = Chord {
            key: key_name(&event.keystroke.key),
            control: modifiers.control,
            meta: modifiers.platform,
            alt: modifiers.alt,
            shift: modifiers.shift,
        };
        let mut draft = editor.draft.clone();
        let index = editor.index.unwrap_or(draft.len());
        if index == draft.len() {
            draft.push(chord);
        } else {
            draft[index] = chord;
        }
        match editor
            .base
            .with_chords(editor.action, draft.clone(), PLATFORM)
        {
            Ok(_) => {
                editor.index = Some(index);
                editor.draft = draft;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
        cx.stop_propagation();
        cx.notify();
    }
}

fn command_options(map: &Bindings, query: &str) -> Vec<ShortcutAction> {
    let query = query.trim().to_lowercase();
    GROUPS
        .iter()
        .flat_map(|&heading| desktop_actions().filter(move |&action| group(action) == heading))
        .filter(|&action| {
            editable(action)
                && map.chords(action, PLATFORM).len() < MAX_BINDINGS
                && format!("{} {}", title(action), group(action))
                    .to_lowercase()
                    .contains(&query)
        })
        .collect()
}

fn group(action: ShortcutAction) -> &'static str {
    match action {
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
fn title(action: ShortcutAction) -> &'static str {
    match action {
        ShortcutAction::CommandPalette => "All commands",
        ShortcutAction::ToggleSidebar => "Sidebar",
        ShortcutAction::OpenSettings => "Settings",
        ShortcutAction::ShowShortcuts => "All shortcuts",
        ShortcutAction::SurfaceClose => "Close",
        ShortcutAction::SelectMainAgent => "Choose main agent",
        ShortcutAction::SelectThinking => "Choose effort",
        ShortcutAction::ToggleReasoning => "Show thinking",
        ShortcutAction::ToggleTools => "Cycle tool view",
        _ => shortcut_spec(action).title,
    }
}
fn when(action: ShortcutAction) -> &'static str {
    match action {
        ShortcutAction::SurfaceClose => "",
        ShortcutAction::RunStop => "A run is going",
        _ if uses_composer_keys(action)
            || available_while_typing(action)
            || NAVIGATION_SHORTCUTS
                .iter()
                .any(|spec| spec.action == action) =>
        {
            ""
        }
        _ => "When not typing",
    }
}
/// The second line a row shows: none when the row reads "leader then key", as the mock.
fn when_shown(action: ShortcutAction, by_leader: bool) -> &'static str {
    if by_leader {
        ""
    } else {
        when(action)
    }
}
/// A leader key as caps: a letter shows as its capital, and a capital is Shift plus the letter.
fn leader_keys(key: &str) -> Vec<String> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), None) if letter.is_ascii_uppercase() => {
            vec!["Shift".to_owned(), letter.to_string()]
        }
        (Some(letter), None) => vec![letter.to_ascii_uppercase().to_string()],
        _ => vec![key.to_owned()],
    }
}
fn matches(action: ShortcutAction, map: &Bindings, query: &str) -> bool {
    format!(
        "{} {} {} {} {}",
        title(action),
        shortcut_spec(action).description,
        group(action),
        when(action),
        map.chords(action, PLATFORM)
            .iter()
            .map(|c| c.label(PLATFORM))
            .collect::<Vec<_>>()
            .join(" ")
    )
    .to_lowercase()
    .contains(&query.trim().to_lowercase())
}
fn button(id: impl Into<gpui::ElementId>, label: &str, theme: Theme) -> ShortcutFeedback {
    shortcut_feedback(
        icon_button(id, "", label, theme)
            .tab_index(0)
            .focus(move |style| style.border_color(theme.secondary)),
        gpui::transparent_black(),
        theme.hover,
    )
}
fn caps(chord: &Chord, theme: Theme) -> gpui::Div {
    key_caps(chord.label(PLATFORM).split('+'), theme)
}

fn key_caps<'a>(labels: impl IntoIterator<Item = &'a str>, theme: Theme) -> gpui::Div {
    let mut keys = div().flex().items_center().gap(px(3.));
    for key in labels {
        keys = keys.child(
            div()
                .min_w(px(20.))
                .h(px(20.))
                .px(px(6.))
                // The mock's keycaps inside a settings card: a soft fill, no border.
                .bg(theme.text.opacity(0.09))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.secondary)
                .child(key.to_owned()),
        );
    }
    keys
}
impl Render for ShortcutsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if self.focus_pending {
            self.focus_pending = false;
            window.focus(&self.recorder);
        }
        let commands_open = self.editor.as_ref().is_some_and(|e| e.commands_open);
        if self.command_focus_pending {
            self.command_focus_pending = false;
            // Workspace restores its root focus before this newly mounted field
            // joins the focus tree. Apply the request here, after that root check.
            if commands_open {
                window.focus(&self.command_search.read(cx).focus_handle(cx));
            } else {
                window.focus(&self.command_trigger);
            }
        }
        let command_turn =
            self.command_turn
                .draw(if commands_open { 0.5 } else { 0. }, theme.motion, window);
        let current = self.store.bindings();
        let map = current.as_ref().cloned().unwrap_or_default();
        let query = self.search.read(cx).text().to_owned();
        let can_add = current
            .as_ref()
            .is_ok_and(|map| !command_options(map, "").is_empty());
        let search_focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        // Like the mock: one full-width search; Add keybinding closes the last card and
        // Restore defaults is its own row at the end.
        let mut page = div().flex().flex_col().gap(px(32.)).child(
            div()
                .w_full()
                .h(px(32.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .border_1()
                .border_color(if search_focused {
                    theme.secondary
                } else {
                    theme.line_strong
                })
                .rounded(px(6.))
                .bg(theme.input)
                .text_size(px(13.))
                .child(crate::icons::icon(
                    crate::icons::KIT_SEARCH,
                    px(14.),
                    theme.muted,
                ))
                .child(div().flex_1().min_w_0().child(self.search.clone())),
        );
        if let Err(error) = &current {
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(note(error.clone(), theme))
                    .child(
                        button("shortcut-recover", "Restore defaults", theme).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.resetting = Some(this.store.snapshot());
                                this.error = None;
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }

        let leader = ShortcutAction::Leader;
        let mut found = matches(leader, &map, &query);
        if found {
            let mut keys = div().flex().items_center().gap(px(6.));
            let chords = map.chords(leader, PLATFORM);
            for (index, chord) in chords.iter().enumerate() {
                if index > 0 {
                    keys = keys.child(note("or", theme).text_size(px(11.)));
                }
                keys = keys.child(caps(chord, theme));
            }
            if chords.is_empty() {
                keys = keys.child(note("Unassigned", theme).text_size(px(12.)));
            }
            let leader_card = card(theme).child(
                shortcut_feedback(
                    row(theme, true)
                        .id(leader.id())
                        .child(row_text("Leader key", "", theme))
                        .child(keys)
                        .child(chevron(theme)),
                    gpui::transparent_black(),
                    theme.hover,
                )
                .when(current.is_err(), |s| s.disabled().opacity(0.5))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.open(ShortcutAction::Leader, false, cx);
                })),
            );
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(section_title("Leader key", theme))
                    .child(leader_card),
            );
        }
        let leader_chord = map.chords(leader, PLATFORM).first().cloned();
        let mut sections: Vec<(&str, gpui::Div)> = Vec::new();
        for &heading in GROUPS {
            let actions: Vec<_> = desktop_actions()
                .filter(|&action| group(action) == heading && matches(action, &map, &query))
                .collect();
            use crate::chat::markdown::{ADD_KEYS, ADD_TO_CHAT};
            let needle = query.trim().to_lowercase();
            let add_selection = heading == "Chat"
                && (ADD_TO_CHAT.to_lowercase().contains(&needle)
                    || ADD_KEYS.to_lowercase().contains(&needle));
            if actions.is_empty() && !add_selection {
                continue;
            }
            found = true;
            let mut rows = card(theme);
            for (position, action) in actions.iter().copied().enumerate() {
                let chords = map.chords(action, PLATFORM);
                let mut keys = div().flex().items_center().gap(px(6.));
                for (index, chord) in chords.iter().enumerate() {
                    if index > 0 {
                        keys = keys.child(note("or", theme).text_size(px(11.)));
                    }
                    keys = keys.child(caps(chord, theme));
                }
                let by_leader = chords
                    .is_empty()
                    .then(|| action.leader_key().zip(leader_chord.as_ref()))
                    .flatten();
                if let Some((key, leader)) = by_leader {
                    keys = keys
                        .child(caps(leader, theme))
                        .child(note("then", theme).text_size(px(12.)))
                        .child(key_caps(leader_keys(key).iter().map(String::as_str), theme));
                } else if chords.is_empty() {
                    keys = keys.child(note("Unassigned", theme).text_size(px(12.)));
                }
                if !editable(action) {
                    keys = keys.child(note("Default", theme).text_size(px(12.)).ml(px(6.)));
                }
                rows =
                    rows.child(
                        shortcut_feedback(
                            row(theme, position + 1 == actions.len() && !add_selection)
                                .id(action.id())
                                .when(!when_shown(action, by_leader.is_some()).is_empty(), |s| {
                                    s.min_h(px(56.))
                                })
                                .child(row_text(
                                    title(action),
                                    when_shown(action, by_leader.is_some()),
                                    theme,
                                ))
                                .child(keys)
                                .child(chevron(theme)),
                            gpui::transparent_black(),
                            theme.hover,
                        )
                        .when(current.is_err() && editable(action), |s| {
                            s.disabled().opacity(0.5)
                        })
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| this.open(action, false, cx),
                        )),
                    );
            }
            if add_selection {
                rows = rows.child(
                    row(theme, true)
                        .child(row_text(ADD_TO_CHAT, "", theme))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(key_caps(ADD_KEYS.split('+'), theme))
                                .child(note("Default", theme).text_size(px(12.))),
                        ),
                );
            }
            sections.push((heading, rows));
        }
        let composer_keys: Vec<_> = [
            ("Mention a file or agent", "In the composer", "@"),
            ("Remove a chip", "After a chip", "Backspace"),
        ]
        .into_iter()
        .filter(|(title, when, key)| {
            [*title, *when, *key].iter().any(|label| {
                label
                    .to_lowercase()
                    .contains(query.trim().to_lowercase().as_str())
            })
        })
        .collect();
        if !composer_keys.is_empty() {
            found = true;
            let mut rows = card(theme);
            for (index, (title, when, key)) in composer_keys.iter().copied().enumerate() {
                rows = rows.child(
                    row(theme, index + 1 == composer_keys.len())
                        .min_h(px(56.))
                        .child(row_text(title, when, theme))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(key_caps([key], theme))
                                .child(note("Default", theme).text_size(px(12.))),
                        ),
                );
            }
            sections.push(("Composer", rows));
        }
        let last = sections.len();
        for (index, (heading, mut rows)) in sections.into_iter().enumerate() {
            if index + 1 == last {
                rows = rows.child(
                    add_row("shortcut-add", "Add keybinding", theme)
                        .border_t_1()
                        .border_color(theme.line)
                        .when(!can_add, |s| s.opacity(0.5).cursor_default())
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if let Ok(map) = this.store.bindings() {
                                if let Some(action) = command_options(&map, "").first() {
                                    this.open(*action, true, cx);
                                }
                            }
                        })),
                );
            }
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(section_title(heading, theme))
                    .child(rows),
            );
        }
        if !found {
            page = page.child(note("No matching shortcuts.", theme));
        }
        page = page.child(
            card(theme).child(
                row(theme, true)
                    .id("shortcut-reset")
                    .min_h(px(56.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .child(row_text(
                        "Restore defaults",
                        "Put every shortcut back the way it shipped",
                        theme,
                    ))
                    .child(chevron(theme))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.resetting = Some(this.store.snapshot());
                        this.error = None;
                        cx.notify();
                    })),
            ),
        );
        if let Some(editor) = &self.editor {
            let action = editor.action;
            let built_in = !editable(action);
            let mut body = div().flex().flex_col();
            if editor.adding {
                let trigger = div()
                    .id("shortcut-command")
                    .track_focus(&self.command_trigger)
                    .focus(move |style| style.border_color(theme.secondary))
                    .relative()
                    .w_full()
                    .h(px(28.))
                    .mt(px(6.))
                    .pl(px(10.))
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .border_1()
                    .border_color(theme.line_strong)
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(if editor.picked {
                                title(action)
                            } else {
                                "Select a command"
                            }),
                    )
                    .child(
                        gpui::svg()
                            .path(crate::icons::KIT_CHEVRON)
                            .size(px(14.))
                            .flex_none()
                            .text_color(theme.muted)
                            .with_transformation(gpui::Transformation::rotate(gpui::percentage(
                                command_turn,
                            ))),
                    )
                    .child({
                        let bounds = self.command_bounds.clone();
                        gpui::canvas(
                            |_, _, _| {},
                            move |rect, _, _, _| {
                                // The inset canvas measures the padding box; include
                                // the trigger\'s one-pixel border in its anchor bounds.
                                bounds.set(Some(rect.dilate(px(1.))));
                            },
                        )
                        .absolute()
                        .inset_0()
                    });
                body = body.child(note("Command", theme)).child(
                    shortcut_feedback(
                        trigger,
                        if commands_open {
                            theme.hover
                        } else {
                            gpui::transparent_black()
                        },
                        theme.hover,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        if this.editor.as_ref().is_some_and(|e| e.commands_open) {
                            this.close_commands(cx);
                        } else {
                            this.open_commands(window, cx);
                        }
                    }))
                    .on_key_down(cx.listener(
                        |this, event: &KeyDownEvent, window, cx| {
                            if matches!(
                                event.keystroke.key.as_str(),
                                "down" | "up" | "enter" | "space"
                            ) {
                                this.open_commands(window, cx);
                                cx.stop_propagation();
                            }
                        },
                    )),
                );
            } else if built_in {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .children(editor.draft.iter().map(|chord| {
                            div()
                                .px(px(8.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(theme.selected)
                                .font_family(theme.mono)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(theme.secondary)
                                .child(chord.label(PLATFORM))
                        }))
                        .child(note("Default", theme).text_size(px(12.))),
                );
            } else {
                let mut list = div().flex().flex_col().gap(px(16.));
                for (position, chord) in editor.draft.iter().enumerate() {
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                button(
                                    ("shortcut-existing", position),
                                    &chord.label(PLATFORM),
                                    theme,
                                )
                                .when(editor.index == Some(position), |s| {
                                    s.border_color(theme.text)
                                })
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        if let Some(e) = &mut this.editor {
                                            e.index = Some(position);
                                        }
                                        this.error = None;
                                        this.focus_pending = true;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(div().flex_1())
                            .child(
                                button(("shortcut-remove", position), "Remove", theme)
                                    .foreground(theme.secondary, theme.text)
                                    .border_color(gpui::transparent_black())
                                    .text_color(theme.secondary)
                                    .when(self.saving, |s| s.disabled())
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        if this.saving {
                                            return;
                                        }
                                        if let Some(e) = &mut this.editor {
                                            e.draft.remove(position);
                                            e.index =
                                                if e.draft.is_empty() { None } else { Some(0) };
                                        }
                                        this.error = None;
                                        this.focus_pending = true;
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                if editor.draft.len() < MAX_BINDINGS && !self.saving {
                    list = list.child(button("shortcut-another", "Add shortcut", theme).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            if let Some(e) = &mut this.editor {
                                e.index = None;
                            }
                            this.error = None;
                            this.focus_pending = true;
                            cx.notify();
                        }),
                    ));
                }
                body = body.child(list);
            }
            if !built_in {
                let captured = editor
                    .index
                    .filter(|_| editor.adding)
                    .and_then(|index| editor.draft.get(index));
                let label = if let Some(chord) = captured {
                    chord.label(PLATFORM)
                } else if editor.index.is_none() {
                    "Press keys to add…".into()
                } else {
                    "Press keys to replace…".into()
                };
                body = body.child(
                    shortcut_feedback(
                        div()
                            .id("shortcut-recorder")
                            .track_focus(&self.recorder)
                            .focus(move |style| style.border_color(theme.secondary))
                            .on_key_down(cx.listener(Self::capture))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.focus_pending = true;
                                cx.notify();
                            }))
                            .min_h(px(56.))
                            .mt(px(12.))
                            .p(px(12.))
                            .border_1()
                            .border_dashed()
                            .border_color(theme.line_strong)
                            .rounded(px(10.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(theme.mono)
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .text_color(theme.secondary)
                            .when(!editor.picked, |s| s.opacity(0.5))
                            .child(label),
                        gpui::transparent_black(),
                        gpui::transparent_black(),
                    )
                    .when(!editor.picked, |s| s.disabled()),
                );
            }
            if let Some(error) = &self.error {
                body = body.child(
                    note(error.clone(), theme)
                        .text_color(theme.danger)
                        .mt(px(8.)),
                );
            }
            let mut footer = div().flex().items_center().gap(px(8.));
            if !editor.adding && !built_in {
                let custom = editor.base.is_custom(action);
                footer = footer.child(
                    button("shortcut-restore", "Restore default", theme)
                        .when(!custom || self.saving, |s| s.disabled().opacity(0.5))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !custom {
                                return;
                            }
                            if let Some(editor) = &this.editor {
                                let expected = Ok(editor.base.clone());
                                let result = editor.base.restored(action, PLATFORM);
                                this.persist(expected, result, cx);
                            }
                        })),
                );
            }
            footer = footer.child(div().flex_1());
            if !built_in {
                let can_save = self.can_save();
                footer = footer
                    .child(
                        button("shortcut-cancel", "Cancel", theme)
                            .when(self.saving, |s| s.disabled())
                            .min_w(px(64.))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
                    )
                    .child(
                        shortcut_feedback(
                            icon_button(
                                "shortcut-save",
                                "",
                                if editor.adding { "Add" } else { "Save" },
                                theme,
                            )
                            .min_w(px(64.))
                            .border_color(if can_save {
                                theme.text
                            } else {
                                theme.line_strong
                            })
                            .text_color(if can_save { theme.bg } else { theme.muted })
                            .when(!can_save, |s| s.cursor_default()),
                            if can_save {
                                theme.text
                            } else {
                                gpui::transparent_black()
                            },
                            if can_save {
                                crate::motion::mix(theme.text, theme.bg, 0.12)
                            } else {
                                gpui::transparent_black()
                            },
                        )
                        .when(can_save, |s| {
                            s.tab_index(0)
                                .focus(move |style| style.border_color(theme.secondary))
                        })
                        .when(!can_save, |s| s.disabled())
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                if can_save {
                                    this.save_editor(cx);
                                }
                            },
                        )),
                    );
            }
            page = page.child(super::modal::shortcut(
                if editor.adding {
                    "Add keybinding"
                } else {
                    title(action)
                },
                Some(body.into_any_element()),
                (!built_in).then(|| footer.into_any_element()),
                self.command_bounds
                    .get()
                    .filter(|_| commands_open)
                    .map(|bounds| self.command_menu(bounds, &map, theme, window, cx)),
                theme,
                window,
                cx,
                Self::close,
            ));
        }
        if self.resetting.is_some() {
            let footer = div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    button("shortcut-reset-cancel", "Cancel", theme)
                        .min_w(px(64.))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
                )
                .child(
                    button("shortcut-reset-confirm", "Restore", theme)
                        .min_w(px(64.))
                        .text_color(theme.danger)
                        .border_color(gpui::transparent_black())
                        .when(self.saving, |s| s.disabled())
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if let Some(expected) = this.resetting.clone() {
                                this.persist(expected, Ok(Bindings::default()), cx);
                            }
                        })),
                );
            let body = self.error.as_ref().map(|error| {
                note(error.clone(), theme)
                    .text_color(theme.danger)
                    .into_any_element()
            });
            page = page.child(super::modal::shortcut(
                "Restore all shortcuts?",
                body,
                Some(footer.into_any_element()),
                None,
                theme,
                window,
                cx,
                Self::close,
            ));
        }
        page
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn test_page(cx: &mut Context<ShortcutsPage>) -> ShortcutsPage {
        ShortcutsPage::with_store(Arc::new(ShortcutStore::new(Ok(None))), cx)
    }
    #[test]
    fn editor_uses_shared_titles_context_and_default_keys() {
        assert_eq!(group(ShortcutAction::CommandPalette), "General");
        assert_eq!(group(ShortcutAction::SelectModel), "Chat");
        assert_eq!(title(ShortcutAction::SurfaceClose), "Close");
        assert_eq!(title(ShortcutAction::CommandPalette), "All commands");
        assert_eq!(when(ShortcutAction::RunStop), "A run is going");
        assert_eq!(
            Bindings::default()
                .label(ShortcutAction::NewChat, PLATFORM)
                .as_deref(),
            Some("Ctrl+Shift+O")
        );
        assert_eq!(key_name("enter"), "Enter");
        assert_eq!(key_name("f12"), "F12");
    }
    #[test]
    fn search_filters_rows() {
        let map = Bindings::default();
        let found: Vec<_> = desktop_actions()
            .filter(|&action| matches(action, &map, "  SEARCH CHATS  "))
            .collect();
        assert_eq!(found, [ShortcutAction::SearchChats]);
    }
    #[test]
    fn restore_default_puts_the_default_key_back() {
        let action = ShortcutAction::NewChat;
        let map = Bindings::default()
            .changed(
                action,
                Some(0),
                Some(Chord {
                    key: "F12".into(),
                    control: true,
                    alt: true,
                    meta: false,
                    shift: false,
                }),
                PLATFORM,
            )
            .unwrap();
        let restored = map.restored(action, PLATFORM).unwrap();
        assert_eq!(
            restored.label(action, PLATFORM).as_deref(),
            Some("Ctrl+Shift+O")
        );
        assert!(!restored.is_custom(action));
    }
    #[test]
    fn command_picker_searches_titles_and_category_hints() {
        let map = Bindings::default();
        assert_eq!(
            command_options(&map, "  MODEL  "),
            [ShortcutAction::SelectModel]
        );
        assert_eq!(
            command_options(&map, "Navigation"),
            [ShortcutAction::SearchChats, ShortcutAction::OpenDashboard]
        );
        // As in the mock's command picker, which searches labels and their group.
        assert_eq!(
            command_options(&map, "Close"),
            [ShortcutAction::CloseTab, ShortcutAction::CloseFile]
        );
    }
    #[gpui::test]
    fn command_picker_types_and_enter_selects(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.bind_keys(crate::composer::input::key_bindings()));
        let (page, cx) = cx.add_window_view(|_, cx| test_page(cx));
        page.update(cx, |page, cx| page.open(ShortcutAction::NewChat, true, cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            page.update(cx, |page, cx| page.open_commands(window, cx));
            // Reproduce the workspace root check before the new field is mounted.
            window.focus(&cx.focus_handle());
        });
        cx.run_until_parked();
        cx.simulate_input("model");
        page.read_with(cx, |page, cx| {
            assert_eq!(page.command_search.read(cx).text(), "model");
            assert_eq!(
                command_options(&page.store.bindings().unwrap(), "model"),
                [ShortcutAction::SelectModel]
            );
        });
        cx.simulate_keystrokes("enter");
        page.read_with(cx, |page, _| {
            let editor = page.editor.as_ref().unwrap();
            assert!(editor.picked && !editor.commands_open);
            assert_eq!(editor.action, ShortcutAction::SelectModel);
        });
    }
    #[gpui::test]
    fn leader_editor_keeps_changes_on_failure_and_locks_save_while_pending(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            crate::toast::install(cx);
        });
        let page = cx.new(test_page);
        page.update(cx, |page, cx| {
            let action = ShortcutAction::Leader;
            page.open(action, false, cx);
            let chord = Chord {
                key: "F12".into(),
                control: true,
                alt: true,
                meta: false,
                shift: false,
            };
            page.editor.as_mut().unwrap().draft = vec![chord];
            assert!(page.can_save());
            let editor = page.editor.as_ref().unwrap();
            let map = editor
                .base
                .with_chords(action, editor.draft.clone(), PLATFORM)
                .unwrap();
            let map = Bindings::parse(&serde_json::to_string(&map).unwrap(), PLATFORM).unwrap();
            let evt = |keys| KeyDownEvent {
                keystroke: gpui::Keystroke::parse(keys).unwrap(),
                is_held: false,
            };
            let mut sequence = ShortcutSequence::default();
            let mut resolve =
                |keys| resolve_with(&map, &mut sequence, &evt(keys), ShortcutContext::default());
            assert_eq!(resolve("ctrl-space"), Resolution::Pass);
            assert_eq!(resolve("ctrl-alt-f12"), Resolution::LeaderPending);
            assert_eq!(resolve("n"), Resolution::Action(ShortcutAction::NewChat));
            page.saving = true;
            assert!(!page.can_save());
            page.saved(Err("private I/O error".into()), cx);
            assert_eq!(page.error, None);
            assert_eq!(crate::toast::shown(cx).as_deref(), Some(SAVE_FAILURE));
            assert!(page.can_save());
            page.saved(Ok(()), cx);
            assert!(page.editor.is_none());
        });
    }

    #[gpui::test]
    fn list_and_recorder_render(cx: &mut gpui::TestAppContext) {
        let page = cx.add_window(|_, cx| test_page(cx));
        page.update(cx, |page, window, cx| {
            let _ = page.render(window, cx);
            page.open(ShortcutAction::NewChat, false, cx);
            let _ = page.render(window, cx);
            page.open(ShortcutAction::SurfaceClose, false, cx);
            let _ = page.render(window, cx);
            page.open(ShortcutAction::NewChat, true, cx);
            page.editor.as_mut().unwrap().commands_open = true;
            page.pick_command(ShortcutAction::SelectModel, cx);
            let editor = page.editor.as_ref().unwrap();
            assert!(editor.picked && !editor.commands_open);
            assert_eq!(editor.action, ShortcutAction::SelectModel);
            let _ = page.render(window, cx);
        })
        .unwrap();
    }
}
