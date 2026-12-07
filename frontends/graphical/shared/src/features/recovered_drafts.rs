//! Recovered drafts: composer texts that lost to a newer save on the runtime.
//! "Recovered drafts (N)" opens a dialog that puts one back into an empty New
//! chat, copies it, or discards that copy. Nothing is sent.
use crate::{
    components::shared::copy_button::CopyButton,
    features::run_view,
    models::{AppState, ModalView},
};
use dioxus::prelude::*;
use kanto_client::conversations::drafts::ComposerDraftConnection;
use kanto_contracts::conversations::drafts::{RecoveredDraft, RecoveredDraftPage};

/// Rows per page, as the runtime pages them.
const PAGE: usize = kanto_contracts::conversations::drafts::RECOVERED_DRAFT_PAGE;

async fn read_page(
    source: run_view::Source,
    before: Option<i64>,
) -> Option<Result<RecoveredDraftPage, ()>> {
    if source.revalidate_runtime().await.is_err() {
        return None;
    }
    let page = match source.owner_endpoint() {
        Ok(endpoint) => endpoint.recovered_drafts(before).await,
        Err(_) => return None,
    };
    source.runtime_current().then(|| page.map_err(|_| ()))
}

pub(crate) fn open(mut app: Signal<AppState>) {
    app.write().ui.active_modal = Some(ModalView::RecoveredDrafts);
}

/// "Recovered drafts (N)": shown only while there are some. `compact` is the
/// icon beside the project picker.
#[component]
pub(crate) fn RecoveryEntry(
    app: Signal<AppState>,
    #[props(default)] compact: bool,
    #[props(default)] on_open: Option<EventHandler<()>>,
) -> Element {
    let revision = use_memo(move || {
        let state = app.read();
        (state.ui.recovered_revision, state.auth.owner_identity())
    });
    let total = use_resource(move || {
        let _ = revision();
        let source = run_view::capture(app);
        async move {
            match read_page(source, None).await {
                Some(Ok(page)) => page.total,
                _ => 0,
            }
        }
    });
    let count = total.read().unwrap_or(0);
    if count == 0 {
        return rsx! {};
    }
    let label = format!("Recovered drafts ({count})");
    rsx! {
        document::Stylesheet { href: asset!("/assets/recovered-drafts.css") }
        button {
            id: "chat-draft-recovery",
            r#type: "button",
            class: "chat-app-recovery",
            "data-compact": "{compact}",
            aria_haspopup: "dialog",
            title: "Open private draft recovery",
            aria_label: if compact { Some(label.clone()) } else { None },
            onclick: move |_| match on_open {
                Some(handler) => handler.call(()),
                None => open(app),
            },
            if compact {
                svg { width: "16", height: "16", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.6", "aria-hidden": "true",
                    path { d: "M3 11a9 9 0 1 1 2.8 6.5M3 4v7h7M12 7v5l3 2" }
                }
            } else {
                "{label}"
            }
        }
    }
}

