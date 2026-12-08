//! Semantic tool headings and bodies. Display metadata never grants authority.
mod body;
mod diff;
mod structured;
use super::{ToolDisplay, ToolState};
use crate::render::display_text;
pub(super) use body::render_body;
use kanto_contracts::tools::ToolPresentationKind as K;

pub(super) fn kind(tool: &ToolDisplay) -> K {
    // The backend's presentation is the only source of a call's kind.
    tool.presentation().kind
}
pub(super) fn failed(tool: &ToolDisplay) -> bool {
    matches!(
        tool.state,
        ToolState::Failed | ToolState::Interrupted | ToolState::Cancelled
    )
}
/// Minimal keeps ordinary calls compact; interactive controls always stay visible.
pub(super) fn expanded_default(
    tool: &ToolDisplay,
    view: kanto_contracts::device_preferences::ToolCallView,
) -> bool {
    use kanto_contracts::device_preferences::ToolCallView;
    match view {
        ToolCallView::Full => true,
        ToolCallView::Minimal => kanto_frontend_shared::tool_fold::visible(tool.presentation()),
        ToolCallView::Compressed => {
            failed(tool)
                || tool.state == ToolState::Unknown
                || matches!(kind(tool), K::Write | K::Edit | K::Command)
                || kanto_frontend_shared::tool_fold::visible(tool.presentation())
        }
    }
}
pub(super) fn inset(tool: &ToolDisplay, expanded: bool) -> bool {
    expanded
        && (kind(tool) == K::Command
            || (tool.state == ToolState::Succeeded
                && tool.presentation().project_details.is_none()
                && matches!(kind(tool), K::Read | K::Write | K::Edit)))
}
pub(super) fn arguments(tool: &ToolDisplay) -> serde_json::Value {
    if tool.presentation().arguments.is_null() {
        serde_json::from_str(tool.arguments()).unwrap_or_default()
    } else {
        tool.presentation().arguments.clone()
    }
}
pub(super) fn target(tool: &ToolDisplay) -> String {
    let p = tool.presentation();
    let args = arguments(tool);
    let query = (kind(tool) == K::Search)
        .then(|| {
            p.search_query.as_deref().or_else(|| {
                args.get("query")
                    .or_else(|| args.get("pattern"))
                    .and_then(|v| v.as_str())
            })
        })
        .flatten();
    display_text(
        query
            .or(p.target.as_deref().filter(|s| !s.trim().is_empty()))
            .or_else(|| {
                ["path", "command", "url", "pattern"]
                    .into_iter()
                    .find_map(|key| args.get(key).and_then(|v| v.as_str()))
            })
            .unwrap_or(if matches!(kind(tool), K::Read | K::Write | K::Edit) {
                "file"
            } else {
                ""
            }),
    )
}
fn heading(tool: &ToolDisplay) -> String {
    let running = tool.state == ToolState::Running;
    let success = tool.state == ToolState::Succeeded;
    let shown_target = if tool.name == "subagent_start" {
        String::new()
    } else {
        target(tool)
    };
    // A command is headed by the command it ran, from its arguments; a descriptive
    // target never replaces it. A call with no command or no target shows its title.
    let command = arguments(tool)
        .get("command")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_owned);
    let shown = match kind(tool) {
        K::Command if command.is_none() => K::Other,
        K::Delegate if shown_target.is_empty() => K::Other,
        kind => kind,
    };
    if let Some(command) = command.as_deref().filter(|_| shown == K::Command) {
        return format!("$ {}", display_text(command));
    }
    let (icon, action): (&str, String) = match shown {
        K::Read => ("→", if running { "Reading" } else { "Read" }.into()),
        K::Write => (
            "#",
            if running {
                "Writing"
            } else if success {
                "Wrote"
            } else {
                "Write"
            }
            .into(),
        ),
        K::Edit => ("←", if running { "Editing" } else { "Edit" }.into()),
        K::Search => ("→", "Search".into()),
        K::List => ("→", if running { "Listing" } else { "List" }.into()),
        K::Fetch => (
            "→",
            if running {
                "Fetching"
            } else if success {
                "Fetched"
            } else {
                "Fetch"
            }
            .into(),
        ),
        K::Delegate => (
            "→",
            if running {
                "Delegating to"
            } else if success {
                "Delegated to"
            } else {
                "Delegate to"
            }
            .into(),
        ),
        K::Todo => ("☷", "Todo list".into()),
        _ => (
            "◇",
            if tool.presentation().title.is_empty() {
                tool.name.replace('_', " ")
            } else {
                tool.presentation().title.clone()
            },
        ),
    };
    format!(
        "{} {action} {}",
        if running {
            "◌"
        } else if failed(tool) {
            "!"
        } else {
            icon
        },
        shown_target
    )
    .trim_end()
    .to_owned()
}
pub(super) fn inspection_heading(
    tool: &ToolDisplay,
    child_label: Option<&(String, String)>,
) -> String {
    if tool.name != "subagent_start" {
        return heading(tool);
    }
    heading_line(
        tool,
        child_label,
        false,
        true,
        kanto_contracts::device_preferences::ToolCallView::Minimal,
    )
    .spans
    .iter()
    .map(|span| span.content.as_ref())
    .collect()
}

