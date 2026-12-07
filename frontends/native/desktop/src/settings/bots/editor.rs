//! The identity draft owns its opened revision and every field not rendered yet.
use super::super::context_memory::known::{memories, Known};
use super::super::prompt_stack::{OpenPrompt, PromptStackEditor};
use super::*;
use crate::avatar::editor as avatar_editor;
use crate::composer::{
    input::{InputEvent, TextInput},
    ModelChoice,
};
use crate::settings::layout::{alert, compact_row};
use crate::single_line::SingleLine;
use gpui::{App, Div, FocusHandle, Focusable, FontWeight, Subscription};
use kanto_client::conversations::ConversationConnection;
use kanto_contracts::bots::{BotBelongings, BotProjectDeletion, BotStartedChat, NewBot, UpdateBot};
use kanto_contracts::configuration::default_main_agent_id;
use kanto_contracts::memory::MemoryLayers;
use kanto_frontend_shared::presentation::relative_time::{parse_timestamp, relative_time};
use std::collections::HashMap;

use super::super::pick::PickDialog;
use super::super::secrets::NewSecretDialog;

#[path = "conflicts.rs"]
mod conflicts;

#[path = "engine.rs"]
mod engine;
pub(super) use engine::engine_label;

#[path = "grants.rs"]
mod grants;

#[path = "schedules.rs"]
mod schedules;
pub(in crate::settings) use schedules::of_bot;

pub(super) enum OpenBot {
    New,
    Edit(String),
}

/// A saved bot's typing waits this long before it is saved.
const TYPING_PAUSE: Duration = Duration::from_millis(600);
/// How long "Saved" shows.
const SAVED_FOR: Duration = Duration::from_millis(1600);
/// What it is, what it can use, the services it talks through and where and when it runs.
const TABS: [&str; 4] = ["Overview", "Access", "Integrations", "Runs"];

pub(super) struct Editor {
    original: Option<(String, i64)>,
    baseline: NewBot,
    pub(super) draft: NewBot,
    pub(super) model_menu: Option<&'static str>,
    /// Add project or Add secret, open over the page.
    picking: Option<(grants::Picking, Entity<PickDialog>, Subscription)>,
    /// New secret, for one only this bot can use.
    new_secret: Option<(Entity<NewSecretDialog>, Subscription)>,
    /// Its own secret that Delete is asking about.
    deleting: Option<kanto_contracts::secrets::SecretView>,
    /// The secrets only it can use.
    own_secrets: Vec<kanto_contracts::secrets::SecretView>,
    _own_secrets: Option<gpui::Task<()>>,
    look: avatar::Look,
    picture_busy: bool,
    picture_error: bool,
    name: Entity<TextInput>,
    instructions: Entity<TextInput>,
    /// A saved bot's prompt stack; a new bot writes plain instructions until it is saved.
    stack: Option<Entity<PromptStackEditor>>,
    /// With an agent picked, Instructions are that agent's stack and edits go to the agent.
    agent_stack: Option<AgentStack>,
    _changes: Vec<Subscription>,
    focus: FocusHandle,
    confirming: bool,
    confirming_discard: bool,
    save_error: Option<ClientError>,
    conflicts: Option<conflicts::Review>,
    tab: &'static str,
    menu: bool,
    picture_menu: bool,
    tagging: bool,
    tag: Entity<TextInput>,
    /// A saved bot's change waiting for its pause.
    pause: Option<gpui::Task<()>>,
    /// A saved bot's change on its way.
    saving: bool,
    /// The draft that last failed to save: it is not sent again until it changes.
    failed: Option<NewBot>,
    saved: Option<gpui::Task<()>>,
    /// What goes with the bot, read when Delete is chosen.
    belongings: Option<BotBelongings>,
    /// The chats this bot started, newest first, read when its page opens.
    chats: Vec<BotStartedChat>,
    /// The names of the projects it made, which Delete asks about.
    made: Vec<String>,
    /// The folders of the projects it made: always Live for it, and not removable.
    made_projects: Vec<String>,
    /// The saved hooks scoped to this bot, enabled or not; 0 hides the Hooks row.
    hooks: u64,
    project_titles: HashMap<i64, String>,
    _places: Option<gpui::Task<()>>,
    /// Its schedules on the Runs tab, read when its page opens.
    schedules: Vec<kanto_contracts::schedules::ScheduleView>,
    _schedules: Option<gpui::Task<()>>,
    /// What the memory agent knows for a saved bot, its count on the Memory card.
    knows: Option<Entity<Known>>,
    /// "What it knows", open over the page.
    knowing: bool,
    /// Add schedule's dialog, open over the page.
    schedule_dialog: Option<(
        Entity<crate::settings::schedules::editor::ScheduleEditor>,
        Subscription,
    )>,
}

/// The picked agent's prompt stack, with its own words the page saves to the agent.
pub(super) struct AgentStack {
    id: String,
    own: Entity<TextInput>,
    stack: Entity<PromptStackEditor>,
    /// Typing in its own block, waiting for its pause.
    pause: Option<gpui::Task<()>>,
    _changes: [Subscription; 3],
}

impl Editor {
    pub(super) fn request(&self, cx: &App) -> NewBot {
        NewBot {
            name: self.name.read(cx).text().to_owned(),
            instructions: self.instructions.read(cx).text().to_owned(),
            tag: tag_value(self.tag.read(cx).text()),
            ..self.draft.clone()
        }
    }

    /// Only typing differs from what is saved, so the save waits for a pause.
    fn typing_only(&self, cx: &App) -> bool {
        let draft = self.request(cx);
        NewBot {
            name: self.baseline.name.clone(),
            instructions: self.baseline.instructions.clone(),
            tag: self.baseline.tag.clone(),
            ..draft
        } == self.baseline
    }

    pub(super) fn can_save(&self, busy: bool, cx: &App) -> bool {
        let draft = self.request(cx);
        !busy
            && !self.saving
            && self.save_error != Some(ClientError::Conflict)
            && self.conflicts.is_none()
            && !self.picture_busy
            && !draft.name.trim().is_empty()
            && draft != self.baseline
    }

    pub(super) fn update_request(&self, cx: &App) -> Option<UpdateBot> {
        let (id, revision) = self.original.as_ref()?;
        Some(UpdateBot {
            id: id.clone(),
            expected_revision: *revision,
            draft: self.request(cx),
        })
    }
}

/// A saved bot as a draft, to save again with a change.
pub(in crate::settings) fn from_bot(bot: &Bot) -> NewBot {
    NewBot {
        id: None,
        name: bot.name.clone(),
        icon: bot.icon.clone(),
        avatar_seed: bot.avatar_seed.clone(),
        instructions: bot.instructions.clone(),
        agent_id: bot.agent_id.clone(),
        model_selection: bot.model_selection.clone(),
        provider: bot.provider.clone(),
        model: bot.model.clone(),
        thinking_variant: bot.thinking_variant.clone(),
        engine: bot.engine.clone(),
        ask_first: bot.ask_first.clone(),
        tag: bot.tag.clone(),
        browser: bot.browser,
        projects: bot.projects.clone(),
        secrets: bot.secrets.clone(),
        memory: Some(bot.memory),
    }
}

/// A new bot starts with no agent, on the machine's default model and effort, when the ready
/// catalog offers exactly that route.
fn new_draft(configuration: Option<&Configuration>, models: &[ModelChoice]) -> NewBot {
    use std::hash::{BuildHasher, Hasher};
    let mut draft = NewBot {
        avatar_seed: kanto_frontend_shared::presentation::bot_face::new_seed("", || {
            std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish()
        }),
        engine: engine::default_engine(),
        memory: Some(MemoryLayers::bot_default()),
        ..Default::default()
    };
    let Some(configuration) = configuration else {
        return draft;
    };
    let effort = |variant: &kanto_contracts::providers::ThinkingVariant| {
        if *variant == kanto_contracts::providers::ThinkingVariant::Default {
            String::new()
        } else {
            variant.label().to_owned()
        }
    };
    if let Some(selected) = configuration
        .default_runtime
        .as_ref()
        .filter(|selected| selected.model_selection.is_some() || !selected.model_id.is_empty())
    {
        draft.provider = selected.provider_id.clone();
        draft.model = selected.model_id.clone();
        draft.model_selection = selected.model_selection.clone();
        draft.thinking_variant = effort(&selected.thinking_variant);
    } else if let Some(agent) = default_main_agent_id(
        configuration
            .agents
            .iter()
            .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
    )
    .and_then(|id| configuration.agents.iter().find(|agent| agent.id == id))
    {
        draft.provider = agent.provider.clone();
        draft.model = agent.model.clone();
        draft.model_selection = agent.model_selection.clone();
        draft.thinking_variant = agent.default_thinking_variant.clone();
    }
    // A saved pin is not proof of a current account. Only seed the draft with
    // an exact route offered by the ready catalog, without guessing an account.
    let mut choices = models.iter().filter(|choice| {
        !choice.stale
            && match draft.model_selection.as_ref() {
                Some(selection) => choice.selection.as_ref() == Some(selection),
                None => choice.matches_runtime(&draft.provider, &draft.model, None),
            }
    });
    let ready = choices.next().filter(|_| choices.next().is_none());
    if let Some(choice) = ready.filter(|choice| choice.selection.is_some()) {
        if matches!(
            choice.selection,
            Some(kanto_contracts::providers::pools::ModelSelection::Direct { .. })
        ) {
            draft.provider = choice.provider().to_owned();
            draft.model = choice.id.clone();
        } else {
            draft.provider.clear();
            draft.model.clear();
        }
        draft.model_selection = choice.selection.clone();
    } else {
        draft.provider.clear();
        draft.model.clear();
        draft.model_selection = None;
        draft.thinking_variant.clear();
    }
    draft
}

