//! Settings › AI › Prompts: the shared prompt library. Any agent or bot can use
//! a library prompt, linked or as a copy, or every agent and bot gets it (Kanto
//! ships two that do). Each one's own prompt stays on its own page. A search with
//! the one "New prompt" action beside it, then every prompt by name: cards on the
//! wide layout, rows on the phone. Each prompt opens as `Prompts / <name>`.
mod page;
pub(crate) mod stack;
#[cfg(test)]
mod tests;

use crate::features::run_view::{self, Source};
use crate::features::settings::kit::{
    use_detail, SettingsSkeleton, SkAddRow, SkIcon, SkRow, SkSearch,
};
use crate::models::AppState;
use crate::primitives::controls::Button;
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, prompts::PromptConnection};
use kanto_contracts::prompts::{
    DeletePrompt, LibraryPrompt, LibraryView, PromptKind, PromptUse, PromptUseMode, SavePrompt,
    StackOwner,
};

pub(crate) use page::PromptPage;

pub(crate) const STYLE: &str = include_str!("../../assets/settings-prompts.css");
/// The item a new prompt opens under (`settings/prompts/new`).
pub(crate) const NEW_PROMPT: &str = "new";
/// Filled in when the prompt is sent, in the order the placeholder names them.
pub(crate) const FILL_INS: [&str; 6] = ["today", "project", "bot", "agent", "budget", "user"];

/// The library as the machine last sent it.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Library {
    pub(crate) view: Option<LibraryView>,
    /// The first read failed; a later configuration change reads again.
    pub(crate) failed: bool,
}

impl Library {
    pub(crate) fn prompt(&self, id: &str) -> Option<&LibraryPrompt> {
        self.view.as_ref()?.prompts.iter().find(|p| p.id == id)
    }
    /// A save's answer holds only the saved prompt and its uses.
    pub(crate) fn merge_saved(&mut self, saved: LibraryView) {
        let Some(view) = self.view.as_mut() else {
            self.view = Some(saved);
            return;
        };
        view.revision = view.revision.max(saved.revision);
        for prompt in saved.prompts {
            view.uses.retain(|entry| entry.prompt_id != prompt.id);
            match view.prompts.iter_mut().find(|p| p.id == prompt.id) {
                Some(slot) => *slot = prompt,
                None => view.prompts.push(prompt),
            }
        }
        view.uses.extend(saved.uses);
    }
}

/// Reads the library while the page is shown, and again after any
/// configuration change (each prompt edit is one).
pub(crate) fn use_library(app: Signal<AppState>, active: bool) -> Signal<Library> {
    let mut library = use_signal(Library::default);
    let mut tried = use_signal(|| None::<Option<i64>>);
    let revision = use_memo(move || app.read().configuration.as_ref().map(|c| c.revision));
    use_effect(use_reactive!(|active| {
        let wanted = revision();
        if !active || *tried.peek() == Some(wanted) {
            return;
        }
        let have = library.peek().view.as_ref().map(|view| view.revision);
        if have.is_some() && have >= wanted {
            return;
        }
        tried.set(Some(wanted));
        let source = run_view::capture(app);
        source.clone().spawn(async move {
            let result = read_library(&source).await;
            if !source.authority_current() || library.try_peek().is_err() {
                return;
            }
            library.with_mut(|library| match result {
                Ok(view) => {
                    library.view = Some(view);
                    library.failed = false;
                }
                Err(_) => library.failed = library.view.is_none(),
            });
        });
    }));
    library
}

async fn read_library(source: &Source) -> Result<LibraryView, ClientError> {
    source.revalidate_retained().await?;
    source.retained_endpoint()?.list_prompts().await
}

/// Saves one prompt. Every settings edit moves the machine's revision, so a
/// conflict reads the library once and saves again, but only while nobody
/// changed this prompt meanwhile.
pub(crate) async fn save(
    source: &Source,
    mut request: SavePrompt,
    before: Option<LibraryPrompt>,
) -> Result<LibraryView, ClientError> {
    source.revalidate_retained().await?;
    match source
        .retained_endpoint()?
        .save_prompt(request.clone())
        .await
    {
        Err(ClientError::Conflict) => {
            let latest = source.retained_endpoint()?.list_prompts().await?;
            let now = latest.prompts.iter().find(|p| p.id == request.id).cloned();
            if now != before {
                return Err(ClientError::Conflict);
            }
            request.expected_revision = latest.revision;
            source.retained_endpoint()?.save_prompt(request).await
        }
        result => result,
    }
}

