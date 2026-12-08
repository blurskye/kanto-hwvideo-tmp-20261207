use super::*;
use crate::tui::{theme, widgets::SettingsRows};
use ratatui::{layout::Rect, text::Span, Frame};

const LABELS: [&str; 8] = [
    "Short name",
    "Name",
    "Command",
    "Arguments",
    "Secret names",
    "Project (optional)",
    "Sign-in",
    "Allowed tools",
];

pub(super) fn field_label(index: usize, local: bool) -> &'static str {
    if index == 2 && !local {
        "Address"
    } else {
        LABELS[index]
    }
}

pub(in crate::tui) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    footer: Rect,
    owner: &Owner,
    no_color: bool,
) {
    let mut rows = SettingsRows::with_field_columns(area.width.saturating_sub(23).min(44));
    if !owner.form {
        rows.heading("MCP servers");
        rows.text("");
        for (index, view) in owner.page.iter().enumerate() {
            rows.row_with_hint(
                &view.definition.label,
                match &view.definition.transport {
                    McpTransport::Stdio { executable, .. } => executable,
                    McpTransport::StreamableHttp { endpoint, .. } => endpoint,
                },
                Span::raw(if view.enabled { "›" } else { "Off  ›" }),
                owner.server == index,
                false,
            );
            if owner.server == index {
                rows.action_notice(&owner.status);
                rows.action_notice(owner.read_error);
            }
            rows.text("");
        }
        if owner.page.is_empty() {
            rows.action_notice(&owner.status);
            rows.action_notice(owner.read_error);
            if !owner.loaded && owner.pending.is_some() {
                rows.notice("Loading servers…");
            } else if owner.loaded {
                rows.notice("No servers");
            }
        }
        let mut hints = Vec::new();
        if !owner.page.is_empty() {
            hints.extend([("↑↓ move", 0), ("Enter edit", 0)]);
        }
        hints.extend([("F5 refresh", 0), ("Ctrl+N add", 1), ("r add remote", 2)]);
        if owner.next_after.is_some() {
            hints.push(("F6 next page", 0));
        }
        hints.push(("Esc back", 0));
        rows.draw(frame, area, footer, &hints, false, no_color);
        return;
    }

    rows.heading(if owner.view.is_some() {
        "Edit server"
    } else {
        "New server"
    });
    rows.text("");
    for &i in owner.form_fields() {
        let label = field_label(i, owner.local);
        let selected = i == owner.selected;
        if i == 0 && owner.view.is_some() {
            rows.read_only_field(label, owner.fields[i].text(), selected);
        } else if !selected && matches!(i, 4 | 5 | 7) && owner.fields[i].is_empty() {
            rows.row(
                label,
                None,
                Span::styled("–", theme::style(no_color, theme::MUTED, theme::BG)),
                false,
                false,
            );
        } else if i == 4 && !selected {
            let names = shlex::split(owner.fields[i].text()).map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry.split_once('=').map(|(_, secret)| secret))
                    .collect::<Vec<_>>()
                    .join(", ")
            });
            rows.field_preview(
                label,
                names.unwrap_or_default(),
                owner.fields[i].text() != owner.baseline[i] || !owner.rebind.is_empty(),
            );
        } else {
            rows.field(
                label,
                &owner.fields[i],
                selected,
                owner.fields[i].text() != owner.baseline[i]
                    || (i == owner.secret_field() && !owner.rebind.is_empty()),
            );
        }
        if selected {
            rows.action_notice(&owner.status);
            rows.action_notice(owner.read_error);
            if i == owner.secret_field() && owner.loaded {
                let project = owner.fields[5].text();
                let mut changed = false;
                let mut unavailable = false;
                for (slot, saved) in owner.saved_bindings() {
                    match owner.current_secret(saved, project, slot) {
                        Some(current) if saved != current => changed = true,
                        None => unavailable = true,
                        _ => {}
                    }
                }
                if unavailable {
                    rows.notice("A saved secret is unavailable.");
                }
                if changed && owner.rebind.is_empty() {
                    rows.notice("Secret changed. F7 selects the current version.");
                }
            }
        }
        rows.text("");
    }
    if let Some(view) = &owner.view {
        if !view.tools.is_empty() {
            rows.heading("Tools");
            for tool in &view.tools {
                rows.text(&tool.name);
            }
        }
    }
    let mut hints = vec![("↑↓ move", 0), ("F5 refresh", 1)];
    if owner.view.is_none() || owner.definition_dirty() {
        hints.push(("Ctrl+S save server", 0));
    }
    if owner.view.is_some() && !owner.dirty() {
        hints.push(("Ctrl+R remove", 1));
    }
    if owner.view.is_some() && !owner.definition_dirty() {
        if owner.selected == 7 || owner.fields[7].text() != owner.baseline[7] {
            hints.push(("Ctrl+G save allowed tools", 0));
        }
        hints.extend([("Ctrl+E on/off", 2), ("Ctrl+L find tools", 2)]);
    }
    hints.push(("Esc back", 0));
    if owner.confirm.is_some() {
        hints.clear();
    }
    rows.draw(
        frame,
        area,
        footer,
        &hints,
        owner.confirm.is_none() && owner.pending.is_none(),
        no_color,
    );
    if let Some(operation) = &owner.confirm {
        let remove = matches!(operation, Operation::Remove(_));
        let question = match operation {
            Operation::Remove(_) => format!(
                "Remove {}? Its tools stop working.",
                owner
                    .view
                    .as_ref()
                    .map(|view| view.definition.label.as_str())
                    .unwrap_or_default()
            ),
            Operation::Discover(_) if owner.local => {
                "Find tools? This runs the server's command outside the sandbox.".into()
            }
            Operation::Discover(_) => "Find tools? This connects to the server over HTTPS.".into(),
            Operation::Configure(change) => match owner.view.as_ref() {
                Some(view) if view.enabled != change.enabled => {
                    if change.enabled {
                        "Enable this server?"
                    } else {
                        "Disable this server?"
                    }
                }
                _ => "Change allowed tools?",
            }
            .into(),
            Operation::Load(_) | Operation::Save(_) => unreachable!("not confirmed here"),
        };
        let modal = super::super::hub::Modal::Info {
            title: "Confirm".into(),
            lines: vec![question],
            scroll: 0,
        };
        let hint = match (remove, owner.confirm_cancel) {
            (true, false) => "› Remove / Cancel",
            (true, true) => "Remove / › Cancel",
            (false, false) => "› Yes / Cancel",
            (false, true) => "Yes / › Cancel",
        };
        super::super::hub::render::draw_modal(frame, area, &modal, Some(hint), no_color);
    }
}
