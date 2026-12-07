//! One agent's or bot's Instructions: its prompt stack. Two parts in one card, the system prompt
//! (sent once, at the start) and the reminder prompt (sent every N turns). Blocks drag within and
//! between the parts, switch on and off, and open to show their words. The page's own words and
//! written blocks are edited in place; linked library blocks are edited in the library; blocks
//! every agent and bot gets are only moved and switched here. Every change saves at once, except
//! the page's own words, which the page saves. "See full prompt" opens what the model gets.

use super::catalog::Page;
use super::detail::{Trail, TrailEvent};
use super::layout::{
    alert, card, footer, ghost_button, icon_button, input_box, note, primary_button, row_text,
    segment, segments, switch, titled,
};
use super::modal;
use super::prompts::fresh_id;
use crate::composer::input::{InputEvent, TextInput};
use crate::session::Session;
use crate::theme::{px, Theme, MONO, TEXT_BASE, TEXT_SMALL};
use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, Focusable,
    FontWeight, HighlightStyle, KeyDownEvent, SharedString, Stateful, StyledText, Subscription,
    Task, Window,
};
use kanto_client::connection::ClientError;
use kanto_client::prompts::{PromptConnection, PromptStackPreviewConnection};
use kanto_contracts::memory::MemoryLayers;
use kanto_contracts::prompts::{
    AssembledPromptStack, BlockContent, DraftBotPrompt, LibraryPrompt, LibraryView,
    MemoryFileBlock, PromptBlock, PromptKind, PromptStack, ReorderStack, SavePrompt, SaveStack,
    StackOwner, StackView,
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

#[cfg(test)]
mod tests;

/// How long typing in a block pauses before it saves.
const AUTOSAVE: Duration = Duration::from_millis(600);
/// The stack a new bot starts with: the prompts every agent and bot gets, and its own words
/// after the system ones, as the server builds a stack that was never saved.
fn draft_stack(library: &[LibraryPrompt]) -> PromptStack {
    let mut blocks = Vec::new();
    for part in [PromptKind::System, PromptKind::Reminder] {
        for prompt in library
            .iter()
            .filter(|prompt| prompt.everyone.contains(&part))
        {
            blocks.push(PromptBlock {
                id: PromptBlock::inherited_id(&prompt.id, part),
                part,
                on: true,
                content: BlockContent::Inherited {
                    prompt_id: prompt.id.clone(),
                    assigned_part: part,
                },
            });
        }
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
        remind_every: 0,
    }
}

/// The most turns a reminder can wait.
const MOST_TURNS: u16 = 99;

/// Asks Settings to open a library prompt on the Prompts page.
pub(super) struct OpenPrompt(pub String);

impl EventEmitter<OpenPrompt> for PromptStackEditor {}

/// Asks Settings to open Settings › Memory, from the memory.md block.
pub(super) struct OpenMemory;

impl EventEmitter<OpenMemory> for PromptStackEditor {}

pub(super) struct PromptStackEditor {
    session: Session,
    owner: StackOwner,
    /// The agent's or bot's name, as the page shows it.
    name: String,
    /// The page whose details this stack's "Full prompt" opens under.
    page: Page,
    trail: Entity<Trail>,
    /// The page's own words: the page holds and saves them.
    own: Entity<TextInput>,
    view: Option<StackView>,
    library: Option<LibraryView>,
    failed: bool,
    busy: bool,
    /// Open blocks, by id; the page's own block starts open.
    opened: HashSet<String>,
    /// The name and words inputs of written blocks and copies, by block id.
    inputs: HashMap<String, BlockInputs>,
    pending: Option<Task<()>>,
    /// A change made while another was saving; it goes once that one is back.
    queued: Option<PromptStack>,
    menu: Option<String>,
    adding: Option<(PromptKind, bool)>,
    palette: Entity<TextInput>,
    highlight: usize,
    /// A copy edited here, waiting for "Use library version".
    confirm_linked: Option<String>,
    /// The block whose ⋯ menu became "Copy to…", and the agents and bots it can go to.
    copying: Option<String>,
    targets: Option<Vec<CopyTarget>>,
    copy_search: Entity<TextInput>,
    preview: Option<Preview>,
    /// The reminder's switch as turned here; until then it is on while a reminder block is.
    reminder_on: Option<bool>,
    /// A new bot's stack, kept here until the bot is added: the stack it started with.
    draft: Option<PromptStack>,
    /// The memory layers behind the memory.md block: the bot page's switches as set, or the
    /// agents' layers from Settings › Memory. Until known, the daemon's block decides.
    memory: Option<MemoryLayers>,
    /// What memory.md says, global then the bot's own, read when its block first opens.
    memory_text: Option<String>,
    memory_read: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct BlockInputs {
    name: Entity<TextInput>,
    body: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

/// The assembled prompt, as "See full prompt" shows it.
struct Preview {
    assembled: Option<AssembledPromptStack>,
    failed: bool,
    tab: PromptKind,
    /// The read, started once no change is still saving.
    read: Option<Task<()>>,
}

/// A block being dragged by its grip.
#[derive(Clone)]
pub(super) struct DraggedBlock {
    pub(super) id: String,
    pub(super) title: SharedString,
    pub(super) theme: Theme,
}

impl Render for DraggedBlock {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(44.))
            .min_w(px(220.))
            .px(px(32.))
            .flex()
            .items_center()
            .rounded(px(10.))
            .bg(self.theme.panel)
            .border_1()
            .border_color(self.theme.line_strong)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.28),
                offset: gpui::point(px(0.), px(10.)),
                blur_radius: px(28.),
                spread_radius: px(0.),
            }])
            .text_size(px(TEXT_BASE))
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.theme.text)
            .child(self.title.clone())
    }
}

impl PromptStackEditor {
    pub(super) fn new(
        session: Session,
        owner: StackOwner,
        name: String,
        page: Page,
        trail: Entity<Trail>,
        own: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut stack = Self::build(session, owner, name, page, trail, own, cx);
        stack.load(cx);
        stack
    }

