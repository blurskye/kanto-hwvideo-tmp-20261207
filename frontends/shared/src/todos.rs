//! The chat's todo list as the clients show it, rebuilt from the transcript's tool calls.

use kanto_contracts::todos::{Todo, TodoStatus};

/// A finished list goes away; open and blocked items stay in view.
pub fn worth_showing(todos: &[Todo]) -> bool {
    todos
        .iter()
        .any(|todo| todo.status != TodoStatus::Completed)
}

/// What a row says: the in-progress item uses its present-tense wording.
pub fn label(todo: &Todo) -> &str {
    match (todo.status, todo.active_form.as_deref()) {
        (TodoStatus::InProgress, Some(form)) if !form.trim().is_empty() => form,
        _ => &todo.content,
    }
}

pub fn mark(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Completed => "✓",
        TodoStatus::InProgress => "▸",
        TodoStatus::Blocked => "⊘",
        TodoStatus::Pending => "○",
    }
}

/// The rows that fit in `rows` lines: finished items drop out first, then the tail is cut.
/// The second value is how many items are not shown.
pub fn window(todos: &[Todo], rows: usize) -> (Vec<&Todo>, usize) {
    let mut shown: Vec<&Todo> = todos.iter().collect();
    if shown.len() > rows {
        let finished = shown.len() - rows;
        let mut drop = finished;
        shown.retain(|todo| {
            let skip = drop > 0 && todo.status == TodoStatus::Completed;
            drop -= usize::from(skip);
            !skip
        });
        shown.truncate(rows);
    }
    let hidden = todos.len() - shown.len();
    (shown, hidden)
}

/// "3 of 5 done", for the list's heading.
pub fn progress(todos: &[Todo]) -> String {
    let done = todos
        .iter()
        .filter(|t| t.status == TodoStatus::Completed)
        .count();
    format!("{done} of {} done", todos.len())
}

/// The chat's todo list replayed from its tool calls, given as presentation kind and
/// arguments. A call the backend presents as a todo row replaces the list when its
/// arguments carry one. Names are not read.
pub fn from_tool_calls<'a>(
    calls: impl IntoIterator<Item = (kanto_contracts::tools::ToolPresentationKind, &'a str)>,
) -> Vec<kanto_contracts::todos::Todo> {
    let mut list = Vec::new();
    for (kind, arguments) in calls {
        if kind != kanto_contracts::tools::ToolPresentationKind::Todo {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(arguments) else {
            continue;
        };
        if let Ok(todos) = kanto_contracts::todos::parse(&value) {
            list = todos;
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    fn todo(content: &str, status: TodoStatus) -> Todo {
        Todo {
            content: content.into(),
            status,
            active_form: None,
            reason: None,
        }
    }

    #[test]
    fn labels_and_progress_use_saved_todos() {
        let list = [
            todo("a", TodoStatus::Completed),
            Todo {
                active_form: Some("Doing b".into()),
                ..todo("b", TodoStatus::InProgress)
            },
        ];
        assert_eq!(label(&list[1]), "Doing b");
        assert_eq!(label(&list[0]), "a");
        assert_eq!(progress(&list), "1 of 2 done");
        assert!(worth_showing(&list));
    }

    #[test]
    fn a_finished_list_is_not_shown_but_a_blocked_one_is() {
        let finished = [todo("a", TodoStatus::Completed)];
        assert!(!worth_showing(&finished));
        let blocked = [Todo {
            reason: Some("no key".into()),
            ..todo("a", TodoStatus::Blocked)
        }];
        assert!(worth_showing(&blocked));
        assert!(!worth_showing(&[]));
    }

    #[test]
    fn a_short_window_drops_finished_items_before_open_ones() {
        let list = [
            todo("a", TodoStatus::Completed),
            todo("b", TodoStatus::Completed),
            todo("c", TodoStatus::InProgress),
            todo("d", TodoStatus::Pending),
        ];
        let (shown, hidden) = window(&list, 3);
        assert_eq!(
            shown.iter().map(|t| t.content.as_str()).collect::<Vec<_>>(),
            ["b", "c", "d"]
        );
        assert_eq!(hidden, 1);
        assert_eq!(window(&list, 9).1, 0);
    }
}

#[cfg(test)]
mod by_kind_tests {
    use super::*;
    use kanto_contracts::tools::ToolPresentationKind;

    #[test]
    fn the_list_is_found_by_kind_and_a_todo_row_replaces_it() {
        let first =
            serde_json::json!({ "todos": [{"content": "a", "status": "pending"}] }).to_string();
        let second =
            serde_json::json!({ "todos": [{"content": "b", "status": "completed"}] }).to_string();
        let found = from_tool_calls([
            (ToolPresentationKind::Todo, first.as_str()),
            (ToolPresentationKind::Other, first.as_str()),
            (ToolPresentationKind::Todo, second.as_str()),
            (ToolPresentationKind::Todo, "{}"),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].content, "b");
    }
}
