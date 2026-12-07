use super::Composer;
use crate::{
    icons, net,
    single_line::SingleLine,
    theme::{px, Theme, ROW, TEXT_BASE, TEXT_CAPTION, TEXT_SMALL},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Focusable, KeyDownEvent, MouseButton,
    ScrollHandle, Task, Window,
};
use kanto_client::{native::NativeConnection, project_files::ProjectFilesConnection};
use kanto_contracts::projects::file_tree::{
    DirectoryListing, DirectoryTarget, EntryKind, ListDirectory, MAX_PAGE_ENTRIES, MAX_SCAN_ENTRIES,
};
use kanto_frontend_shared::conversations::chips::{ChipKind, LineRange};
use std::{collections::BTreeSet, ops::Range};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mention {
    pub range: Range<usize>,
    query: String,
    lines: Option<LineRange>,
    file_only: bool,
}

pub(super) fn at(text: &str, caret: usize) -> Option<Mention> {
    let before = text.get(..caret)?;
    let start = before.rfind(char::is_whitespace).map_or(0, |offset| {
        offset + before[offset..].chars().next().map_or(0, char::len_utf8)
    });
    let word = before[start..].strip_prefix('@')?;
    if word.contains('@') {
        return None;
    }
    let range_suffix = word.rsplit_once('#').and_then(|(query, suffix)| {
        let (first, last) = suffix.split_once('-').unwrap_or((suffix, suffix));
        let first = first.strip_prefix(['L', 'l']).unwrap_or(first);
        let last = last.strip_prefix(['L', 'l']).unwrap_or(last);
        (!first.is_empty()
            && first.bytes().all(|byte| byte.is_ascii_digit())
            && last.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some((query, first, last))
    });
    let (query, lines) = match range_suffix {
        None => (word, None),
        Some((query, first, last)) => {
            let first = first.parse::<u32>().ok()?;
            let last = last.parse::<u32>().ok()?;
            if first == 0 || last < first {
                return None;
            }
            (query, Some((first, last)))
        }
    };
    Some(Mention {
        range: start..caret,
        query: query.to_lowercase(),
        lines,
        file_only: word.contains('#'),
    })
}

fn ranked_files<'a>(files: &'a [String], query: &str) -> Vec<&'a str> {
    if query.is_empty() {
        return files.iter().take(8).map(String::as_str).collect();
    }
    let mut matches: Vec<_> = files
        .iter()
        .filter_map(|path| {
            let full = path.to_lowercase();
            let name = full.rsplit('/').next().unwrap_or(&full);
            let rank = if name.starts_with(query) {
                0
            } else if name.contains(query) {
                1
            } else if full.contains(query) {
                2
            } else {
                let mut letters = full.chars();
                for letter in query.chars() {
                    if !letters.any(|candidate| candidate == letter) {
                        return None;
                    }
                }
                3
            };
            Some((rank, path.as_str()))
        })
        .collect();
    matches.sort_by_key(|(rank, path)| (*rank, path.len()));
    matches.into_iter().take(8).map(|(_, path)| path).collect()
}

#[derive(Default)]
pub(super) struct Mentions {
    pub connection: Option<NativeConnection>,
    active: Option<Mention>,
    root: Option<DirectoryTarget>,
    files: Vec<String>,
    selected: usize,
    scroll: ScrollHandle,
    load: Option<Task<()>>,
}

