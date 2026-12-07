//! Settings › Prompts / <name>: one library prompt. Its name in the hero,
//! whether every agent and bot gets it (in the system prompt, the reminder
//! prompt or both; each can still turn it off in its own stack), then its words
//! on a blank canvas with Copy at its top right. An existing prompt saves as you
//! go; a new one has Cancel / Add prompt.
use super::{delete, fill_ins_placeholder, save, set_everyone, Library};
use crate::components::shared::copy_button::CopyButton;
use crate::features::run_view;
use crate::features::settings::autosave::{self, use_autosave, BadFields, FieldProblems};
use crate::features::settings::kit::{
    DesktopSettingsState, DetailAction, DetailPage, PhoneDetailPage, SkRow, SkSwitch,
};
use crate::models::AppState;
use crate::primitives::controls::{Button, Textarea};
use dioxus::prelude::*;
use kanto_contracts::prompts::{LibraryPrompt, PromptKind, SavePrompt};

#[component]
pub(crate) fn PromptPage(
    app: Signal<AppState>,
    mut library: Signal<Library>,
    /// None for a new prompt.
    id: Option<String>,
    compact: bool,
    on_close: EventHandler<()>,
    /// A prompt this page made (added, or a duplicate) opens in its place.
    on_open: EventHandler<String>,
) -> Element {
    let original = use_hook(|| {
        id.as_deref()
            .and_then(|id| library.peek().prompt(id).cloned())
    });
    let source = use_hook(|| run_view::capture(app));
    let editing = original.is_some();
    let mut name = use_signal(|| {
        original
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_default()
    });
    let mut body = use_signal(|| {
        original
            .as_ref()
            .map(|p| p.body.clone())
            .unwrap_or_default()
    });
    let mut everyone = use_signal(|| {
        original
            .as_ref()
            .map(|p| p.everyone.clone())
            .unwrap_or_default()
    });
    // What the machine holds now: no-op saves skip, conflicts compare against it.
    let mut saved = use_signal(|| original.clone());
    let mut adding = use_signal(|| false);
    // Where to go once "Discard this prompt?" is answered.
    let mut leave = use_signal(|| None::<EventHandler<()>>);
    let commit_source = source.clone();
    let auto = use_autosave(
        |_| FieldProblems::default(),
        move |_skip: BadFields| {
            let Some(before) = saved.peek().clone() else {
                return autosave::done(false);
            };
            let typed = name.peek().trim().to_owned();
            let request = SavePrompt {
                expected_revision: revision(library),
                id: before.id.clone(),
                // A blank name keeps the saved one.
                name: if typed.is_empty() {
                    before.name.clone()
                } else {
                    typed
                },
                kind: before.kind,
                body: body.peek().clone(),
                everyone: everyone.peek().clone(),
            };
            if request.name == before.name
                && request.body == before.body
                && request.everyone == before.everyone
            {
                return autosave::done(false);
            }
            let source = commit_source.clone();
            autosave::later(async move {
                match save(&source, request, Some(before)).await {
                    Ok(view) => {
                        let open = saved.try_peek().is_ok();
                        if let (Some(prompt), true) = (view.prompts.first().cloned(), open) {
                            saved.set(Some(prompt));
                        }
                        if library.try_peek().is_ok() {
                            library.with_mut(|library| library.merge_saved(view));
                        }
                        true
                    }
                    Err(_) => {
                        crate::features::notice::show(app, "Couldn't save the prompt.");
                        false
                    }
                }
            })
        },
    );
    // Leaving saves an existing prompt now; a new one with words in it asks first.
    let back = use_callback(move |destination: EventHandler<()>| {
        if *adding.peek() {
            return;
        }
        let blank =
            name.peek().trim().is_empty() && body.peek().is_empty() && everyone.peek().is_empty();
        if editing {
            auto.flush();
            destination.call(());
        } else if blank {
            destination.call(());
        } else {
            leave.set(Some(destination));
        }
    });
    let close = move |_: ()| back.call(on_close);
    // The header's breadcrumb and the phone's Back go through the same check.
    let settings = try_consume_context::<DesktopSettingsState>();
    let scope = dioxus::core::current_scope_id();
    use_effect(use_reactive!(|compact| {
        if let Some(settings) = settings {
            let mut slot = settings.detail_back;
            if !compact {
                slot.set(Some((scope, back)));
            } else if slot.peek().is_some_and(|(owner, _)| owner == scope) {
                slot.set(None);
            }
        }
    }));
    use_drop(move || {
        if let Some(settings) = settings {
            let mut slot = settings.detail_back;
            let owns_back = slot
                .try_peek()
                .is_ok_and(|entry| entry.is_some_and(|(owner, _)| owner == scope));
            if owns_back {
                slot.set(None);
            }
        }
    });
    crate::features::back::use_back_handler(move || {
        if !compact {
            return false;
        }
        if leave.peek().is_some() {
            leave.set(None);
        } else {
            back.call(on_close);
        }
        true
    });
    let Some(prompt) = saved().or_else(|| (id.is_none()).then(new_prompt)) else {
        let missing =
            rsx! { div { class: "sk-empty", role: "status", "This prompt no longer exists." } };
        return if compact {
            rsx! { PhoneDetailPage { title: "Prompt", on_back: on_close, hero: false, {missing} } }
        } else {
            rsx! { DetailPage { title: "Prompt", hero: false, {missing} } }
        };
    };
    let add_source = source.clone();
    let add = move |_: MouseEvent| {
        let title = name.peek().trim().to_owned();
        if editing || *adding.peek() || title.is_empty() {
            return;
        }
        let request = SavePrompt {
            expected_revision: revision(library),
            id: super::new_prompt_id(),
            name: title,
            kind: PromptKind::System,
            body: body.peek().clone(),
            everyone: everyone.peek().clone(),
        };
        adding.set(true);
        let source = add_source.clone();
        spawn(async move {
            match save(&source, request, None).await {
                Ok(view) => {
                    let id = view.prompts.first().map(|p| p.id.clone());
                    library.with_mut(|library| library.merge_saved(view));
                    match id {
                        Some(id) => on_open.call(id),
                        None => on_close.call(()),
                    }
                }
                Err(_) => {
                    adding.set(false);
                    crate::features::notice::show(app, "Couldn't add the prompt.");
                }
            }
        });
    };
    let menu = if editing {
        let copy_source = source.clone();
        let copy_of = prompt.clone();
        let duplicate = EventHandler::new(move |_: ()| {
            auto.flush();
            let request = SavePrompt {
                expected_revision: revision(library),
                id: super::new_prompt_id(),
                name: format!("{} copy", copy_of.name),
                kind: copy_of.kind,
                body: copy_of.body.clone(),
                everyone: Vec::new(),
            };
            let source = copy_source.clone();
            spawn(async move {
                match save(&source, request, None).await {
                    Ok(view) => {
                        let id = view.prompts.first().map(|p| p.id.clone());
                        library.with_mut(|library| library.merge_saved(view));
                        if let Some(id) = id {
                            on_open.call(id);
                        }
                    }
                    Err(_) => crate::features::notice::show(app, "Couldn't duplicate the prompt."),
                }
            });
        });
        let delete_source = source.clone();
        let gone = prompt.id.clone();
        let remove = EventHandler::new(move |_: ()| {
            let source = delete_source.clone();
            let id = gone.clone();
            spawn(async move {
                match delete(&source, id, revision(library)).await {
                    Ok(view) => {
                        library.with_mut(|library| library.view = Some(view));
                        on_close.call(());
                    }
                    Err(_) => crate::features::notice::show(app, "Couldn't delete the prompt."),
                }
            });
        });
        let uses = library
            .read()
            .view
            .as_ref()
            .map(|view| view.uses.clone())
            .unwrap_or_default();
        vec![
            DetailAction::new("Duplicate", duplicate).icon("copy"),
            DetailAction::new(format!("Delete {}", prompt.name), remove)
                .icon("trash")
                .danger(
                    format!("Delete {}?", prompt.name),
                    super::delete_description(&prompt, &uses),
                    "Delete",
                ),
        ]
    } else {
        Vec::new()
    };
    let title = if editing {
        prompt.name.clone()
    } else {
        "New prompt".to_owned()
    };
    let name_placeholder = if editing { "Name" } else { "Name your prompt" }.to_owned();
    let on_name = EventHandler::new(move |value: String| {
        name.set(value);
        if editing {
            auto.typed();
        }
    });
    let mut part = move |kind: PromptKind, on: bool| {
        let next = set_everyone(&everyone.peek(), kind, on);
        everyone.set(next);
        if editing {
            auto.change();
        }
    };
    let footer = (!editing).then(|| {
        rsx! {
            if !compact {
                span { class: "grow" }
                Button { r#type: "button", class: "sk-btn sk-cancel", disabled: adding(), onclick: move |_| close(()), "Cancel" }
            }
            Button { r#type: "button", class: "sk-btn sk-form-action primary", disabled: adding() || name().trim().is_empty(), onclick: add, "Add prompt" }
        }
    });
    let text = body();
    let content = rsx! {
        section { class: "pd-every", aria_label: "Every agent and bot",
            div { class: "sk-section-head", h2 { "Every agent and bot" } }
            div { class: "sk-card",
                SkRow { title: "In the system prompt", end: rsx! {
                    SkSwitch { label: "Every agent and bot gets it in the system prompt", value: everyone().contains(&PromptKind::System),
                        on_change: move |on: bool| part(PromptKind::System, on) }
                } }
                SkRow { title: "In the reminder prompt", end: rsx! {
                    SkSwitch { label: "Every agent and bot gets it in the reminder prompt", value: everyone().contains(&PromptKind::Reminder),
                        on_change: move |on: bool| part(PromptKind::Reminder, on) }
                } }
            }
        }
        div { class: "pd-wrap",
            Textarea { class: "pd-canvas", aria_label: "Prompt", placeholder: fill_ins_placeholder(), spellcheck: "true", value: text.clone(),
                oninput: move |event: FormEvent| {
                    body.set(event.value());
                    if editing {
                        auto.typed();
                    }
                },
                onblur: move |_| auto.flush() }
            if !text.trim().is_empty() {
                div { class: "pd-copy", CopyButton { content: text.clone(), label: "Copy prompt", copied_label: "Copied prompt" } }
            }
        }
    };
    let flush = EventHandler::new(move |_: ()| auto.flush());
    let page = if compact {
        rsx! {
            PhoneDetailPage { title, on_back: close, name: Some(name()), name_placeholder, on_name,
                saved: auto.saved(), on_flush: flush, menu, footer, {content} }
        }
    } else {
        rsx! {
            DetailPage { title, name: Some(name()), name_placeholder, on_name,
                saved: auto.saved(), on_flush: flush, menu, footer, {content} }
        }
    };
    rsx! {
        {page}
        if leave().is_some() {
            crate::features::dialogs::ConfirmSettingsActionDialog {
                title: "Discard this prompt?".to_owned(),
                description: "It hasn't been added yet.".to_owned(),
                action: "Discard".to_owned(),
                on_cancel: move |_| leave.set(None),
                on_confirm: move |_| {
                    let destination = *leave.peek();
                    leave.set(None);
                    if let Some(destination) = destination {
                        destination.call(());
                    }
                },
            }
        }
    }
}

fn revision(library: Signal<Library>) -> i64 {
    library
        .try_peek()
        .ok()
        .and_then(|library| library.view.as_ref().map(|view| view.revision))
        .unwrap_or_default()
}

fn new_prompt() -> LibraryPrompt {
    LibraryPrompt {
        id: String::new(),
        name: String::new(),
        kind: PromptKind::System,
        body: String::new(),
        created_at: 0,
        everyone: Vec::new(),
    }
}