    /// A new bot's stack: edited here with nothing saved, then written to the bot once it is
    /// added (see [`Self::draft_changes`]).
    pub(super) fn draft(
        session: Session,
        name: String,
        page: Page,
        trail: Entity<Trail>,
        own: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> Self {
        let owner = StackOwner::Bot(String::new());
        let mut stack = Self::build(session, owner.clone(), name, page, trail, own, cx);
        let initial = draft_stack(&[]);
        stack.view = Some(StackView {
            revision: 0,
            owner,
            owner_text: String::new(),
            stack: initial.clone(),
            memory_file: MemoryLayers::bot_default().file.then(|| MemoryFileBlock {
                name: "memory.md".into(),
            }),
        });
        stack.memory = Some(MemoryLayers::bot_default());
        stack.draft = Some(initial);
        let connection = stack.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.list_prompts().await },
            |stack: &mut Self, result, cx| {
                // Without the library the stack still has the bot's own words.
                if let Ok(library) = result {
                    let initial = draft_stack(&library.prompts);
                    if stack.view.as_ref().map(|view| &view.stack) == stack.draft.as_ref() {
                        if let Some(view) = &mut stack.view {
                            view.stack = initial.clone();
                        }
                    }
                    stack.draft = Some(initial);
                    stack.library = Some(library);
                    cx.notify();
                }
            },
        )
        .detach();
        stack
    }

    /// A new bot's stack as edited, when it differs from the one it started with. Typing still
    /// waiting is part of it.
    pub(super) fn draft_changes(&mut self, cx: &mut Context<Self>) -> Option<PromptStack> {
        self.pending = None;
        self.draft_typed(cx)
    }

    /// The same, read without taking the waiting typing.
    pub(super) fn draft_typed(&self, cx: &App) -> Option<PromptStack> {
        let initial = self.draft.clone()?;
        let current = self.current().cloned()?;
        let typed = with_typed(current, |id| {
            self.inputs.get(id).map(|inputs| {
                (
                    inputs.name.read(cx).text().to_owned(),
                    inputs.body.read(cx).text().to_owned(),
                )
            })
        });
        (typed != initial).then_some(typed)
    }

    fn build(
        session: Session,
        owner: StackOwner,
        name: String,
        page: Page,
        trail: Entity<Trail>,
        own: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> Self {
        let palette = cx.new(|cx| TextInput::new(cx, "Search prompts", false, false));
        let picking = cx.subscribe(&palette, |stack: &mut Self, _, event: &InputEvent, cx| {
            stack.palette_key(event, false, cx);
        });
        let copy_search = cx.new(|cx| TextInput::new(cx, "Search agents and bots", false, false));
        let copy_picking = cx.subscribe(
            &copy_search,
            |stack: &mut Self, _, event: &InputEvent, cx| {
                stack.copy_key(event, cx);
            },
        );
        let own_typed = cx.observe(&own, |_, _, cx| cx.notify());
        let crumbs = cx.subscribe(&trail, |stack: &mut Self, _, event: &TrailEvent, cx| {
            if let TrailEvent::Close { page, depth } = event {
                if *page == stack.page && *depth >= 2 {
                    stack.preview = None;
                    cx.notify();
                }
            }
        });
        Self {
            session,
            owner,
            name,
            page,
            trail,
            own,
            view: None,
            library: None,
            failed: false,
            busy: false,
            opened: HashSet::from(["own".to_owned()]),
            inputs: HashMap::new(),
            pending: None,
            queued: None,
            menu: None,
            adding: None,
            palette,
            highlight: 0,
            confirm_linked: None,
            copying: None,
            targets: None,
            copy_search,
            preview: None,
            reminder_on: None,
            draft: None,
            memory: None,
            memory_text: None,
            memory_read: None,
            _subscriptions: vec![picking, copy_picking, own_typed, crumbs],
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.failed = false;
        let connection = self.session.connection.clone();
        let owner = self.owner.clone();
        if matches!(owner, StackOwner::Agent(_)) && self.memory.is_none() {
            // Agents follow Settings › Memory; without it the block reads from the daemon alone.
            let connection = connection.clone();
            crate::net::run_owned(
                cx,
                async move { connection.context_memory_settings().await },
                |stack: &mut Self, result, cx| {
                    if let Ok(snapshot) = result {
                        stack.memory = Some(snapshot.settings.layers);
                        cx.notify();
                    }
                },
            )
            .detach();
        }
        crate::net::run_owned(
            cx,
            async move {
                let view = connection.read_prompt_stack(owner).await?;
                let library = connection.list_prompts().await?;
                Ok::<_, ClientError>((view, library))
            },
            |stack, result, cx| {
                match result {
                    Ok((view, library)) => {
                        stack.library = Some(library);
                        stack.show(view, cx);
                    }
                    Err(_) => stack.failed = true,
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// The stack the daemon holds now; inputs follow it, keeping what is being typed.
    fn show(&mut self, view: StackView, cx: &mut Context<Self>) {
        let ids: HashSet<&str> = view
            .stack
            .blocks
            .iter()
            .map(|block| block.id.as_str())
            .collect();
        self.inputs.retain(|id, _| ids.contains(id.as_str()));
        self.opened
            .retain(|id| id.as_str() == "own" || ids.contains(id.as_str()));
        for block in &view.stack.blocks {
            let (name, body) = match &block.content {
                BlockContent::Text { name, body, .. } => (name.as_str(), body.as_str()),
                BlockContent::Copy { body, .. } => ("", body.as_str()),
                _ => continue,
            };
            if !self.inputs.contains_key(&block.id) {
                let inputs = Self::block_inputs(name, body, cx);
                self.inputs.insert(block.id.clone(), inputs);
            }
        }
        self.view = Some(view);
    }

    fn block_inputs(name: &str, body: &str, cx: &mut Context<Self>) -> BlockInputs {
        let name_input = cx.new(|cx| {
            let mut input = TextInput::new(cx, "Block name", false, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(name, cx);
            input
        });
        let body_input = cx.new(|cx| {
            let mut input = TextInput::new(cx, "Write the words to send.", true, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(body, cx);
            input
        });
        let subscriptions = [&name_input, &body_input].map(|input| {
            cx.subscribe(input, |stack: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    stack.typed(cx);
                }
            })
        });
        BlockInputs {
            name: name_input,
            body: body_input,
            _subscriptions: subscriptions,
        }
    }

    /// Words typed in a block save after a pause.
    fn typed(&mut self, cx: &mut Context<Self>) {
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE).await;
            let _ = this.update(cx, |stack, cx| stack.save_typed(cx));
        }));
        cx.notify();
    }

    /// Saves typing that is still waiting, before the page closes.
    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        if self.pending.take().is_some() {
            self.save_typed(cx);
        }
    }

    fn save_typed(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        let Some(stack) = self.current().cloned() else {
            return;
        };
        let typed = with_typed(stack.clone(), |id| {
            self.inputs.get(id).map(|inputs| {
                (
                    inputs.name.read(cx).text().to_owned(),
                    inputs.body.read(cx).text().to_owned(),
                )
            })
        });
        if typed != stack {
            self.save(typed, cx);
        }
    }

    fn current(&self) -> Option<&PromptStack> {
        self.view.as_ref().map(|view| &view.stack)
    }

    /// The bot page's memory switches, so the memory.md block follows them before a save.
    pub(super) fn set_memory(&mut self, layers: MemoryLayers, cx: &mut Context<Self>) {
        if self.memory != Some(layers) {
            self.memory = Some(layers);
            cx.notify();
        }
    }

    /// Reads memory.md once: the global file, then a saved bot's own. A failed read shows none.
    fn read_memory_text(&mut self, cx: &mut Context<Self>) {
        if self.memory_text.is_some() || self.memory_read.is_some() {
            return;
        }
        let connection = self.session.connection.clone();
        let scopes = memory_scopes(&self.owner);
        self.memory_read = Some(crate::net::run_owned(
            cx,
            async move {
                let mut parts = Vec::new();
                for scope in scopes {
                    parts.push(connection.read_memory_file(scope).await?.content);
                }
                Ok::<_, ClientError>(parts)
            },
            |stack: &mut Self, result, cx| {
                stack.memory_read = None;
                stack.memory_text = Some(result.map(|parts| joined(&parts)).unwrap_or_default());
                cx.notify();
            },
        ));
    }

    /// The memory.md block's name while it is sent: the bot's folder switch while set here,
    /// else the daemon's block.
    fn memory_file(&self) -> Option<String> {
        let daemon = self
            .view
            .as_ref()
            .and_then(|view| view.memory_file.as_ref());
        memory_file_name(&self.owner, self.memory, daemon)
    }

    fn prompt(&self, id: &str) -> Option<&LibraryPrompt> {
        self.library
            .as_ref()?
            .prompts
            .iter()
            .find(|prompt| prompt.id == id)
    }

    fn save(&mut self, stack: PromptStack, cx: &mut Context<Self>) {
        let Some(revision) = self.view.as_ref().map(|view| view.revision) else {
            return;
        };
        if let Some(view) = &mut self.view {
            view.stack = stack.clone();
        }
        if self.draft.is_some() {
            cx.notify();
            return;
        }
        if self.busy {
            self.queued = Some(stack);
            cx.notify();
            return;
        }
        let request = SaveStack {
            expected_revision: revision,
            owner: self.owner.clone(),
            stack,
        };
        let connection = self.session.connection.clone();
        self.send(
            async move { connection.save_prompt_stack(request).await },
            cx,
        );
    }

    fn reorder(&mut self, id: &str, part: PromptKind, index: usize, cx: &mut Context<Self>) {
        let (Some(revision), Some(stack)) = (
            self.view.as_ref().map(|view| view.revision),
            self.current().cloned(),
        ) else {
            return;
        };
        let moved = moved(stack, id, part, index);
        if Some(&moved) == self.current() {
            return;
        }
        if self.draft.is_some() {
            if let Some(view) = &mut self.view {
                view.stack = moved;
            }
            cx.notify();
            return;
        }
        if self.busy {
            self.save(moved, cx);
            return;
        }
        if let Some(view) = &mut self.view {
            view.stack = moved;
        }
        let request = ReorderStack {
            expected_revision: revision,
            owner: self.owner.clone(),
            block_id: id.to_owned(),
            part,
            index,
        };
        let connection = self.session.connection.clone();
        self.send(
            async move { connection.reorder_prompt_stack(request).await },
            cx,
        );
    }

    /// Sends one change; the daemon's stack replaces the one shown, or a failure reloads it.
    fn send(
        &mut self,
        work: impl std::future::Future<Output = Result<StackView, ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        crate::net::run_owned(cx, work, |stack: &mut Self, result, cx| {
            stack.busy = false;
            match result {
                Ok(view) => {
                    stack.show(view, cx);
                    if let Some(queued) = stack.queued.take() {
                        stack.save(queued, cx);
                    }
                    stack.read_preview(cx);
                }
                Err(error) => {
                    stack.queued = None;
                    if let Some(preview) = &mut stack.preview {
                        preview.failed = true;
                    }
                    crate::toast::show(
                        if matches!(error, ClientError::Conflict) {
                            "Couldn't save the change. It changed elsewhere."
                        } else {
                            "Couldn't save the change."
                        },
                        cx,
                    );
                    stack.inputs.clear();
                    stack.load(cx);
                }
            }
            cx.notify();
        })
        .detach();
        cx.notify();
    }

    fn update_block(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut PromptBlock),
        cx: &mut Context<Self>,
    ) {
        let Some(mut stack) = self.current().cloned() else {
            return;
        };
        let Some(block) = stack.blocks.iter_mut().find(|block| block.id == id) else {
            return;
        };
        change(block);
        self.save(stack, cx);
    }

    fn set_on(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        self.update_block(id, |block| block.on = on, cx);
    }

    fn send_as(&mut self, id: &str, part: PromptKind, cx: &mut Context<Self>) {
        let Some(stack) = self.current() else {
            return;
        };
        if stack
            .blocks
            .iter()
            .any(|block| block.id == id && block.part == part)
        {
            return;
        }
        let index = part_of(stack, part).count();
        self.reorder(id, part, index, cx);
    }

    /// The reminder prompt is off until its switch turns it on: off, nothing of it is sent.
    fn reminder_shown(&self) -> bool {
        self.reminder_on.unwrap_or_else(|| {
            // Zero turns turns the whole reminder part off.
            self.current().is_some_and(|stack| {
                stack.remind_every > 0 && part_of(stack, PromptKind::Reminder).any(|block| block.on)
            })
        })
    }

    /// Off switches every reminder block off; on switches them back on.
    fn set_reminder(&mut self, on: bool, cx: &mut Context<Self>) {
        self.reminder_on = Some(on);
        let Some(mut stack) = self.current().cloned() else {
            cx.notify();
            return;
        };
        // A stack saved with zero turns has its reminder off; switching it on starts at every turn.
        let mut changed = on && stack.remind_every == 0;
        if changed {
            stack.remind_every = 1;
        }
        for block in stack
            .blocks
            .iter_mut()
            .filter(|block| block.part == PromptKind::Reminder && block.on != on)
        {
            block.on = on;
            changed = true;
        }
        if changed {
            self.save(stack, cx);
        } else {
            cx.notify();
        }
    }

    fn set_remind_every(&mut self, turns: u16, cx: &mut Context<Self>) {
        let Some(mut stack) = self.current().cloned() else {
            return;
        };
        stack.remind_every = turns.clamp(1, MOST_TURNS);
        self.save(stack, cx);
    }

    /// Linked or a copy. Back to linked asks first when the copy was edited here.
    fn set_copy(&mut self, id: &str, copy: bool, confirmed: bool, cx: &mut Context<Self>) {
        let Some(block) = self.current().and_then(|stack| block(stack, id)).cloned() else {
            return;
        };
        let content = match (&block.content, copy) {
            (BlockContent::Linked { prompt_id }, true) => BlockContent::Copy {
                prompt_id: prompt_id.clone(),
                body: self
                    .prompt(prompt_id)
                    .map(|prompt| prompt.body.clone())
                    .unwrap_or_default(),
                from: None,
            },
            (
                BlockContent::Copy {
                    prompt_id, body, ..
                },
                false,
            ) => {
                let edited = self
                    .prompt(prompt_id)
                    .is_some_and(|prompt| &prompt.body != body);
                if edited && !confirmed {
                    self.confirm_linked = Some(id.to_owned());
                    self.menu = None;
                    cx.notify();
                    return;
                }
                BlockContent::Linked {
                    prompt_id: prompt_id.clone(),
                }
            }
            _ => return,
        };
        self.confirm_linked = None;
        self.inputs.remove(id);
        self.update_block(id, |block| block.content = content, cx);
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(mut stack) = self.current().cloned() else {
            return;
        };
        stack.blocks.retain(|block| block.id != id);
        self.menu = None;
        self.save(stack, cx);
    }

    /// A library prompt at the end of `part`, linked or as a copy.
    fn add_from_library(
        &mut self,
        prompt_id: &str,
        copy: bool,
        part: PromptKind,
        cx: &mut Context<Self>,
    ) {
        let Some(stack) = self.current().cloned() else {
            return;
        };
        let content = if copy {
            BlockContent::Copy {
                prompt_id: prompt_id.to_owned(),
                body: self
                    .prompt(prompt_id)
                    .map(|prompt| prompt.body.clone())
                    .unwrap_or_default(),
                from: None,
            }
        } else {
            BlockContent::Linked {
                prompt_id: prompt_id.to_owned(),
            }
        };
        self.adding = None;
        let block = PromptBlock {
            id: fresh_id("block"),
            part,
            on: true,
            content,
        };
        self.save(appended(stack, block), cx);
    }

    /// A new written block at the end of `part`, open and ready for its words.
    fn write_new(&mut self, part: PromptKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stack) = self.current().cloned() else {
            return;
        };
        self.adding = None;
        let id = fresh_id("block");
        let inputs = Self::block_inputs("New block", "", cx);
        window.focus(&inputs.body.read(cx).focus_handle(cx));
        self.inputs.insert(id.clone(), inputs);
        self.opened.insert(id.clone());
        let block = PromptBlock {
            id,
            part,
            on: true,
            content: BlockContent::Text {
                name: "New block".into(),
                body: String::new(),
                from: None,
            },
        };
        self.save(appended(stack, block), cx);
    }

    /// Adds a written block, or the page's own words, to the library. A written block then links
    /// to the library prompt it became.
    fn save_to_library(&mut self, id: &str, cx: &mut Context<Self>) {
        self.flush(cx);
        self.menu = None;
        let (Some(revision), Some(block)) = (
            self.library.as_ref().map(|library| library.revision),
            self.current().and_then(|stack| block(stack, id)).cloned(),
        ) else {
            return;
        };
        let (name, body, own) = match &block.content {
            BlockContent::Text { name, body, .. } => (name.clone(), body.clone(), false),
            BlockContent::Own => (
                format!("{} instructions", self.name),
                self.own.read(cx).text().to_owned(),
                true,
            ),
            _ => return,
        };
        let prompt_id = fresh_id("prompt");
        let saved = format!("{} is in your prompts now.", name.trim());
        let request = SavePrompt {
            expected_revision: revision,
            id: prompt_id.clone(),
            name,
            kind: block.part,
            body,
            everyone: Vec::new(),
        };
        let connection = self.session.connection.clone();
        let block_id = block.id;
        crate::net::run_owned(
            cx,
            async move { connection.save_prompt(request).await },
            move |stack, result, cx| {
                match result {
                    Ok(library) => {
                        // Stacks and the library share one revision: the stack is still current
                        // at the new one when nothing else changed in between.
                        if let Some(view) =
                            stack.view.as_mut().filter(|view| view.revision == revision)
                        {
                            view.revision = library.revision;
                        }
                        stack.library = Some(library);
                        if !own {
                            stack.inputs.remove(&block_id);
                            stack.update_block(
                                &block_id,
                                |block| block.content = BlockContent::Linked { prompt_id },
                                cx,
                            );
                        }
                        crate::toast::show(saved, cx);
                    }
                    Err(_) => crate::toast::show("Couldn't save it to the library.", cx),
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    fn open_in_library(&mut self, prompt_id: String, cx: &mut Context<Self>) {
        self.flush(cx);
        self.menu = None;
        cx.emit(OpenPrompt(prompt_id));
    }

    /// The palette's search: arrows move, Enter adds the highlighted prompt (Alt+Enter as a copy).
    fn palette_key(&mut self, event: &InputEvent, copy: bool, cx: &mut Context<Self>) {
        let Some((part, true)) = self.adding else {
            return;
        };
        let items = self.palette_items(cx);
        let pickable: Vec<&PaletteItem> = items.iter().filter(|item| !item.added).collect();
        match event {
            InputEvent::Changed => self.highlight = 0,
            InputEvent::Down if !pickable.is_empty() => {
                self.highlight = (self.highlight + 1) % pickable.len();
            }
            InputEvent::Up if !pickable.is_empty() => {
                self.highlight = (self.highlight + pickable.len() - 1) % pickable.len();
            }
            InputEvent::Submit => {
                if let Some(item) = pickable.get(self.highlight) {
                    let id = item.id.clone();
                    self.add_from_library(&id, copy, part, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn palette_items(&self, cx: &App) -> Vec<PaletteItem> {
        let query = self.palette.read(cx).text().trim().to_lowercase();
        let (Some(library), Some(stack)) = (&self.library, self.current()) else {
            return Vec::new();
        };
        library_items(&library.prompts, stack)
            .into_iter()
            .filter(|item| {
                query.is_empty()
                    || format!("{} {}", item.name, item.hint)
                        .to_lowercase()
                        .contains(&query)
            })
            .collect()
    }

    fn open_add(
        &mut self,
        part: PromptKind,
        palette: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.adding = Some((part, palette));
        if palette {
            self.highlight = 0;
            self.palette.update(cx, |input, cx| input.set_text("", cx));
            window.focus(&self.palette.read(cx).focus_handle(cx));
        }
        cx.notify();
    }

    /// "See full prompt": the stack as the model gets it, under the page's crumbs. A new bot's
    /// is assembled from its draft, with nothing saved.
    fn open_preview(&mut self, cx: &mut Context<Self>) {
        self.flush(cx);
        self.preview = Some(Preview {
            assembled: None,
            failed: false,
            tab: PromptKind::System,
            read: None,
        });
        self.read_preview(cx);
        let page = self.page;
        self.trail
            .update(cx, |trail, cx| trail.open(page, "Full prompt", cx));
        cx.notify();
    }

    /// Reads the full prompt once every change has saved, so it shows them.
    fn read_preview(&mut self, cx: &mut Context<Self>) {
        let waiting = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.read.is_none());
        if !waiting || self.busy {
            return;
        }
        let connection = self.session.connection.clone();
        let owner = self.owner.clone();
        let draft = self.draft_request(cx);
        let read = crate::net::run_owned(
            cx,
            async move {
                match draft {
                    Some(draft) => connection.preview_draft_prompt_stack(draft).await,
                    None => connection.preview_prompt_stack(owner).await,
                }
            },
            |stack, result, cx| {
                if let Some(preview) = &mut stack.preview {
                    match result {
                        Ok(assembled) => preview.assembled = Some(assembled),
                        Err(_) => preview.failed = true,
                    }
                }
                cx.notify();
            },
        );
        if let Some(preview) = &mut self.preview {
            preview.read = Some(read);
        }
    }

    /// A new bot's draft as the draft preview takes it; `None` once the bot is saved.
    fn draft_request(&self, cx: &App) -> Option<DraftBotPrompt> {
        if self.draft.is_none() {
            return None;
        }
        let stack = with_typed(self.current()?.clone(), |id| {
            self.inputs.get(id).map(|inputs| {
                (
                    inputs.name.read(cx).text().to_owned(),
                    inputs.body.read(cx).text().to_owned(),
                )
            })
        });
        let library = self.library.as_ref().map_or(&[][..], |view| &view.prompts);
        Some(draft_prompt(
            &stack,
            self.own.read(cx).text(),
            library,
            self.memory.unwrap_or(MemoryLayers::bot_default()),
        ))
    }

    /// "Copy to…": the block's menu becomes a search over every other agent and bot.
    fn open_copy(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.flush(cx);
        self.copying = Some(id);
        self.highlight = 0;
        self.copy_search
            .update(cx, |input, cx| input.set_text("", cx));
        window.focus(&self.copy_search.read(cx).focus_handle(cx));
        if self.targets.is_none() {
            self.load_targets(cx);
        }
        cx.notify();
    }

    fn load_targets(&mut self, cx: &mut Context<Self>) {
        use kanto_client::bots::BotConnection;
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move {
                let (agents, bots) =
                    futures_util::join!(connection.list_agents(), connection.bots());
                Ok::<_, ClientError>(copy_targets(agents?, bots?))
            },
            |stack, result, cx| {
                // A failed read leaves the list empty; the palette says nothing matches.
                stack.targets = Some(result.unwrap_or_default());
                cx.notify();
            },
        )
        .detach();
    }

    fn copy_items(&self, cx: &App) -> Vec<CopyTarget> {
        let query = self.copy_search.read(cx).text().trim().to_lowercase();
        self.targets
            .iter()
            .flatten()
            .filter(|target| target.owner != self.owner)
            .filter(|target| {
                query.is_empty()
                    || format!("{} {}", target.name, target.group())
                        .to_lowercase()
                        .contains(&query)
            })
            .cloned()
            .collect()
    }

    /// The copy search: arrows move, Enter copies to the highlighted one.
    fn copy_key(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        if self.copying.is_none() {
            return;
        }
        let items = self.copy_items(cx);
        match event {
            InputEvent::Changed => self.highlight = 0,
            InputEvent::Down if !items.is_empty() => {
                self.highlight = (self.highlight + 1) % items.len();
            }
            InputEvent::Up if !items.is_empty() => {
                self.highlight = (self.highlight + items.len() - 1) % items.len();
            }
            InputEvent::Submit => {
                if let Some(target) = items.get(self.highlight).cloned() {
                    self.copy_to(target, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Puts a copy of the block at the end of the same part of `target`'s stack, as its words
    /// read now, and says where it went.
    fn copy_to(&mut self, target: CopyTarget, cx: &mut Context<Self>) {
        let Some(id) = self.copying.take() else {
            return;
        };
        self.menu = None;
        let Some(mut source) = self.current().and_then(|stack| block(stack, &id)).cloned() else {
            return;
        };
        // Text typed in the block counts, even while its save is waiting.
        if let Some(inputs) = self.inputs.get(&id) {
            let typed_name = inputs.name.read(cx).text().to_owned();
            let typed_body = inputs.body.read(cx).text().to_owned();
            match &mut source.content {
                BlockContent::Text { name, body, .. } => {
                    *name = typed_name;
                    *body = typed_body;
                }
                BlockContent::Copy { body, .. } => *body = typed_body,
                _ => {}
            }
        }
        let library = self
            .library
            .as_ref()
            .map_or(&[][..], |library| library.prompts.as_slice());
        let own = self.own.read(cx).text().to_owned();
        let (title, _) = block_view(&source, library, &self.name, &own);
        let Some(copy) = copied_block(&source, &title, &own, &self.name, fresh_id("block")) else {
            return;
        };
        let held = self.view.as_ref().map(|view| view.revision);
        let connection = self.session.connection.clone();
        let owner = target.owner.clone();
        let done = format!("Copied to {}.", target.name);
        crate::net::run_owned(
            cx,
            async move {
                let view = connection.read_prompt_stack(owner.clone()).await?;
                let read = view.revision;
                let saved = connection
                    .save_prompt_stack(SaveStack {
                        expected_revision: read,
                        owner,
                        stack: appended(view.stack, copy),
                    })
                    .await?;
                Ok::<_, ClientError>((read, saved.revision))
            },
            move |stack, result, cx| {
                match result {
                    Ok((read, saved)) => {
                        // Stacks share one revision. When nothing else changed in between, this
                        // stack is still current at the new one; otherwise read it again.
                        match (&mut stack.view, held) {
                            (Some(view), Some(held))
                                if held == read && view.revision == held && !stack.busy =>
                            {
                                view.revision = saved;
                            }
                            _ if !stack.busy => stack.load(cx),
                            _ => {}
                        }
                        crate::toast::show(done, cx);
                    }
                    Err(_) => crate::toast::show("Couldn't copy the block.", cx),
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    pub(super) fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Escape: an open menu, palette or question closes first.
    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.menu.is_some() || self.adding.is_some() || self.confirm_linked.is_some();
        self.menu = None;
        self.copying = None;
        self.adding = None;
        self.confirm_linked = None;
        cx.notify();
        open
    }
}

/// An agent or bot a block can be copied to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CopyTarget {
    pub owner: StackOwner,
    pub name: String,
    /// A bot's face; agents have none.
    pub look: Option<crate::avatar::Look>,
}

impl CopyTarget {
    fn group(&self) -> &'static str {
        match self.owner {
            StackOwner::Agent(_) => "Agents",
            StackOwner::Bot(_) => "Bots",
        }
    }
}

/// Every agent, then every bot, each by name.
pub(crate) fn copy_targets(
    agents: Vec<kanto_contracts::configuration::StoredAgent>,
    bots: Vec<kanto_contracts::bots::Bot>,
) -> Vec<CopyTarget> {
    let mut agents: Vec<CopyTarget> = agents
        .into_iter()
        .map(|agent| CopyTarget {
            owner: StackOwner::Agent(agent.id),
            name: agent.name,
            look: None,
        })
        .collect();
    agents.sort_by_key(|target| target.name.to_lowercase());
    let mut bots: Vec<CopyTarget> = bots
        .into_iter()
        .map(|bot| CopyTarget {
            look: Some(crate::avatar::Look::of(&bot)),
            owner: StackOwner::Bot(bot.id),
            name: bot.name,
        })
        .collect();
    bots.sort_by_key(|target| target.name.to_lowercase());
    agents.extend(bots);
    agents
}

/// The block as another stack gets it: library blocks stay linked or copied, written words and
/// the page's own words arrive as a written block that says where they came from. Blocks every
/// agent and bot gets are not copied.
pub(crate) fn copied_block(
    block: &PromptBlock,
    title: &str,
    own: &str,
    from: &str,
    id: String,
) -> Option<PromptBlock> {
    let content = match &block.content {
        BlockContent::Inherited { .. } => return None,
        BlockContent::Linked { prompt_id } => BlockContent::Linked {
            prompt_id: prompt_id.clone(),
        },
        BlockContent::Copy {
            prompt_id, body, ..
        } => BlockContent::Copy {
            prompt_id: prompt_id.clone(),
            body: body.clone(),
            from: Some(from.to_owned()),
        },
        BlockContent::Text { name, body, .. } => BlockContent::Text {
            name: name.clone(),
            body: body.clone(),
            from: Some(from.to_owned()),
        },
        BlockContent::Own => BlockContent::Text {
            name: title.to_owned(),
            body: own.to_owned(),
            from: Some(from.to_owned()),
        },
    };
    Some(PromptBlock {
        id,
        part: block.part,
        on: true,
        content,
    })
}

/// One library prompt in "Add from library".
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PaletteItem {
    pub id: String,
    pub name: String,
    pub hint: String,
    /// Already linked or copied into this stack.
    pub added: bool,
}

/// Every library prompt by name, with the ones in this stack marked. A prompt every agent and bot
/// gets is not listed: the stack has it already.
pub(crate) fn library_items(prompts: &[LibraryPrompt], stack: &PromptStack) -> Vec<PaletteItem> {
    let mut items: Vec<PaletteItem> = prompts
        .iter()
        .filter(|prompt| prompt.everyone.is_empty())
        .map(|prompt| PaletteItem {
            id: prompt.id.clone(),
            name: prompt.name.clone(),
            hint: first_line(&prompt.body),
            added: stack.blocks.iter().any(|block| {
                matches!(&block.content,
                    BlockContent::Linked { prompt_id } | BlockContent::Copy { prompt_id, .. }
                        if *prompt_id == prompt.id)
            }),
        })
        .collect();
    items.sort_by_key(|item| item.name.to_lowercase());
    items
}

/// The first line of a body as plain words, markdown marks dropped.
pub(crate) fn first_line(body: &str) -> String {
    body.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | '`' | '#' | '>'))
        .collect::<String>()
        .trim()
        .to_owned()
}

fn block<'a>(stack: &'a PromptStack, id: &str) -> Option<&'a PromptBlock> {
    stack.blocks.iter().find(|block| block.id == id)
}

fn part_of(stack: &PromptStack, part: PromptKind) -> impl Iterator<Item = &PromptBlock> {
    stack.blocks.iter().filter(move |block| block.part == part)
}

/// The stack with `block` after the last block of its part. Blocks are kept system first.
pub(crate) fn appended(mut stack: PromptStack, block: PromptBlock) -> PromptStack {
    let at = stack
        .blocks
        .partition_point(|entry| entry.part <= block.part);
    stack.blocks.insert(at, block);
    stack
}

/// The stack with block `id` moved to `index` among the blocks of `part`, as the daemon moves it:
/// taken out first, then put at that place, or last when the part is shorter.
pub(crate) fn moved(
    mut stack: PromptStack,
    id: &str,
    part: PromptKind,
    index: usize,
) -> PromptStack {
    let Some(from) = stack.blocks.iter().position(|block| block.id == id) else {
        return stack;
    };
    let mut block = stack.blocks.remove(from);
    block.part = part;
    let start = stack.blocks.partition_point(|entry| entry.part < part);
    let end = stack.blocks.partition_point(|entry| entry.part <= part);
    stack.blocks.insert(start + index.min(end - start), block);
    stack
}

/// The stack with the words typed into written blocks and copies.
pub(crate) fn with_typed(
    mut stack: PromptStack,
    typed: impl Fn(&str) -> Option<(String, String)>,
) -> PromptStack {
    for block in &mut stack.blocks {
        let Some((typed_name, typed_body)) = typed(&block.id) else {
            continue;
        };
        match &mut block.content {
            BlockContent::Text { name, body, .. } => {
                let typed_name = typed_name.trim();
                *name = if typed_name.is_empty() {
                    "Untitled".into()
                } else {
                    typed_name.to_owned()
                };
                *body = typed_body;
            }
            BlockContent::Copy { body, .. } => *body = typed_body,
            _ => {}
        }
    }
    stack
}

/// "turn" or "N turns", after "Sent every".
pub(crate) fn remind_label(every: u16) -> String {
    if every <= 1 {
        "turn".into()
    } else {
        format!("{every} turns")
    }
}

/// A block's title and the line under it.
pub(crate) fn block_view(
    block: &PromptBlock,
    library: &[LibraryPrompt],
    name: &str,
    own: &str,
) -> (String, String) {
    let prompt = |id: &str| library.iter().find(|prompt| prompt.id == id);
    let removed = || "Removed prompt".to_owned();
    let with = |body: &str, from: String| {
        [first_line(body), from]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    };
    match &block.content {
        BlockContent::Own => {
            let line = first_line(own);
            (
                name.to_owned(),
                if line.is_empty() {
                    "Not written yet".to_owned()
                } else {
                    line
                },
            )
        }
        BlockContent::Text {
            name: title,
            body,
            from,
        } => {
            let meta = with(
                body,
                from.as_ref()
                    .map(|from| format!("copied from {from}"))
                    .unwrap_or_default(),
            );
            (
                if title.trim().is_empty() {
                    "Untitled".into()
                } else {
                    title.clone()
                },
                if meta.is_empty() {
                    "Written here".into()
                } else {
                    meta
                },
            )
        }
        BlockContent::Linked { prompt_id } => match prompt(prompt_id) {
            Some(prompt) => (prompt.name.clone(), first_line(&prompt.body)),
            None => (removed(), String::new()),
        },
        BlockContent::Copy {
            prompt_id,
            body,
            from,
        } => {
            let edited = prompt(prompt_id).is_some_and(|prompt| prompt.body != *body);
            let from = match from {
                Some(from) => format!("copy from {from}"),
                None if edited => format!("edited for {name}"),
                None => String::new(),
            };
            (
                prompt(prompt_id).map_or_else(removed, |prompt| prompt.name.clone()),
                with(body, from),
            )
        }
        BlockContent::Inherited { prompt_id, .. } => match prompt(prompt_id) {
            Some(prompt) => {
                let line = first_line(&prompt.body);
                (
                    prompt.name.clone(),
                    if line.is_empty() {
                        "Nothing written yet".into()
                    } else {
                        line
                    },
                )
            }
            None => (removed(), String::new()),
        },
    }
}

/// Words with their `{{fill-ins}}` marked, as the read-only blocks and the full prompt show them.
fn marked_text(body: &str, theme: Theme) -> StyledText {
    let mut highlights = Vec::new();
    let mut from = 0;
    while let Some(start) = body[from..].find("{{").map(|at| from + at) {
        let Some(end) = body[start + 2..].find("}}").map(|at| start + 4 + at) else {
            break;
        };
        highlights.push((
            start..end,
            HighlightStyle {
                background_color: Some(theme.accent.opacity(0.18)),
                ..Default::default()
            },
        ));
        from = end;
    }
    StyledText::new(SharedString::from(body.to_owned())).with_highlights(highlights)
}

/// A minus or plus beside the turns, dimmed at the end of the range.
fn step(id: &'static str, icon: &'static str, enabled: bool, theme: Theme) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover))
        })
        .when(!enabled, |button| button.opacity(0.4))
        .child(crate::icons::icon(icon, px(15.), theme.secondary))
}

/// "Linked" or "Copy" beside a library block's title.
fn chip(linked: bool, theme: Theme) -> Div {
    div()
        .flex_none()
        .h(px(20.))
        .px(px(7.))
        .flex()
        .items_center()
        .rounded(px(5.))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .when(linked, |chip| {
            chip.bg(theme.accent.opacity(0.16)).text_color(theme.accent)
        })
        .when(!linked, |chip| {
            chip.bg(theme.raised).text_color(theme.secondary)
        })
        .child(if linked { "Linked" } else { "Copy" })
}

pub(super) fn menu_label(text: &'static str, theme: Theme) -> Div {
    div()
        .px(px(8.))
        .pt(px(6.))
        .pb(px(4.))
        .text_size(px(TEXT_SMALL))
        .text_color(theme.muted)
        .child(text)
}

pub(super) fn menu_line(theme: Theme) -> Div {
    div().my(px(4.)).h(px(1.)).bg(theme.line)
}

pub(super) fn menu_action(
    key: String,
    icon: &'static str,
    text: impl Into<SharedString>,
    danger: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let color = if danger { theme.danger } else { theme.text };
    crate::dropdown::row(SharedString::from(key), theme)
        .foreground(color, color, color)
        .child(crate::icons::icon(icon, px(14.), color))
        .child(crate::dropdown::label(text, None, theme))
}

/// The memory.md block's name while it is sent. A bot's switches as set on its page decide, so
/// the block follows them before a save; an agent's block is the daemon's.
pub(crate) fn memory_file_name(
    owner: &StackOwner,
    layers: Option<MemoryLayers>,
    daemon: Option<&MemoryFileBlock>,
) -> Option<String> {
    match (owner, layers) {
        (StackOwner::Bot(_), Some(layers)) => layers
            .file
            .then(|| daemon.map_or_else(|| "memory.md".to_owned(), |block| block.name.clone())),
        _ => daemon.map(|block| block.name.clone()),
    }
}

/// A new bot's stack as the draft preview takes it: its own words while their block is on, and
/// the reminder words it adds. The server adds the prompts every agent and bot gets.
pub(crate) fn draft_prompt(
    stack: &PromptStack,
    own: &str,
    library: &[LibraryPrompt],
    memory: MemoryLayers,
) -> DraftBotPrompt {
    let own_on = stack
        .blocks
        .iter()
        .any(|block| block.on && matches!(block.content, BlockContent::Own));
    let reminder = part_of(stack, PromptKind::Reminder)
        .filter(|block| block.on)
        .filter_map(|block| match &block.content {
            BlockContent::Text { body, .. } | BlockContent::Copy { body, .. } => {
                Some(body.as_str())
            }
            BlockContent::Linked { prompt_id } => library
                .iter()
                .find(|prompt| prompt.id == *prompt_id)
                .map(|prompt| prompt.body.as_str()),
            BlockContent::Own | BlockContent::Inherited { .. } => None,
        })
        .map(str::trim)
        .filter(|body| !body.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    DraftBotPrompt {
        agent_id: None,
        instructions: if own_on {
            own.to_owned()
        } else {
            String::new()
        },
        reminder,
        remind_every: stack.remind_every,
        memory,
    }
}

/// The memory.md files a stack sends: the global one, then a saved bot's own.
pub(crate) fn memory_scopes(owner: &StackOwner) -> Vec<String> {
    let mut scopes = vec!["you".to_owned()];
    if let StackOwner::Bot(id) = owner {
        if !id.is_empty() {
            scopes.push(format!("bot:{id}"));
        }
    }
    scopes
}

/// The files' words in order, the empty ones left out.
pub(crate) fn joined(parts: &[String]) -> String {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The memory.md block's line: what is sent and when, as the mock words it.
pub(crate) fn memory_meta(local: Option<&str>, brief: bool) -> String {
    let local = local.map_or(String::new(), |name| format!(", then {name}'s"));
    let brief = if brief {
        ", plus a memory brief with each message"
    } else {
        ""
    };
    format!("Global{local}, sent every session{brief}")
}

pub(super) fn text_link(key: String, text: &'static str, theme: Theme) -> Stateful<Div> {
    div()
        .id(SharedString::from(key))
        .flex_none()
        .text_size(px(12.5))
        .text_color(theme.accent)
        .cursor_pointer()
        .hover(|style| style.underline())
        .child(text)
}

/// The line under an open block: what editing it does, and where to edit it.
pub(super) fn block_foot(text: String, link: Option<Stateful<Div>>, theme: Theme) -> Div {
    div()
        .mt(px(6.))
        .mx(px(2.))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .text_size(px(TEXT_SMALL))
        .text_color(theme.muted)
        .child(text)
        .children(link)
}

/// Library words shown here but edited in the library.
pub(super) fn read_only(body: &str, theme: Theme) -> Div {
    div()
        .px(px(12.))
        .py(px(8.))
        .border_1()
        .border_color(theme.line)
        .rounded(px(9.))
        .text_size(px(TEXT_BASE))
        .line_height(px(20.))
        .text_color(theme.secondary)
        .child(marked_text(body, theme))
}

/// A key and what it does, under the palette.
fn key_hint(key: &'static str, does: &'static str, theme: Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .px(px(5.))
                .h(px(18.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(theme.raised)
                .font_family(MONO)
                .text_size(px(11.))
                .text_color(theme.secondary)
                .child(key),
        )
        .child(does)
}

/// Words edited in place.
fn words(input: Entity<TextInput>, theme: Theme) -> Div {
    div()
        .min_h(px(44.))
        .pt(px(2.))
        .pb(px(10.))
        .text_size(px(TEXT_BASE))
        .line_height(px(20.))
        .text_color(theme.text)
        .child(input)
}

impl PromptStackEditor {
    fn stepper(&self, every: u16, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let fewer = step(
            "stack-fewer-turns",
            crate::icons::KIT_MINUS,
            every > 1,
            theme,
        )
        .when(every > 1, |button| {
            button.on_click(cx.listener(move |stack, _: &ClickEvent, _, cx| {
                stack.set_remind_every(every - 1, cx)
            }))
        });
        let more = step(
            "stack-more-turns",
            crate::icons::KIT_PLUS,
            every < MOST_TURNS,
            theme,
        )
        .when(every < MOST_TURNS, |button| {
            button.on_click(cx.listener(move |stack, _: &ClickEvent, _, cx| {
                stack.set_remind_every(every + 1, cx)
            }))
        });
        div()
            .id("stack-turns")
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .h(px(30.))
            .rounded(px(8.))
            .bg(theme.raised)
            .child(fewer)
            .child(
                div()
                    .min_w(px(56.))
                    .flex()
                    .justify_center()
                    .text_size(px(TEXT_BASE))
                    .text_color(theme.text)
                    .child(remind_label(every)),
            )
            .child(more)
    }

    fn part_head(&self, part: PromptKind, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let every = self.current().map_or(1, |stack| stack.remind_every.max(1));
        let reminder = part == PromptKind::Reminder;
        let shown = !reminder || self.reminder_shown();
        let (title, meaning) = match part {
            PromptKind::System => ("System prompt", "Sent once, at the start"),
            PromptKind::Reminder => ("Reminder prompt", "Sent every"),
        };
        div()
            .id(("stack-head", part as usize))
            .when(reminder, |head| head.pt(px(16.)))
            .when(shown, |head| head.mb(px(6.)))
            .min_h(px(30.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.5))
            .text_color(theme.muted)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.secondary)
                    .child(title),
            )
            .when(shown, |head| head.child(meaning))
            .when(reminder && shown, |head| {
                head.child(self.stepper(every, theme, cx))
            })
            // The reminder's switch ends its title row.
            .when(reminder, |head| {
                head.child(div().flex_1()).child(
                    switch("stack-reminder-on", shown, theme).on_click(cx.listener(
                        move |stack, _: &ClickEvent, _, cx| stack.set_reminder(!shown, cx),
                    )),
                )
            })
            .on_drop(cx.listener(move |stack, dragged: &DraggedBlock, _, cx| {
                stack.reorder(&dragged.id, part, 0, cx)
            }))
            .into_any_element()
    }

    /// A block's menu: Send as, Linked or Copy, then its actions.
    /// "Copy to…" in a block's menu.
    fn copy_action(&self, id: &str, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let id = id.to_owned();
        menu_action(
            format!("stack-copy-{id}"),
            crate::icons::KIT_COPY,
            "Copy to…",
            false,
            theme,
        )
        .on_click(cx.listener(move |stack, _: &ClickEvent, window, cx| {
            stack.open_copy(id.clone(), window, cx)
        }))
    }

    fn block_menu(
        &self,
        block: &PromptBlock,
        title: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = block.id.clone();
        let mut menu = crate::dropdown::surface(theme).w(px(240.)).child(
            div()
                .px(px(8.))
                .pt(px(4.))
                .truncate()
                .text_size(px(TEXT_BASE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title.to_owned()),
        );
        let mut send = segments(theme).mx(px(8.));
        for (part, label) in [
            (PromptKind::System, "System prompt"),
            (PromptKind::Reminder, "Reminder"),
        ] {
            let id = id.clone();
            let key = format!("stack-send-{}-{id}", part as usize);
            send = send.child(
                segment(SharedString::from(key), label, block.part == part, theme)
                    .flex_1()
                    .on_click(cx.listener(move |stack, _: &ClickEvent, _, cx| {
                        stack.send_as(&id, part, cx)
                    })),
            );
        }
        menu = menu.child(menu_label("Send as", theme)).child(send);
        let library = match &block.content {
            BlockContent::Linked { prompt_id } => Some((prompt_id.clone(), false)),
            BlockContent::Copy { prompt_id, .. } => Some((prompt_id.clone(), true)),
            _ => None,
        };
        if let Some((_, copy)) = &library {
            let mut how = segments(theme).mx(px(8.));
            for (as_copy, label) in [(false, "Linked"), (true, "Copy")] {
                let id = id.clone();
                let key = format!("stack-how-{}-{id}", as_copy as usize);
                how = how.child(
                    segment(SharedString::from(key), label, *copy == as_copy, theme)
                        .flex_1()
                        .on_click(cx.listener(move |stack, _: &ClickEvent, _, cx| {
                            stack.set_copy(&id, as_copy, false, cx)
                        })),
                );
            }
            menu = menu.child(menu_label("From the library", theme)).child(how);
        }
        menu = menu.child(menu_line(theme));
        match (&block.content, library) {
            (BlockContent::Inherited { prompt_id, .. }, _) => {
                let prompt_id = prompt_id.clone();
                let key = format!("stack-edit-{id}");
                menu = menu.child(
                    menu_action(
                        key,
                        crate::icons::KIT_EXTERNAL,
                        "Edit in library",
                        false,
                        theme,
                    )
                    .on_click(cx.listener(
                        move |stack, _: &ClickEvent, _, cx| {
                            stack.open_in_library(prompt_id.clone(), cx)
                        },
                    )),
                );
            }
            (_, Some((prompt_id, copy))) => {
                let text = if copy {
                    "Open in library"
                } else {
                    "Edit in library"
                };
                let remove = format!("Remove from {}", self.name);
                menu = menu
                    .child(
                        menu_action(
                            format!("stack-edit-{id}"),
                            crate::icons::LU_PENCIL,
                            text,
                            false,
                            theme,
                        )
                        .on_click(cx.listener(
                            move |stack, _: &ClickEvent, _, cx| {
                                stack.open_in_library(prompt_id.clone(), cx)
                            },
                        )),
                    )
                    .child(self.copy_action(&id, theme, cx))
                    .child(menu_line(theme))
                    .child(
                        menu_action(
                            format!("stack-remove-{id}"),
                            crate::icons::KIT_TRASH,
                            remove,
                            true,
                            theme,
                        )
                        .on_click(cx.listener({
                            let id = id.clone();
                            move |stack, _: &ClickEvent, _, cx| stack.remove(&id, cx)
                        })),
                    );
            }
            (content, None) => {
                let written = matches!(content, BlockContent::Text { .. });
                menu = menu.child(
                    menu_action(
                        format!("stack-library-{id}"),
                        crate::icons::KIT_PROMPT,
                        "Save to library",
                        false,
                        theme,
                    )
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |stack, _: &ClickEvent, _, cx| stack.save_to_library(&id, cx)
                    })),
                );
                menu = menu.child(self.copy_action(&id, theme, cx));
                if written {
                    menu = menu.child(menu_line(theme)).child(
                        menu_action(
                            format!("stack-delete-{id}"),
                            crate::icons::KIT_TRASH,
                            "Delete block",
                            true,
                            theme,
                        )
                        .on_click(cx.listener({
                            let id = id.clone();
                            move |stack, _: &ClickEvent, _, cx| stack.remove(&id, cx)
                        })),
                    );
                }
            }
        }
        menu.into_any_element()
    }

    /// An open block's words: edited in place, or read here and edited in the library.
    fn block_body(&self, block: &PromptBlock, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = block.id.clone();
        let edit_in_library = |prompt_id: &String, cx: &mut Context<Self>| {
            let prompt_id = prompt_id.clone();
            text_link(format!("stack-open-library-{id}"), "Edit in library", theme).on_click(
                cx.listener(move |stack, _: &ClickEvent, _, cx| {
                    stack.open_in_library(prompt_id.clone(), cx)
                }),
            )
        };
        let body: AnyElement = match &block.content {
            BlockContent::Own => words(self.own.clone(), theme).into_any_element(),
            BlockContent::Text { .. } => match self.inputs.get(&block.id) {
                Some(inputs) => div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mb(px(6.))
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::MEDIUM)
                            .child(inputs.name.clone()),
                    )
                    .child(words(inputs.body.clone(), theme))
                    .into_any_element(),
                None => div().into_any_element(),
            },
            BlockContent::Copy {
                prompt_id, body, ..
            } => {
                let edited = self
                    .prompt(prompt_id)
                    .is_some_and(|prompt| prompt.body != *body);
                let text = if edited {
                    format!(
                        "Edited for {}. The library version stays as it is.",
                        self.name
                    )
                } else {
                    format!("A copy for {}. Edits stay here.", self.name)
                };
                let back = self.prompt(prompt_id).is_some().then(|| {
                    let id = id.clone();
                    text_link(
                        format!("stack-use-library-{id}"),
                        "Use the library version",
                        theme,
                    )
                    .on_click(cx.listener(
                        move |stack, _: &ClickEvent, _, cx| stack.set_copy(&id, false, false, cx),
                    ))
                });
                div()
                    .children(
                        self.inputs
                            .get(&block.id)
                            .map(|inputs| words(inputs.body.clone(), theme)),
                    )
                    .child(block_foot(text, back, theme))
                    .into_any_element()
            }
            BlockContent::Linked { prompt_id } => {
                let read = self
                    .prompt(prompt_id)
                    .map(|prompt| read_only(&prompt.body, theme));
                div()
                    .children(read)
                    .child(block_foot(
                        "Linked: edits in the library show up everywhere it's used.".into(),
                        Some(edit_in_library(prompt_id, cx)),
                        theme,
                    ))
                    .into_any_element()
            }
            BlockContent::Inherited { prompt_id, .. } => {
                let body = self
                    .prompt(prompt_id)
                    .map(|prompt| prompt.body.clone())
                    .unwrap_or_default();
                let read = if body.trim().is_empty() {
                    div()
                        .py(px(8.))
                        .text_size(px(TEXT_BASE))
                        .text_color(theme.muted)
                        .child("Nothing here yet.")
                } else {
                    read_only(&body, theme)
                };
                div()
                    .child(read)
                    .child(block_foot(
                        "Every agent and bot gets it.".into(),
                        Some(edit_in_library(prompt_id, cx)),
                        theme,
                    ))
                    .into_any_element()
            }
        };
        div()
            .pl(px(32.))
            .pr(px(12.))
            .pb(px(12.))
            .child(body)
            .into_any_element()
    }

    fn block_row(
        &self,
        block: &PromptBlock,
        index: usize,
        first: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let library = self
            .library
            .as_ref()
            .map_or(&[][..], |library| library.prompts.as_slice());
        let own = self.own.read(cx).text().to_owned();
        let (title, meta) = block_view(block, library, &self.name, &own);
        let open = self.opened.contains(&block.id);
        let id = block.id.clone();
        let part = block.part;
        let group = SharedString::from(format!("stack-block-{id}"));
        let fade = if block.on { 1. } else { 0.5 };
        let linked = match &block.content {
            BlockContent::Linked { .. } => Some(true),
            BlockContent::Copy { .. } => Some(false),
            _ => None,
        };
        let grip = div()
            .id(SharedString::from(format!("stack-grip-{id}")))
            .absolute()
            .left(px(8.))
            .top_0()
            .bottom_0()
            .w(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .opacity(0.)
            .group_hover(group.clone(), |style| style.opacity(1.))
            .cursor_grab()
            .child(crate::icons::icon(
                crate::icons::KIT_GRIP,
                px(12.),
                theme.muted,
            ))
            .on_drag(
                DraggedBlock {
                    id: id.clone(),
                    title: title.clone().into(),
                    theme,
                },
                |block, _, _, cx| cx.new(|_| block.clone()),
            );
        let toggle = {
            let id = id.clone();
            cx.listener(move |stack: &mut Self, _: &ClickEvent, _, cx| {
                if !stack.opened.remove(&id) {
                    stack.opened.insert(id.clone());
                }
                cx.notify();
            })
        };
        let menu_open = self.menu.as_deref() == Some(id.as_str());
        let more = {
            let id = id.clone();
            icon_button(
                SharedString::from(format!("stack-more-{id}")),
                crate::icons::MORE,
                "",
                theme,
            )
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(move |stack, _: &ClickEvent, _, cx| {
                stack.menu = if stack.menu.as_deref() == Some(id.as_str()) {
                    None
                } else {
                    Some(id.clone())
                };
                stack.copying = None;
                stack.adding = None;
                cx.notify();
            }))
        };
        let menu = menu_open.then(|| {
            if self.copying.as_deref() == Some(id.as_str()) {
                self.copy_view(&title, theme, cx)
            } else {
                self.block_menu(block, &title, theme, cx)
            }
        });
        let on = block.on;
        let line = div()
            .id(SharedString::from(format!("stack-row-{id}")))
            .group(group)
            .relative()
            .min_h(px(56.))
            .pl(px(32.))
            .pr(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .hover(move |style| style.bg(theme.hover))
            .child(grip)
            .child(
                div()
                    .id(SharedString::from(format!("stack-open-{id}")))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .opacity(fade)
                    .child(row_text(title.clone(), meta, theme))
                    .on_click(toggle),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .children(linked.map(|linked| div().opacity(fade).child(chip(linked, theme))))
                    .child({
                        let id = id.clone();
                        switch(SharedString::from(format!("stack-on-{id}")), on, theme).on_click(
                            cx.listener(move |stack, _: &ClickEvent, _, cx| {
                                stack.set_on(&id, !on, cx)
                            }),
                        )
                    })
                    .child(crate::dropdown::floating(
                        more,
                        menu,
                        crate::dropdown::Placement::Below { end: true },
                        px(4.),
                        cx.listener(|stack, _, _, cx| {
                            stack.menu = None;
                            stack.copying = None;
                            cx.notify();
                        }),
                    )),
            );
        div()
            .id(SharedString::from(format!("stack-block-{id}")))
            .flex()
            .flex_col()
            .min_w_0()
            .when(!first, |block| block.border_t_1().border_color(theme.line))
            .drag_over::<DraggedBlock>(move |style, _, _, _| {
                style.border_t_2().border_color(theme.accent)
            })
            .on_drop(cx.listener(move |stack, dragged: &DraggedBlock, _, cx| {
                stack.reorder(&dragged.id, part, index, cx)
            }))
            .child(line)
            .when(open, |row| row.child(self.block_body(block, theme, cx)))
            .into_any_element()
    }

    /// The memory.md block: sent after the system prompts while the memory folder is on. It is
    /// kept by the agent, so it opens read-only and its switch and menu lead to Settings › Memory.
    fn memory_row(
        &self,
        name: &str,
        first: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = "memory-file";
        let open = self.opened.contains(id);
        let local = match &self.owner {
            StackOwner::Bot(_) => Some(self.name.as_str()),
            StackOwner::Agent(_) => None,
        };
        let brief = self.memory.is_some_and(|layers| layers.agent);
        let meta = memory_meta(local, brief);
        let toggle = cx.listener(move |stack: &mut Self, _: &ClickEvent, _, cx| {
            if !stack.opened.remove(id) {
                stack.opened.insert(id.to_owned());
                stack.read_memory_text(cx);
            }
            cx.notify();
        });
        let menu_open = self.menu.as_deref() == Some(id);
        let more = icon_button("stack-more-memory-file", crate::icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(move |stack, _: &ClickEvent, _, cx| {
                stack.menu = (stack.menu.as_deref() != Some(id)).then(|| id.to_owned());
                stack.copying = None;
                stack.adding = None;
                cx.notify();
            }));
        let menu = menu_open.then(|| {
            crate::dropdown::surface(theme)
                .w(px(240.))
                .child(
                    menu_action(
                        "stack-open-memory-file".to_owned(),
                        crate::icons::KIT_FOLDER,
                        format!("Open {name}"),
                        false,
                        theme,
                    )
                    .on_click(cx.listener(|stack, _: &ClickEvent, _, cx| {
                        stack.menu = None;
                        cx.emit(OpenMemory);
                    })),
                )
                .into_any_element()
        });
        let line = div()
            .id("stack-row-memory-file")
            .relative()
            .min_h(px(56.))
            .pl(px(32.))
            .pr(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .hover(move |style| style.bg(theme.hover))
            .child(
                div()
                    .id("stack-open-memory-file")
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .child(row_text(name.to_owned(), meta, theme))
                    .on_click(toggle),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    // The folder is turned off on the Memory settings of the bot or of agents.
                    .child(
                        switch("stack-on-memory-file", true, theme)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(OpenMemory))),
                    )
                    .child(crate::dropdown::floating(
                        more,
                        menu,
                        crate::dropdown::Placement::Below { end: true },
                        px(4.),
                        cx.listener(|stack, _, _, cx| {
                            stack.menu = None;
                            cx.notify();
                        }),
                    )),
            );
        let text = self
            .memory_text
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(|text| read_only(text, theme));
        let body = open.then(|| {
            div()
                .pl(px(32.))
                .pr(px(12.))
                .pb(px(12.))
                .children(text)
                .child(block_foot(
                    "Kept by the agent in its memory folder.".to_owned(),
                    Some(
                        text_link("stack-memory-file-link".to_owned(), "Open", theme)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(OpenMemory))),
                    ),
                    theme,
                ))
        });
        div()
            .id("stack-block-memory-file")
            .flex()
            .flex_col()
            .min_w_0()
            .when(!first, |block| block.border_t_1().border_color(theme.line))
            .child(line)
            .children(body)
            .into_any_element()
    }

    fn add_row(
        &self,
        part: PromptKind,
        count: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let trigger = div()
            .id(("stack-add", part as usize))
            .w_full()
            .min_h(px(44.))
            .px(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .text_size(px(TEXT_BASE))
            .text_color(theme.secondary)
            .cursor_pointer()
            .hover(move |style| style.bg(theme.hover).text_color(theme.text))
            // The settings add row: the plus in the 16px icon slot, the label on the title column.
            .child(
                div()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::icons::icon(
                        crate::icons::KIT_PLUS,
                        px(15.),
                        theme.muted,
                    )),
            )
            .child("Add prompt")
            .on_click(cx.listener(move |stack, _: &ClickEvent, window, cx| {
                if stack.adding.is_some_and(|(open, _)| open == part) {
                    stack.adding = None;
                    cx.notify();
                } else {
                    stack.open_add(part, false, window, cx);
                }
            }));
        let menu = match self.adding {
            Some((open, false)) if open == part => Some(
                crate::dropdown::surface(theme)
                    .min_w(px(200.))
                    .child(
                        crate::dropdown::row(("stack-from-library", part as usize), theme)
                            .child(crate::dropdown::row_icon(crate::icons::KIT_BOOK, theme))
                            .child(crate::dropdown::label("From library…", None, theme))
                            .on_click(cx.listener(move |stack, _: &ClickEvent, window, cx| {
                                stack.open_add(part, true, window, cx)
                            })),
                    )
                    .child(
                        crate::dropdown::row(("stack-write-new", part as usize), theme)
                            .child(crate::dropdown::row_icon(crate::icons::LU_PENCIL, theme))
                            .child(crate::dropdown::label("Write new", None, theme))
                            .on_click(cx.listener(move |stack, _: &ClickEvent, window, cx| {
                                stack.write_new(part, window, cx)
                            })),
                    )
                    .into_any_element(),
            ),
            Some((open, true)) if open == part => Some(self.palette_view(part, theme, cx)),
            _ => None,
        };
        div()
            .id(("stack-adds", part as usize))
            .when(count > 0, |adds| adds.border_t_1().border_color(theme.line))
            .drag_over::<DraggedBlock>(move |style, _, _, _| {
                style.border_t_2().border_color(theme.accent)
            })
            .on_drop(cx.listener(move |stack, dragged: &DraggedBlock, _, cx| {
                stack.reorder(&dragged.id, part, count, cx)
            }))
            .child(crate::dropdown::floating(
                trigger,
                menu,
                crate::dropdown::Placement::Below { end: false },
                px(4.),
                cx.listener(|stack, _, _, cx| {
                    stack.adding = None;
                    cx.notify();
                }),
            ))
            .into_any_element()
    }

    /// "Copy to…": a search, the agents and then the bots by name, and what Enter does.
    fn copy_view(&self, title: &str, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let items = self.copy_items(cx);
        let mut list = div()
            .id("stack-copy-list")
            .max_h(px(280.))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        if items.is_empty() && self.targets.is_none() {
            list = list.child(crate::motion::loading("Loading", theme));
        } else if items.is_empty() {
            list = list.child(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .text_size(px(TEXT_BASE))
                    .text_color(theme.muted)
                    .child("Nothing matches"),
            );
        }
        let mut group = None;
        for (index, target) in items.into_iter().enumerate() {
            if group != Some(target.group()) {
                group = Some(target.group());
                list = list.child(
                    div()
                        .px(px(8.))
                        .pt(px(6.))
                        .pb(px(2.))
                        .text_size(px(TEXT_SMALL))
                        .text_color(theme.muted)
                        .child(target.group()),
                );
            }
            let face = target
                .look
                .clone()
                .map(|look| crate::avatar::avatar(("stack-copy-face", index), look, 22., theme));
            let name = target.name.clone();
            list = list.child(
                crate::dropdown::row(("stack-copy", index), theme)
                    .when(index == self.highlight, |row| row.bg(theme.hover))
                    .children(face)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_BASE))
                            .child(name),
                    )
                    .on_click(cx.listener(move |stack, _: &ClickEvent, _, cx| {
                        stack.copy_to(target.clone(), cx)
                    })),
            );
        }
        crate::dropdown::surface(theme)
            .w(px(400.))
            .debug_selector(|| "stack-copy".into())
            .child(
                div()
                    .px(px(8.))
                    .pt(px(4.))
                    .truncate()
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.muted)
                    .child(format!("Copy {title} to")),
            )
            .child(
                div()
                    .p(px(4.))
                    .child(input_box(self.copy_search.clone(), theme)),
            )
            .child(list)
            .child(
                div()
                    .mt(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_row()
                    .gap(px(14.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.muted)
                    .child(key_hint("↵", "Copy here", theme)),
            )
            .into_any_element()
    }

    /// "Add from library": a search, the prompts by name, and what Enter does.
    fn palette_view(&self, part: PromptKind, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let items = self.palette_items(cx);
        let mut pickable = 0;
        let mut list = div()
            .id("stack-palette-list")
            .max_h(px(280.))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        if items.is_empty() {
            list = list.child(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .text_size(px(TEXT_BASE))
                    .text_color(theme.muted)
                    .child("Nothing matches"),
            );
        }
        for (index, item) in items.into_iter().enumerate() {
            let highlighted = !item.added && pickable == self.highlight;
            if !item.added {
                pickable += 1;
            }
            let id = item.id.clone();
            let mut entry = crate::dropdown::row(("stack-palette", index), theme)
                .when(highlighted, |row| row.bg(theme.hover))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().text_size(px(TEXT_BASE)).child(item.name))
                        .when(!item.hint.is_empty(), |text| {
                            text.child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(theme.muted)
                                    .child(item.hint),
                            )
                        }),
                );
            if item.added {
                entry = entry.opacity(0.6).cursor_default().child(
                    div()
                        .flex_none()
                        .text_size(px(TEXT_SMALL))
                        .text_color(theme.muted)
                        .child("Added"),
                );
            } else {
                entry = entry.on_click(cx.listener(move |stack, event: &ClickEvent, _, cx| {
                    let copy = event.modifiers().alt;
                    stack.add_from_library(&id, copy, part, cx)
                }));
            }
            list = list.child(entry);
        }
        crate::dropdown::surface(theme)
            .w(px(400.))
            .capture_key_down(cx.listener(move |stack, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" && event.keystroke.modifiers.alt {
                    stack.palette_key(&InputEvent::Submit, true, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .p(px(4.))
                    .child(input_box(self.palette.clone(), theme)),
            )
            .child(
                div()
                    .px(px(8.))
                    .pt(px(6.))
                    .pb(px(2.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.muted)
                    .child("Prompts"),
            )
            .child(list)
            .child(
                div()
                    .mt(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_row()
                    .gap(px(14.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.muted)
                    .child(key_hint("↵", "Add linked", theme))
                    .child(key_hint("⌥↵", "Add as copy", theme)),
            )
            .into_any_element()
    }

    /// The full prompt page, drawn by the agent or bot page while it is open.
    pub(super) fn preview_page(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(preview) = &self.preview else {
            return div().into_any_element();
        };
        let mut tabs = segments(theme);
        for (part, label) in [
            (PromptKind::System, "System prompt"),
            (PromptKind::Reminder, "Reminder prompt"),
        ] {
            tabs = tabs.child(
                segment(
                    ("preview-tab", part as usize),
                    label,
                    preview.tab == part,
                    theme,
                )
                .on_click(cx.listener(move |stack, _: &ClickEvent, _, cx| {
                    if let Some(preview) = &mut stack.preview {
                        preview.tab = part;
                    }
                    cx.notify();
                })),
            );
        }
        let text = preview
            .assembled
            .as_ref()
            .map(|assembled| match preview.tab {
                PromptKind::System => assembled.system.clone(),
                PromptKind::Reminder => assembled.reminder.clone(),
            });
        let doc: AnyElement = match text {
            None if preview.failed => {
                alert("Couldn't load the full prompt.".into(), theme).into_any_element()
            }
            None => div().into_any_element(),
            Some(text) if text.trim().is_empty() => note(
                match preview.tab {
                    PromptKind::System => "Nothing is sent at the start.",
                    PromptKind::Reminder => "No reminders.",
                },
                theme,
            )
            .text_size(px(TEXT_BASE))
            .into_any_element(),
            Some(text) => div()
                .text_size(px(TEXT_BASE))
                .line_height(px(13. * 1.6))
                .text_color(theme.text)
                .child(marked_text(&text, theme))
                .into_any_element(),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Full prompt"),
            )
            .child(div().flex().child(tabs))
            .child(card(theme).p(px(16.)).child(doc));
        super::detail::view(body, None, theme).into_any_element()
    }
}

impl Render for PromptStackEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let Some(stack) = self.current().cloned() else {
            let failed = self.failed.then(|| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(alert("Couldn't load the instructions.".into(), theme))
                    .child(
                        ghost_button("stack-retry", "Try again", theme)
                            .on_click(cx.listener(|stack, _: &ClickEvent, _, cx| stack.load(cx))),
                    )
            });
            return titled("Instructions", None::<Div>, div().children(failed)).into_any_element();
        };
        let memory_file = self.memory_file();
        let count_on = stack.blocks.iter().filter(|block| block.on).count()
            + usize::from(memory_file.is_some());
        let see = icon_button(
            "stack-see-full",
            crate::icons::KIT_EYE,
            "See full prompt",
            theme,
        )
        .border_color(gpui::transparent_black())
        .text_color(theme.secondary)
        .on_click(cx.listener(|stack, _: &ClickEvent, _, cx| stack.open_preview(cx)));
        let mut lines = div().flex().flex_col().min_w_0();
        for part in [PromptKind::System, PromptKind::Reminder] {
            lines = lines.child(self.part_head(part, theme, cx));
            if part == PromptKind::Reminder && !self.reminder_shown() {
                continue;
            }
            let blocks: Vec<PromptBlock> = part_of(&stack, part).cloned().collect();
            let count = blocks.len();
            // Columns all the way down, so each row is exactly the card's width and its
            // switch and menu stay inside the card's clip.
            let mut part_card = div()
                .flex()
                .flex_col()
                .min_w_0()
                .border_1()
                .border_color(theme.line)
                .rounded(px(12.))
                .bg(theme.panel)
                .overflow_hidden();
            for (index, block) in blocks.iter().enumerate() {
                part_card = part_card.child(self.block_row(block, index, index == 0, theme, cx));
            }
            if let Some(name) = memory_file.as_ref().filter(|_| part == PromptKind::System) {
                part_card = part_card.child(self.memory_row(name, count == 0, theme, cx));
            }
            lines = lines.child(part_card.child(self.add_row(part, count, theme, cx)));
        }
        // The mock's head: "Instructions" with its count beside it, See full prompt on the right.
        let head = div()
            .min_h(px(20.))
            .mb(px(8.))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(super::layout::section_title("Instructions", theme))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.muted)
                            .child(format!("{count_on} on")),
                    ),
            )
            .child(see);
        let mut section = div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(head)
            .child(lines)
            .into_any_element();
        if let Some(id) = self.confirm_linked.clone() {
            let buttons = footer()
                .child(
                    ghost_button("stack-keep-copy", "Cancel", theme).on_click(cx.listener(
                        |stack, _: &ClickEvent, _, cx| {
                            stack.confirm_linked = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    primary_button("stack-use-library", "Use library version", theme).on_click(
                        cx.listener(move |stack, _: &ClickEvent, _, cx| {
                            stack.set_copy(&id, false, true, cx)
                        }),
                    ),
                );
            section = div()
                .child(section)
                .child(modal::render(
                    "Use the library version?",
                    note("The edits made here go.", theme).text_size(px(TEXT_BASE)),
                    buttons,
                    theme,
                    window,
                    cx,
                    |stack, cx| {
                        stack.confirm_linked = None;
                        cx.notify();
                    },
                ))
                .into_any_element();
        }
        section
    }
}
