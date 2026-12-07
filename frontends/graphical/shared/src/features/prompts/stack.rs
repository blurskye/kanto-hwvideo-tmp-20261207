//! One agent's or bot's prompt stack, in one card under "Instructions": the
//! system prompt, sent once at the start, and the reminder prompt, sent every N
//! turns. Each block switches on and off and opens to show its words. The
//! page's own words and copies are edited in place; a linked library prompt is
//! edited in the library; one every agent and bot gets is only moved and
//! switched here. Every change saves at once.
use super::{use_library, Library};
use crate::features::run_view::{self, Source};
use crate::features::settings::kit::{
    MenuButton, MenuItem, MoreMenu, SettingsSkeleton, SkIcon, SkSwitch,
};
use crate::models::AppState;
use crate::primitives::controls::{Button, Input, Textarea};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, prompts::PromptConnection};
use kanto_contracts::prompts::{
    BlockContent, PromptBlock, PromptKind, PromptStack, SaveStack, StackOwner, StackView,
};
use std::rc::Rc;

/// One change to the stack, applied again over a fresher stack after a conflict.
type Edit = Rc<dyn Fn(&mut PromptStack)>;

/// The most turns between reminders the stepper offers.
pub(crate) const MAX_REMIND_EVERY: u16 = 99;

#[derive(Default)]
struct Stack {
    /// What the machine last sent back.
    confirmed: Option<StackView>,
    /// Edits on their way, then edits waiting for them; the page shows both.
    in_flight: Vec<Edit>,
    queued: Vec<Edit>,
    saving: bool,
    failed: bool,
    /// The configuration revision the last read was for.
    read_for: Option<Option<i64>>,
}

impl Stack {
    fn shown(&self) -> Option<PromptStack> {
        let mut stack = self.confirmed.as_ref()?.stack.clone();
        for edit in self.in_flight.iter().chain(&self.queued) {
            edit(&mut stack);
        }
        Some(stack)
    }
}

/// What a stack holds before its owner is added: its own words, then what
/// every agent and bot gets.
pub(crate) fn unsaved_stack(library: &Library) -> PromptStack {
    let mut blocks = Vec::new();
    let prompts = library
        .view
        .as_ref()
        .map(|view| view.prompts.as_slice())
        .unwrap_or_default();
    for part in [PromptKind::System, PromptKind::Reminder] {
        blocks.extend(
            prompts
                .iter()
                .filter(|p| p.everyone.contains(&part))
                .map(|prompt| PromptBlock {
                    id: PromptBlock::inherited_id(&prompt.id, part),
                    part,
                    on: true,
                    content: BlockContent::Inherited {
                        prompt_id: prompt.id.clone(),
                        assigned_part: part,
                    },
                }),
        );
        if part == PromptKind::System {
            blocks.push(PromptBlock {
                id: "own".into(),
                part,
                on: true,
                content: BlockContent::Own,
            });
        }
    }
    PromptStack {
        blocks,
        remind_every: 1,
    }
}

/// Moves `id` to `index` among `part`'s blocks (the end when past it).
pub(crate) fn place(stack: &mut PromptStack, id: &str, part: PromptKind, index: usize) {
    let Some(at) = stack.blocks.iter().position(|block| block.id == id) else {
        return;
    };
    let mut block = stack.blocks.remove(at);
    block.part = part;
    let positions: Vec<usize> = stack
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.part == part)
        .map(|(position, _)| position)
        .collect();
    let to = match positions.get(index) {
        Some(position) => *position,
        None => match positions.last() {
            Some(last) => last + 1,
            // An empty part: the system prompt comes before every reminder.
            None if part == PromptKind::System => stack
                .blocks
                .iter()
                .position(|block| block.part == PromptKind::Reminder)
                .unwrap_or(stack.blocks.len()),
            None => stack.blocks.len(),
        },
    };
    stack.blocks.insert(to, block);
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    match line.char_indices().nth(120) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_owned(),
    }
}

/// A block's title, the line under it and its words.
#[derive(Clone, PartialEq)]
pub(crate) struct BlockView {
    pub(crate) title: String,
    pub(crate) meta: String,
    pub(crate) body: String,
    /// Linked or Copy, for a library prompt.
    pub(crate) chip: Option<&'static str>,
}