impl BotsPage {
    pub(super) fn seed_new(&mut self) {
        if let Some(editor) = &mut self.editor {
            let unseeded =
                editor.baseline.model_selection.is_none() && editor.baseline.model.is_empty();
            if editor.original.is_none() && unseeded {
                let seed = new_draft(self.configuration.as_ref(), &self.models);
                macro_rules! seed_if_unchanged {
                    ($($field:ident),+ $(,)?) => {
                        if $(editor.draft.$field == editor.baseline.$field)&&+ {
                            $(editor.draft.$field = seed.$field.clone();)+
                        }
                        $(editor.baseline.$field = seed.$field;)+
                    };
                }
                seed_if_unchanged!(provider, model, model_selection);
                seed_if_unchanged!(thinking_variant);
            }
        }
    }

    pub(crate) fn request_new(&mut self, cx: &mut Context<Self>) {
        self.pending_editor = Some(OpenBot::New);
        cx.notify();
    }

    pub(crate) fn request_edit(&mut self, id: String, cx: &mut Context<Self>) {
        self.pending_editor = Some(OpenBot::Edit(id));
        cx.notify();
    }

    pub(super) fn open_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some()
            || self.configuration_read.is_some()
            || self.roster_read.is_some()
            || self.configuration.is_none()
            || self.bots.is_none()
            || self.busy
        {
            return;
        }
        let Some(request) = &self.pending_editor else {
            return;
        };
        let index = match request {
            OpenBot::New => None,
            OpenBot::Edit(id) => {
                let Some(index) = self
                    .bots
                    .as_ref()
                    .and_then(|bots| bots.iter().position(|bot| &bot.id == id))
                else {
                    self.pending_editor = None;
                    return;
                };
                Some(index)
            }
        };
        if let Some(editor) = &self.editor {
            let same = match request {
                OpenBot::New => editor.original.is_none(),
                OpenBot::Edit(id) => editor.original.as_ref().is_some_and(|(open, _)| open == id),
            };
            if same {
                self.pending_editor = None;
                return;
            }
            if editor.picture_busy || editor.request(cx) != editor.baseline {
                return;
            }
            self.close(false, cx);
        }
        self.pending_editor = None;
        self.open(index, window, cx);
    }

    pub(super) fn open(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.editor.is_some() {
            return;
        }
        let bot = index.and_then(|index| self.bots.as_ref()?.get(index));
        if index.is_some() && bot.is_none() {
            return;
        }
        self.dismiss_runtime(cx);
        let baseline = bot
            .map(from_bot)
            .unwrap_or_else(|| new_draft(self.configuration.as_ref(), &self.models));
        let original = bot.map(|bot| (bot.id.clone(), bot.revision));
        let look = bot
            .map(avatar::Look::of)
            .unwrap_or_else(|| avatar::Look::face(&baseline.avatar_seed));
        let title = bot
            .map(|bot| bot.name.clone())
            .unwrap_or_else(|| "New bot".into());
        let name =
            cx.new(|cx| TextInput::new(cx, "Name your bot", false, false).faint_placeholder());
        // The mock names an unnamed bot's own prompt "New bot", and its placeholder after the bot.
        let stack_name = match baseline.name.trim() {
            "" => "New bot".to_owned(),
            name => name.to_owned(),
        };
        let instructions = cx.new(|cx| {
            TextInput::new(
                cx,
                format!("What {stack_name} does and how it works."),
                true,
                false,
            )
            .faint_placeholder()
            .max_height(px(98.))
        });
        let tag =
            cx.new(|cx| TextInput::new(cx, "Support, Research…", false, false).faint_placeholder());
        name.update(cx, |input, cx| input.set_text(&baseline.name, cx));
        instructions.update(cx, |input, cx| input.set_text(&baseline.instructions, cx));
        let saved_tag = baseline.tag.clone().unwrap_or_default();
        tag.update(cx, |input, cx| input.set_text(&saved_tag, cx));
        let stack = {
            let session = self.session.clone();
            let trail = self.trail.clone();
            let name = stack_name;
            let own = instructions.clone();
            // A new bot edits its stack here and writes it once the bot is added.
            Some(match original.as_ref() {
                Some((id, _)) => {
                    let owner = kanto_contracts::prompts::StackOwner::Bot(id.clone());
                    cx.new(|cx| {
                        PromptStackEditor::new(session, owner, name, Page::Bots, trail, own, cx)
                    })
                }
                None => {
                    cx.new(|cx| PromptStackEditor::draft(session, name, Page::Bots, trail, own, cx))
                }
            })
        };
        let mut changes: Vec<Subscription> = [&name, &instructions, &tag]
            .into_iter()
            .map(|input| {
                cx.subscribe(input, |page, input, event: &InputEvent, cx| match event {
                    InputEvent::Changed => {
                        if let Some(editor) = &mut page.editor {
                            editor.pause = None;
                        }
                        cx.notify();
                    }
                    InputEvent::Submit => {
                        if page
                            .editor
                            .as_ref()
                            .is_some_and(|editor| editor.tag == input)
                        {
                            page.done_tagging(cx);
                        } else {
                            page.flush_bot(cx);
                        }
                    }
                    _ => (),
                })
            })
            .collect();
        if let Some(stack) = &stack {
            changes.push(
                cx.subscribe(stack, |_: &mut Self, _, event: &OpenPrompt, cx| {
                    cx.emit(OpenPrompt(event.0.clone()))
                }),
            );
            changes.push(cx.subscribe(stack, |_: &mut Self, _, _: &OpenMemory, cx| {
                cx.emit(OpenMemory)
            }));
            let layers = baseline.memory.unwrap_or(MemoryLayers::bot_default());
            stack.update(cx, |stack, cx| stack.set_memory(layers, cx));
        }
        // Its own memories, one layer, never mixed with yours.
        let knows = original.as_ref().map(|(id, _)| {
            let session = self.session.clone();
            let known = cx.new(|cx| Known::of(session, format!("bot:{id}"), cx));
            known.update(cx, |known, cx| known.reload(cx));
            changes.push(cx.observe(&known, |_, _, cx| cx.notify()));
            known
        });
        window.focus(&name.read(cx).focus_handle(cx));
        self.editor = Some(Editor {
            original,
            draft: baseline.clone(),
            baseline,
            model_menu: None,
            picking: None,
            new_secret: None,
            deleting: None,
            own_secrets: Vec::new(),
            _own_secrets: None,
            look,
            picture_busy: false,
            picture_error: false,
            name,
            instructions,
            stack,
            agent_stack: None,
            _changes: changes,
            focus: cx.focus_handle(),
            confirming: false,
            confirming_discard: false,
            save_error: None,
            conflicts: None,
            tab: "Overview",
            menu: false,
            picture_menu: false,
            tagging: false,
            tag,
            pause: None,
            saving: false,
            failed: None,
            saved: None,
            belongings: None,
            chats: Vec::new(),
            made: Vec::new(),
            made_projects: Vec::new(),
            hooks: 0,
            project_titles: HashMap::new(),
            _places: None,
            schedules: Vec::new(),
            _schedules: None,
            knows,
            knowing: false,
            schedule_dialog: None,
        });
        self.load_places(cx);
        self.load_schedules(cx);
        self.load_own_secrets(cx);
        self.sync_agent_stack(cx);
        self.trail
            .update(cx, |trail, cx| trail.open(Page::Bots, title, cx));
        cx.notify();
    }

    /// A saved bot's chats (every page of them) and the projects it made.
    fn load_places(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some((id, _)) = editor.original.clone() else {
            return;
        };
        let connection = self.session.connection.clone();
        let bot = id.clone();
        editor._places = Some(crate::net::run_owned(
            cx,
            async move {
                let projects = connection.list_projects().await;
                // Quiet on failure: its made projects then show as ordinary rows.
                let fixed = connection.bot_made_projects(bot.clone()).await;
                // Quiet on failure: the Hooks row stays hidden.
                let hooks = connection.bot_hook_count(bot.clone()).await;
                let mut chats = Vec::new();
                let mut before = None;
                loop {
                    let page = connection.bot_started_chats(bot.clone(), before).await?;
                    chats.extend(page.chats);
                    // The cursor only moves back; one that doesn't is the last page.
                    match page.next_before {
                        Some(next) if before.is_none_or(|before| next < before) => {
                            before = Some(next)
                        }
                        _ => break,
                    }
                }
                Ok::<_, ClientError>((projects, fixed, hooks, chats))
            },
            move |page: &mut Self, result, cx| {
                let Some(editor) = page.editor.as_mut().filter(|editor| {
                    editor
                        .original
                        .as_ref()
                        .is_some_and(|(open, _)| *open == id)
                }) else {
                    return;
                };
                editor._places = None;
                // Quiet on failure: the Chats list stays hidden and Delete asks the plain way.
                let Ok((projects, fixed, hooks, chats)) = result else {
                    return;
                };
                if let Ok(hooks) = hooks {
                    editor.hooks = hooks;
                }
                if let Ok(fixed) = fixed {
                    editor.made_projects = fixed;
                }
                if let Ok(projects) = projects {
                    editor.made = made_by(&projects, &id);
                    editor.project_titles = projects
                        .into_iter()
                        .map(|project| (project.id, project.title))
                        .collect();
                }
                editor.chats = chats;
                cx.notify();
            },
        ));
    }

    /// A chat it started: what was typed is saved, then Settings closes onto that chat.
    fn open_chat(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        self.flush_bot(cx);
        self.flush_stack(cx);
        cx.emit(super::OpenChat(chat_id));
    }

    fn new_look(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            if editor.picture_busy || editor.look.picture.is_some() {
                return;
            }
            use std::hash::{BuildHasher, Hasher};
            editor.draft.avatar_seed = kanto_frontend_shared::presentation::bot_face::new_seed(
                &editor.draft.avatar_seed,
                || {
                    std::collections::hash_map::RandomState::new()
                        .build_hasher()
                        .finish()
                },
            );
            editor.look = avatar::Look::face(&editor.draft.avatar_seed);
            editor.picture_error = false;
            cx.notify();
        }
    }

    fn remove_picture(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            if editor.picture_busy {
                return;
            }
            editor.draft.icon.clear();
            editor.look = avatar::Look::face(&editor.draft.avatar_seed);
            editor.picture_error = false;
            cx.notify();
        }
    }

    fn choose_picture(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        if self.busy || editor.picture_busy {
            return;
        }
        let opened = editor.name.clone();
        editor.picture_busy = true;
        editor.picture_error = false;
        cx.notify();
        avatar_editor::choose(cx, move |page, result, cx| {
            let Some(editor) = page.editor.as_mut().filter(|editor| editor.name == opened) else {
                return;
            };
            editor.picture_busy = false;
            match result {
                Some(Ok(icon)) => {
                    editor.look.picture = Some(icon.clone());
                    editor.draft.icon = icon;
                }
                Some(Err(())) => editor.picture_error = true,
                None => (),
            }
            cx.notify();
        });
    }

    /// The stack Instructions show: the picked agent's, or the bot's own with no agent.
    fn stack(&self) -> Option<Entity<PromptStackEditor>> {
        let editor = self.editor.as_ref()?;
        match &editor.agent_stack {
            Some(agent) => Some(agent.stack.clone()),
            None if editor.draft.agent_id.is_empty() => editor.stack.clone(),
            None => None,
        }
    }

    /// Saves the Instructions' typing that is still waiting.
    pub(super) fn flush_stack(&mut self, cx: &mut Context<Self>) {
        if let Some(stack) = self.stack() {
            stack.update(cx, |stack, cx| stack.flush(cx));
        }
        self.flush_agent_text(cx);
    }

    /// Shows the picked agent's stack, built once the agent is known; no agent shows the bot's.
    pub(super) fn sync_agent_stack(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let wanted = editor.draft.agent_id.clone();
        let shown = editor.agent_stack.as_ref().map(|agent| agent.id.clone());
        if shown.as_deref() == Some(wanted.as_str()) {
            return;
        }
        let agent = (!wanted.is_empty())
            .then(|| {
                self.configuration
                    .as_ref()?
                    .agents
                    .iter()
                    .find(|agent| agent.id == wanted)
                    .cloned()
            })
            .flatten();
        if shown.is_none() && agent.is_none() {
            return;
        }
        // What was shown keeps its waiting typing.
        if let Some(old) = shown.is_some().then(|| self.stack()).flatten() {
            old.update(cx, |stack, cx| stack.flush(cx));
        } else if let Some(own) = self.editor.as_ref().and_then(|editor| editor.stack.clone()) {
            own.update(cx, |stack, cx| stack.flush(cx));
        }
        self.flush_agent_text(cx);
        let built = agent.map(|agent| {
            let own = cx.new(|cx| {
                TextInput::new(cx, "What it should do", true, false)
                    .faint_placeholder()
                    .max_height(px(98.))
            });
            own.update(cx, |input, cx| input.set_text(&agent.prompt, cx));
            let session = self.session.clone();
            let trail = self.trail.clone();
            let owner = kanto_contracts::prompts::StackOwner::Agent(agent.id.clone());
            let name = agent.name.clone();
            let words = own.clone();
            let stack = cx.new(|cx| {
                PromptStackEditor::new(session, owner, name, Page::Bots, trail, words, cx)
            });
            let typed = cx.subscribe(&own, |page: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    page.agent_text_changed(cx);
                }
            });
            let opened = cx.subscribe(&stack, |_: &mut Self, _, event: &OpenPrompt, cx| {
                cx.emit(OpenPrompt(event.0.clone()))
            });
            let memory = cx.subscribe(&stack, |_: &mut Self, _, _: &OpenMemory, cx| {
                cx.emit(OpenMemory)
            });
            AgentStack {
                id: agent.id,
                own,
                stack,
                pause: None,
                _changes: [typed, opened, memory],
            }
        });
        if let Some(editor) = &mut self.editor {
            editor.agent_stack = built;
        }
        cx.notify();
    }

    /// The agent's own words save after a pause in typing.
    fn agent_text_changed(&mut self, cx: &mut Context<Self>) {
        let Some(agent) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.agent_stack.as_mut())
        else {
            return;
        };
        agent.pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let _ = this.update(cx, |page, cx| page.flush_agent_text(cx));
        }));
        cx.notify();
    }

    /// Sends the agent's waiting words now, onto the latest configuration.
    fn flush_agent_text(&mut self, cx: &mut Context<Self>) {
        let Some(agent) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.agent_stack.as_mut())
        else {
            return;
        };
        if agent.pause.take().is_none() {
            return;
        }
        let id = agent.id.clone();
        let text = agent.own.read(cx).text().to_owned();
        let saved = self
            .configuration
            .as_ref()
            .and_then(|configuration| configuration.agents.iter().find(|agent| agent.id == id))
            .is_some_and(|agent| agent.prompt == text);
        if saved {
            return;
        }
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move {
                // Another change landing first is read again and this one goes on top of it.
                for _ in 0..2 {
                    let mut latest = connection.load_configuration().await?;
                    let Some(agent) = latest.agents.iter_mut().find(|agent| agent.id == id) else {
                        return Ok(None);
                    };
                    agent.prompt = text.clone();
                    match connection.save_configuration(latest).await {
                        Err(ClientError::Conflict) => continue,
                        result => return result.map(Some),
                    }
                }
                Err(ClientError::Conflict)
            },
            |page: &mut Self, result, cx| match result {
                Ok(Some(configuration)) => {
                    page.configuration = Some(configuration);
                    cx.notify();
                }
                Ok(None) => {}
                Err(_) => crate::toast::show("Couldn't save the agent's instructions.", cx),
            },
        )
        .detach();
    }

    fn set_memory(&mut self, folder: bool, agent: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            let layers = MemoryLayers {
                file: folder,
                agent,
            };
            editor.draft.memory = Some(layers);
            if let Some(stack) = &editor.stack {
                stack.update(cx, |stack, cx| stack.set_memory(layers, cx));
            }
            cx.notify();
        }
    }

    /// The full prompt, while it is open over the bot.
    pub(super) fn stack_preview(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stack = self.stack()?;
        stack
            .read(cx)
            .previewing()
            .then(|| stack.update(cx, |stack, cx| stack.preview_page(theme, cx)))
    }

    pub(super) fn detail_open(&self, cx: &App) -> bool {
        self.trail.read(cx).on(Page::Bots).next().is_some()
    }

    pub(in crate::settings) fn has_draft(&self, cx: &App) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            self.busy
                || editor.saving
                || editor.picture_busy
                || editor.conflicts.is_some()
                || editor.request(cx) != editor.baseline
                || Self::stack_drafted(editor, cx)
        })
    }

    /// A new bot's Instructions changed from the stack it starts with.
    fn stack_drafted(editor: &Editor, cx: &App) -> bool {
        editor.original.is_none()
            && editor
                .stack
                .as_ref()
                .is_some_and(|stack| stack.read(cx).draft_typed(cx).is_some())
    }

    pub(super) fn hide_editor(&mut self, cx: &App) {
        if !self.has_draft(cx) {
            self.editor = None;
        } else if let Some(editor) = &mut self.editor {
            editor.confirming = false;
            editor.model_menu = None;
            editor.menu = false;
            editor.picture_menu = false;
            editor.tagging = false;
            editor.schedule_dialog = None;
        }
    }

    pub(super) fn resume_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_open(cx) {
            return;
        }
        if let Some(editor) = &self.editor {
            let title = if editor.original.is_some() {
                editor.baseline.name.as_str()
            } else {
                "New bot"
            };
            self.trail
                .update(cx, |trail, cx| trail.open(Page::Bots, title.to_owned(), cx));
            window.focus(&editor.name.read(cx).focus_handle(cx));
            cx.notify();
        }
    }

    pub(in crate::settings) fn request_close(
        &mut self,
        destination: Option<Page>,
        cx: &mut Context<Self>,
    ) {
        if self
            .stack()
            .is_some_and(|stack| stack.read(cx).previewing())
        {
            self.trail
                .update(cx, |trail, cx| trail.back_to(Page::Bots, 1, cx));
            if destination.is_none() {
                return;
            }
        }
        let Some(editor) = &mut self.editor else {
            self.close(false, cx);
            return;
        };
        if self.busy || editor.picture_busy {
            return;
        }
        if editor.original.is_some() {
            // A saved bot saves what was typed and closes; a change still on its way keeps the
            // draft until it lands.
            self.flush_bot(cx);
            self.flush_stack(cx);
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Bots, cx));
            self.hide_editor(cx);
            cx.notify();
            return;
        }
        if editor.request(cx) != editor.baseline || Self::stack_drafted(editor, cx) {
            editor.confirming_discard = true;
            self.trail
                .update(cx, |trail, _| trail.set_discard_destination(destination));
            cx.notify();
        } else {
            self.close(false, cx);
        }
    }

    fn close(&mut self, discard: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.flush_stack(cx);
        self.editor = None;
        // Discard goes on to where leaving was headed, as a page picked in the list.
        self.trail.update(cx, |trail, cx| {
            if discard {
                trail.discard(Page::Bots, cx);
            } else {
                trail.close(Page::Bots, cx);
            }
        });
        cx.notify();
    }

    fn eligible_agent(&self, id: &str) -> bool {
        self.configuration_read.is_none()
            && self.configuration_error.is_none()
            && self.configuration.as_ref().is_some_and(|configuration| {
                configuration
                    .agents
                    .iter()
                    .any(|agent| agent.id == id && agent.is_main_agent)
            })
    }

    /// A bot runs with a main agent, or with no agent and a model of its own.
    fn can_save(&self, cx: &App) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            let draft = &editor.draft;
            let runs = if draft.agent_id.is_empty() {
                draft.model_selection.is_some() || !draft.model.is_empty()
            } else {
                self.eligible_agent(&draft.agent_id)
            };
            // A new bot needs a route the ready catalog offers now.
            runs && (editor.original.is_some() || draft.model_selection.is_some())
                && editor.can_save(self.busy, cx)
        })
    }

    /// A saved bot saves as you go: a switch or a pick at once, typing after a pause.
    pub(super) fn autosave(&mut self, cx: &mut Context<Self>) {
        let ready = self.can_save(cx);
        let Some(editor) = &mut self.editor else {
            return;
        };
        if !ready || editor.original.is_none() || editor.pause.is_some() {
            return;
        }
        if editor.failed.as_ref() == Some(&editor.request(cx)) {
            return;
        }
        if !editor.typing_only(cx) {
            self.save(cx);
            return;
        }
        editor.pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let _ = this.update(cx, |page, cx| {
                if let Some(editor) = &mut page.editor {
                    editor.pause = None;
                }
                page.save(cx);
            });
        }));
    }

    /// Saves a saved bot's waiting typing now.
    pub(super) fn flush_bot(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self
            .editor
            .as_mut()
            .filter(|editor| editor.original.is_some())
        else {
            return;
        };
        editor.pause = None;
        if editor.failed.as_ref() != Some(&editor.request(cx)) {
            self.save(cx);
        }
    }

    /// Adds a new bot, or sends a saved bot's change.
    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.can_save(cx) {
            return;
        }
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let draft = editor.request(cx);
        let update = editor.update_request(cx);
        if update.is_some() {
            editor.saving = true;
        } else {
            self.busy = true;
        }
        editor.save_error = None;
        self.roster_read = None;
        let connection = self.session.connection.clone();
        let sent = draft.clone();
        let work = crate::net::spawn(cx, async move {
            if super::super::capture_settings_failures() {
                return Err(ClientError::Offline);
            }
            match update {
                Some(update) => connection.update_bot(update).await,
                None => connection.create_bot(draft).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |page, cx| page.finish_save(sent, result, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish_save(
        &mut self,
        sent: NewBot,
        result: Result<Bot, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let added = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.original.is_none());
        if added {
            self.busy = false;
        }
        match result {
            Ok(bot) => {
                // A bot with no agent uses its own stack; one with an agent uses the agent's.
                let drafted = self
                    .editor
                    .as_ref()
                    .filter(|_| added && sent.agent_id.is_empty())
                    .and_then(|editor| editor.stack.clone())
                    .and_then(|stack| stack.update(cx, |stack, cx| stack.draft_changes(cx)));
                if let Some(stack) = drafted {
                    self.save_new_stack(&bot.id, stack, cx);
                }
                let bots = self.bots.get_or_insert_with(Vec::new);
                if let Some(saved) = bots.iter_mut().find(|saved| saved.id == bot.id) {
                    *saved = bot.clone();
                } else {
                    bots.push(bot.clone());
                }
                if added {
                    self.close(false, cx);
                } else {
                    self.saved_bot(&bot, cx);
                }
            }
            Err(error) => {
                if let Some(editor) = &mut self.editor {
                    editor.saving = false;
                    editor.failed = Some(sent);
                }
                if error == ClientError::Conflict {
                    if let Some(editor) = &mut self.editor {
                        editor.save_error = Some(error);
                    }
                } else {
                    crate::toast::show("Couldn't save this bot.", cx);
                }
            }
        }
        if self.active {
            if self.configuration.is_none() && self.configuration_error.is_none() {
                self.load_configuration(cx);
            }
            self.load_roster(cx);
        }
        cx.notify();
    }

    /// Writes a new bot's Instructions over the stack the server made for it.
    fn save_new_stack(
        &mut self,
        bot_id: &str,
        stack: kanto_contracts::prompts::PromptStack,
        cx: &mut Context<Self>,
    ) {
        use kanto_client::prompts::PromptConnection;
        let owner = kanto_contracts::prompts::StackOwner::Bot(bot_id.to_owned());
        let connection = self.session.connection.clone();
        crate::net::run(
            cx,
            async move {
                let view = connection
                    .read_prompt_stack(owner.clone())
                    .await
                    .map_err(|_| String::new())?;
                connection
                    .save_prompt_stack(kanto_contracts::prompts::SaveStack {
                        expected_revision: view.revision,
                        owner,
                        stack,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            |_: &mut Self, result, cx| {
                if result.is_err() {
                    crate::toast::show("Couldn't save the bot's instructions.", cx);
                }
            },
        );
    }

    /// The page's Saved tick, which clears itself.
    fn saved_tick(cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = this.update(cx, |page, cx| {
                if let Some(editor) = &mut page.editor {
                    editor.saved = None;
                }
                cx.notify();
            });
        })
    }

    /// A saved bot's change landed: what is saved moves on, and anything typed since stays.
    fn saved_bot(&mut self, bot: &Bot, cx: &mut Context<Self>) {
        let open = self.detail_open(cx);
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.saving = false;
        editor.failed = None;
        editor.original = Some((bot.id.clone(), bot.revision));
        let renamed = editor.baseline.name != bot.name;
        editor.baseline = from_bot(bot);
        editor.saved = Some(Self::saved_tick(cx));
        if renamed && open {
            let name = bot.name.clone();
            self.trail
                .update(cx, |trail, cx| trail.rename(Page::Bots, name, cx));
        }
        if !open && !self.has_draft(cx) {
            self.editor = None;
        }
    }

    fn reload_saved_bot(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref().filter(|editor| {
            !self.busy && !editor.picture_busy && editor.save_error == Some(ClientError::Conflict)
        }) else {
            return;
        };
        let Some((id, _)) = &editor.original else {
            return;
        };
        let id = id.clone();
        self.busy = true;
        self.roster_read = None;
        let connection = self.session.connection.clone();
        let work = crate::net::spawn(cx, async move { connection.bots().await });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(bots) => {
                        if let Some(bot) = bots.iter().find(|bot| bot.id == id) {
                            page.review_saved_bot(bot, cx);
                        } else if page.editor.is_some() {
                            crate::toast::show("This bot was removed elsewhere.", cx);
                        }
                        page.on_roster(Ok(bots), cx);
                    }
                    Err(_) => {
                        crate::toast::show("Couldn't reload the bot.", cx);
                        if page.active {
                            page.load_roster(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// "Delete <name>" from the menu: asks first, with what goes with it.
    fn confirm_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some((id, _)) = editor.original.clone() else {
            return;
        };
        editor.menu = false;
        editor.confirming = true;
        editor.belongings = None;
        window.focus(&editor.focus);
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.bot_belongings(id).await },
            |page: &mut Self, result, cx| {
                if let (Some(editor), Ok(goes)) = (&mut page.editor, result) {
                    if editor.confirming {
                        editor.belongings = Some(goes);
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        cx.notify();
    }

    /// Deletes the bot; `projects` says what happens to the projects it made.
    fn remove(&mut self, projects: Option<BotProjectDeletion>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some((id, _)) = &editor.original else {
            return;
        };
        let id = id.clone();
        editor.confirming = false;
        self.busy = true;
        self.roster_read = None;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                if super::super::capture_settings_failures() {
                    return Err(String::new());
                }
                match projects {
                    Some(projects) => {
                        connection
                            .delete_bot_with_projects(id.clone(), projects)
                            .await
                    }
                    None => connection.delete_bot(id.clone()).await,
                }
                .map_err(|_| String::new())?;
                Ok(id)
            },
            Self::finish_remove,
        );
    }

    fn finish_remove(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        self.busy = false;
        match result {
            Ok(id) => {
                if let Some(bots) = &mut self.bots {
                    bots.retain(|bot| bot.id != id);
                }
                self.close(false, cx);
                // Its projects are kept as yours or leave the list: the sidebar reads them again.
                cx.emit(super::ProjectsChanged);
            }
            Err(_) => crate::toast::show("Couldn't delete the bot.", cx),
        }
        if self.active {
            self.load_configuration(cx);
            self.load_roster(cx);
        }
        cx.notify();
    }

    fn set_tab(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.tab = tab;
            editor.model_menu = None;
            editor.menu = false;
            if let (true, Some((id, _)), Some(page)) = (
                tab == "Integrations",
                editor.original.clone(),
                self.integrations.clone(),
            ) {
                page.update(cx, |page, cx| page.show_bot(id, cx));
            }
        }
        cx.notify();
    }

    fn set_menu(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.menu = open && !self.busy;
            editor.picture_menu = false;
        }
        cx.notify();
    }

    fn set_picture_menu(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.picture_menu = open && !self.busy;
            editor.menu = false;
        }
        cx.notify();
    }

    fn start_tagging(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut().filter(|_| !self.busy) {
            editor.menu = false;
            editor.tagging = true;
            window.focus(&editor.tag.read(cx).focus_handle(cx));
        }
        cx.notify();
    }

    fn done_tagging(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.tagging = false;
        }
        self.flush_bot(cx);
        cx.notify();
    }

    fn set_browser(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut().filter(|_| !self.busy) {
            editor.draft.browser = on;
        }
        cx.notify();
    }

    /// Escape inside the page: a menu or a question closes first, then the Instructions menu.
    pub(in crate::settings) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_access_dialog(cx) {
            return true;
        }
        if self.editor.as_ref().is_some_and(|editor| editor.knowing) {
            self.close_knowing(cx);
            return true;
        }
        if let Some(editor) = &mut self.editor {
            let open = editor.menu
                || editor.picture_menu
                || editor.confirming
                || editor.confirming_discard;
            if editor.tagging {
                self.done_tagging(cx);
                return true;
            }
            if open {
                editor.menu = false;
                editor.picture_menu = false;
                editor.confirming = false;
                if editor.confirming_discard {
                    editor.confirming_discard = false;
                    self.trail
                        .update(cx, |trail, _| trail.set_discard_destination(None));
                }
                cx.notify();
                return true;
            }
        }
        self.stack()
            .is_some_and(|stack| stack.update(cx, |stack, cx| stack.dismiss(cx)))
    }

    fn picture_hero(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        avatar_editor::Controls {
            has_picture: editor.look.picture.is_some(),
            busy: editor.picture_busy,
            saving: self.busy,
            rejected: editor.picture_error,
            upload: Self::choose_picture,
            remove: Self::remove_picture,
            shuffle: Some(Self::new_look),
        }
        .hero(
            avatar::avatar("settings-bot-avatar", editor.look.clone(), 40., theme),
            editor.picture_menu,
            Self::set_picture_menu,
            theme,
            cx,
        )
    }

    /// ⋯ beside the name: Add tag or Edit tag, and Delete.
    fn more_menu(&self, editor: &Editor, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = editor.menu;
        let trigger = super::super::layout::icon_button("bot-menu", crate::icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.set_menu(!open, cx)));
        let tag_label = if editor.request(cx).tag.is_some() {
            "Edit tag"
        } else {
            "Add tag"
        };
        let name = editor.baseline.name.clone();
        let menu = open.then(|| {
            crate::dropdown::surface(theme)
                .min_w(px(180.))
                .child(
                    crate::dropdown::row("bot-tag", theme)
                        .child(crate::dropdown::row_icon(crate::icons::KIT_TAG, theme))
                        .child(crate::dropdown::label(tag_label, None, theme))
                        .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                            page.start_tagging(window, cx)
                        })),
                )
                .child(
                    crate::dropdown::row("bot-delete", theme)
                        .foreground(theme.danger, theme.danger, theme.danger)
                        .child(crate::icons::icon(
                            crate::icons::KIT_TRASH,
                            px(14.),
                            theme.danger,
                        ))
                        .child(crate::dropdown::label(
                            format!("Delete {name}"),
                            None,
                            theme,
                        ))
                        .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                            page.confirm_remove(window, cx)
                        })),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|page, _, _, cx| page.set_menu(false, cx)),
        )
    }

    /// The tag, once set, sits beside the name; it opens the tag dialog.
    fn tag_chip(tag: String, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        crate::motion::feedback(
            div().id("bot-tag-chip"),
            theme.raised,
            theme.selected,
            theme.selected,
            theme.motion,
        )
        .foreground(theme.secondary, theme.text, theme.text)
        .min_h(px(20.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded_full()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(tag)
        .on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.start_tagging(window, cx)))
        .into_any_element()
    }

    fn browser_section(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.draft.browser);
        let control = super::super::layout::switch("bot-browser", on, theme)
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.set_browser(!on, cx)));
        compact_section(
            "Browser",
            div(),
            card(theme).child(compact_row(
                "Uses its browser",
                "Opens sites, signs in and fills forms",
                control,
                theme,
            )),
            theme,
        )
        .into_any_element()
    }

    fn overview(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let editor = self.editor.as_ref().unwrap();
        // Its agent's instructions, or its own: never both.
        let instructions = match self.stack() {
            Some(stack) => stack.into_any_element(),
            // The picked agent's stack shows once the agent is read.
            None if !editor.draft.agent_id.is_empty() => div().into_any_element(),
            None => field(
                "Instructions",
                editor.instructions.clone(),
                true,
                self.busy,
                theme,
                window,
                cx,
            )
            .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(32.))
            .child(self.model_section(theme, cx))
            .child(instructions)
            .child(self.memory_section(editor, theme, cx))
            .children(self.chats_section(editor, theme, cx))
    }

    /// "Memory": its own memory folder and the memory agent learning alongside it.
    fn memory_section(&self, editor: &Editor, theme: Theme, cx: &mut Context<Self>) -> Div {
        use super::super::layout::{row, row_icon, row_text, switch};
        let layers = editor.draft.memory.unwrap_or(MemoryLayers::bot_default());
        let (folder, agent) = (layers.file, layers.agent);
        let knows = editor.knows.as_ref().filter(|_| agent);
        let rows = card(theme)
            .child(
                row(theme, false)
                    .child(row_icon(crate::icons::KIT_FOLDER, theme))
                    .child(row_text(
                        "Memory folder",
                        "The agent keeps its own memory.md and notes. memory.md is sent every session",
                        theme,
                    ))
                    .child(switch("bot-memory-folder", folder, theme).on_click(cx.listener(
                        move |page, _: &ClickEvent, _, cx| page.set_memory(!folder, agent, cx),
                    ))),
            )
            .child(
                row(theme, knows.is_none())
                    .child(row_icon(crate::icons::KIT_BRAIN, theme))
                    .child(row_text(
                        "Memory agent",
                        "A second agent that reads every chat, learns, updates and deletes memories, and adds what matters when needed",
                        theme,
                    ))
                    .child(switch("bot-memory-agent", agent, theme).on_click(cx.listener(
                        move |page, _: &ClickEvent, _, cx| page.set_memory(folder, !agent, cx),
                    ))),
            )
            .when_some(knows, |rows, known| {
                rows.child(
                    super::super::layout::link_row(
                        "bot-memory-knows",
                        row_icon(crate::icons::KIT_SEARCH, theme).into_any_element(),
                        "What it knows",
                        memories(known.read(cx).count),
                        None,
                        true,
                        theme,
                    )
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        if let Some(editor) = &mut page.editor {
                            editor.knowing = true;
                        }
                        cx.notify();
                    })),
                )
            });
        compact_section("Memory", div(), rows, theme)
    }

    /// "Chats": the project chats it started, newest first. The sidebar leaves them out, so
    /// they open from here.
    fn chats_section(&self, editor: &Editor, theme: Theme, cx: &mut Context<Self>) -> Option<Div> {
        if editor.original.is_none() || editor.chats.is_empty() {
            return None;
        }
        let now = chrono::Utc::now().timestamp();
        let count = editor.chats.len();
        let mut rows = card(theme);
        for (index, chat) in editor.chats.iter().enumerate() {
            let chat_id = chat.chat_id;
            let face = avatar::avatar(("bot-chat-face", index), editor.look.clone(), 20., theme);
            let running = self.chat_running(chat_id, cx);
            let meta = chat_meta(chat, &editor.project_titles, running, now);
            let mark = running
                .then(|| crate::workspace::status_running(theme, format!("bot-chat-{chat_id}")));
            rows = rows.child(
                super::super::layout::link_row(
                    ("bot-chat", index),
                    face.into_any_element(),
                    chat.title.clone(),
                    meta,
                    mark,
                    index + 1 == count,
                    theme,
                )
                .on_click(
                    cx.listener(move |page, _: &ClickEvent, _, cx| page.open_chat(chat_id, cx)),
                ),
            );
        }
        Some(compact_section(
            "Chats",
            note(count.to_string(), theme),
            rows,
            theme,
        ))
    }

    fn access(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.projects_section(theme, cx))
            .child(self.secrets_section(theme, cx))
            .child(self.browser_section(theme, cx))
    }

    pub(super) fn detail(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let editing = editor.original.is_some();
        let focused = editor.name.read(cx).focus_handle(cx).is_focused(window);
        let name = super::super::detail::hero_name(editor.name.clone(), focused, theme);
        // A saved bot says under its name what it is running, else where it runs, as its row does.
        let name = match &editor.original {
            Some((id, _)) => {
                let meta = self
                    .live
                    .as_ref()
                    .and_then(|(live, key, _)| live.read(cx).bot_running_line(key, id))
                    .unwrap_or_else(|| engine::engine_label(&editor.draft.engine).to_owned());
                div()
                    .flex()
                    .flex_col()
                    .child(name)
                    .child(
                        div()
                            .min_w_0()
                            .single_line()
                            .text_size(px(crate::theme::TEXT_SMALL))
                            .line_height(px(16.))
                            .text_color(theme.muted)
                            .child(meta),
                    )
                    .into_any_element()
            }
            None => name.into_any_element(),
        };
        let mut end = Vec::new();
        if editor.saved.is_some() {
            end.push(super::super::detail::saved_tick(theme).into_any_element());
        }
        if let Some(tag) = editor.request(cx).tag {
            end.push(Self::tag_chip(tag, theme, cx));
        }
        if editing {
            end.push(self.more_menu(editor, theme, cx));
        }
        let hero = super::super::detail::hero(Some(self.picture_hero(theme, cx)), name, end);
        let mut tabs = super::super::detail::tabs(theme);
        // Integrations only once the bot exists.
        let shown = TABS
            .into_iter()
            .filter(|tab| editing || *tab != "Integrations");
        for (index, tab) in shown.enumerate() {
            tabs = tabs.child(
                super::super::detail::tab(("bot-tab", index), tab, tab == editor.tab, theme)
                    .on_click(
                        cx.listener(move |page, _: &ClickEvent, _, cx| page.set_tab(tab, cx)),
                    ),
            );
        }
        let pane = match editor.tab {
            "Access" => self.access(theme, cx),
            "Runs" => div()
                .flex()
                .flex_col()
                .gap(px(32.))
                .child(self.engine_section(theme, window, cx))
                .when(editor.original.is_some(), |s| {
                    s.child(self.schedules_section(theme, cx))
                }),
            "Integrations" => div().children(self.integrations.clone()),
            _ => self.overview(theme, window, cx),
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(hero)
            // The mock's detail body: 32 px from the head to the tabs, 28 from the tabs on.
            .child(tabs.mt(px(12.)))
            // The pane shrinks to the page; a long row line ends in an ellipsis instead of
            // widening every card past the tabs.
            .child(
                div()
                    .mt(px(8.))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(pane.min_w_0()),
            );
        if let Some(conflicts) = &editor.conflicts {
            body = body.child(self.conflict_section(editor, conflicts, theme, cx));
        }
        // No agent runs on the bot's own model; only a picked agent has to be a main one.
        if self.configuration_error.is_some()
            || (!editor.draft.agent_id.is_empty() && !self.eligible_agent(&editor.draft.agent_id))
        {
            body = body.child(if self.configuration_error.is_some() {
                Self::read_failure(
                    "retry-bot-agent-configuration",
                    "Couldn't load agents.",
                    Self::load_configuration,
                    theme,
                    cx,
                )
            } else {
                note("Turn on a main agent under Agents first.", theme)
            });
        }
        // Conflict guidance stays next to the recovery controls.
        let conflict_message = if editor.save_error.is_some() {
            Some("This bot changed elsewhere.")
        } else if editor.conflicts.is_some() {
            Some("Choose which edits to keep.")
        } else {
            None
        };
        if let Some(message) = conflict_message.map(str::to_owned) {
            let mut line = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(alert(message, theme)));
            if editor.save_error == Some(ClientError::Conflict) && editing {
                line = line.child(
                    button("bot-reload", "Reload bot", false, self.busy, theme).on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| page.reload_saved_bot(cx)),
                    ),
                );
            }
            body = body.child(line);
        }
        let switching = self.pending_editor.is_some();
        let footer = (!editing).then(|| {
            let adding = !self.busy && self.can_save(cx);
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(switching, |slot| {
                            slot.child(note("Add or discard this bot first.", theme))
                        })
                        .when(
                            !switching && editor.draft.model_selection.is_none(),
                            |slot| slot.child(note("Choose a model.", theme)),
                        ),
                )
                .child(
                    button(
                        "bot-cancel",
                        if switching { "Discard" } else { "Cancel" },
                        false,
                        self.busy,
                        theme,
                    )
                    .on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| page.request_close(None, cx)),
                    ),
                )
                .child(
                    button(
                        "bot-add",
                        if self.busy { "Adding…" } else { "Add bot" },
                        true,
                        !adding,
                        theme,
                    )
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.save(cx))),
                )
                .into_any_element()
        });
        let page = super::super::detail::view(body, footer, theme)
            .id("bot-detail")
            .track_focus(&editor.focus);
        let made = made_count(editor);
        let dialog = if editor.confirming && made > 0 {
            let one = (made == 1 && editor.made.len() == 1).then(|| editor.made[0].clone());
            let made_name = one.clone().unwrap_or_else(|| format!("{made} projects"));
            let line = match &editor.belongings {
                Some(goes) => super::removal_text(goes),
                None => "Its chats stay.".to_owned(),
            };
            let (keep, keep_meta, delete, delete_meta) = match &one {
                Some(name) => (
                    format!("Keep {name}"),
                    "It becomes yours",
                    format!("Delete {name} too"),
                    "It leaves your projects; its files stay",
                ),
                None => (
                    "Keep its projects".to_owned(),
                    "They become yours",
                    "Delete its projects too".to_owned(),
                    "They leave your projects; their files stay",
                ),
            };
            let choices = card(theme)
                .child(
                    super::super::layout::link_row(
                        "bot-remove-keep",
                        super::super::layout::row_icon(crate::icons::KIT_FOLDER, theme)
                            .into_any_element(),
                        keep,
                        keep_meta,
                        None,
                        false,
                        theme,
                    )
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.remove(Some(BotProjectDeletion::KeepProjects), cx)
                    })),
                )
                .child(
                    super::super::layout::link_row(
                        "bot-remove-delete",
                        super::super::layout::row_icon(crate::icons::KIT_TRASH, theme)
                            .into_any_element(),
                        delete,
                        delete_meta,
                        None,
                        true,
                        theme,
                    )
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.remove(Some(BotProjectDeletion::DeleteProjects), cx)
                    })),
                );
            let body = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(note(format!("{line} It made {made_name}."), theme))
                .child(choices);
            let footer = div().flex().justify_end().child(
                button("bot-remove-cancel", "Cancel", false, false, theme)
                    .focus_hover()
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.dismiss_remove(cx))),
            );
            Some(super::super::modal::render(
                &format!("Delete {}?", editor.baseline.name),
                body,
                footer,
                theme,
                window,
                cx,
                Self::dismiss_remove,
            ))
        } else if editor.confirming {
            let footer = div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    button("bot-remove-cancel", "Cancel", false, false, theme)
                        .focus_hover()
                        .on_click(
                            cx.listener(|page, _: &ClickEvent, _, cx| page.dismiss_remove(cx)),
                        ),
                )
                .child(
                    super::super::layout::danger_button("bot-remove-confirm", "Delete", theme)
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.remove(None, cx))),
                );
            let line = match &editor.belongings {
                Some(goes) => super::removal_text(goes),
                None => "Its chats stay.".to_owned(),
            };
            Some(super::super::modal::render(
                &format!("Delete {}?", editor.baseline.name),
                note(line, theme),
                footer,
                theme,
                window,
                cx,
                Self::dismiss_remove,
            ))
        } else if editor.tagging {
            let footer =
                div()
                    .flex()
                    .justify_end()
                    .child(button("bot-tag-done", "Done", true, false, theme).on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| page.done_tagging(cx)),
                    ));
            let body = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(note("A word or two beside its name here", theme))
                .child(field(
                    "Tag",
                    editor.tag.clone(),
                    false,
                    false,
                    theme,
                    window,
                    cx,
                ));
            Some(super::super::modal::render(
                "Tag",
                body,
                footer,
                theme,
                window,
                cx,
                Self::done_tagging,
            ))
        } else if editor.confirming_discard {
            let footer = div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    button("bot-keep-editing", "Keep editing", false, false, theme).on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| {
                            page.dismiss_dialog(cx);
                        }),
                    ),
                )
                .child(
                    super::super::layout::danger_button("bot-discard", "Discard", theme)
                        .debug_selector(|| "bot-discard".into())
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                            if page.editor.as_ref().is_some_and(|e| !e.picture_busy) {
                                page.close(true, cx);
                            }
                        })),
                );
            Some(super::super::modal::render(
                "Discard this bot?",
                note("It hasn't been added yet.", theme),
                footer,
                theme,
                window,
                cx,
                |page, cx| {
                    page.dismiss_dialog(cx);
                },
            ))
        } else if let Some(known) = editor.knows.clone().filter(|_| editor.knowing) {
            Some(super::super::modal::body_only(
                &format!("What {} knows", editor.baseline.name),
                known,
                theme,
                window,
                cx,
                Self::close_knowing,
            ))
        } else {
            self.access_dialog(theme, window, cx)
        };
        div()
            .size_full()
            .child(page)
            .children(dialog)
            .children(self.schedule_dialog())
            .into_any_element()
    }

    /// Escape closes the How to search menu first, then the dialog.
    fn close_knowing(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        if let Some(known) = editor.knows.clone() {
            if known.update(cx, |known, cx| known.close_menu(cx)) {
                return;
            }
        }
        editor.knowing = false;
        cx.notify();
    }

    fn dismiss_remove(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.confirming = false;
        }
        cx.notify();
    }
}

