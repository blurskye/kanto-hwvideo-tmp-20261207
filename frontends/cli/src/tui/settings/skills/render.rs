use super::*;
use crate::tui::{
    theme,
    widgets::fit_text,
    widgets::{self, SettingsRows},
};
use ratatui::{
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    Frame,
};

pub(in crate::tui) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    footer: Rect,
    owner: &Owner,
    no_color: bool,
) {
    let mut rows = SettingsRows::default();
    if let (Some(scroll), Some(instructions)) = (owner.instruction_scroll, owner.instructions()) {
        rows.heading("Instructions");
        let lines = instruction_lines(instructions, area.width);
        let scroll = scroll.min(lines.len().saturating_sub(instruction_height(area)));
        for line in lines
            .into_iter()
            .skip(scroll)
            .take(instruction_height(area))
        {
            rows.text(line);
        }
        rows.draw(
            frame,
            area,
            footer,
            &[("↑↓ scroll", 0), ("Esc back", 0)],
            false,
            no_color,
        );
        return;
    }
    let hints: &[(&str, u8)] = match &owner.mode {
        Mode::Source(editor) => {
            rows.heading("Install from git URL");
            rows.text("");
            rows.field("Git URL or folder", editor, true, false);
            rows.action_notice(owner.notice());
            &[("Enter preview", 0), ("Esc back", 0)]
        }
        Mode::Choose {
            source,
            found,
            index,
            destination,
        } => {
            let folder = std::path::Path::new(source).is_absolute();
            rows.heading(if folder {
                "Install from folder"
            } else {
                "Install from git URL"
            });
            rows.text("");
            rows.read_only_field(if folder { "Folder" } else { "Git URL" }, source, false);
            if !found.is_empty() {
                let label = match destination.as_deref() {
                    None => owner.place_label(SkillScope::Personal),
                    Some(id) => owner
                        .projects
                        .iter()
                        .find(|project| project.id == id)
                        .map_or("Choose destination", |project| project.label.as_str()),
                };
                rows.row(
                    "Install to",
                    None,
                    widgets::dropdown_value(label, no_color),
                    false,
                    false,
                );
            }
            let count = if found.len() == 1 {
                "1 skill".to_owned()
            } else {
                format!("{} skills", found.len())
            };
            rows.text("");
            rows.notice(&count);
            for (i, item) in found.iter().enumerate() {
                rows.item(
                    &item.name,
                    &item.description,
                    Span::raw(if item.has_scripts { "Has scripts" } else { "" }),
                    i == *index,
                );
                if i == *index {
                    rows.action_notice(owner.notice());
                }
                rows.text("");
            }
            if let Some(item) = found.get(*index) {
                rows.notice(&format!("Files · {}", item.total_files));
                for file in item.files.iter().take(12) {
                    rows.notice(&file.path);
                }
            }
            let mut hints = vec![];
            if found.len() > 1 {
                hints.push(("↑↓ move", 0));
            }
            if !owner.projects.is_empty() && !found.is_empty() {
                hints.push(("←→ change", 1));
            }
            if !found.is_empty() && (!owner.projects.is_empty() || destination.is_some()) {
                hints.push(("g Global", 1));
            }
            if !found.is_empty() {
                hints.push(("v instructions", 0));
                if !owner.reread_before_change
                    && destination
                        .as_ref()
                        .is_none_or(|id| owner.projects.iter().any(|project| &project.id == id))
                {
                    hints.push(("Enter install", 0));
                }
            }
            hints.push(("Esc cancel", 0));
            rows.draw(frame, area, footer, &hints, false, no_color);
            return;
        }
        Mode::Filter { project } => {
            rows.heading("Skills");
            rows.action_notice(owner.notice());
            let index = Owner::filter_index(&owner.projects, project.as_deref());
            for (i, label) in std::iter::once("All projects")
                .chain(owner.projects.iter().map(|p| p.label.as_str()))
                .enumerate()
            {
                rows.row(label, None, Span::raw(""), i == index, false);
            }
            &[("↑↓ move", 0), ("Enter select", 0), ("Esc back", 0)]
        }
        Mode::Detail(target) => {
            rows.heading("Skills");
            let mut actions = vec![("↑↓ move", 0)];
            if let Some(skill) = owner.detail_skill(target) {
                rows.text("");
                rows.item(
                    &skill.name,
                    &skill.description,
                    widgets::toggle(skill.enabled, no_color),
                    false,
                );
                rows.text("");
                rows.heading("Copies");
                rows.text("");
                for place in [SkillScope::Personal, SkillScope::Project] {
                    for copy in skill.copies.iter().filter(|copy| copy.scope == place) {
                        let selected = copy.scope == target.scope;
                        let has_personal =
                            skill.copies.iter().any(|c| c.scope == SkillScope::Personal);
                        let badge = if place == SkillScope::Project && has_personal {
                            overrides_global(selected, no_color)
                        } else {
                            Span::raw("")
                        };
                        rows.row_with_hint(
                            owner.place_label(copy.scope),
                            &copy.path,
                            badge,
                            selected,
                            false,
                        );
                        if selected {
                            if !owner.reread_before_change {
                                if copy.updatable {
                                    actions.push(("u update", 1));
                                }
                                actions.push(("d remove", 0));
                                if target.project_directory_id.is_some()
                                    && !skill.copies.iter().any(|c| c.scope == other(copy.scope))
                                {
                                    actions.extend([("c copy", 2), ("m move", 2)]);
                                }
                            }
                            rows.action_notice(owner.notice());
                        }
                        rows.text("");
                    }
                }
            }
            if !owner.reread_before_change {
                actions.push(("e on/off", 2));
            }
            actions.push(("Esc back", 0));
            rows.draw(
                frame,
                area,
                footer,
                &actions,
                owner.pending.is_none(),
                no_color,
            );
            return;
        }

        _ => {
            rows.heading("Skills");
            rows.row(
                "",
                None,
                widgets::dropdown_value(owner.filter_label(), no_color),
                false,
                false,
            );
            rows.text("");
            let installed = owner.rows();
            let mut last_group = None;
            for (i, (skill, scope, project)) in installed.iter().enumerate() {
                let group = (*scope, *project);
                if last_group != Some(group) {
                    rows.heading(if *scope == SkillScope::Personal {
                        owner.place_label(*scope)
                    } else {
                        project.map_or("", |id| owner.project_label(id))
                    });
                    last_group = Some(group);
                    rows.text("");
                }
                let selected = i == owner.selected;
                let toggle = widgets::toggle(skill.enabled, no_color);
                let control = if *scope == SkillScope::Project
                    && skill
                        .copies
                        .iter()
                        .any(|copy| copy.scope == SkillScope::Personal)
                {
                    Line::from(vec![
                        overrides_global(selected, no_color),
                        Span::raw(" "),
                        toggle,
                    ])
                } else {
                    Line::from(toggle)
                };
                rows.item(&skill.name, &skill.description, control, selected);
                if selected {
                    rows.action_notice(owner.notice());
                }
                rows.text("");
            }
            if installed.is_empty() {
                if owner.loaded && owner.next_cursor.is_none() && !owner.reread_before_change {
                    rows.notice("No skills");
                }
                rows.action_notice(owner.notice());
                list_hints(false, owner)
            } else if matches!(owner.mode, Mode::Confirm(_)) {
                &[("y remove", 0), ("n cancel", 0)]
            } else {
                list_hints(true, owner)
            }
        }
    };
    rows.draw(
        frame,
        area,
        footer,
        hints,
        owner.pending.is_none(),
        no_color,
    );
}