pub(crate) fn block_view(
    library: &Library,
    name: &str,
    own: &str,
    block: &PromptBlock,
) -> BlockView {
    let removed = || "Removed prompt".to_owned();
    let join = |first: String, from: String| {
        [first, from]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    };
    match &block.content {
        BlockContent::Own => BlockView {
            title: name.to_owned(),
            meta: Some(first_line(own))
                .filter(|line| !line.is_empty())
                .unwrap_or_else(|| "Not written yet".to_owned()),
            body: own.to_owned(),
            chip: None,
        },
        BlockContent::Text {
            name: title,
            body,
            from,
        } => {
            let from = from
                .as_ref()
                .map(|from| format!("copied from {from}"))
                .unwrap_or_default();
            BlockView {
                title: if title.trim().is_empty() {
                    "Untitled".into()
                } else {
                    title.clone()
                },
                meta: Some(join(first_line(body), from))
                    .filter(|line| !line.is_empty())
                    .unwrap_or_else(|| "Written here".into()),
                body: body.clone(),
                chip: None,
            }
        }
        BlockContent::Linked { prompt_id } => {
            let prompt = library.prompt(prompt_id);
            let body = prompt.map(|p| p.body.clone()).unwrap_or_default();
            BlockView {
                title: prompt.map_or_else(removed, |p| p.name.clone()),
                meta: first_line(&body),
                body,
                chip: Some("Linked"),
            }
        }
        BlockContent::Copy {
            prompt_id,
            body,
            from,
        } => {
            let prompt = library.prompt(prompt_id);
            let from = match (from, prompt) {
                (Some(from), _) => format!("copy from {from}"),
                (None, Some(prompt)) if prompt.body != *body => format!("edited for {name}"),
                _ => String::new(),
            };
            BlockView {
                title: prompt.map_or_else(removed, |p| p.name.clone()),
                meta: join(first_line(body), from),
                body: body.clone(),
                chip: Some("Copy"),
            }
        }
        BlockContent::Inherited { prompt_id, .. } => {
            let prompt = library.prompt(prompt_id);
            let body = prompt.map(|p| p.body.clone()).unwrap_or_default();
            BlockView {
                title: prompt.map_or_else(removed, |p| p.name.clone()),
                meta: Some(first_line(&body))
                    .filter(|line| !line.is_empty())
                    .unwrap_or_else(|| "Nothing written yet".into()),
                body,
                chip: None,
            }
        }
    }
}

/// "turn" or "5 turns", after "Sent every".
pub(crate) fn remind_label(every: u16) -> String {
    if every <= 1 {
        "turn".into()
    } else {
        format!("{every} turns")
    }
}

/// Text with its `{{fill-ins}}` split out, to draw them as chips.
pub(crate) fn fill_spans(text: &str) -> Vec<(bool, String)> {
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start + 2..].find("}}") else {
            break;
        };
        let name = rest[start + 2..start + 2 + len].trim();
        let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic() || c == '_');
        if !valid {
            spans.push((false, rest[..start + 2].to_owned()));
            rest = &rest[start + 2..];
            continue;
        }
        if start > 0 {
            spans.push((false, rest[..start].to_owned()));
        }
        spans.push((true, name.to_ascii_lowercase()));
        rest = &rest[start + 2 + len + 2..];
    }
    if !rest.is_empty() {
        spans.push((false, rest.to_owned()));
    }
    spans
}

async fn read(source: &Source, owner: StackOwner) -> Result<StackView, ClientError> {
    source.revalidate_retained().await?;
    source.retained_endpoint()?.read_prompt_stack(owner).await
}

/// Saves `edits` over `base`. Every settings edit moves the machine's
/// revision, so a conflict reads the stack once and applies them again.
async fn save(
    source: &Source,
    owner: StackOwner,
    base: StackView,
    edits: &[Edit],
) -> Result<StackView, ClientError> {
    let request = |view: &StackView| {
        let mut stack = view.stack.clone();
        for edit in edits {
            edit(&mut stack);
        }
        SaveStack {
            expected_revision: view.revision,
            owner: owner.clone(),
            stack,
        }
    };
    source.revalidate_retained().await?;
    match source
        .retained_endpoint()?
        .save_prompt_stack(request(&base))
        .await
    {
        Err(ClientError::Conflict) => {
            let latest = read(source, owner.clone()).await?;
            source
                .retained_endpoint()?
                .save_prompt_stack(request(&latest))
                .await
        }
        result => result,
    }
}