/// The Recovered drafts dialog: eight a page, newest first.
#[component]
pub(crate) fn RecoveredDraftsDialog(app: Signal<AppState>, on_close: EventHandler<()>) -> Element {
    // Cursors of the pages walked so far; the last one is on screen.
    let mut cursors = use_signal(|| vec![None::<i64>]);
    let mut confirming = use_signal(|| None::<i64>);
    let mut notice = use_signal(|| None::<&'static str>);
    let mut busy = use_signal(|| false);
    let revision = use_memo(move || app.read().ui.recovered_revision);
    let mut page = use_resource(move || {
        let _ = revision();
        let before = cursors.read().last().copied().flatten();
        let source = run_view::capture(app);
        async move { read_page(source, before).await }
    });
    let result = page.read().clone().flatten();
    let index = cursors.read().len() - 1;
    let projects = app.read().projects.items.clone();
    let project_name = move |id: Option<i64>| {
        id.and_then(|id| projects.iter().find(|p| p.id as i64 == id))
            .map(|p| p.title.clone())
    };
    let failed = matches!(result, Some(Err(())));
    let (rows, next, total) = match result {
        Some(Ok(page)) => (page.drafts, page.next, page.total),
        _ => (Vec::new(), None, 0),
    };
    let start = index * PAGE + 1;
    let end = index * PAGE + rows.len();
    let loaded = page.read().is_some();
    // The last row of a later page steps back to the page before.
    let emptied = rows.len() == 1 && index > 0;
    let mut discard = move |id: i64| {
        busy.set(true);
        let source = run_view::capture(app);
        spawn(async move {
            let done = match source.owner_endpoint() {
                Ok(endpoint) => endpoint.discard_recovered_draft(id).await.is_ok(),
                Err(_) => false,
            };
            busy.set(false);
            confirming.set(None);
            if done {
                if emptied {
                    cursors.write().pop();
                }
                app.write().ui.recovered_revision += 1;
            } else {
                crate::features::notice::show(app, "Couldn't discard the draft.");
            }
        });
    };
    rsx! {
        document::Stylesheet { href: asset!("/assets/recovered-drafts.css") }
        div {
            class: "kanto-dialog recovered-drafts-dialog",
            role: "dialog",
            aria_modal: "true",
            aria_labelledby: "recovered-drafts-title",
            aria_describedby: "recovered-drafts-description",
            onclick: move |event| event.stop_propagation(),
            onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::Escape && confirming.peek().is_some() {
                    event.stop_propagation();
                    confirming.set(None);
                }
            },
            div { class: "recovered-drafts-heading",
                h2 { id: "recovered-drafts-title", class: "kanto-dialog-title", "Recovered drafts" }
                button { r#type: "button", class: "recovered-drafts-close", aria_label: "Close recovered drafts",
                    onclick: move |_| on_close.call(()),
                    crate::features::settings::kit::SkIcon { name: "x", size: 16 }
                }
            }
            p { id: "recovered-drafts-description", class: "recovered-drafts-description",
                "Put a draft back into an empty New chat. Pick its project and files again. Nothing is sent."
            }
            if let Some(text) = notice() {
                p { role: "status", class: "recovered-drafts-description", "{text}" }
            }
            if failed {
                p { role: "status", class: "recovered-drafts-description", "Couldn't read recovered drafts." }
                button { r#type: "button", class: "recovered-drafts-action",
                    onclick: move |_| page.restart(),
                    "Retry"
                }
            }
            div { class: "recovered-drafts-list",
                if loaded && !failed && rows.is_empty() {
                    p { class: "recovered-drafts-description", "No recovered drafts." }
                }
                for draft in rows {
                    DraftRow {
                        key: "{draft.id}",
                        app,
                        project: project_name(draft.project_id),
                        draft: draft.clone(),
                        busy: busy(),
                        on_recovered: move |_| on_close.call(()),
                        on_blocked: move |_| notice.set(Some("Open an empty New chat first.")),
                        on_discard: move |id| confirming.set(Some(id)),
                    }
                }
            }
            if total > PAGE as u64 {
                div { class: "recovered-drafts-pagination",
                    button { r#type: "button", class: "recovered-drafts-action", disabled: index == 0,
                        onclick: move |_| { cursors.write().pop(); },
                        "Previous"
                    }
                    span { "{start}–{end} of {total}" }
                    button { r#type: "button", class: "recovered-drafts-action", disabled: next.is_none(),
                        onclick: move |_| if let Some(next) = next { cursors.write().push(Some(next)); },
                        "Next"
                    }
                }
            }
            if let Some(id) = confirming() {
                div { class: "kanto-dialog", role: "alertdialog", aria_label: "Discard recovered draft?",
                    h2 { class: "kanto-dialog-title", "Discard recovered draft?" }
                    p { "Only this copy is removed. Your chats stay as they are." }
                    div { class: "kanto-dialog-actions",
                        button { r#type: "button", class: "kanto-button", disabled: busy(),
                            onclick: move |_| confirming.set(None),
                            "Cancel"
                        }
                        button { r#type: "button", class: "kanto-button", disabled: busy(),
                            onclick: move |_| discard(id),
                            "Discard copy"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn DraftRow(
    app: Signal<AppState>,
    draft: RecoveredDraft,
    project: Option<String>,
    busy: bool,
    on_recovered: EventHandler<()>,
    on_blocked: EventHandler<()>,
    on_discard: EventHandler<i64>,
) -> Element {
    let title = draft
        .chat_title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| "New chat".into());
    let id = draft.id;
    let text = draft.text.clone();
    // Its project, then the chat's model by its catalog name.
    let model = draft.model_id.clone().map(|model| {
        draft
            .provider_id
            .as_deref()
            .and_then(|provider| {
                app.read()
                    .model_catalogs()
                    .get(provider)?
                    .iter()
                    .find(|item| item.id == model)
                    .map(|item| item.label.clone())
            })
            .unwrap_or(model)
    });
    let context = project
        .into_iter()
        .chain(model)
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    rsx! {
        div { class: "recovered-draft-row",
            h3 { class: "recovered-draft-title", "{title}" }
            if !context.is_empty() {
                p { class: "recovered-draft-context", "{context}" }
            }
            if draft.interrupted {
                p { class: "recovered-drafts-description", role: "status",
                    "This may have been sent already. Check the chat before you send it again."
                }
            }
            div { class: "recovered-draft-actions",
                button { r#type: "button", class: "recovered-drafts-action", disabled: busy || draft.text.is_empty(),
                    onclick: move |_| {
                        if recover(app, &text) {
                            // The text is back in the composer: this copy goes.
                            let source = run_view::capture(app);
                            spawn(async move {
                                if let Ok(endpoint) = source.owner_endpoint() {
                                    let _ = endpoint.discard_recovered_draft(id).await;
                                }
                                app.write().ui.recovered_revision += 1;
                            });
                            crate::features::notice::show(app, "Draft recovered.");
                            on_recovered.call(());
                        } else {
                            on_blocked.call(());
                        }
                    },
                    "Recover text"
                }
                CopyButton {
                    content: draft.text.clone(),
                    label: "Copy recovery text",
                    copied_label: "Text copied",
                    show_label: true,
                    class: "recovered-drafts-action",
                }
                if let Some(sent) = draft.unconfirmed_text.clone() {
                    CopyButton {
                        content: sent,
                        label: "Copy the sent text",
                        copied_label: "Text copied",
                        show_label: true,
                        class: "recovered-drafts-action",
                    }
                }
                button { r#type: "button", class: "recovered-drafts-action recovered-drafts-discard", disabled: busy,
                    onclick: move |_| on_discard.call(id),
                    "Discard copy…"
                }
            }
        }
    }
}

/// Opens New chat and fills its composer, only when that chat is empty.
fn recover(mut app: Signal<AppState>, text: &str) -> bool {
    if !crate::features::conversations::try_start_new_chat(app) {
        return false;
    }
    let mut state = app.write();
    if !state.chat.messages.is_empty()
        || !state.chat.input.is_empty()
        || !state.chat.attachments.is_empty()
    {
        return false;
    }
    let Some(owner) = crate::features::chat_sessions::active_owner(&state) else {
        return false;
    };
    crate::features::chat_sessions::state::edit(&mut state, owner, text.to_owned());
    true
}