pub(crate) async fn delete(
    source: &Source,
    id: String,
    revision: i64,
) -> Result<LibraryView, ClientError> {
    source.revalidate_retained().await?;
    let request = DeletePrompt {
        expected_revision: revision,
        id: id.clone(),
    };
    match source.retained_endpoint()?.delete_prompt(request).await {
        Err(ClientError::Conflict) => {
            let latest = source.retained_endpoint()?.list_prompts().await?;
            if !latest.prompts.iter().any(|p| p.id == id) {
                return Ok(latest);
            }
            let request = DeletePrompt {
                expected_revision: latest.revision,
                id,
            };
            source.retained_endpoint()?.delete_prompt(request).await
        }
        result => result,
    }
}

/// A fresh library id for a new prompt.
pub(crate) fn new_prompt_id() -> String {
    format!("prompt-{}", crate::features::secrets::new_id())
}

/// The canvas placeholder names every fill-in.
pub(crate) fn fill_ins_placeholder() -> String {
    let names: Vec<_> = FILL_INS
        .iter()
        .map(|name| format!("{{{{{name}}}}}"))
        .collect();
    format!(
        "Write the prompt. {} are filled in when it's sent.",
        names.join(", ")
    )
}

/// The fill-ins a prompt's words use, each once, in order.
pub(crate) fn fill_ins(body: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        rest = &rest[start + 2..];
        let Some(end) = rest.find("}}") else {
            break;
        };
        let name = rest[..end].trim().to_lowercase();
        if !name.is_empty()
            && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            && !found.contains(&name)
        {
            found.push(name);
        }
        rest = &rest[end + 2..];
    }
    found
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Who gets a prompt: every agent and bot (less any that switched it off), or
/// the agents and bots that send it.
pub(crate) fn users(prompt: &LibraryPrompt, uses: &[PromptUse]) -> String {
    let own = uses.iter().filter(|entry| entry.prompt_id == prompt.id);
    if !prompt.everyone.is_empty() {
        let mut off: Vec<&StackOwner> = Vec::new();
        for entry in own.filter(|e| e.mode == PromptUseMode::Inherited && !e.on) {
            if !off.contains(&&entry.owner) {
                off.push(&entry.owner);
            }
        }
        if off.is_empty() {
            return "Every agent and bot".into();
        }
        let agents = off
            .iter()
            .filter(|owner| matches!(owner, StackOwner::Agent(_)))
            .count();
        let bots = off.len() - agents;
        let parts = [
            (agents > 0).then(|| count(agents, "agent", "agents")),
            (bots > 0).then(|| count(bots, "bot", "bots")),
        ];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        return format!("Every agent and bot but {}", parts.join(" and "));
    }
    let mut names: Vec<&str> = Vec::new();
    for entry in own.filter(|entry| entry.on && entry.mode != PromptUseMode::Inherited) {
        if !names.contains(&entry.owner_name.as_str()) {
            names.push(&entry.owner_name);
        }
    }
    match names.as_slice() {
        [] => "Not used yet".into(),
        [one] => format!("Used by {one}"),
        [a, b] => format!("Used by {a}, {b}"),
        [a, b, rest @ ..] => format!("Used by {a}, {b} +{}", rest.len()),
    }
}

/// The confirm line for deleting a prompt: who loses it.
pub(crate) fn delete_description(prompt: &LibraryPrompt, uses: &[PromptUse]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for entry in uses
        .iter()
        .filter(|e| e.prompt_id == prompt.id && e.mode != PromptUseMode::Inherited)
    {
        if !names.contains(&entry.owner_name.as_str()) {
            names.push(&entry.owner_name);
        }
    }
    let list = match names.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] if names.len() <= 3 => format!("{} and {last}", first.join(", ")),
        _ => format!("{} and {} more", names[..3].join(", "), names.len() - 3),
    };
    let mut said = Vec::new();
    if !prompt.everyone.is_empty() {
        said.push("Every agent and bot stops getting it.".to_owned());
    }
    if !list.is_empty() {
        said.push(format!("It goes from {list}."));
    }
    if said.is_empty() {
        "It is not used anywhere.".into()
    } else {
        format!("{} Copies stay as written text.", said.join(" "))
    }
}