/// Gives `to` the blocks and reminder interval `from` has (a duplicate
/// just added).
pub(crate) async fn copy_stack(
    source: &Source,
    from: StackOwner,
    to: StackOwner,
) -> Result<StackView, ClientError> {
    let copied = read(source, from).await?.stack;
    let base = read(source, to.clone()).await?;
    save(
        source,
        to,
        base,
        &[edit(move |stack| *stack = copied.clone())],
    )
    .await
}

/// Sends what is queued, one save at a time.
fn pump(
    mut stack: Signal<Stack>,
    source: Source,
    owner: StackOwner,
    app: Signal<AppState>,
    on_saved: Option<EventHandler<()>>,
) {
    let (base, edits) = {
        let mut state = stack.write();
        if state.saving || state.queued.is_empty() {
            return;
        }
        let Some(base) = state.confirmed.clone() else {
            return;
        };
        state.in_flight = std::mem::take(&mut state.queued);
        state.saving = true;
        (base, state.in_flight.clone())
    };
    source.clone().spawn(async move {
        let result = save(&source, owner.clone(), base, &edits).await;
        if !source.authority_current() || stack.try_peek().is_err() {
            return;
        }
        match result {
            Ok(view) => {
                stack.with_mut(|state| {
                    state.confirmed = Some(view);
                    state.in_flight.clear();
                    state.saving = false;
                });
                if let Some(on_saved) = on_saved {
                    on_saved.call(());
                }
                pump(stack, source, owner, app, on_saved);
            }
            Err(_) => {
                stack.with_mut(|state| {
                    state.in_flight.clear();
                    state.queued.clear();
                    state.saving = false;
                });
                crate::features::notice::show(app, "Couldn't save the prompts.");
                // Show what the machine holds now.
                if let Ok(view) = read(&source, owner).await {
                    if source.authority_current() && stack.try_peek().is_ok() {
                        stack.with_mut(|state| state.confirmed = Some(view));
                    }
                }
            }
        }
    });
}

fn edit(f: impl Fn(&mut PromptStack) + 'static) -> Edit {
    Rc::new(f)
}

fn block_mut<'a>(stack: &'a mut PromptStack, id: &str) -> Option<&'a mut PromptBlock> {
    stack.blocks.iter_mut().find(|block| block.id == id)
}

fn new_block_id() -> String {
    format!("block-{}", crate::features::secrets::new_id())
}