/// The names of the projects a bot made.
fn made_by(
    projects: &[kanto_contracts::conversations::sessions::StoredProject],
    bot: &str,
) -> Vec<String> {
    projects
        .iter()
        .filter(|project| project.made_by.as_deref() == Some(bot))
        .map(|project| project.title.clone())
        .collect()
}

/// How many projects Delete asks about: the ones listed, or the count the delete preview read.
fn made_count(editor: &Editor) -> usize {
    let previewed = editor.belongings.map_or(0, |goes| {
        usize::try_from(goes.projects).unwrap_or(usize::MAX)
    });
    editor.made.len().max(previewed)
}

/// A started chat's line: its project, then Running or when it last changed.
fn chat_meta(
    chat: &BotStartedChat,
    projects: &HashMap<i64, String>,
    running: bool,
    now: i64,
) -> String {
    let when = if running {
        "Running".to_owned()
    } else {
        relative_time(parse_timestamp(&chat.updated_at), now)
    };
    let project = chat.project_id.and_then(|id| projects.get(&id));
    [project.map(String::as_str), Some(when.as_str())]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

// Feedback inherits the mock's 120ms CSS-ease button transition and keyboard focus.
fn button(
    id: &'static str,
    label: &str,
    primary: bool,
    disabled: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let normal = if primary && !disabled {
        theme.text
    } else {
        gpui::transparent_black()
    };
    let hover = if disabled {
        normal
    } else if primary {
        crate::motion::mix(theme.text, theme.chrome, 0.12)
    } else {
        theme.hover
    };
    crate::motion::feedback(
        div()
            .id(id)
            .h(px(28.))
            .min_w(px(64.))
            .px(px(10.))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(if primary && !disabled {
                theme.text
            } else {
                theme.line_strong
            })
            .rounded(px(6.))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if primary {
                if disabled {
                    theme.muted
                } else {
                    theme.bg
                }
            } else {
                theme.text
            })
            .when(disabled, |s| s.opacity(0.5).cursor_default())
            .when(!disabled, |s| s.cursor_pointer()),
        normal,
        hover,
        hover,
        theme.motion,
    )
    .when(!disabled, |s| s.focus_border(theme.secondary))
    .child(label.to_owned())
}