async fn project_files(connection: NativeConnection, root: DirectoryTarget) -> Option<Vec<String>> {
    let mut directories = vec![String::new()];
    let mut files = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut scanned = 0;
    'directories: while let Some(path) = directories.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let target = DirectoryTarget {
            project_directory_id: root.project_directory_id.clone(),
            path: match (root.path.is_empty(), path.is_empty()) {
                (true, _) => path.clone(),
                (_, true) => root.path.clone(),
                _ => format!("{}/{path}", root.path),
            },
        };
        let mut cursor = None;
        let mut restarted = false;
        let mut entries = Vec::new();
        loop {
            let request = ListDirectory {
                target: target.clone(),
                cursor,
                limit: MAX_PAGE_ENTRIES,
            };
            let has_cursor = request.cursor.is_some();
            let listing = match connection.list_directory(request.clone()).await {
                Err(_) => connection.list_directory(request).await,
                listing => listing,
            };
            let page = match listing {
                Ok(DirectoryListing::Page(page)) => page,
                Ok(DirectoryListing::StaleCursor) if !restarted && has_cursor => {
                    cursor = None;
                    restarted = true;
                    // Discard the old listing, but still count the work against the scan cap.
                    entries.clear();
                    continue;
                }
                _ if path.is_empty() => return None,
                _ => continue 'directories,
            };
            for entry in page.entries.into_iter().take(MAX_SCAN_ENTRIES - scanned) {
                scanned += 1;
                entries.push(entry);
            }
            cursor = page.next_cursor;
            if scanned == MAX_SCAN_ENTRIES || cursor.is_none() {
                break;
            }
        }
        for entry in entries {
            if entry.name == ".git" {
                continue;
            }
            let name = if path.is_empty() {
                entry.name
            } else {
                format!("{path}/{}", entry.name)
            };
            match entry.kind {
                EntryKind::Directory => directories.push(name),
                EntryKind::File => {
                    files.insert(name);
                }
                _ => {}
            }
        }
        if scanned == MAX_SCAN_ENTRIES {
            break;
        }
    }
    Some(files.into_iter().collect())
}

impl Composer {
    pub(super) fn update_mentions(&mut self, cx: &mut Context<Self>) {
        let mention = self.input.read(cx).mention();
        let root_changed = self.mentions.root != self.state.mention_root;
        if root_changed {
            self.mentions.files.clear();
            self.mentions.root.clone_from(&self.state.mention_root);
            self.mentions.load = None;
        }
        let new_trigger = mention
            .as_ref()
            .zip(self.mentions.active.as_ref())
            .is_none_or(|(next, old)| next.range.start != old.range.start);
        if mention != self.mentions.active || root_changed {
            self.mentions.selected = 0;
            self.mentions.scroll = ScrollHandle::new();
        }
        self.mentions.active = mention;
        if self.mentions.active.is_some()
            && self.mentions.load.is_none()
            && (new_trigger || root_changed)
        {
            if let Some((connection, root)) = self
                .mentions
                .connection
                .clone()
                .zip(self.mentions.root.clone())
            {
                let request = net::spawn(cx, project_files(connection, root.clone()));
                self.mentions.load = Some(cx.spawn(async move |this, cx| {
                    let files = request.await;
                    this.update(cx, |this, cx| {
                        if this.mentions.root.as_ref() != Some(&root) {
                            return;
                        }
                        this.mentions.load = None;
                        if let Some(files) = files {
                            let selected = this
                                .mention_choices()
                                .into_iter()
                                .nth(this.mentions.selected);
                            this.mentions.files = files;
                            let rows = this.mention_choices();
                            this.mentions.selected = selected
                                .and_then(|selected| rows.iter().position(|row| *row == selected))
                                .unwrap_or(0);
                            if !rows.is_empty() {
                                this.mentions.scroll.scroll_to_item(this.mentions.selected);
                            }
                            this.update_mention_keys(cx);
                            cx.notify();
                        }
                    })
                    .ok();
                }));
            }
        }
        self.update_mention_keys(cx);
        cx.notify();
    }

    fn mention_choices(&self) -> Vec<ChipKind> {
        let Some(active) = &self.mentions.active else {
            return Vec::new();
        };
        let agents = self
            .state
            .mention_agents
            .iter()
            .filter(|name| !active.file_only && name.to_lowercase().contains(&active.query))
            .take(4)
            .map(|name| ChipKind::Agent { name: name.clone() })
            .collect::<Vec<_>>();
        let files = ranked_files(&self.mentions.files, &active.query)
            .into_iter()
            .map(|path| ChipKind::File {
                path: path.into(),
                lines: active.lines,
            });
        let agents_first = !active.query.is_empty() && agents.iter().any(|chip| {
            matches!(chip, ChipKind::Agent { name } if name.to_lowercase().starts_with(&active.query))
        });
        if agents_first {
            agents.into_iter().chain(files).collect()
        } else {
            files.chain(agents).collect()
        }
    }