#[component]
pub(crate) fn PromptStackEditor(
    app: Signal<AppState>,
    /// `None` until the bot or agent is added: its own words and what every
    /// agent and bot gets show, and the rest waits.
    owner: Option<StackOwner>,
    /// Who it belongs to, for its own block's title ("Scout").
    name: String,
    /// The page's own words, as the page holds them (a draft while you type).
    own: String,
    on_own: EventHandler<String>,
    /// Leaving its own words: the page saves what was typed.
    on_own_done: EventHandler<()>,
    /// After any change here went through: the page's Saved tick.
    #[props(default)]
    on_saved: Option<EventHandler<()>>,
    /// "See full prompt".
    #[props(default)]
    on_preview: Option<EventHandler<()>>,
    /// Opens a library prompt (`Edit in library`).
    #[props(default)]
    on_library: Option<EventHandler<String>>,
    #[props(default)] disabled: bool,
    /// Drawn under the reminder prompt (an agent's "Re-read a file").
    #[props(default)]
    after: Option<Element>,
    /// A duplicate not added yet: the stack it copies shows until it is.
    #[props(default)]
    seed: Option<StackOwner>,
) -> Element {
    let library = use_library(app, true);
    let mut stack = use_signal(Stack::default);
    let source = use_hook(|| run_view::capture(app));
    let mut opened = use_signal(|| vec!["own".to_owned()]);
    let revision = use_memo(move || app.read().configuration.as_ref().map(|c| c.revision));
    let read_owner = owner.clone().or(seed);
    let reads = read_owner.is_some();
    let read_source = source.clone();
    use_effect(move || {
        let wanted = revision();
        let Some(owner) = read_owner.clone() else {
            return;
        };
        {
            let state = stack.peek();
            let fresh = state
                .confirmed
                .as_ref()
                .is_some_and(|view| wanted.is_none_or(|wanted| view.revision >= wanted));
            if state.saving || !state.queued.is_empty() || fresh || state.read_for == Some(wanted) {
                return;
            }
        }
        stack.write().read_for = Some(wanted);
        let source = read_source.clone();
        source.clone().spawn(async move {
            let result = read(&source, owner).await;
            if !source.authority_current() || stack.try_peek().is_err() {
                return;
            }
            stack.with_mut(|state| match result {
                // A save that landed meanwhile is newer.
                Ok(view) if !state.saving => {
                    state.confirmed = Some(view);
                    state.failed = false;
                }
                Ok(_) => {}
                Err(_) => state.failed = state.confirmed.is_none(),
            });
        });
    });
    let run_owner = owner.clone();
    let run = use_callback(move |change: Edit| {
        let Some(owner) = run_owner.clone() else {
            return;
        };
        if stack.peek().confirmed.is_none() {
            return;
        }
        stack.write().queued.push(change);
        pump(stack, source.clone(), owner, app, on_saved);
    });
    let saved = owner.is_some();
    let library_now = library.read();
    let shown = if reads {
        let state = stack.read();
        if state.failed {
            // Its own words are the page's, so they stay to edit.
            return rsx! { section { class: "pst", aria_label: "Instructions",
                div { class: "sk-section-head", h2 { "Instructions" } }
                p { class: "sk-empty-line", role: "status", "Couldn't load the prompts." }
                div { class: "sk-card pst-list",
                    div { class: "pst-block", "data-open": "true",
                        div { class: "pst-body",
                            Textarea { class: "sk-input pst-text", aria_label: "{name}", rows: "6", value: own.clone(), disabled,
                                placeholder: "What {name} does and how it works.",
                                oninput: move |event: FormEvent| on_own.call(event.value()),
                                onblur: move |_| on_own_done.call(()) }
                        }
                    }
                }
                {after}
            } };
        }
        match state.shown() {
            Some(shown) => shown,
            None => {
                return rsx! { section { class: "pst", aria_label: "Instructions",
                    div { class: "sk-section-head", h2 { "Instructions" } }
                    SettingsSkeleton {}
                } };
            }
        }
    } else {
        unsaved_stack(&library_now)
    };
    let on = shown.blocks.iter().filter(|block| block.on).count();
    let in_stack: Vec<&str> = shown
        .blocks
        .iter()
        .filter_map(|block| match &block.content {
            BlockContent::Linked { prompt_id }
            | BlockContent::Copy { prompt_id, .. }
            | BlockContent::Inherited { prompt_id, .. } => Some(prompt_id.as_str()),
            _ => None,
        })
        .collect();
    let mut add_items = vec![MenuItem::new("write", "Write new").icon("edit")];
    if let Some(view) = library_now.view.as_ref() {
        add_items.extend(
            view.prompts
                .iter()
                .filter(|prompt| !in_stack.contains(&prompt.id.as_str()))
                .map(|prompt| {
                    MenuItem::new(format!("library:{}", prompt.id), prompt.name.clone())
                        .icon("book")
                }),
        );
    }
    let remind_every = shown.remind_every;
    let parts = [PromptKind::System, PromptKind::Reminder].map(|part| {
        let blocks: Vec<PromptBlock> = shown
            .blocks
            .iter()
            .filter(|block| block.part == part)
            .cloned()
            .collect();
        (part, blocks)
    });
    let views: Vec<Vec<BlockView>> = parts
        .iter()
        .map(|(_, blocks)| {
            blocks
                .iter()
                .map(|block| block_view(&library_now, &name, &own, block))
                .collect()
        })
        .collect();
    let library_bodies: Vec<Vec<Option<String>>> = parts
        .iter()
        .map(|(_, blocks)| {
            blocks
                .iter()
                .map(|block| match &block.content {
                    BlockContent::Linked { prompt_id } | BlockContent::Copy { prompt_id, .. } => {
                        library_now
                            .prompt(prompt_id)
                            .map(|prompt| prompt.body.clone())
                    }
                    _ => None,
                })
                .collect()
        })
        .collect();
    drop(library_now);
    let mut add = move |part: PromptKind, value: String| {
        if value == "write" {
            let id = new_block_id();
            let block = PromptBlock {
                id: id.clone(),
                part,
                on: true,
                content: BlockContent::Text {
                    name: "New prompt".into(),
                    body: String::new(),
                    from: None,
                },
            };
            opened.write().push(id);
            run.call(edit(move |stack| {
                stack.blocks.push(block.clone());
                place(stack, &block.id, part, usize::MAX);
            }));
        } else if let Some(prompt_id) = value.strip_prefix("library:") {
            let block = PromptBlock {
                id: new_block_id(),
                part,
                on: true,
                content: BlockContent::Linked {
                    prompt_id: prompt_id.to_owned(),
                },
            };
            run.call(edit(move |stack| {
                stack.blocks.push(block.clone());
                place(stack, &block.id, part, usize::MAX);
            }));
        }
    };
    rsx! {
        section { class: "pst", aria_label: "Instructions",
            div { class: "sk-section-head",
                h2 { "Instructions" span { class: "sk-count", "{on} on" } }
                if let (Some(preview), true) = (on_preview, saved) {
                    Button { r#type: "button", class: "sk-btn ghost pst-see", onclick: move |_| preview.call(()),
                        SkIcon { name: "eye", size: 14 } "See full prompt" }
                }
            }
            div { class: "pst-card",
                for ((part, blocks), views) in parts.into_iter().zip(views) {
                    div { key: "{part:?}", class: "pst-part",
                        div { class: "sk-section-head sk-group-head pst-part-head",
                            if part == PromptKind::System {
                                h3 { "System prompt" span { class: "sk-count", "Sent once, at the start" } }
                            } else {
                                h3 { "Reminder prompt" span { class: "sk-count", "Sent every" } }
                                Stepper { label: "Turns between reminders", value: remind_every, disabled: disabled || !saved,
                                    on_change: move |every: u16| run.call(edit(move |stack| stack.remind_every = every)) }
                            }
                        }
                        div { class: "sk-card pst-list",
                        for (index, (block, view)) in blocks.iter().cloned().zip(views).enumerate() {
                            BlockRow { key: "{block.id}", block: block.clone(), view,
                                library_body: library_bodies[if part == PromptKind::System { 0 } else { 1 }][index].clone(),
                                open: opened.read().contains(&block.id),
                                first: index == 0, last: index + 1 == blocks.len(),
                                own: own.clone(), name: name.clone(), disabled, saved, run, on_own, on_own_done, on_library,
                                on_toggle: move |id: String| {
                                    let mut list = opened.write();
                                    if let Some(at) = list.iter().position(|entry| *entry == id) { list.remove(at); } else { list.push(id); }
                                } }
                        }
                        div { class: "pst-adds",
                            MenuButton { label: "Add prompt", row: true, items: add_items.clone(), disabled: disabled || !saved,
                                on_pick: move |value: String| add(part, value) }
                        }
                        }
                        if part == PromptKind::Reminder { {after.clone()} }
                    }
                }
            }
        }
    }
}