pub(super) fn heading_line(
    tool: &ToolDisplay,
    child_label: Option<&(String, String)>,
    focused: bool,
    no_color: bool,
    view: kanto_contracts::device_preferences::ToolCallView,
) -> ratatui::text::Line<'static> {
    use super::markdown::style;
    use super::theme;
    use ratatui::text::{Line, Span};
    let running = tool.state == ToolState::Running;
    let raw = heading(tool);
    let remainder = raw.split_once(' ').map_or(raw.as_str(), |(_, rest)| rest);
    let command = raw.starts_with("$ ");
    let shown_target = target(tool);
    let (verb, arg) = if command {
        (if running { "Running" } else { "Ran" }, remainder)
    } else if let Some(verb) = remainder
        .strip_suffix(&shown_target)
        .filter(|_| !shown_target.is_empty())
    {
        (verb.trim_end(), shown_target.as_str())
    } else if let Some((verb, arg)) = remainder.split_once(" · ") {
        (verb, arg)
    } else {
        (remainder, "")
    };
    let (glyph, color) = match tool.state {
        ToolState::Succeeded => ("✓ ", theme::GREEN),
        ToolState::Running => ("⠋ ", theme::ACCENT),
        ToolState::Unknown => ("? ", theme::MUTED),
        _ => ("✗ ", theme::RED),
    };
    let verb_style = style(
        if focused {
            theme::ACCENT
        } else if failed(tool) {
            theme::RED
        } else {
            theme::TEXT
        },
        no_color,
    )
    .bold();
    if tool.name == "subagent_start"
        && (child_label.is_some() || tool.state == ToolState::Succeeded)
    {
        use kanto_frontend_shared::conversations::run_projection::UNKNOWN_CHILD_NAME;
        let args = arguments(tool);
        let saved_task = args["task"]
            .as_str()
            .filter(|task| !(task.starts_with('<') && task.ends_with(" bytes>")))
            .unwrap_or_default();
        let (name, task) = child_label
            .map(|(name, task)| (name.as_str(), task.as_str()))
            .unwrap_or((UNKNOWN_CHILD_NAME, saved_task));
        let mut spans = vec![
            Span::styled(glyph, style(color, no_color)),
            Span::styled(
                "Spawned agent",
                if focused {
                    verb_style.underlined()
                } else {
                    verb_style
                },
            ),
            Span::raw(" · "),
            Span::styled(display_text(name), style(theme::TEXT, no_color)),
        ];
        let task = theme::task_line(task);
        if !task.is_empty() {
            spans.push(Span::raw(format!(" · {}", display_text(task))));
        }
        if view != kanto_contracts::device_preferences::ToolCallView::Minimal
            && tool.state == ToolState::Succeeded
        {
            spans.push(Span::raw(if args["background"].as_bool() == Some(true) {
                "  background"
            } else {
                "  waits"
            }));
        }
        return Line::from(spans);
    }
    let mut spans = vec![
        Span::styled(glyph, style(color, no_color)),
        Span::styled(
            display_text(verb),
            if focused {
                verb_style.underlined()
            } else {
                verb_style
            },
        ),
    ];
    if !arg.is_empty() {
        spans.push(Span::raw(
            if matches!(kind(tool), K::Delegate) && raw.contains(" · ") {
                " · "
            } else {
                " "
            },
        ));
        spans.push(Span::styled(
            display_text(arg),
            style(theme::SYNTAX_STRING, no_color),
        ));
    }
    Line::from(spans)
}

