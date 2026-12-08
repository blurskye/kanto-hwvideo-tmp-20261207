use super::*;
use crossterm::event::KeyEventKind;
use ratatui::widgets::{Block, Borders, Clear};
use std::cell::Cell;

const ACTIONS: [&str; 6] = [
    "Hover",
    "Completion preview",
    "Definitions",
    "Symbols",
    "Diagnostics",
    "Format preview (4 spaces)",
];
pub(super) struct Panel {
    body: Body,
    rows: Rows,
    selected: usize,
    scroll: usize,
    left: usize,
    painted: Cell<bool>,
}
enum Body {
    Menu,
    Waiting {
        suggestions: bool,
    },
    Notice(String),
    Results {
        reply: OperationReply,
        offset: usize,
    },
    Preview {
        proposal: BufferEditProposal,
        validated: bool,
    },
}
pub(super) const SUGGESTIONS_FAILED: &str = "Couldn't get suggestions.";
pub(super) const EDIT_FAILED: &str = "Couldn't apply the edit.";
const JUMP_FAILED: &str = "Couldn't find that place.";

impl Panel {
    fn new(body: Body, buffer: Option<&Buffer>) -> Self {
        let mut panel = Self {
            body,
            rows: Rows::default(),
            selected: 0,
            scroll: 0,
            left: 0,
            painted: Cell::new(false),
        };
        panel.rows = panel.index(buffer);
        panel
    }
    pub(super) fn results(
        reply: OperationReply,
        operation: &LanguageOperation,
        buffer: &Buffer,
    ) -> Self {
        let offset = match operation {
            LanguageOperation::Completion { offset } => *offset as usize,
            _ => 0,
        };
        Self::new(Body::Results { reply, offset }, Some(buffer))
    }
    pub(super) fn awaiting_suggestions(&self) -> bool {
        matches!(self.body, Body::Waiting { suggestions: true })
    }
    pub(super) fn preview(proposal: BufferEditProposal, validated: bool, buffer: &Buffer) -> Self {
        Self::new(
            Body::Preview {
                proposal,
                validated,
            },
            Some(buffer),
        )
    }
    fn count(&self) -> usize {
        match &self.body {
            Body::Menu => ACTIONS.len(),
            Body::Results { reply, .. } => match &reply.result {
                LanguageResult::Completion { items, .. } => items.len(),
                LanguageResult::Symbols(items) => items.len(),
                LanguageResult::Definitions(items) => items.len(),
                LanguageResult::Diagnostics { items, .. } => items.len(),
                _ => 0,
            },
            _ => 0,
        }
    }
    fn current(&self, state: &LanguageState, buffer: &Buffer) -> bool {
        match &self.body {
            Body::Results { reply, .. } => state.current(buffer) == Some(&reply.document),
            Body::Preview { proposal, .. } => state.current(buffer) == Some(&proposal.document),
            _ => true,
        }
    }
    fn index(&self, buffer: Option<&Buffer>) -> Rows {
        let mut rows = Rows::default();
        match &self.body {
            Body::Menu => {
                for (i, action) in ACTIONS.iter().enumerate() {
                    rows.item(i, (*action).into());
                }
            }
            Body::Waiting { .. } => return rows,
            Body::Notice(message) => rows.plain(message.clone()),
            Body::Results { reply, .. } => {
                let buffer = buffer.expect("language results have a buffer");
                match &reply.result {
                    LanguageResult::Pending { .. } | LanguageResult::Unavailable { .. } => {}
                    LanguageResult::Hover { contents, range } => {
                        if let Some(range) = range {
                            rows.plain(location(buffer, *range));
                        }
                        for content in contents {
                            rows.plain(content.clone());
                        }
                    }
                    LanguageResult::Completion { items, incomplete } => {
                        for (i, value) in items.iter().enumerate() {
                            let label = value.detail.as_ref().map_or_else(
                                || value.label.clone(),
                                |detail| format!("{} — {detail}", value.label),
                            );
                            rows.item(i, label);
                        }
                        rows.plain(
                            if *incomplete {
                                "More completions available; keep typing to narrow them."
                            } else {
                                "Enter: preview completion"
                            }
                            .into(),
                        );
                    }
                    LanguageResult::Symbols(items) => {
                        for (i, value) in items.iter().enumerate() {
                            rows.item(
                                i,
                                format!("{} · {}", value.name, location(buffer, value.range)),
                            );
                        }
                    }
                    LanguageResult::Definitions(items) => {
                        for (i, value) in items.iter().enumerate() {
                            let label = if value.document == reply.document
                                && value.path == buffer.target.path
                            {
                                format!(
                                    "{} · {} · Enter jump",
                                    value.path,
                                    location(buffer, value.range)
                                )
                            } else {
                                value.path.clone()
                            };
                            rows.item(i, label);
                        }
                    }
                    LanguageResult::Diagnostics { items, .. } => {
                        for (i, value) in items.iter().enumerate() {
                            let severity = match value.severity {
                                Some(1) => "error",
                                Some(2) => "warning",
                                Some(3) => "info",
                                Some(4) => "hint",
                                _ => "unspecified",
                            };
                            rows.item(
                                i,
                                format!(
                                    "{severity} · {}{}{}\n{}",
                                    location(buffer, value.range),
                                    value
                                        .source
                                        .as_ref()
                                        .map(|s| format!(" · {s}"))
                                        .unwrap_or_default(),
                                    value
                                        .code
                                        .as_ref()
                                        .map(|s| format!(" [{s}]"))
                                        .unwrap_or_default(),
                                    value.message
                                ),
                            );
                        }
                    }
                    LanguageResult::EditProposal(proposals) => {
                        if let Some(proposal) = proposals.first() {
                            preview(&mut rows, proposal, buffer);
                            rows.plain("Enter: preview edit".into());
                        } else {
                            rows.plain("Already formatted.".into());
                        }
                    }
                    LanguageResult::Places(_) | LanguageResult::Rename(_) => {
                        rows.plain(
                            "This result is for the agent's code tools, not the editor.".into(),
                        );
                    }
                }
            }
            Body::Preview {
                proposal,
                validated,
            } => {
                rows.plain(
                    if *validated {
                        "Press a to apply. Undo reverts it."
                    } else {
                        "Preview. Enter checks it before applying."
                    }
                    .into(),
                );
                preview(
                    &mut rows,
                    proposal,
                    buffer.expect("edit preview has a buffer"),
                );
            }
        }
        if rows.len == 0 {
            rows.plain("No results.".into());
        }
        rows
    }
}