#[component]
fn BlockRow(
    block: PromptBlock,
    view: BlockView,
    library_body: Option<String>,
    open: bool,
    first: bool,
    last: bool,
    own: String,
    name: String,
    disabled: bool,
    /// The owner is added, so blocks other than its own words can change.
    saved: bool,
    run: Callback<Edit>,
    on_own: EventHandler<String>,
    on_own_done: EventHandler<()>,
    on_library: Option<EventHandler<String>>,
    on_toggle: EventHandler<String>,
) -> Element {
    let id = block.id.clone();
    let part = block.part;
    let body = match &block.content {
        BlockContent::Text { body, .. } | BlockContent::Copy { body, .. } => body.clone(),
        _ => String::new(),
    };
    let mut text = use_signal(|| body.clone());
    use_effect(use_reactive!(|body| text.set(body)));
    let mut items = Vec::new();
    if saved {
        items.push(match part {
            PromptKind::System => MenuItem::new("reminder", "Send as a reminder"),
            PromptKind::Reminder => MenuItem::new("system", "Send in the system prompt"),
        });
        match &block.content {
            BlockContent::Linked { .. } if library_body.is_some() => {
                items.push(MenuItem::new("copy", "Use a copy").icon("copy"))
            }
            BlockContent::Copy { .. } if library_body.is_some() => {
                items.push(MenuItem::new("linked", "Use the library version").icon("book"))
            }
            _ => {}
        }
        if !first {
            items.push(MenuItem::new("up", "Move up"));
        }
        if !last {
            items.push(MenuItem::new("down", "Move down"));
        }
        if matches!(
            block.content,
            BlockContent::Text { .. } | BlockContent::Linked { .. } | BlockContent::Copy { .. }
        ) {
            items.push(MenuItem::new("remove", "Remove").icon("trash").danger());
        }
    }
    let pick = {
        let id = id.clone();
        let library_body = library_body.clone();
        move |value: String| {
            let id = id.clone();
            let change: Edit = match value.as_str() {
                "reminder" => {
                    edit(move |stack| place(stack, &id, PromptKind::Reminder, usize::MAX))
                }
                "system" => edit(move |stack| place(stack, &id, PromptKind::System, usize::MAX)),
                "up" | "down" => {
                    let up = value == "up";
                    edit(move |stack| {
                        let index = stack
                            .blocks
                            .iter()
                            .filter(|block| block.part == part)
                            .position(|block| block.id == id);
                        if let Some(index) = index {
                            let to = if up {
                                index.saturating_sub(1)
                            } else {
                                index + 1
                            };
                            place(stack, &id, part, to);
                        }
                    })
                }
                "copy" => {
                    let body = library_body.clone().unwrap_or_default();
                    edit(move |stack| {
                        if let Some(block) = block_mut(stack, &id) {
                            if let BlockContent::Linked { prompt_id } = &block.content {
                                block.content = BlockContent::Copy {
                                    prompt_id: prompt_id.clone(),
                                    body: body.clone(),
                                    from: None,
                                };
                            }
                        }
                    })
                }
                "linked" => edit(move |stack| {
                    if let Some(block) = block_mut(stack, &id) {
                        if let BlockContent::Copy { prompt_id, .. } = &block.content {
                            block.content = BlockContent::Linked {
                                prompt_id: prompt_id.clone(),
                            };
                        }
                    }
                }),
                "remove" => edit(move |stack| stack.blocks.retain(|block| block.id != id)),
                _ => return,
            };
            run.call(change);
        }
    };
    let set_on = {
        let id = id.clone();
        move |on: bool| {
            let id = id.clone();
            run.call(edit(move |stack| {
                if let Some(block) = block_mut(stack, &id) {
                    block.on = on;
                }
            }));
        }
    };
    let save_text = {
        let id = id.clone();
        let body = body.clone();
        move |_| {
            let next = text.peek().clone();
            if next == body {
                return;
            }
            let id = id.clone();
            run.call(edit(move |stack| {
                if let Some(block) = block_mut(stack, &id) {
                    if let BlockContent::Text { body, .. } | BlockContent::Copy { body, .. } =
                        &mut block.content
                    {
                        *body = next.clone();
                    }
                }
            }));
        }
    };
    let rename = {
        let id = id.clone();
        move |event: FormEvent| {
            let next = event.value().trim().to_owned();
            if next.is_empty() {
                return;
            }
            let id = id.clone();
            run.call(edit(move |stack| {
                if let Some(PromptBlock {
                    content: BlockContent::Text { name, .. },
                    ..
                }) = block_mut(stack, &id)
                {
                    *name = next.clone();
                }
            }));
        }
    };
    let library_id = match &block.content {
        BlockContent::Linked { prompt_id } | BlockContent::Inherited { prompt_id, .. } => {
            Some(prompt_id.clone())
        }
        _ => None,
    };
    let toggle = id.clone();
    let title = view.title.clone();
    rsx! {
        div { class: if block.on { "pst-block" } else { "pst-block off" }, "data-open": open.to_string(),
            div { class: "sk-row pst-row",
                Button { r#type: "button", class: "sk-row-main pst-main", aria_expanded: open.to_string(),
                    onclick: move |_| on_toggle.call(toggle.clone()),
                    span { class: "sk-row-text",
                        span { class: "sk-row-title pst-title", "{view.title}" }
                        if !view.meta.is_empty() { span { class: "sk-row-meta pst-meta", "{view.meta}" } }
                    }
                }
                div { class: "sk-row-end pst-end",
                    if let Some(chip) = view.chip { span { class: "sk-chip pst-chip", "{chip}" } }
                    SkSwitch { label: "Send {title}", value: block.on, disabled: disabled || !saved, on_change: set_on }
                    if !items.is_empty() {
                        MoreMenu { items, disabled, label: "More for {title}", on_pick: pick }
                    }
                }
            }
            if open {
                div { class: "pst-body",
                    match block.content.clone() {
                        BlockContent::Own => rsx! {
                            Textarea { class: "sk-input pst-text", aria_label: "{title}", rows: "6", value: own.clone(),
                                placeholder: "What {name} does and how it works.",
                                oninput: move |event: FormEvent| on_own.call(event.value()),
                                onblur: move |_| on_own_done.call(()) }
                        },
                        BlockContent::Text { name: block_name, .. } => rsx! {
                            Input { class: "sk-input pst-name", aria_label: "Block name", value: block_name, disabled, onchange: rename }
                            Textarea { class: "sk-input pst-text", aria_label: "{title}", rows: "6", value: text(), disabled,
                                placeholder: "Write the words to send.",
                                oninput: move |event: FormEvent| text.set(event.value()), onblur: save_text }
                        },
                        BlockContent::Copy { .. } => rsx! {
                            Textarea { class: "sk-input pst-text", aria_label: "{title}", rows: "6", value: text(), disabled,
                                oninput: move |event: FormEvent| text.set(event.value()), onblur: save_text }
                            p { class: "pst-foot",
                                span {
                                    if library_body.as_ref().is_some_and(|library| *library != body) { "Edited for {name}. The library version stays as it is." }
                                    else { "A copy for {name}. Edits stay here." }
                                }
                            }
                        },
                        BlockContent::Linked { .. } | BlockContent::Inherited { .. } => rsx! {
                            if view.body.trim().is_empty() {
                                p { class: "pst-empty", "Nothing here yet." }
                            } else {
                                div { class: "pst-read",
                                    for (index, (fill, piece)) in fill_spans(&view.body).into_iter().enumerate() {
                                        if fill { span { key: "{index}", class: "sk-fill", "{piece}" } } else { span { key: "{index}", "{piece}" } }
                                    }
                                }
                            }
                            p { class: "pst-foot",
                                span {
                                    if matches!(block.content, BlockContent::Linked { .. }) { "Linked: edits in the library show up everywhere it's used." }
                                    else { "Every agent and bot gets it." }
                                }
                                if let (Some(open_library), Some(prompt)) = (on_library, library_id.clone()) {
                                    Button { r#type: "button", class: "pst-link", onclick: move |_| open_library.call(prompt.clone()), "Edit in library" }
                                }
                            }
                        },
                    }
                }
            }
        }
    }
}

/// − N turns +, for the reminder prompt.
#[component]
fn Stepper(label: String, value: u16, disabled: bool, on_change: EventHandler<u16>) -> Element {
    let shown = remind_label(value);
    rsx! {
        div { class: "se-stepper", role: "group", aria_label: label.clone(),
            Button { r#type: "button", aria_label: "Fewer turns", disabled: disabled || value <= 1,
                onclick: move |_| on_change.call(value.saturating_sub(1).max(1)), SkIcon { name: "minus", size: 13 } }
            output { "{shown}" }
            Button { r#type: "button", aria_label: "More turns", disabled: disabled || value >= MAX_REMIND_EVERY,
                onclick: move |_| on_change.call((value + 1).min(MAX_REMIND_EVERY)), SkIcon { name: "plus", size: 13 } }
        }
    }
}

/// About how many tokens the words are: four characters each.
pub(crate) fn about_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// "See full prompt": what the model gets from the saved stack, in order, as
/// the system prompt and the reminder prompt. Fill-ins show as chips; they are
/// filled in when it's sent.
#[component]
pub(crate) fn PromptPreview(
    app: Signal<AppState>,
    owner: StackOwner,
    name: String,
    compact: bool,
    on_close: EventHandler<()>,
) -> Element {
    use kanto_client::prompts::PromptStackPreviewConnection;
    use kanto_contracts::prompts::AssembledPromptStack;
    let mut view = use_signal(|| None::<Result<AssembledPromptStack, ()>>);
    let mut tab = use_signal(|| 0usize);
    let source = use_hook(|| run_view::capture(app));
    let read_owner = owner.clone();
    use_hook(move || {
        let source = source.clone();
        source.clone().spawn(async move {
            let result = async {
                source.revalidate_retained().await?;
                source
                    .retained_endpoint()?
                    .preview_prompt_stack(read_owner)
                    .await
            }
            .await;
            if source.authority_current() && view.try_peek().is_ok() {
                view.set(Some(result.map_err(|_| ())));
            }
        });
    });
    let labels = vec!["System prompt", "Reminder prompt"];
    let shown = view();
    let tokens = match &shown {
        Some(Ok(stack)) => about_tokens(&stack.system) + about_tokens(&stack.reminder),
        _ => 0,
    };
    let line = format!("{name} · about {tokens} tokens");
    let body = match shown {
        None => rsx! { SettingsSkeleton {} },
        Some(Err(())) => {
            rsx! { p { class: "sk-empty-line", role: "status", "Couldn't load the full prompt." } }
        }
        Some(Ok(stack)) => {
            let reminder = tab() == 1;
            let text = if reminder {
                stack.reminder.clone()
            } else {
                stack.system.clone()
            };
            let label = labels[tab()];
            rsx! {
                section { aria_label: label,
                    div { class: "sk-card ppv-doc",
                        if text.trim().is_empty() {
                            p { class: "sk-empty-line",
                                if reminder { "No reminders." } else { "Nothing is sent at the start." }
                            }
                        } else {
                            if reminder {
                                p { class: "ppv-mark", "Sent every {remind_label(stack.remind_every)}" }
                            }
                            div { class: "ppv-text",
                                for (index, (fill, piece)) in fill_spans(&text).into_iter().enumerate() {
                                    if fill { span { key: "{index}", class: "sk-fill", "{piece}" } } else { span { key: "{index}", "{piece}" } }
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    if compact {
        rsx! {
            crate::features::settings::kit::PhoneDetailPage { title: "Full prompt", on_back: on_close, hero: false,
                div { class: "ppv-phone-tabs",
                    crate::features::settings::kit::SkSeg { label: "Part", labels: labels.clone(), selected: Some(tab()),
                        on_change: move |index| tab.set(index) }
                }
                p { class: "ppv-phone-total", "{line}" }
                {body}
            }
        }
    } else {
        rsx! {
            crate::features::settings::kit::SubDetailPage { title: "Full prompt", on_close, subtitle: line,
                lead: rsx! { span { class: "sk-hero-icon", SkIcon { name: "eye", size: 20 } } },
                tabs: labels, tab: tab(), on_tab: move |index| tab.set(index),
                {body}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: &str, part: PromptKind) -> PromptBlock {
        PromptBlock {
            id: id.into(),
            part,
            on: true,
            content: BlockContent::Own,
        }
    }

    fn order(stack: &PromptStack) -> Vec<(&str, PromptKind)> {
        stack
            .blocks
            .iter()
            .map(|block| (block.id.as_str(), block.part))
            .collect()
    }

    #[test]
    fn placing_a_block_moves_it_within_or_between_parts() {
        use PromptKind::{Reminder, System};
        let mut stack = PromptStack {
            blocks: vec![block("a", System), block("b", System), block("r", Reminder)],
            remind_every: 1,
        };
        place(&mut stack, "b", System, 0);
        assert_eq!(
            order(&stack),
            [("b", System), ("a", System), ("r", Reminder)]
        );
        place(&mut stack, "a", Reminder, usize::MAX);
        assert_eq!(
            order(&stack),
            [("b", System), ("r", Reminder), ("a", Reminder)]
        );
        // Into an empty system prompt: before every reminder.
        place(&mut stack, "b", Reminder, 0);
        place(&mut stack, "r", System, 0);
        assert_eq!(
            order(&stack),
            [("r", System), ("b", Reminder), ("a", Reminder)]
        );
        place(&mut stack, "missing", System, 0);
        assert_eq!(stack.blocks.len(), 3);
    }

    #[test]
    fn reminder_labels_and_fill_ins() {
        assert_eq!(remind_label(0), "turn");
        assert_eq!(remind_label(1), "turn");
        assert_eq!(remind_label(5), "5 turns");
        assert_eq!(
            fill_spans("Hi {{ Name }}, see {{date}}."),
            [
                (false, "Hi ".to_owned()),
                (true, "name".to_owned()),
                (false, ", see ".to_owned()),
                (true, "date".to_owned()),
                (false, ".".to_owned()),
            ]
        );
        // Not a fill-in: empty, other characters, or never closed.
        assert!(fill_spans("{{}} {{a-b}} {{open")
            .iter()
            .all(|(fill, _)| !fill));
        assert_eq!(
            fill_spans("{{}} {{open")
                .into_iter()
                .map(|(_, text)| text)
                .collect::<String>(),
            "{{}} {{open"
        );
        assert_eq!(about_tokens("abcde"), 2);
    }
}