pub(super) fn duration(ms: u64) -> String {
    if ms < 100 {
        format!("{ms}ms")
    } else if ms % 1000 == 0 {
        format!("{}s", ms / 1000)
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

pub(super) fn command_output(tool: &ToolDisplay) -> &str {
    use kanto_contracts::tools::project::{CommandOutcome, ProjectToolDetails};
    if let Some(ProjectToolDetails::Command(outcome)) = &tool.presentation().project_details {
        if let Some((first, rest)) = tool.output.split_once('\n') {
            if serde_json::from_str::<CommandOutcome>(first).ok().as_ref() == Some(outcome) {
                return rest;
            }
        }
    }
    &tool.output
}

pub(super) fn failure_excerpt(tool: &ToolDisplay) -> Vec<String> {
    if kind(tool) == K::Command {
        command_output(tool)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(2)
            .map(str::to_owned)
            .collect()
    } else {
        structured::rows(kind(tool), &tool.output)
            .into_iter()
            .filter(|line| !line.trim().is_empty())
            .take(2)
            .collect()
    }
}

pub(super) fn trailing(
    tool: &ToolDisplay,
    expanded: bool,
    focused: bool,
    no_color: bool,
    _view: kanto_contracts::device_preferences::ToolCallView,
) -> ratatui::text::Line<'static> {
    use super::markdown::{style, MUTED, RED};
    use kanto_contracts::tools::project::ProjectToolDetails;
    use ratatui::text::Line;
    let p = tool.presentation();
    let number = |key: &str| -> Option<usize> {
        let data: serde_json::Value = serde_json::from_str(&tool.output).ok()?;
        Some(data.get(key)?.as_array()?.len())
    };
    let mut parts = Vec::new();
    if let Some(ProjectToolDetails::Command(outcome)) = &p.project_details {
        if let Some(exit) = outcome.exit_code {
            parts.push(format!("exit {exit}"));
        }
        if let Some(signal) = outcome.signal {
            parts.push(format!("signal {signal}"));
        }
    } else if tool.state == ToolState::Succeeded {
        let result = match kind(tool) {
            K::Read => p
                .after
                .as_ref()
                .map(|s| (s.lines().count(), "line", "lines")),
            K::Search => p
                .sources
                .as_ref()
                .map(|s| s.links.len())
                .or_else(|| number("matches"))
                .map(|n| (n, "match", "matches")),
            K::List => number("entries").map(|n| (n, "entry", "entries")),
            _ => None,
        };
        if let Some((n, one, many)) = result {
            parts.push(format!("{n} {}", if n == 1 { one } else { many }));
        }
    }
    if failed(tool) || focused {
        if let Some(ms) = tool.duration_ms() {
            parts.push(duration(ms));
        }
    }
    if focused {
        parts.push(
            if expanded {
                "Enter collapse"
            } else {
                "Enter open"
            }
            .into(),
        );
        parts.push("i inspect".into());
        parts.push("c copy…".into());
    }
    Line::styled(
        parts.join(" · "),
        style(if failed(tool) { RED } else { MUTED }, no_color),
    )
}
