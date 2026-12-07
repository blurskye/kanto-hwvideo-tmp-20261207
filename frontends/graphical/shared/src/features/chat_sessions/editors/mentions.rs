//! Desktop web mention completion and the matching textarea paint layer.
use kanto_frontend_shared::conversations::chips::{self, Chip, ChipDraft, ChipKind, LineRange};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mention {
    range: Range<usize>,
    query: String,
    lines: Option<LineRange>,
}

fn mention_at(text: &str, caret: usize) -> Option<Mention> {
    let before = text.get(..caret)?;
    let start = before
        .rfind(char::is_whitespace)
        .map_or(0, |at| at + before[at..].chars().next().unwrap().len_utf8());
    let word = before[start..].strip_prefix('@')?;
    if word.contains('@') {
        return None;
    }
    let (query, lines) = if let Some((query, suffix)) = word.split_once('#') {
        let line = |value: &str| -> Option<u32> {
            let digits = value.strip_prefix('L').unwrap_or(value);
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            digits.parse().ok().filter(|&line| line > 0)
        };
        let (first, last) = suffix.split_once('-').unwrap_or((suffix, suffix));
        let lines = line(first)
            .zip(line(last))
            .filter(|(first, last)| first <= last)?;
        (query, Some(lines))
    } else {
        (word, None)
    };
    Some(Mention {
        range: start..caret,
        query: query.to_lowercase(),
        lines,
    })
}

fn rank_files<'a>(paths: &'a [String], query: &str) -> Vec<&'a str> {
    if query.is_empty() {
        return paths.iter().take(8).map(String::as_str).collect();
    }
    let mut ranked: Vec<_> = paths
        .iter()
        .filter_map(|path| {
            let full = path.to_lowercase();
            let name = full.rsplit('/').next().unwrap_or_default();
            let rank = if name.starts_with(query) {
                0
            } else if name.contains(query) {
                1
            } else if full.contains(query) {
                2
            } else {
                let mut letters = full.chars();
                if !query
                    .chars()
                    .all(|letter| letters.any(|candidate| candidate == letter))
                {
                    return None;
                }
                3
            };
            Some((rank, path.as_str()))
        })
        .collect();
    ranked.sort_by_key(|(rank, path)| (*rank, path.encode_utf16().count()));
    ranked.into_iter().take(8).map(|(_, path)| path).collect()
}

/// The browser edits pill tokens, while every saved draft and submission uses
/// the same readable text. Retain tokens from native Undo until an outside edit
/// replaces the draft.
#[derive(Default)]
pub(super) struct Draft {
    markdown: String,
    shown: String,
    known: Vec<Chip>,
    recalled: Option<usize>,
}

impl Draft {
    pub(super) fn restore(&mut self, markdown: &str) -> &str {
        if self.markdown != markdown {
            let ChipDraft { text, chips } = chips::parse(markdown);
            self.markdown = markdown.into();
            self.shown = text;
            self.known = chips;
            self.recalled = None;
        }
        &self.shown
    }

    pub(super) fn input(&mut self, shown: String) -> String {
        self.markdown = chips::expand(&shown, &self.known);
        self.shown = shown;
        self.recalled = None;
        self.markdown.clone()
    }

    fn insert(&mut self, selection: Range<usize>, kind: ChipKind) -> (Range<usize>, String) {
        let chip = Chip::new(kind, &self.known);
        let mut next = self.shown.clone();
        let end = chips::insert_token(&mut next, selection.clone(), &chip)
            .expect("selection comes from this draft");
        self.known.push(chip);
        (selection.clone(), next[selection.start..end].into())
    }