fn list_hints(installed: bool, owner: &Owner) -> &'static [(&'static str, u8)] {
    if owner.next_cursor.is_some() && !owner.reread_before_change {
        &[
            ("F6 next page", 0),
            ("i install", 0),
            ("f filter", 1),
            ("Esc back", 0),
        ]
    } else if installed {
        &[
            ("↑↓ move", 0),
            ("Enter details", 0),
            ("i install", 0),
            ("f filter", 1),
            ("Esc back", 0),
        ]
    } else {
        &[("i install", 0), ("f filter", 1), ("Esc back", 0)]
    }
}

fn instruction_lines(instructions: &str, width: u16) -> Vec<String> {
    super::super::hub::render::wrap_chars(instructions, usize::from(width.saturating_sub(2)))
}

fn instruction_height(area: Rect) -> usize {
    usize::from(area.height.saturating_sub(2))
}

pub(super) fn instruction_scroll_max(instructions: &str, area: Rect) -> usize {
    instruction_lines(instructions, area.width)
        .len()
        .saturating_sub(instruction_height(area))
}

fn overrides_global(selected: bool, no_color: bool) -> Span<'static> {
    let bg = if selected {
        theme::SELECTED
    } else {
        theme::INPUT
    };
    Span::styled(
        " Overrides global ",
        theme::style(no_color, theme::MUTED, bg).remove_modifier(Modifier::BOLD),
    )
}