/// A tag is a word or two: trimmed, at most 24 characters, and none when blank.
fn tag_value(text: &str) -> Option<String> {
    let tag: String = text.trim().chars().take(24).collect();
    let tag = tag.trim_end();
    (!tag.is_empty()).then(|| tag.to_owned())
}

fn field(
    label: &str,
    input: Entity<TextInput>,
    multiline: bool,
    busy: bool,
    theme: Theme,
    window: &Window,
    cx: &App,
) -> Div {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    let mut control = div()
        .h(px(if multiline { 112. } else { 28. }))
        .px(px(10.))
        .when(multiline, |s| s.py(px(6.)))
        .when(!multiline, |s| s.flex().items_center())
        .border_1()
        .border_color(if focused {
            theme.secondary
        } else {
            theme.line_strong
        })
        .rounded(px(6.))
        .text_size(px(13.));
    control = if busy {
        control.child(input.read(cx).text().to_owned())
    } else {
        control.child(input)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.secondary)
                .child(label.to_owned()),
        )
        .child(control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_bot_inherits_only_a_ready_exact_default_account() {
        use kanto_contracts::providers::{catalog::ModelProtocol, pools::ModelSelection};
        let select = |account: &str| ModelSelection::Direct {
            provider_id: "openai".into(),
            account_id: account.into(),
            model_id: "gpt".into(),
            protocol: ModelProtocol::OpenAiResponses,
        };
        let config: Configuration = serde_json::from_value(serde_json::json!({
            "revision": 1,
            "machine_name": null,
            "preferences": kanto_contracts::configuration::AppPreferences::default(),
            "agents": [{"id":"main","name":"Main","is_main_agent":true,
                "description":"","icon":"","provider":"","model":"",
                "default_thinking_variant":"","prompt":""}],
            "default_runtime": {"agent_id":"main","provider_id":"openai","model_id":"gpt",
                "thinking_variant":kanto_contracts::providers::ThinkingVariant::Default,
                "model_selection":select("codex")},
        }))
        .unwrap();
        let mut choice = ModelChoice {
            speeds: Vec::new(),
            selection: Some(select("other")),
            id: "gpt".into(),
            label: "GPT".into(),
            notice: None,
            account_label: None,
            stale: false,
            context_window: None,
            efforts: Vec::new(),
        };
        let signed_out = new_draft(Some(&config), std::slice::from_ref(&choice));
        assert!(signed_out.agent_id.is_empty());
        assert!(signed_out.model_selection.is_none());
        assert!(signed_out.model.is_empty() && signed_out.provider.is_empty());
        choice.selection = Some(select("codex"));
        let connected = new_draft(Some(&config), &[choice]);
        assert_eq!(connected.model_selection, Some(select("codex")));
        assert_eq!(
            (connected.provider.as_str(), connected.model.as_str()),
            ("openai", "gpt")
        );
    }

    #[test]
    fn delete_asks_only_about_the_projects_this_bot_made() {
        let project = |id, title: &str, made_by: Option<&str>| {
            kanto_contracts::conversations::sessions::StoredProject {
                made_by: made_by.map(str::to_owned),
                id,
                title: title.into(),
                location: None,
            }
        };
        let projects = [
            project(1, "Site", Some("scout")),
            project(2, "Notes", None),
            project(3, "Shop", Some("other")),
        ];
        assert_eq!(made_by(&projects, "scout"), ["Site"]);
        assert!(made_by(&projects, "nobody").is_empty());
    }

    #[test]
    fn a_started_chat_line_names_its_project_then_its_time() {
        let now = 1_000_000;
        let chat = |project_id, updated_at: &str| BotStartedChat {
            chat_id: 7,
            title: "Weekly check".into(),
            project_id,
            updated_at: updated_at.into(),
            running_since: None,
            queued: false,
        };
        let projects = HashMap::from([(4, "Site".to_owned())]);
        let four_minutes_ago = (now - 240).to_string();
        assert_eq!(
            chat_meta(&chat(Some(4), &four_minutes_ago), &projects, false, now),
            "Site · 4m"
        );
        assert_eq!(
            chat_meta(&chat(None, &four_minutes_ago), &projects, false, now),
            "4m"
        );
        assert_eq!(chat_meta(&chat(Some(9), ""), &projects, false, now), "");
        assert_eq!(
            chat_meta(&chat(Some(4), &four_minutes_ago), &projects, true, now),
            "Site · Running"
        );
    }

    #[test]
    fn a_tag_is_trimmed_kept_short_and_none_when_blank() {
        assert_eq!(tag_value("  Support "), Some("Support".to_owned()));
        assert_eq!(tag_value("   "), None);
        assert_eq!(tag_value(&"x".repeat(30)).map(|tag| tag.len()), Some(24));
    }

    #[gpui::test]
    fn new_look_changes_the_seed(cx: &mut gpui::TestAppContext) {
        let _runtime = crate::settings::tests::net_runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.open(None, window, cx);
            let before = page.editor.as_ref().unwrap().draft.avatar_seed.clone();
            page.new_look(cx);
            assert_ne!(
                page.editor.as_ref().unwrap().request(cx).avatar_seed,
                before
            );
        })
        .unwrap();
    }

    #[gpui::test]
    fn remove_picture_clears_the_custom_icon(cx: &mut gpui::TestAppContext) {
        let _runtime = crate::settings::tests::net_runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.open(None, window, cx);
            let editor = page.editor.as_mut().unwrap();
            editor.draft.icon = "data:image/jpeg;base64,aW1hZ2U=".into();
            editor.look.picture = Some(editor.draft.icon.clone());
            page.remove_picture(cx);
            let editor = page.editor.as_ref().unwrap();
            assert!(editor.request(cx).icon.is_empty());
            assert!(editor.look.picture.is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn bot_row_opens_its_identity_page(cx: &mut gpui::TestAppContext) {
        crate::settings::tests::runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.bots = Some(vec![serde_json::from_value(serde_json::json!({
                "id":"bot", "revision":7, "created_at":1, "name":"Reviewer", "icon":"agent",
                "instructions":"Read carefully", "agent_id":"coding", "provider":"p", "model":"m", "thinking_variant":""
            })).unwrap()]);
            page.open(Some(0), window, cx);
            assert_eq!(page.trail.read(cx).crumbs()[0].label.as_ref(), "Reviewer");
            assert_eq!(page.editor.as_ref().unwrap().name.read(cx).text(), "Reviewer");
            let _ = page.render(window, cx);
        }).unwrap();
    }

    #[gpui::test]
    fn save_requires_changes_a_name_and_a_runtime(cx: &mut gpui::TestAppContext) {
        let _runtime = crate::settings::tests::net_runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.open(None, window, cx);
            let editor = page.editor.as_ref().unwrap();
            assert!(!editor.can_save(false, cx));
            editor
                .name
                .update(cx, |input, cx| input.set_text("Reviewer", cx));
            assert!(editor.can_save(false, cx));
            assert!(!page.can_save(cx));
            assert!(!editor.can_save(true, cx));
            editor.name.update(cx, |input, cx| input.set_text("  ", cx));
            assert!(!editor.can_save(false, cx));
        })
        .unwrap();
    }

    #[gpui::test]
    fn identity_update_keeps_the_opened_revision_and_unshown_fields(cx: &mut gpui::TestAppContext) {
        crate::settings::tests::runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            let bot: Bot = serde_json::from_value(serde_json::json!({
                "id":"bot", "revision":7, "created_at":1, "name":"Reviewer", "icon":"agent", "avatar_seed":"face",
                "instructions":"Read carefully", "agent_id":"off-agent", "provider":"p", "model":"exact-model", "thinking_variant":"High",
                "engine":{"kind":"container", "network":true, "desktop":true}, "ask_first":[],
                "projects":[{"projectId":"project"}], "anyProject":true, "secrets":[{"id":"ssh-key"}]
            })).unwrap();
            let mut expected: NewBot =
                serde_json::from_value(serde_json::to_value(&bot).unwrap()).unwrap();
            // An update names the bot apart from its draft.
            expected.id = None;
            page.bots = Some(vec![bot]);
            page.open(Some(0), window, cx);
            let editor = page.editor.as_ref().unwrap();
            assert!(!editor.can_save(false, cx));
            editor.name.update(cx, |input, cx| input.set_text("Renamed", cx));
            expected.name = "Renamed".into();
            assert_eq!(editor.update_request(cx).unwrap(), UpdateBot { id: "bot".into(), expected_revision: 7, draft: expected });
        }).unwrap();
    }

    #[gpui::test]
    fn rejected_save_keeps_bot_edits_and_says_so_in_the_toast(cx: &mut gpui::TestAppContext) {
        let _runtime = crate::settings::tests::net_runtime(cx);
        cx.update(|cx| {
            crate::toast::install(cx);
        });
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.open(None, window, cx);
            page.editor
                .as_ref()
                .unwrap()
                .name
                .update(cx, |input, cx| input.set_text("Reviewer", cx));
            let sent = page.editor.as_ref().unwrap().request(cx);
            page.finish_save(sent, Err(ClientError::Offline), cx);
            let editor = page.editor.as_ref().unwrap();
            assert_eq!(editor.name.read(cx).text(), "Reviewer");
            assert_eq!(editor.save_error, None);
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't save this bot.")
            );
        })
        .unwrap();
    }

    #[gpui::test]
    fn rejected_remove_leaves_saved_bot(cx: &mut gpui::TestAppContext) {
        crate::settings::tests::runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            let bot: Bot = serde_json::from_value(serde_json::json!({
                "id":"bot", "revision":7, "created_at":1, "name":"Reviewer", "icon":"agent",
                "instructions":"Read carefully", "agent_id":"coding", "provider":"p", "model":"m", "thinking_variant":""
            })).unwrap();
            page.bots = Some(vec![bot]);
            page.open(Some(0), window, cx);
            page.finish_remove(Err("private details".into()), cx);
            assert_eq!(page.bots.as_ref().unwrap()[0].id, "bot");
            assert_eq!(crate::toast::shown(cx).as_deref(), Some("Couldn't delete the bot."));
        }).unwrap();
    }
}
