//! The chat's todo list, pinned above the composer while any item is unfinished.
use super::theme::{self, ACCENT, MUTED, RED, TEXT};
use kanto_contracts::todos::{Todo, TodoStatus};
use kanto_frontend_shared::todos;
use ratatui::{
    style::Modifier,
    text::{Line, Span},
};

/// Most rows the list asks for; the shell gives it fewer on a short screen.
pub(crate) const PREFERRED_ROWS: usize = 10;

/// The list in at most `rows` lines: a heading, the items and, when some do not fit, a "more" line.
pub(crate) fn lines(list: &[Todo], no_color: bool, rows: usize) -> Vec<Line<'static>> {
    if !todos::worth_showing(list) || rows == 0 {
        return Vec::new();
    }
    let style = |color| theme::style(no_color, color, theme::GROUND);
    let (mut shown, mut hidden) = todos::window(list, rows - 1);
    if hidden > 0 {
        (shown, hidden) = todos::window(list, rows.saturating_sub(2));
    }
    let mut out = vec![Line::from(Span::styled(
        format!("Todos · {}", todos::progress(list)),
        style(MUTED).add_modifier(Modifier::BOLD),
    ))];
    if rows == 1 {
        return out;
    }
    for todo in shown {
        let (color, weight) = match todo.status {
            TodoStatus::Completed => (MUTED, Modifier::empty()),
            TodoStatus::InProgress => (ACCENT, Modifier::BOLD),
            TodoStatus::Blocked => (RED, Modifier::empty()),
            TodoStatus::Pending => (TEXT, Modifier::empty()),
        };
        let mut text = format!("  {} {}", todos::mark(todo.status), todos::label(todo));
        if let Some(reason) = todo
            .reason
            .as_deref()
            .filter(|_| todo.status == TodoStatus::Blocked)
        {
            text.push_str(&format!(" — {reason}"));
        }
        out.push(Line::from(Span::styled(
            crate::render::display_text(&text),
            style(color).add_modifier(weight),
        )));
    }
    if hidden > 0 {
        out.push(Line::from(Span::styled(
            format!("  … {hidden} more"),
            style(MUTED),
        )));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: serde_json::Value) -> Vec<Todo> {
        kanto_frontend_shared::todos::from_tool_calls([(
            kanto_contracts::tools::ToolPresentationKind::Todo,
            serde_json::json!({ "todos": items }).to_string().as_str(),
        )])
    }

    #[test]
    fn open_items_are_listed_under_a_progress_heading() {
        let rows = lines(
            &list(serde_json::json!([
                {"content": "Write parser", "status": "completed"},
                {"content": "Run tests", "status": "in_progress", "activeForm": "Running tests"},
                {"content": "Deploy", "status": "blocked", "reason": "Needs the key"}
            ])),
            true,
            PREFERRED_ROWS,
        );
        let text: Vec<String> = rows
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(text[0], "Todos · 1 of 3 done");
        assert_eq!(text[1], "  ✓ Write parser");
        assert_eq!(text[2], "  ▸ Running tests");
        assert_eq!(text[3], "  ⊘ Deploy — Needs the key");
    }

    #[test]
    fn a_finished_list_shows_nothing() {
        assert!(lines(
            &list(serde_json::json!([{"content": "a", "status": "completed"}])),
            true,
            PREFERRED_ROWS
        )
        .is_empty());
    }

    #[test]
    fn a_one_row_allocation_is_the_heading_alone() {
        let list = list(serde_json::json!([{"content": "a", "status": "pending"}]));
        assert_eq!(lines(&list, true, 1).len(), 1);
    }

    #[test]
    fn a_short_allocation_still_reports_how_many_items_are_hidden() {
        let items: Vec<_> = (0..10)
            .map(|n| serde_json::json!({"content": format!("item {n}"), "status": "pending"}))
            .collect();
        let rows = lines(&list(serde_json::Value::Array(items)), true, 7);
        let text: Vec<String> = rows
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(text.len(), 7);
        assert_eq!(text[0], "Todos · 0 of 10 done");
        assert_eq!(text[5], "  ○ item 4");
        assert_eq!(text[6], "  … 5 more");
    }
}
