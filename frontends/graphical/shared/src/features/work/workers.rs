//! A disposable view of durable native workers. Closing it never stops work.
use crate::{
    models::AppState,
    primitives::controls::{Button, Div, Input},
};
use dioxus::prelude::*;
use kanto_client::connection::{ClientError, RuntimeConnection};
use kanto_contracts::runs::RunLifecycleState;

#[component]
pub(crate) fn Workers(app: Signal<AppState>, on_load_chat: EventHandler<usize>) -> Element {
    let mut open = use_signal(|| false);
    let chat = app.read().chat.selected_chat;
    rsx! {
        if chat > 0 {
            Div { class: "shrink-0 border-b border-kanto-border",
                Button { r#type: "button", class: "min-h-9 px-4 text-xs text-kanto-secondary hover:bg-kanto-hover", aria_expanded: open(),
                    onclick: move |_| open.toggle(), if open() { "Close workers" } else { "Workers" } }
                if open() { Panel { app, on_load_chat } }
            }
        }
    }
}

#[component]
fn Panel(app: Signal<AppState>, on_load_chat: EventHandler<usize>) -> Element {
    let mut refresh = use_signal(|| 0u64);
    let mut query = use_signal(String::new);
    let mut busy = use_signal(|| None::<String>);
    let mut notice = use_signal(|| None::<(String, bool)>);
    let view = use_memo(move || {
        let s = app.read();
        (
            s.chat.selected_chat,
            s.chat.attachment_epoch,
            s.projects.selected_id.clone(),
            s.auth.selection_epoch.clone(),
            s.runtime.selection_epoch.clone(),
            s.auth.binding.clone(),
        )
    });
    let tree = use_resource(move || {
        let identity = view();
        let _ = refresh();
        let source = crate::features::run_view::capture(app);
        async move {
            let result = match &source.connection.endpoint {
                Ok(endpoint) => endpoint.workers(source.chat_id).await,
                Err(error) => Err(error.clone()),
            };
            (
                identity,
                if source.current() {
                    result
                } else {
                    Err(ClientError::StaleContext)
                },
            )
        }
    });
    let changes = try_consume_context::<crate::features::attention::Live>();
    use_future(move || async move {
        let mut seen = None;
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(1)).await;
            if *tree.state().peek() == UseResourceState::Pending {
                continue;
            }
            let chat = view.peek().0;
            let revision = changes.map(|live| (chat, live.worker_revision(chat as i64)));
            let changed = revision.is_some() && revision != seen;
            seen = revision;
            let active = tree.peek().as_ref().is_some_and(|(identity, result)| {
                *identity == *view.peek()
                    && result
                        .as_ref()
                        .is_ok_and(|t| t.workers.iter().any(|w| w.status.is_active()))
            });
            if changed || (changes.is_none() && active) {
                refresh += 1;
            }
        }
    });
    let result = tree()
        .filter(|(identity, _)| identity == &view())
        .map(|(_, result)| result);
    let search = query().to_lowercase();
    rsx! {
        section { class: "max-h-[45vh] overflow-y-auto px-4 pb-3", aria_label: "Native workers",
            Div { class: "flex items-center gap-2 pb-2",
                Input { class: "kanto-field min-w-0 flex-1", aria_label: "Search workers", placeholder: "Search names, assignments or status", value: "{query}", oninput: move |event: FormEvent| query.set(event.value()) }
                Button { class: "min-h-9 px-2 text-xs", onclick: move |_| refresh += 1, "Refresh" }
            }
            if let Some((message, failed)) = notice() {
                p { role: if failed { "alert" } else { "status" },
                    class: if failed { "text-xs text-kanto-danger" } else { "text-xs text-kanto-muted" }, "{message}" }
            }
            match result {
                None => rsx! {},
                Some(Err(error)) => rsx! { p { role: "alert", class: "text-xs text-kanto-danger", "Couldn't load workers: {error:?}. Refresh to try again." } },
                Some(Ok(tree)) => rsx! {
                    if tree.workers.is_empty() { p { class: "text-xs text-kanto-muted", "No recorded runs in this conversation." } }
                    for worker in tree.workers.into_iter().filter(|w| search.is_empty() || format!("{} {} {} {}", w.name, w.assignment, w.status.as_str(), w.run_id).to_lowercase().contains(&search)) {
                        {
                            let source = crate::features::run_view::capture(app);
                            let navigation = source.clone();
                            let id = worker.run_id.clone();
                            let chat = worker.chat_id as usize;
                            let can_stop = matches!(worker.status, RunLifecycleState::Queued | RunLifecycleState::Running) && busy().is_none();
                            let role = if worker.parent_run_id.is_some() { "Worker" } else { "Lead" };
                            let model = worker.model_id.clone().unwrap_or_else(|| "Not recorded".into());
                            rsx! {
                                article { key: "{worker.run_id}", class: "border-l border-kanto-border py-2 pl-3 text-xs", style: "margin-left: {worker.depth.min(8) * 12}px",
                                    Div { class: "flex flex-wrap items-center gap-2",
                                        strong { "{role} · {worker.name}" }
                                        span { "{worker.status.as_str()} · {worker.phase.as_str()}" }
                                        span { class: "text-kanto-muted", "{model}" }
                                        Button { class: "min-h-8 px-2 underline", onclick: move |_| {
                                            if !navigation.current() || app.peek().chat.selected_chat == chat { return; }
                                            if navigation_blocked(&app.peek()) {
                                                notice.set(Some(("Send or clear your draft before opening another chat.".into(), true)));
                                                return;
                                            }
                                            notice.set(None);
                                            on_load_chat.call(chat);
                                        }, "Open conversation" }
                                        if can_stop {
                                            Button { class: "min-h-8 px-2 text-kanto-danger", onclick: move |_| {
                                                if !source.current() { return; }
                                                let source = source.clone(); let id = id.clone();
                                                busy.set(Some(id.clone())); notice.set(None);
                                                spawn(async move {
                                                    let result = match &source.connection.endpoint {
                                                        Ok(endpoint) => endpoint.cancel_run(&id).await,
                                                        Err(error) => Err(error.clone()),
                                                    };
                                                    busy.set(None);
                                                    if source.current() {
                                                        notice.set(Some(match result {
                                                            Ok(()) => ("Stopping…".into(), false),
                                                            Err(error) => (format!("Couldn't confirm the stop: {error:?}"), true),
                                                        }));
                                                        refresh += 1;
                                                    }
                                                });
                                            }, "Stop subtree" }
                                        }
                                    }
                                    details { summary { class: "cursor-pointer py-1 text-kanto-secondary", "Assignment and identity" }
                                        p { class: "whitespace-pre-wrap [overflow-wrap:anywhere]", "{worker.assignment}" }
                                        if worker.assignment_truncated { p { "Preview. Open the chat for the full request." } }
                                        p { class: "text-kanto-muted [overflow-wrap:anywhere]", "Run {worker.run_id}" }
                                        if let Some(parent) = worker.parent_run_id { p { "Parent {parent}" } }
                                        if let Some(bot) = worker.bot_id { p { "Bot {bot}" } }
                                    }
                                    if let Some(error) = worker.error { p { class: "whitespace-pre-wrap text-kanto-danger", "{error}" } }
                                }
                            }
                        }
                    }
                    if tree.more { p { role: "status", "Showing the first 256 runs." } }
                },
            }
        }
    }
}
pub(crate) fn navigation_blocked(app: &AppState) -> bool {
    !app.chat.input.is_empty()
        || app.chat.draft_activity.composing
        || !app.chat.attachments.is_empty()
        || app.chat.attachment_uploads > 0
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_navigation_never_discards_an_unsent_draft_or_ongoing_composition() {
        let mut app = AppState::default();
        assert!(!navigation_blocked(&app));
        app.chat.input = "unsent".into();
        assert!(navigation_blocked(&app));
        app.chat.input.clear();
        app.chat.draft_activity.composition(true);
        assert!(navigation_blocked(&app));
        app.chat.draft_activity.composition(false);
        app.chat.attachment_uploads = 1;
        assert!(navigation_blocked(&app));
        assert!(RunLifecycleState::Cancelling.is_active());
        assert!(!RunLifecycleState::Completed.is_active());
    }
}