    fn paste(&mut self, selection: Range<usize>, text: &str) -> Option<(Range<usize>, String)> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let copies: Vec<_> = chips::spans(&text, &self.known)
            .into_iter()
            .map(|(range, chip)| (range, chip.kind.clone()))
            .collect();
        if copies.is_empty() && !chips::is_large_paste(&text) {
            return None;
        }
        let selection = if selection.is_empty() {
            selection
        } else {
            self.deletion(selection.clone(), false).unwrap_or(selection)
        };
        if copies.is_empty() {
            return Some(self.insert(selection, ChipKind::Paste { text }));
        }
        // The clipboard can contain tokens from this same editor. Give each
        // pasted chip its own token so edits and notes do not affect the source.
        let mut text = text;
        for (range, kind) in copies.into_iter().rev() {
            let copy = Chip::new(kind, &self.known);
            text.replace_range(range, copy.token());
            self.known.push(copy);
        }
        Some((selection, text))
    }

    fn peek_edit(&self, token: &str, expand: bool) -> Option<(Range<usize>, String)> {
        let (mut range, chip) = chips::spans(&self.shown, &self.known)
            .into_iter()
            .find(|(_, chip)| chip.token() == token)?;
        if expand {
            let ChipKind::Paste { text } = &chip.kind else {
                return None;
            };
            Some((range, text.clone()))
        } else {
            range.end += usize::from(self.shown[range.end..].starts_with(' '));
            Some((range, String::new()))
        }
    }

    fn recall<'a>(
        &mut self,
        mut prompts: impl Iterator<Item = &'a str>,
        older: bool,
        caret: usize,
    ) -> Option<&str> {
        let before = self.shown.get(..caret)?;
        let after = self.shown.get(caret..)?;
        let next = if older
            && !before.contains('\n')
            && (self.shown.is_empty() || self.recalled.is_some())
        {
            Some(self.recalled.map_or(0, |index| index + 1))
        } else if !older && !after.contains('\n') {
            self.recalled?.checked_sub(1)
        } else {
            return None;
        };
        let markdown = match next {
            Some(index) => prompts.nth(index)?,
            None => "",
        };
        self.restore(markdown);
        self.recalled = next;
        Some(&self.markdown)
    }

    fn deletion(&self, mut selection: Range<usize>, backward: bool) -> Option<Range<usize>> {
        let mut hit = false;
        for (range, _) in chips::spans(&self.shown, &self.known) {
            let trailing = usize::from(self.shown[range.end..].starts_with(' '));
            let adjacent = if backward {
                range.start < selection.start && selection.start <= range.end + trailing
            } else {
                range.contains(&selection.start)
            };
            if (selection.is_empty() && adjacent)
                || (selection.start < range.end && range.start < selection.end)
            {
                selection.start = selection.start.min(range.start);
                selection.end = selection.end.max(range.end + trailing);
                hit = true;
            }
        }
        hit.then_some(selection)
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) mod browser {
    use super::*;
    use crate::{
        features::{
            conversations::{
                composer::slash::CompletionList,
                state::{ChatState, MessageRole},
            },
            draft::Edit,
            run_view::Source,
            session::OwnerIdentity,
        },
        models::AppState,
    };
    use dioxus::prelude::*;
    use kanto_client::project_files::ProjectFilesConnection;
    use kanto_contracts::projects::file_tree::{
        DirectoryListing, DirectoryTarget, EntryKind, ListDirectory, MAX_PAGE_ENTRIES,
        MAX_SCAN_ENTRIES,
    };
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};
    use wasm_bindgen::{closure::Closure, JsCast};
    use web_sys::{HtmlDocument, HtmlElement, HtmlTextAreaElement};

    // The native event is needed synchronously, while the browser still grants
    // access to the clipboard and the default insertion can still be prevented.
    pub(in super::super) struct PasteListener {
        field: HtmlTextAreaElement,
        callback: Closure<dyn FnMut(web_sys::ClipboardEvent)>,
    }

    impl PasteListener {
        pub(in super::super) fn attach(
            mounted: MountedEvent,
            paste: Callback<web_sys::ClipboardEvent>,
        ) -> Option<Self> {
            use dioxus::web::WebEventExt;
            let field = mounted
                .try_as_web_event()?
                .dyn_into::<HtmlTextAreaElement>()
                .ok()?;
            let callback: Closure<dyn FnMut(web_sys::ClipboardEvent)> =
                Closure::new(move |event| paste.call(event));
            field
                .add_event_listener_with_callback("paste", callback.as_ref().unchecked_ref())
                .ok()?;
            Some(Self { field, callback })
        }
    }

    impl Drop for PasteListener {
        fn drop(&mut self) {
            let _ = self.field.remove_event_listener_with_callback(
                "paste",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }

    #[derive(Clone)]
    pub(in super::super) struct Menu {
        field: String,
        pub list: String,
        current: Signal<Option<Mention>>,
        index: Signal<usize>,
        dismissed: Signal<bool>,
        rows: Vec<ChipKind>,
        draft: Rc<RefCell<Draft>>,
        peek: Signal<Option<String>>,
        focus_note: Signal<bool>,
        raw_paste: Signal<bool>,
        enabled: bool,
        phone: bool,
    }

    // Keep one bounded listing per editor. A short expiry lets new files appear
    // without fetching the whole tree for each mention.
    const PATHS_MAX_AGE_MS: f64 = 30_000.0;
    type PathsKey = (String, Option<OwnerIdentity>, Edit);
    type CachedPaths = Rc<RefCell<Option<(PathsKey, f64, Rc<Vec<String>>)>>>;

    pub(in super::super) fn use_menu(
        field: String,
        enabled: bool,
        phone: bool,
        source: Source,
        draft: Rc<RefCell<Draft>>,
        state: &AppState,
    ) -> Menu {
        let current = use_signal(|| None::<Mention>);
        let index = use_signal(|| 0);
        let dismissed = use_signal(|| false);
        let mention = current();
        let key = source.project_directory_id().map(|directory| {
            (
                directory.to_owned(),
                source.identity().cloned(),
                state.chat_sessions.authority.clone(),
            )
        });
        let cache: CachedPaths = use_hook(CachedPaths::default);
        let loading_key = key.clone();
        let searching = enabled && !phone && mention.is_some() && !dismissed();
        let paths = use_resource(use_reactive!(|(searching, loading_key)| {
            let source = source.clone();
            let cache = cache.clone();
            async move {
                if !searching || !source.file_current() {
                    return None;
                }
                let key = loading_key?;
                let cached = cache
                    .borrow()
                    .as_ref()
                    .filter(|(known, at, _)| {
                        known == &key && js_sys::Date::now() - at < PATHS_MAX_AGE_MS
                    })
                    .map(|(_, _, paths)| paths.clone());
                if let Some(paths) = cached {
                    return Some((key, paths));
                }
                let (paths, complete) = project_paths(&source, &key.0).await;
                if !source.file_current() {
                    return None;
                }
                let paths = Rc::new(paths);
                if complete {
                    *cache.borrow_mut() = Some((key.clone(), js_sys::Date::now(), paths.clone()));
                }
                Some((key, paths))
            }
        }));
        let paths = paths.read();
        let files = paths
            .as_ref()
            .and_then(Option::as_ref)
            .filter(|(project, _)| key.as_ref() == Some(project))
            .map(|(_, paths)| paths.as_slice())
            .unwrap_or_default();
        let mut rows = Vec::new();
        if let Some(mention) = mention.filter(|_| searching) {
            let mut rest = Vec::new();
            if mention.lines.is_none() && state.preferences.subagents_enabled {
                for agent in state
                    .agents
                    .items
                    .iter()
                    .filter(|agent| {
                        agent.is_subagent && agent.name.to_lowercase().contains(&mention.query)
                    })
                    .take(4)
                {
                    let row = ChipKind::Agent {
                        name: agent.name.clone(),
                    };
                    if !mention.query.is_empty()
                        && agent.name.to_lowercase().starts_with(&mention.query)
                    {
                        rows.push(row);
                    } else {
                        rest.push(row);
                    }
                }
            }
            rows.extend(
                rank_files(files, &mention.query)
                    .into_iter()
                    .map(|path| ChipKind::File {
                        path: path.into(),
                        lines: mention.lines,
                    }),
            );
            rows.extend(rest);
        }
        let mut peek = use_signal(|| None::<String>);
        let mut focus_note = use_signal(|| false);
        let import_field = field.clone();
        let shortcuts = crate::features::shortcuts::current();
        use_effect(move || {
            if let Some(mut shortcuts) = shortcuts {
                let request = shortcuts.selection_peek.read().clone();
                if let Some((_, token)) = request.filter(|(id, _)| *id == import_field) {
                    focus_note.set(true);
                    peek.set(Some(token));
                    shortcuts.selection_peek.set(None);
                }
            }
        });
        Menu {
            list: format!("{field}-mentions"),
            field,
            current,
            index,
            dismissed,
            rows,
            draft,
            peek,
            focus_note,
            raw_paste: use_signal(|| false),
            enabled,
            phone,
        }
    }

    async fn project_paths(source: &Source, project: &str) -> (Vec<String>, bool) {
        let mut pending = VecDeque::from([String::new()]);
        let mut files = Vec::new();
        let mut complete = true;
        let mut remaining = MAX_SCAN_ENTRIES;
        'walk: while let Some(path) = pending.pop_front() {
            let target = DirectoryTarget {
                project_directory_id: project.into(),
                path,
            };
            let mut cursor = None;
            loop {
                if !source.file_current() {
                    break 'walk;
                }
                let Ok(endpoint) = source.owner_endpoint() else {
                    break 'walk;
                };
                let Ok(DirectoryListing::Page(page)) = endpoint
                    .list_directory(ListDirectory {
                        target: target.clone(),
                        cursor,
                        limit: MAX_PAGE_ENTRIES,
                    })
                    .await
                else {
                    complete = false;
                    break;
                };
                for entry in page.entries {
                    if remaining == 0 {
                        break 'walk;
                    }
                    remaining -= 1;
                    if entry.name == ".git" {
                        continue;
                    }
                    let Some(child) = target.child(&entry.name) else {
                        continue;
                    };
                    match entry.kind {
                        EntryKind::File => files.push(child),
                        EntryKind::Directory => pending.push_back(child),
                        _ => {}
                    }
                }
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
        }
        files.sort();
        (files, complete)
    }

    impl Menu {
        pub(in super::super) fn open(&self) -> bool {
            !self.rows.is_empty()
        }

        fn selected(&self) -> usize {
            (self.index)().min(self.rows.len().saturating_sub(1))
        }

        fn select_from_keyboard(&mut self, index: usize) {
            self.index.set(index);
            let Some(doc) = self.field().and_then(|field| field.owner_document()) else {
                return;
            };
            let Some(list) = doc.get_element_by_id(&self.list) else {
                return;
            };
            let Some(row) = doc
                .get_element_by_id(&format!("{}-{index}", self.list))
                .and_then(|row| row.dyn_into::<HtmlElement>().ok())
            else {
                return;
            };
            // Scroll only the suggestions, never the composer or transcript.
            let top = list.scroll_top();
            let bottom = row.offset_top() + row.offset_height();
            if row.offset_top() < top {
                list.set_scroll_top(row.offset_top());
            } else if bottom > top + list.client_height() {
                list.set_scroll_top(bottom - list.client_height());
            }
        }

        pub(in super::super) fn active_row(&self) -> Option<String> {
            self.open()
                .then(|| format!("{}-{}", self.list, self.selected()))
        }

        fn textarea(&self) -> Option<HtmlTextAreaElement> {
            let node = web_sys::window()?.document()?.active_element()?;
            (node.id() == self.field).then_some(node)?.dyn_into().ok()
        }

        fn field(&self) -> Option<HtmlTextAreaElement> {
            web_sys::window()?
                .document()?
                .get_element_by_id(&self.field)?
                .dyn_into()
                .ok()
        }

        fn selection(&self, field: &HtmlTextAreaElement) -> Option<Range<usize>> {
            let draft = self.draft.borrow();
            if field.value() != draft.shown || field.read_only() {
                return None;
            }
            let byte = |offset| {
                let mut at = 0;
                for (index, ch) in draft.shown.char_indices() {
                    if at == offset {
                        return Some(index);
                    }
                    at += ch.len_utf16() as u32;
                }
                (at == offset).then_some(draft.shown.len())
            };
            Some(byte(field.selection_start().ok()??)?..byte(field.selection_end().ok()??)?)
        }

        fn at_caret(&self, field: &HtmlTextAreaElement) -> Option<Mention> {
            let range = self.selection(field)?;
            if !range.is_empty() {
                return None;
            }
            mention_at(&self.draft.borrow().shown, range.start)
        }

        pub(in super::super) fn refresh(&mut self, edited: bool) {
            let next = self.textarea().and_then(|field| self.at_caret(&field));
            if edited || *self.current.peek() != next {
                self.index.set(0);
                self.dismissed.set(false);
                self.current.set(next);
            }
        }

        pub(in super::super) fn close(&mut self) {
            if self.current.peek().is_some() {
                self.current.set(None);
            }
        }

        pub(in super::super) fn close_peek(&mut self) {
            if *self.focus_note.peek() {
                self.focus_note.set(false);
            }
            if self.peek.peek().is_some() {
                self.peek.set(None);
            }
        }

        pub(in super::super) fn blur_peek(&mut self, event: &FocusEvent) {
            let inside = event
                .downcast::<web_sys::FocusEvent>()
                .and_then(web_sys::FocusEvent::related_target)
                .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
                .is_some_and(|target| {
                    target.id() == self.field
                        || target
                            .closest(&format!("#{}-peek, #{}-chips", self.field, self.field))
                            .ok()
                            .flatten()
                            .is_some()
                });
            if !inside {
                self.close_peek();
            }
        }

        pub(in super::super) fn paste(&mut self, event: &web_sys::ClipboardEvent) {
            let raw = self.raw_paste.replace(false);
            if !self.enabled {
                return;
            }
            let Some(field) = self.textarea() else { return };
            let Some(selection) = self.selection(&field) else {
                return;
            };
            let Some(clipboard) = event.clipboard_data() else {
                return;
            };
            if clipboard.files().is_some_and(|files| files.length() != 0) {
                return;
            }
            let Ok(text) = clipboard.get_data("text/plain") else {
                return;
            };
            let known = self.draft.borrow().known.len();
            let edit = if raw && chips::spans(&text, &self.draft.borrow().known).is_empty() {
                None
            } else {
                self.draft.borrow_mut().paste(selection, &text)
            };
            if let Some((range, token)) = edit {
                if self.replace(&field, range, &token) {
                    event.prevent_default();
                } else {
                    self.draft.borrow_mut().known.truncate(known);
                }
            }
        }

        pub(in super::super) fn recall(
            &mut self,
            event: &KeyboardEvent,
            mut app: Signal<AppState>,
            owner: super::super::EditorOwner,
        ) -> bool {
            let older = match event.key() {
                Key::ArrowUp => true,
                Key::ArrowDown => false,
                _ => return false,
            };
            if !self.enabled || !event.modifiers().is_empty() {
                return false;
            }
            let Some(field) = self.textarea() else {
                return false;
            };
            let Some(range) = self.selection(&field).filter(Range::is_empty) else {
                return false;
            };
            let edit = {
                let state = app.peek();
                let ChatState {
                    messages,
                    loading_chat,
                    ..
                } = &state.chat;
                if *loading_chat {
                    return false;
                }
                let prompts = messages.iter().rev().filter_map(|message| {
                    (message.role == MessageRole::User
                        && message.persisted
                        && !message.content.trim().is_empty())
                    .then_some(message.content.as_str())
                });
                let mut draft = self.draft.borrow_mut();
                let Some(markdown) = draft.recall(prompts, older, range.start).map(str::to_owned)
                else {
                    return false;
                };
                (markdown, draft.shown.clone())
            };
            event.prevent_default();
            event.stop_propagation();
            field.set_value(&edit.1);
            let caret = if older {
                0
            } else {
                edit.1.encode_utf16().count() as u32
            };
            let _ = field.set_selection_range(caret, caret);
            app.with_mut(|state| super::super::state::edit(state, owner, edit.0));
            self.close_peek();
            self.refresh(false);
            true
        }

        fn replace(&self, field: &HtmlTextAreaElement, range: Range<usize>, with: &str) -> bool {
            let Some(document) = field
                .owner_document()
                .and_then(|doc| doc.dyn_into::<HtmlDocument>().ok())
            else {
                return false;
            };
            let offset = |at| self.draft.borrow().shown[..at].encode_utf16().count() as u32;
            if field
                .set_selection_range(offset(range.start), offset(range.end))
                .is_err()
            {
                return false;
            }
            // Let the native input event own the edit and preserve the browser's Undo stack.
            document
                .exec_command_with_show_ui_and_value(
                    if with.is_empty() {
                        "delete"
                    } else {
                        "insertText"
                    },
                    false,
                    with,
                )
                .unwrap_or(false)
        }

        fn pick(&self, kind: ChipKind) {
            let Some(field) = self.textarea() else {
                return;
            };
            let Some(mention) = self.at_caret(&field) else {
                return;
            };
            if self.current.peek().as_ref() != Some(&mention) {
                return;
            }
            let (range, text) = self.draft.borrow_mut().insert(mention.range, kind);
            if !self.replace(&field, range, &text) {
                self.draft.borrow_mut().known.pop();
            }
        }

        pub(in super::super) fn key(&mut self, event: &KeyboardEvent) -> bool {
            let key = event.key();
            let modifiers = event.modifiers();
            self.raw_paste.set(
                matches!(&key, Key::Character(key) if key.eq_ignore_ascii_case("v"))
                    && modifiers.contains(Modifiers::SHIFT)
                    && modifiers.intersects(Modifiers::CONTROL | Modifiers::META),
            );
            if key == Key::Escape && self.peek.peek().is_some() {
                self.close_peek();
                event.prevent_default();
                event.stop_propagation();
                return true;
            }
            if matches!(key, Key::Backspace | Key::Delete) {
                let Some(field) = self.textarea() else {
                    return false;
                };
                let range = self.selection(&field).and_then(|selection| {
                    self.draft
                        .borrow()
                        .deletion(selection, key == Key::Backspace)
                });
                if let Some(range) = range {
                    event.prevent_default();
                    event.stop_propagation();
                    self.replace(&field, range, "");
                    return true;
                }
            }
            if !self.open()
                || self
                    .textarea()
                    .and_then(|field| self.at_caret(&field))
                    .as_ref()
                    != self.current.peek().as_ref()
            {
                return false;
            }
            let index = self.selected();
            match key {
                Key::ArrowDown => self.select_from_keyboard((index + 1) % self.rows.len()),
                Key::ArrowUp => {
                    self.select_from_keyboard((index + self.rows.len() - 1) % self.rows.len())
                }
                Key::Tab | Key::Enter if event.modifiers().is_empty() => {
                    self.pick(self.rows[index].clone())
                }
                Key::Escape => self.dismissed.set(true),
                _ => return false,
            }
            event.prevent_default();
            event.stop_propagation();
            true
        }

        pub(in super::super) fn view(&self, may_pick: Rc<dyn Fn() -> bool>) -> Element {
            let index = self.selected();
            let mut selection = self.index;
            let mut previous = None;
            rsx! {
                if self.open() {
                    CompletionList { label: "Mention a file or agent", id: self.list.clone(), class: "mention-menu",
                        for (at, kind) in self.rows.iter().cloned().enumerate() {
                            {
                                let agent = matches!(kind, ChipKind::Agent { .. });
                                let group = previous != Some(agent) && (at > 0 || agent);
                                previous = Some(agent);
                                let pick = self.clone();
                                let may_pick = may_pick.clone();
                                let row_id = format!("{}-{at}", self.list);
                                rsx! {
                                    if group { div { class: "mention-group", role: "presentation", if agent { "Agents" } else { "Files" } } }
                                    button {
                                        class: "kanto-search-row mention-option", id: row_id, role: "option", r#type: "button", tabindex: "-1",
                                        aria_selected: at == index,
                                        onmouseenter: move |_| selection.set(at),
                                        onmousedown: move |event: MouseEvent| event.prevent_default(),
                                        onclick: { let kind = kind.clone(); move |_| if may_pick() { pick.pick(kind.clone()); } },
                                        match &kind {
                                            ChipKind::Agent { name } => rsx! {
                                                span { class: "mention-name", "{name}" }
                                                span { class: "mention-dir", "Subagent" }
                                            },
                                            ChipKind::File { path, lines } => {
                                                let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
                                                rsx! {
                                                    Face { kind: kind.clone(), size: 13 }
                                                    span { class: "mention-name", "{name}" }
                                                    span { class: "mention-dir", "{dir}" }
                                                    if let Some((first, last)) = lines {
                                                        span { class: "mention-lines", if first == last { "L{first}" } else { "L{first}–{last}" } }
                                                    }
                                                }
                                            },
                                            _ => rsx! {},
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        pub(in super::super) fn peek(
            &self,
            may_pick: Rc<dyn Fn() -> bool>,
            mut app: Signal<AppState>,
            owner: super::super::EditorOwner,
        ) -> Element {
            if !self.enabled {
                return rsx! {};
            }
            let Some(token) = (self.peek)() else {
                return rsx! {};
            };
            let draft = self.draft.borrow();
            let Some((_, chip)) = chips::spans(&draft.shown, &draft.known)
                .into_iter()
                .find(|(_, chip)| chip.token() == token)
            else {
                return rsx! {};
            };
            let (text, note) = match &chip.kind {
                ChipKind::Paste { text } => (text, None),
                ChipKind::Quote { text, note }
                | ChipKind::Editor { text, note, .. }
                | ChipKind::Terminal { text, note, .. } => (text, Some(note)),
                _ => return rsx! {},
            };
            let note_token = token.clone();
            let note_draft = self.draft.clone();
            let note_allowed = may_pick.clone();
            let mut auto = self.focus_note;
            let mut blur_note = self.clone();
            let mut done = self.clone();
            let mut done_by_key = self.clone();
            let mut close = self.clone();
            let phone = self.phone;
            let label = chip.label();
            rsx! {
                div { class: if phone { "chip-peek phone-chip-peek" } else { "slash-completion chip-peek" }, id: "{self.field}-peek",
                    role: "dialog", aria_label: label.clone(),
                    onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                        event.prevent_default();
                        event.stop_propagation();
                        if let Some(field) = close.field() { let _ = field.focus(); }
                        close.close_peek();
                    },
                    div { class: "chip-peek-head",
                        if !phone { Face { kind: chip.kind.clone(), size: 13 } }
                        span { class: "chip-peek-title", if matches!(&chip.kind, ChipKind::Quote { .. }) { "Quote" } else { "{label}" } }
                        span { class: "chip-peek-space" }
                        for (expand, label) in [(true, "Expand"), (false, "Remove")].into_iter().filter(|(expand, _)| !expand || note.is_none()) {
                            {
                                let mut action = self.clone();
                                let mut blur = self.clone();
                                let allowed = may_pick.clone();
                                let token = token.clone();
                                rsx! {
                                    button { class: "chip-peek-action", r#type: "button",
                                        onmousedown: move |event: MouseEvent| event.prevent_default(),
                                        onblur: move |event: FocusEvent| blur.blur_peek(&event),
                                        onclick: move |_| {
                                            if !allowed() { return; }
                                            let Some(field) = action.field() else { return };
                                            let _ = field.focus();
                                            if action.selection(&field).is_none() { return; }
                                            let edit = action.draft.borrow().peek_edit(&token, expand);
                                            if let Some((range, text)) = edit {
                                                action.replace(&field, range, &text);
                                            }
                                            action.close_peek();
                                        },
                                        "{label}"
                                    }
                                }
                            }
                        }
                        if phone {
                            button { class: "chip-peek-action phone-chip-done", r#type: "button",
                                onmousedown: move |event: MouseEvent| event.prevent_default(),
                                onclick: move |_| done.close_peek(),
                                "Done"
                            }
                        }
                    }
                    pre { class: "chip-peek-body", "{text}" }
                    if let Some(note) = note {
                        input { class: "chip-peek-note", placeholder: "Add a note", aria_label: "Note for this chip",
                            value: "{note}",
                            onkeydown: move |event: KeyboardEvent| if phone && event.key() == Key::Enter && !event.is_composing() {
                                event.prevent_default();
                                done_by_key.close_peek();
                            },
                            onmounted: move |event| {
                                if auto.replace(false) {
                                    let field = event.data();
                                    spawn(async move { let _ = field.set_focus(true).await; });
                                }
                            },
                            onblur: move |event: FocusEvent| blur_note.blur_peek(&event),
                            oninput: move |event: FormEvent| {
                                if !note_allowed() { return; }
                                let mut draft = note_draft.borrow_mut();
                                let Some(chip) = draft.known.iter_mut().find(|chip| chip.token() == note_token) else { return };
                                match &mut chip.kind {
                                    ChipKind::Quote { note, .. } | ChipKind::Editor { note, .. }
                                    | ChipKind::Terminal { note, .. } => *note = event.value(),
                                    _ => return,
                                }
                                draft.markdown = chips::expand(&draft.shown, &draft.known);
                                app.with_mut(|state| super::super::state::edit(state, owner, draft.markdown.clone()));
                            }
                        }
                    }
                }
            }
        }

        pub(in super::super) fn layer(&self, may_pick: Rc<dyn Fn() -> bool>) -> Element {
            let draft = self.draft.borrow();
            let text = draft.shown.as_str();
            let spans = chips::spans(text, &draft.known);
            if spans.is_empty() {
                return rsx! {};
            }
            let mut start = 0;
            let scroll = self.clone();
            rsx! {
                div { id: "{self.field}-chips", class: "composer-chip-layer",
                    onmounted: move |_| scroll.scroll(),
                    div { class: "composer-chip-content",
                    for (range, chip) in spans {
                        {
                            let plain = &text[start..range.start];
                            let token = &text[range.clone()];
                            start = range.end;
                            let previewable = matches!(chip.kind, ChipKind::Paste { .. } | ChipKind::Quote { .. } | ChipKind::Editor { .. } | ChipKind::Terminal { .. });
                            let mut opener = self.clone();
                            let mut blur = self.clone();
                            let allowed = may_pick.clone();
                            let target = token.to_owned();
                            rsx! {
                                span { aria_hidden: "true", "{plain}" }
                                mark { class: "composer-chip",
                                    if !matches!(chip.kind, ChipKind::Agent { .. }) {
                                        span { class: "composer-chip-face", Face { kind: chip.kind.clone(), size: 12 } }
                                    }
                                    span { aria_hidden: "true", "{token}" }
                                    if previewable && self.enabled {
                                        button {
                                            class: "composer-paste-chip", r#type: "button",
                                            aria_label: chip.label(), aria_haspopup: "dialog",
                                            aria_expanded: self.peek.read().as_deref() == Some(token),
                                            onmousedown: move |event: MouseEvent| event.prevent_default(),
                                            onblur: move |event: FocusEvent| blur.blur_peek(&event),
                                            onclick: move |_| {
                                                if !allowed() { return; }
                                                if let Some(field) = opener.field() { let _ = field.focus(); }
                                                opener.close();
                                                opener.peek.set(Some(target.clone()));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    span { aria_hidden: "true", "{&text[start..]}\u{200b}" }
                    }
                }
            }
        }

        pub(in super::super) fn scroll(&self) {
            if let Some(field) = self.field() {
                if let Some(layer) = field
                    .owner_document()
                    .and_then(|doc| doc.get_element_by_id(&format!("{}-chips", self.field)))
                    .and_then(|layer| layer.dyn_into::<HtmlElement>().ok())
                {
                    // Do not let a second scroll box clamp this value to its own
                    // content height. The textarea owns the viewport and caret.
                    let _ = layer.style().set_property(
                        "--chip-scroll-offset",
                        &format!("{}px", -field.scroll_top()),
                    );
                }
            }
        }
    }

    #[component]
    /// A chip's icon. Agents have none: an agent chip is its name only.
    fn Face(kind: ChipKind, size: u8) -> Element {
        rsx! {
            svg { class: "mention-file", width: "{size}", height: "{size}", view_box: "0 0 24 24", "aria-hidden": "true",
                path { d: match kind {
                    ChipKind::Paste { .. } => "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8l6 6v12a2 2 0 0 1-2 2Z M14 2v6h6 M8 13h8m-8 4h8",
                    ChipKind::Quote { .. } => "M3 21c3 0 7-2 7-9V5c0-1-.6-2-2-2H4C3 3 2 4 2 5v5c0 1 1 2 2 2h1c0 3-1 5-3 6v2l1 1Zm12 0c3 0 7-2 7-9V5c0-1-.6-2-2-2h-4c-1 0-2 1-2 2v5c0 1 1 2 2 2h1c0 3-1 5-3 6v2l1 1Z",
                    ChipKind::Terminal { .. } => "M4 3h16a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1Z M7 8l4 4-4 4m6 0h4",
                    _ => "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8l6 6v12a2 2 0 0 1-2 2Z M14 2v6h6 M10 13l-2 2 2 2m4-4 2 2-2 2",
                } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_paste_can_be_expanded_or_removed_without_touching_the_rest_of_the_draft() {
        let mut draft = Draft::default();
        let text = "a\n".repeat(13);
        draft.restore("Look at this ");
        let caret = draft.shown.len();
        assert!(draft.paste(caret..caret, "one line").is_none());
        let (range, pill) = draft.paste(caret..caret, &text).unwrap();
        let mut shown = draft.shown.clone();
        shown.replace_range(range, &pill);
        draft.input(shown);
        let token = draft.known[0].token();
        let (span, expanded) = draft.peek_edit(token, true).unwrap();
        assert_eq!(expanded, text);
        assert_eq!(span.end + 1, draft.shown.len());
        let (span, removed) = draft.peek_edit(token, false).unwrap();
        assert_eq!(&draft.shown[..span.start], "Look at this ");
        assert_eq!(span.end, draft.shown.len());
        assert!(removed.is_empty());
    }

    #[test]
    fn recall_walks_back_through_prompts_restores_chips_and_returns_to_an_empty_draft() {
        let mut draft = Draft::default();
        let prompts = ["Ask **`@Vega`**", "First prompt"];
        assert_eq!(draft.recall(prompts.into_iter(), true, 0), Some(prompts[0]));
        assert_eq!(
            chips::spans(&draft.shown, &draft.known)[0].1.label(),
            "Vega"
        );
        assert_eq!(draft.recall(prompts.into_iter(), true, 0), Some(prompts[1]));
        assert_eq!(
            draft.recall(prompts.into_iter(), false, 0),
            Some(prompts[0])
        );
        assert_eq!(draft.recall(prompts.into_iter(), false, 0), Some(""));
        assert!(draft.shown.is_empty());
    }

    #[test]
    fn typing_a_mention_ranks_files_and_picking_expands_for_send() {
        let mut draft = Draft::default();
        let text = "See ☕ @pipe#L12-20 next";
        draft.restore(text);
        let mention = mention_at(text, text.find(" next").unwrap()).unwrap();
        let paths = ["tests/test_pipeline.py", "src/pipeline.py", "pipe/README"].map(str::to_owned);
        let ranked = rank_files(&paths, &mention.query);
        let (range, token) = draft.insert(
            mention.range,
            ChipKind::File {
                path: ranked[0].into(),
                lines: mention.lines,
            },
        );
        let mut shown = text.to_owned();
        shown.replace_range(range, &token);
        assert_eq!(draft.input(shown), "See ☕ [`src/pipeline.py`#L12-20] next");
    }

    #[test]
    fn backspace_after_a_picked_chip_removes_the_chip_and_its_space() {
        let mut draft = Draft::default();
        draft.restore("Ask **`@Vega`** now");
        let caret = draft.shown.find("now").unwrap();
        let range = draft.deletion(caret..caret, true).unwrap();
        let mut shown = draft.shown.clone();
        shown.replace_range(range, "");
        assert_eq!(draft.input(shown), "Ask now");
    }
}