/// The library page on either layout, and the open prompt over it.
#[component]
pub(crate) fn PromptsPanel(app: Signal<AppState>, active: bool, compact: bool) -> Element {
    let library = use_library(app, active);
    let detail = use_detail();
    // The phone opens a prompt over the page; the wide layout opens it by link.
    let mut phone_open = use_signal(|| None::<String>);
    let open = if compact {
        phone_open()
    } else {
        detail.item().filter(|_| active)
    };
    let mut query = use_signal(String::new);
    let mut open_prompt = move |id: String| {
        if compact {
            phone_open.set(Some(id));
        } else {
            detail.open(id);
        }
    };
    let close = move |_: ()| {
        if compact {
            phone_open.set(None);
        } else {
            detail.close();
        }
    };
    let state = library.read();
    let text = query().trim().to_lowercase();
    let mut rows: Vec<LibraryPrompt> = state
        .view
        .as_ref()
        .map(|view| view.prompts.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| {
            text.is_empty()
                || format!("{} {}", p.name, p.body)
                    .to_lowercase()
                    .contains(&text)
        })
        .collect();
    rows.sort_by_key(|p| p.name.to_lowercase());
    let uses = state
        .view
        .as_ref()
        .map(|view| view.uses.clone())
        .unwrap_or_default();
    let loaded = state.view.is_some();
    let failed = state.failed;
    drop(state);
    let empty = if text.is_empty() {
        "No prompts yet"
    } else {
        "No prompts match"
    };
    let page = open.filter(|_| loaded).map(|id| {
        rsx! {
            PromptPage { key: "{id}", app, library, id: (id != NEW_PROMPT).then_some(id.clone()), compact,
                on_close: close, on_open: move |next: String| open_prompt(next) }
        }
    });
    // The wide layout opens a prompt in the list's place; the phone's covers it.
    if !compact && page.is_some() {
        return rsx! {
            style { dangerous_inner_html: STYLE }
            {page}
        };
    }
    rsx! {
        style { dangerous_inner_html: STYLE }
        div { class: "sk-page pl-page",
            div { class: "pl-top",
                div { class: "pl-search",
                    SkSearch { label: "Search prompts", placeholder: "Search prompts", value: query(), on_input: move |value: String| query.set(value) }
                    if !compact {
                        Button { r#type: "button", class: "sk-btn primary pl-new", disabled: !loaded,
                            onclick: move |_| open_prompt(NEW_PROMPT.to_owned()),
                            SkIcon { name: "plus", size: 15 } "New prompt" }
                    }
                }
            }
            section { aria_label: "Prompts",
                if failed {
                    p { class: "sk-empty-line", role: "status", "Couldn't load prompts." }
                } else if !loaded {
                    SettingsSkeleton {}
                } else if compact {
                    div { class: "sk-card",
                        for prompt in rows.iter() {
                            SkRow { key: "{prompt.id}", title: prompt.name.clone(), meta: users(prompt, &uses),
                                onclick: { let id = prompt.id.clone(); move |_| open_prompt(id.clone()) } }
                        }
                        if rows.is_empty() { p { class: "sk-empty-line", "{empty}" } }
                        SkAddRow { label: "New prompt", on_click: move |_| open_prompt(NEW_PROMPT.to_owned()) }
                    }
                } else if rows.is_empty() {
                    p { class: "sk-empty-line", "{empty}" }
                } else {
                    div { class: "pl-grid",
                        for prompt in rows.iter() {
                            PromptCard { key: "{prompt.id}", prompt: prompt.clone(), used: users(prompt, &uses),
                                on_open: { let id = prompt.id.clone(); move |_| open_prompt(id.clone()) } }
                        }
                    }
                }
            }
            crate::features::context_settings::InstructionExtensions { app, shown: text.is_empty() }
            p { class: "sk-note", "A project’s AGENTS.md is read from its folder and sent just before memory.md." }
        }
        {page}
    }
}

#[component]
fn PromptCard(prompt: LibraryPrompt, used: String, on_open: EventHandler<()>) -> Element {
    let fills = fill_ins(&prompt.body);
    rsx! {
        Button { r#type: "button", class: "pl-card", onclick: move |_| on_open.call(()),
            span { class: "pl-card-name", "{prompt.name}" }
            span { class: "pl-card-body", {crate::components::shared::markdown::render(&prompt.body)} }
            if !fills.is_empty() {
                span { class: "pl-card-fills",
                    for fill in fills { span { key: "{fill}", class: "sk-fill", "{fill}" } }
                }
            }
            span { class: "pl-used", "{used}" }
        }
    }
}

/// Which parts every agent and bot gets the prompt in, kept in the stack's order.
pub(crate) fn set_everyone(current: &[PromptKind], part: PromptKind, on: bool) -> Vec<PromptKind> {
    [PromptKind::System, PromptKind::Reminder]
        .into_iter()
        .filter(|entry| {
            if *entry == part {
                on
            } else {
                current.contains(entry)
            }
        })
        .collect()
}