#[derive(Default)]
struct Rows {
    groups: Vec<RowGroup>,
    items: Vec<usize>,
    len: usize,
    width: usize,
}
struct RowGroup {
    text: String,
    starts: Vec<usize>,
    first: usize,
    prefix: &'static str,
    item: Option<usize>,
}
impl Rows {
    fn plain(&mut self, text: String) {
        self.push(text, "", None);
    }
    fn item(&mut self, item: usize, text: String) {
        self.items.push(self.len);
        self.push(text, "  ", Some(item));
    }
    fn push(&mut self, text: String, prefix: &'static str, item: Option<usize>) {
        let mut starts = vec![0];
        let mut offset = 0;
        for line in text.split('\n') {
            self.width = self.width.max(super::super::line_width(line, prefix.len()));
            offset += line.len() + 1;
            if offset <= text.len() {
                starts.push(offset);
            }
        }
        let first = self.len;
        self.len += starts.len();
        self.groups.push(RowGroup {
            text,
            starts,
            first,
            prefix,
            item,
        });
    }
    fn line(&self, row: usize, selected: usize) -> (&str, &str) {
        let group = &self.groups[self.groups.partition_point(|g| g.first <= row) - 1];
        let index = row - group.first;
        let start = group.starts[index];
        let end = group
            .starts
            .get(index + 1)
            .map_or(group.text.len(), |next| next - 1);
        let prefix = if index == 0 && group.item == Some(selected) {
            "▸ "
        } else {
            group.prefix
        };
        (prefix, &group.text[start..end])
    }
}
fn location(buffer: &Buffer, range: ByteRange) -> String {
    let (line, col) = buffer.position(range.start as usize);
    format!("{}:{}", line + 1, col + 1)
}
fn preview(rows: &mut Rows, proposal: &BufferEditProposal, buffer: &Buffer) {
    rows.plain(proposal.path.clone());
    for edit in &proposal.edits {
        rows.plain(location(buffer, edit.range));
        if validation::range(buffer, edit.range) {
            rows.push(
                buffer.slice(edit.range.start as usize..edit.range.end as usize),
                "- ",
                None,
            );
        }
        rows.push(edit.text.clone(), "+ ", None);
    }
}
impl LanguageState {
    pub fn is_modal(&self) -> bool {
        self.panel.is_some()
    }
    pub(super) fn notice(&mut self, message: &str) {
        self.panel = Some(Panel::new(Body::Notice(message.into()), None));
    }
    pub fn handle_input(
        &mut self,
        event: &Event,
        buffer: &mut Buffer,
    ) -> (bool, Option<&'static str>) {
        self.observe(buffer);
        let Event::Key(key) = event else {
            return (self.is_modal(), None);
        };
        if key.code == KeyCode::F(9) && key.modifiers.is_empty() && key.kind == KeyEventKind::Press
        {
            self.dismiss();
            self.panel = Some(Panel::new(Body::Menu, None));
            return (true, None);
        }
        if !self.is_modal() {
            return (false, None);
        }
        // Copy stays the existing exact-source operation, never panel display text.
        if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
            return (false, None);
        }
        if key.kind == KeyEventKind::Release {
            return (true, None);
        }
        if key.code == KeyCode::Esc {
            self.dismiss();
            return (true, None);
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return (true, None);
        }
        let mut panel = self.panel.take().expect("modal panel");
        if !panel.current(self, buffer) {
            self.dismiss();
            self.notice("The file changed. F9 to try again.");
            return (true, None);
        }
        match key.code {
            KeyCode::Up | KeyCode::Down if panel.count() > 0 => {
                panel.selected = if key.code == KeyCode::Up {
                    panel.selected.saturating_sub(1)
                } else {
                    (panel.selected + 1).min(panel.count() - 1)
                };
                panel.scroll = panel.rows.items[panel.selected];
            }
            KeyCode::Up => panel.scroll = panel.scroll.saturating_sub(1),
            KeyCode::Down => {
                panel.scroll = (panel.scroll + 1).min(panel.rows.len.saturating_sub(1))
            }
            KeyCode::PageUp => panel.scroll = panel.scroll.saturating_sub(8),
            KeyCode::PageDown => {
                panel.scroll = (panel.scroll + 8).min(panel.rows.len.saturating_sub(1))
            }
            KeyCode::Left => panel.left = panel.left.saturating_sub(8),
            KeyCode::Right => {
                panel.left = panel
                    .left
                    .saturating_add(8)
                    .min(panel.rows.width.saturating_sub(1));
            }
            KeyCode::Home => {
                panel.scroll = 0;
                panel.left = 0;
            }
            KeyCode::End => panel.scroll = panel.rows.len.saturating_sub(1),
            KeyCode::Enter
                if key.kind == KeyEventKind::Press
                    && panel.painted.get()
                    && !matches!(
                        &panel.body,
                        Body::Preview {
                            validated: true,
                            ..
                        }
                    ) =>
            {
                return (true, self.activate(panel, buffer));
            }
            // A different confirmation key prevents held/repeated Enter on
            // terminals without repeat reporting from accepting a new preview.
            KeyCode::Char('a' | 'A')
                if key.kind == KeyEventKind::Press
                    && panel.painted.get()
                    && matches!(
                        &panel.body,
                        Body::Preview {
                            validated: true,
                            ..
                        }
                    ) =>
            {
                return (true, self.activate(panel, buffer));
            }
            _ => {}
        }
        panel.painted.set(false);
        self.panel = Some(panel);
        (true, None)
    }
    fn activate(&mut self, panel: Panel, buffer: &mut Buffer) -> Option<&'static str> {
        match &panel.body {
            Body::Menu => {
                if self.failed {
                    self.failed = false;
                    self.retried = false;
                }
                if buffer.composing() {
                    self.notice("Finish typing first.");
                    return None;
                }
                let offset = buffer.selections()[0].head as u32;
                let operation = match panel.selected {
                    0 => LanguageOperation::Hover { offset },
                    1 => LanguageOperation::Completion { offset },
                    2 => LanguageOperation::Definitions { offset },
                    3 => LanguageOperation::Symbols,
                    4 => LanguageOperation::Diagnostics,
                    _ => LanguageOperation::Formatting {
                        tab_size: 4,
                        insert_spaces: true,
                    },
                };
                self.queued = Some((buffer.revision(), operation));
                self.panel = Some(Panel::new(Body::Waiting { suggestions: true }, None));
            }
            Body::Results { reply, offset } => match &reply.result {
                LanguageResult::Completion { items, .. } => {
                    let Some(item) = items.get(panel.selected) else {
                        self.panel = Some(panel);
                        return None;
                    };
                    match validation::completion(item, &reply.document, buffer, *offset) {
                        Ok(proposal) => {
                            self.panel = Some(Panel::preview(proposal, false, buffer));
                        }
                        Err(_) => self.notice(EDIT_FAILED),
                    }
                }
                LanguageResult::EditProposal(proposals) if !proposals.is_empty() => {
                    self.panel = Some(Panel::preview(proposals[0].clone(), false, buffer));
                }
                LanguageResult::Symbols(items) => {
                    if let Some(item) = items.get(panel.selected) {
                        self.jump(item.range, buffer);
                    } else {
                        self.panel = Some(panel);
                    }
                }
                LanguageResult::Definitions(items) => {
                    if let Some(item) = items.get(panel.selected) {
                        if item.document == reply.document && item.path == buffer.target.path {
                            self.jump(item.range, buffer);
                        } else {
                            self.panel = Some(panel);
                        }
                    } else {
                        self.panel = Some(panel);
                    }
                }
                LanguageResult::Diagnostics { items, .. } => {
                    if let Some(item) = items.get(panel.selected) {
                        self.jump(item.range, buffer);
                    } else {
                        self.panel = Some(panel);
                    }
                }
                _ => self.panel = Some(panel),
            },
            Body::Preview {
                proposal,
                validated: false,
            } => {
                if !validation::proposal(proposal, buffer) {
                    self.notice(EDIT_FAILED);
                    return None;
                }
                self.validation = Some(proposal.clone());
                self.panel = Some(Panel::new(Body::Waiting { suggestions: false }, None));
            }
            Body::Preview {
                proposal,
                validated: true,
            } => match validation::apply(proposal, buffer) {
                Ok(changed) => {
                    self.dismiss();
                    self.observe(buffer);
                    return Some(if changed {
                        "Edit applied · Undo reverts it"
                    } else {
                        "No change needed"
                    });
                }
                Err(_) => self.notice(EDIT_FAILED),
            },
            _ => self.panel = Some(panel),
        }
        None
    }
    fn jump(&mut self, range: ByteRange, buffer: &mut Buffer) {
        if !validation::range(buffer, range) {
            self.notice(JUMP_FAILED);
            return;
        }
        match buffer.select(vec![Selection {
            anchor: range.start as usize,
            head: range.end as usize,
        }]) {
            Ok(()) => {
                buffer.reveal_primary();
                self.dismiss();
            }
            Err(_) => self.notice(JUMP_FAILED),
        }
    }
}
fn clipped(text: &str, left: usize, width: usize) -> String {
    let mut result = String::new();
    for glyph in super::super::glyphs(text, 0) {
        if glyph.column >= left.saturating_add(width) {
            break;
        }
        if glyph.column + glyph.width <= left {
            continue;
        }
        if glyph.column < left || glyph.column + glyph.width > left.saturating_add(width) {
            result.push_str(&" ".repeat(
                (glyph.column + glyph.width).min(left.saturating_add(width))
                    - glyph.column.max(left),
            ));
        } else {
            result.push_str(&glyph.text);
        }
    }
    result
}
pub(in super::super::super) fn draw_language(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &LanguageState,
    buffer: &Buffer,
    no_color: bool,
) {
    let Some(panel) = &state.panel else {
        return;
    };
    if area.is_empty() {
        panel.painted.set(false);
        return;
    }
    // Only the editor rectangle is covered; never replace chat/global navigation.
    let area = Rect::new(area.x, area.y, area.width, area.height.min(18));
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Language · F9 menu · Esc close ")
        .style(theme::style(no_color, theme::TEXT, theme::PANEL))
        .border_style(theme::style(no_color, theme::LINE, theme::PANEL));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let current = panel.current(state, buffer);
    let selected = current
        .then(|| panel.rows.items.get(panel.selected).copied())
        .flatten();
    let count = if current { panel.rows.len } else { 1 };
    let required_height = if matches!(&panel.body, Body::Preview { .. }) {
        6
    } else {
        3
    };
    let usable = inner.width >= 24 && inner.height >= required_height;
    let selected_visible = selected.is_none_or(|row| {
        row >= panel.scroll && row < panel.scroll + usize::from(inner.height.saturating_sub(1))
    });
    panel.painted.set(current && usable && selected_visible);
    if inner.is_empty() {
        return;
    }
    let body = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(1),
    );
    // Skip rows ourselves rather than truncating long output to a u16 line offset.
    let lines: Vec<_> = if current {
        (panel.scroll..count)
            .take(usize::from(body.height))
            .map(|row| {
                let (prefix, text) = panel.rows.line(row, panel.selected);
                Line::raw(clipped(
                    &format!("{prefix}{text}"),
                    panel.left,
                    usize::from(body.width),
                ))
            })
            .collect()
    } else {
        vec![Line::raw("The file changed. F9 to try again.")]
    };
    frame.render_widget(
        Paragraph::new(lines).style(theme::style(no_color, theme::TEXT, theme::PANEL)),
        body,
    );
    if let Some(row) = selected.filter(|_| selected_visible) {
        frame.set_cursor_position((inner.x, inner.y + (row - panel.scroll) as u16));
    }
    let action = if matches!(
        &panel.body,
        Body::Preview {
            validated: true,
            ..
        }
    ) {
        "a apply"
    } else {
        "Enter"
    };
    let footer = if !usable {
        "Enlarge editor to use language actions".into()
    } else {
        format!(
            "↑↓ select/scroll · PgUp/PgDn · ←→ pan · {action} · {}/{}",
            panel.scroll + 1,
            count
        )
    };
    frame.render_widget(
        Paragraph::new(footer).style(theme::style(no_color, theme::MUTED, theme::PANEL)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}
