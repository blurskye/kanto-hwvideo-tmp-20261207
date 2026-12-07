//! The chat's todo list, pinned above the composer while any item is unfinished.
use crate::features::conversations::state::{MessageRole, ToolStatus};
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_contracts::todos::{Todo, TodoStatus};
use kanto_frontend_shared::todos;

#[component]
pub(crate) fn TodoList(app: Signal<AppState>) -> Element {
    let key = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.chat.selected_chat,
            state.chat.history.epoch,
            state
                .chat
                .messages
                .iter()
                .filter(|message| message.role == MessageRole::Tool)
                .filter_map(|message| message.tool.as_ref())
                .filter(|tool| tool.status == ToolStatus::Succeeded)
                .count(),
        )
    });
    let saved = use_resource(move || {
        let key = key();
        let source = crate::features::run_view::capture(app);
        async move {
            let result = async {
                if source.chat_id <= 0 {
                    return Ok(Vec::new());
                }
                source.revalidate().await?;
                source.endpoint()?.load_todos(source.chat_id).await
            }
            .await;
            (key, source.current(), result)
        }
    });
    let read = saved.read();
    let Some((loaded, true, result)) = read.as_ref() else {
        return rsx! {};
    };
    if *loaded != key() {
        return rsx! {};
    }
    match result {
        Ok(list) => rsx! { TodoItems { list: list.clone() } },
        Err(_) => {
            rsx! { span { role: "status", class: "text-xs text-kanto-secondary", "Couldn't load the saved todo list." } }
        }
    }
}

#[component]
fn TodoItems(list: Vec<Todo>) -> Element {
    let mut open = use_signal(|| true);
    if !todos::worth_showing(&list) {
        return rsx! {};
    }
    let progress = todos::progress(&list);
    let shown = open();
    rsx! {
        Div { class: "todo-list mb-2 w-full rounded-2xl border border-kanto-border bg-kanto-content px-3.5 text-xs text-kanto-secondary", aria_label: "Todo list",
            Button {
                class: "flex min-h-9 w-full items-center gap-2 border-0 bg-transparent text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent",
                r#type: "button",
                aria_expanded: shown,
                onclick: move |_| open.toggle(),
                span { class: "shrink-0 font-medium text-kanto-secondary", "Todos" }
                span { class: "min-w-0 flex-1 truncate tabular-nums text-kanto-muted", "{progress}" }
                svg {
                    class: if shown { "size-3.5 shrink-0 rotate-180" } else { "size-3.5 shrink-0" },
                    style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                    view_box: "0 0 24 24",
                    path { d: "m7 10 5 5 5-5" }
                }
            }
            if shown {
                ul { class: "m-0 mb-2 max-h-40 list-none space-y-1 overflow-y-auto p-0",
                    for (index, todo) in list.iter().enumerate() {
                        li { key: "{index}", class: row_class(todo.status), "data-status": status_name(todo.status),
                            span { class: "w-4 shrink-0 text-center", aria_hidden: "true", "{todos::mark(todo.status)}" }
                            span { class: "min-w-0 flex-1 [overflow-wrap:anywhere]",
                                span { class: if todo.status == TodoStatus::Completed { "line-through" } else { "" }, "{todos::label(todo)}" }
                                if let Some(reason) = todo.reason.as_deref().filter(|_| todo.status == TodoStatus::Blocked) {
                                    span { class: "block text-kanto-danger", "{reason}" }
                                }
                            }
                            span { class: "sr-only", "{status_name(todo.status)}" }
                        }
                    }
                }
            }
        }
    }
}

fn row_class(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::InProgress => "flex gap-2 font-medium text-kanto-primary",
        TodoStatus::Completed => "flex gap-2 text-kanto-muted",
        TodoStatus::Blocked => "flex gap-2 text-kanto-danger",
        TodoStatus::Pending => "flex gap-2",
    }
}

fn status_name(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Pending => "pending",
        TodoStatus::InProgress => "in progress",
        TodoStatus::Completed => "done",
        TodoStatus::Blocked => "blocked",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(items: serde_json::Value) -> String {
        let list = kanto_contracts::todos::parse(&serde_json::json!({"todos": items})).unwrap();
        let mut dom = VirtualDom::new_with_props(TodoItems, TodoItemsProps { list });
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn open_list_shows_progress_the_active_wording_and_blocked_reasons() {
        let html = render(serde_json::json!([
            {"content": "Write parser", "status": "completed"},
            {"content": "Run tests", "status": "in_progress", "activeForm": "Running tests"},
            {"content": "Deploy", "status": "blocked", "reason": "Needs the key"},
            {"content": "Announce", "status": "pending"}
        ]));
        assert!(html.contains("1 of 4 done"), "{html}");
        assert!(
            html.contains("Running tests") && !html.contains(">Run tests<"),
            "{html}"
        );
        assert!(html.contains("Needs the key"), "{html}");
        assert!(html.contains("data-status=\"in progress\""), "{html}");
    }

    #[test]
    fn a_finished_list_is_not_pinned() {
        let html = render(serde_json::json!([{"content": "Write parser", "status": "completed"}]));
        assert!(!html.contains("Todo list"), "{html}");
    }
}