    fn pick_mention(&mut self, kind: ChipKind, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.pick_mention(kind, cx));
    }

    pub(super) fn mentions_visible(&self, cx: &gpui::App) -> bool {
        self.input.read(cx).mention().is_some() && !self.mention_choices().is_empty()
    }

    fn update_mention_keys(&self, cx: &mut Context<Self>) {
        let ready = self.mentions_visible(cx);
        self.input
            .update(cx, |input, _| input.mention_choices_ready = ready);
    }

    pub(super) fn apply_mention_key(
        &mut self,
        older: Option<bool>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.input.read(cx).mention().is_none() {
            return false;
        }
        let mut rows = self.mention_choices();
        if rows.is_empty() {
            return false;
        }
        let len = rows.len();
        let at = self.mentions.selected.min(len - 1);
        match older {
            Some(true) => self.mentions.selected = (at + len - 1) % len,
            Some(false) => self.mentions.selected = (at + 1) % len,
            None => self.pick_mention(rows.swap_remove(at), cx),
        }
        if older.is_some() {
            self.mentions.scroll.scroll_to_item(self.mentions.selected);
        }
        cx.notify();
        true
    }

    pub(super) fn mention_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "tab"
            || self.menu.is_some()
            || self.question_focus.is_some()
            || !self.input.read(cx).focus_handle(cx).is_focused(window)
        {
            return;
        }
        let mods = event.keystroke.modifiers;
        if !(mods.shift || mods.control || mods.alt || mods.platform)
            && self.apply_mention_key(None, cx)
        {
            cx.stop_propagation();
        }
    }

    pub(super) fn mention_menu(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.menu.is_some()
            || self.question_focus.is_some()
            || !self.input.read(cx).focus_handle(cx).is_focused(window)
        {
            return None;
        }
        let rows = self.mention_choices();
        if rows.is_empty() {
            return None;
        }
        let highlighted = self.mentions.selected.min(rows.len() - 1);
        let mut menu = crate::dropdown::surface(theme)
            .id("Mention a file or agent")
            .absolute()
            .left_0()
            .right_0()
            .bottom(gpui::relative(1.))
            .mb(px(super::POPUP_GAP))
            .max_h(self.popup_space())
            .overflow_y_scroll()
            .track_scroll(&self.mentions.scroll);
        let mut previous = None;
        for (index, chip) in rows.into_iter().enumerate() {
            let (agent, face, name, detail, range) = match &chip {
                ChipKind::File { path, lines } => {
                    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
                    let range = lines.map(|(a, b)| {
                        if a == b {
                            format!("L{a}")
                        } else {
                            format!("L{a}–{b}")
                        }
                    });
                    (
                        false,
                        Some(
                            icons::icon(icons::LU_FILE_CODE, px(13.), theme.muted)
                                .into_any_element(),
                        ),
                        name.to_owned(),
                        dir.to_owned(),
                        range,
                    )
                }
                // Agents are names only, under their "Agents" heading.
                ChipKind::Agent { name } => (true, None, name.clone(), "Subagent".to_owned(), None),
                _ => unreachable!(),
            };
            let mut item = div().flex_none().flex().flex_col();
            if previous != Some(agent) && (previous.is_some() || agent) {
                item = item.child(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .pt(px(6.))
                        .pb(px(2.))
                        .text_size(px(TEXT_CAPTION))
                        .line_height(px(14.))
                        .text_color(theme.muted)
                        .child(if agent { "Agents" } else { "Files" }),
                );
            }
            previous = Some(agent);
            menu = menu.child(
                item.child(
                    div()
                        .id(("mention", index))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(ROW))
                        .flex_none()
                        .px(px(8.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .when(index == highlighted, |row| row.bg(theme.hover))
                        .hover(|row| row.bg(theme.hover))
                        .active(|row| row.bg(theme.hover))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && this.mentions.selected != index {
                                this.mentions.selected = index;
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.pick_mention(chip.clone(), cx)
                        }))
                        .children(face)
                        .child(
                            div()
                                .min_w_0()
                                .single_line()
                                .text_size(px(TEXT_BASE))
                                .text_color(theme.text)
                                .child(name),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .single_line()
                                .text_size(px(TEXT_SMALL))
                                .text_color(theme.muted)
                                .child(detail),
                        )
                        .children(range.map(|range| {
                            div()
                                .flex_none()
                                .font_family(theme.mono)
                                .text_size(px(TEXT_CAPTION))
                                .text_color(theme.secondary)
                                .child(range)
                        })),
                ),
            );
        }
        Some(gpui::deferred(menu).priority(2).into_any_element())
    }
}
