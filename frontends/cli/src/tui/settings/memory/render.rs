use super::*;
use crate::tui::{
    theme,
    widgets::{self, SettingsRows},
};
use kanto_frontend_shared::memory::{meta, mode_label};
use ratatui::{layout::Rect, text::Span, Frame};

pub(in crate::tui) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    footer: Rect,
    owner: &Owner,
    no_color: bool,
) {
    let mut rows = SettingsRows::default();
    let paint = theme::style(no_color, theme::TEXT, theme::INPUT);
    match owner.screen {
        Screen::Record if owner.edit.is_some() => {
            let edit = owner.edit.as_ref().unwrap();
            owner
                .editor_columns
                .set(SettingsRows::multiline_columns(area.width));
            let show_status = |rows: &mut SettingsRows<'_>| {
                rows.action_notice(owner.read_error);
                rows.action_notice(&owner.status);
            };
            rows.heading("Edit memory");
            rows.text("");
            rows.field(
                "Title",
                &edit.title,
                edit.selected == 0,
                edit.title.text() != edit.base.title,
            );
            if edit.selected == 0 {
                show_status(&mut rows);
            }
            rows.text("");
            rows.field(
                "Folder",
                &edit.folder,
                edit.selected == 1,
                edit.folder.text() != edit.base.folder,
            );
            if edit.selected == 1 {
                show_status(&mut rows);
            }
            rows.text("");
            rows.row(
                "Kind",
                None,
                widgets::dropdown_value(edit.kind.label(), no_color),
                edit.selected == 2,
                edit.kind != edit.base.kind,
            );
            if edit.selected == 2 {
                show_status(&mut rows);
            }
            rows.text("");
            rows.field(
                "When it applies",
                &edit.when,
                edit.selected == 3,
                edit.when.text() != edit.base.when.as_deref().unwrap_or_default(),
            );
            if edit.selected == 3 {
                show_status(&mut rows);
            }
            rows.text("");
            let text_rows = if edit.selected == 4 && !owner.read_error.is_empty() {
                rows.action_notice(owner.read_error);
                // Leave room for the refresh error above the editor at any caret position.
                usize::from(
                    area.height
                        .saturating_sub(2 + u16::from(!owner.status.is_empty())),
                )
            } else {
                6
            };
            rows.multiline_field(
                "Text",
                &edit.content,
                area.width,
                text_rows,
                edit.selected == 4,
                edit.content.text() != edit.base.content,
            );
            if edit.selected == 4 {
                rows.action_notice(&owner.status);
            }
            let mut hints = vec![];
            if edit.selected < 4 {
                hints.push(("↑↓ move", 0));
            }
            hints.push(("Tab next field", 1));
            if edit.selected == 2 {
                hints.push(("←→ change", 1));
            }
            hints.extend([("Ctrl+S save", 0), ("Esc back", 0)]);
            rows.draw(
                frame,
                area,
                footer,
                &hints,
                owner.pending.is_none(),
                no_color,
            );
        }
        _ => {
            let model = owner.agent_model_label();
            let details: Vec<_> = owner
                .records
                .iter()
                .map(|record| {
                    meta(record)
                        .split(" · ")
                        .map(|part| if part == "personal" { "Personal" } else { part })
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .collect();
            let selection = owner.rows();
            if selection.is_empty() {
                rows.action_notice(owner.read_error);
            }
            for (i, row) in selection.iter().copied().enumerate() {
                let selected = i == owner.selected;
                match row {
                    Row::Mode => {
                        let control = widgets::dropdown_value(mode_label(owner.mode), no_color);
                        rows.row(
                            "Memory",
                            None,
                            control,
                            selected,
                            owner.saved_mode() != owner.mode,
                        );
                    }
                    Row::AgentModel => rows.row(
                        "Agent model",
                        None,
                        widgets::dropdown_value(&model, no_color),
                        selected,
                        owner
                            .saved
                            .as_ref()
                            .is_some_and(|s| s.settings.agent_model != owner.agent_model),
                    ),
                    Row::Search => {
                        rows.heading("Saved memories");
                        rows.text("");
                        rows.field("Search memories", &owner.query, selected, false);
                        if owner.records_loaded && owner.query.text() != owner.shown_query {
                            let shown = if owner.shown_query.is_empty() {
                                "Showing all memories.".into()
                            } else {
                                format!("Showing results for: {}", owner.shown_query)
                            };
                            rows.notice(&shown);
                        }
                        if owner.records_loaded && owner.records.is_empty() {
                            rows.notice(if owner.shown_query.is_empty() {
                                "No saved memories yet."
                            } else {
                                "No memories match this search."
                            });
                        }
                    }
                    Row::Memory(at) => {
                        let record = &owner.records[at];
                        let confirming = owner.confirm_delete.as_ref().is_some_and(|sent| {
                            matches!(&sent.intent, MemoryOperationIntent::Delete(delete) if delete.id == record.id)
                        });
                        if !confirming {
                            rows.row_with_hint(
                                &record.title,
                                &details[at],
                                Span::raw(if record.pinned { "Pinned ›" } else { "›" }),
                                selected,
                                false,
                            );
                        }
                    }
                    Row::Draft => rows.row(
                        "Unsaved memory",
                        None,
                        Span::styled(
                            owner.edit.as_ref().map_or("", |edit| edit.title.text()),
                            paint,
                        ),
                        selected,
                        true,
                    ),
                    Row::More => rows.row("More memories", None, Span::raw("›"), selected, false),
                }
                if selected && owner.confirm_delete.is_none() {
                    rows.action_notice(owner.read_error);
                    rows.action_notice(&owner.status);
                }
                rows.text("");
            }
            if Shows::of(owner.saved_mode()) == Shows::Memories && owner.chat_id() <= 0 {
                rows.heading("Saved memories");
                rows.text("");
                rows.notice("No saved memories yet.");
            }
            let mut hints = vec![];
            if !selection.is_empty() {
                hints.push(("↑↓ move", 0));
            }
            hints.push(("F5 refresh", 1));
            match owner.row() {
                Some(Row::Mode) => hints.extend([("Space toggle", 0), ("←→ change", 1)]),
                Some(Row::AgentModel) => hints.push(("←→ change", 0)),
                Some(Row::Draft) => hints.push(("Enter edit", 0)),
                Some(Row::Search) => hints.push(("Enter search", 0)),
                Some(Row::Memory(_)) => {
                    hints.extend([("e edit", 0), ("p pin", 2), ("d delete", 1)])
                }
                Some(Row::More) => hints.push(("Enter show more", 0)),
                _ => {}
            }
            if owner.settings_dirty() {
                hints.push(("Ctrl+S save", 0));
            }
            hints.push(("Esc back", 0));
            if owner.confirm_delete.is_some() {
                hints.clear();
            }
            rows.draw(
                frame,
                area,
                footer,
                &hints,
                owner.pending.is_none(),
                no_color,
            );
            if let Some(record) = owner.confirm_delete.as_ref().and_then(|sent| {
                let MemoryOperationIntent::Delete(delete) = &sent.intent else {
                    return None;
                };
                owner.records.iter().find(|record| record.id == delete.id)
            }) {
                let width = area.width.min(64);
                let height = area.height.min(4);
                widgets::confirmation(
                    frame,
                    Rect::new(
                        area.x + (area.width - width) / 2,
                        area.y + (area.height - height) / 2,
                        width,
                        height,
                    ),
                    "Delete this memory?",
                    Some(&record.title),
                    ("Delete", "  y "),
                    "Esc ",
                    true,
                    no_color,
                );
            }
        }
    }
}
