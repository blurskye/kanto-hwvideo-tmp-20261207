//! Agents: the agent profiles the daemon's configuration holds. The page lists them, and one opens
//! as its own page: what it is used for, when other agents hand it work, its model and effort, its
//! prompt stack with a file to re-read, and its tools. An added agent saves as you go; a new one
//! keeps Cancel / Add agent. Duplicate and Delete sit in the ⋯ menu, and deleting moves its bots
//! and chats to the agent that takes over.

mod editor;
mod model;
#[cfg(test)]
mod tests;

use super::layout::{alert, card, chevron, compact_section, empty, row, row_text, run};
use super::{
    catalog::Page,
    detail::{Trail, TrailEvent},
    models::{read_labeled_catalogs, retry_read, watch_model_changes, LabeledCatalog},
    prompt_stack::{OpenPrompt, PromptStackEditor},
};
use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme, TEXT_BASE};
use editor::{AgentEditor, Ask};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Entity, EventEmitter, Render, Subscription,
    Task, Window,
};
use kanto_client::projects::ProjectConnection;
use kanto_client::prompts::PromptConnection;
use kanto_client::providers::pools::PoolsConnection;
use kanto_client::tasks::TaskControlConnection;
use kanto_client::{configuration::ConfigurationConnection, connection::ClientError};
use kanto_contracts::configuration::{
    AgentDeletion, Configuration, DeleteAgent, DeletedAgent, StoredAgent, TailFile,
    MAX_AGENT_NAME_BYTES,
};
use kanto_contracts::prompts::{SaveStack, StackOwner};
use kanto_contracts::providers::inventory::find_provider;
use kanto_contracts::providers::pools::{ListPools, ModelSelection, PoolView};
use kanto_frontend_shared::presentation::agents as rules;
use model::has_own_model;
use std::time::Duration;

/// Typing saves after this pause; a switch or a pick saves at once.
const TYPING_PAUSE: Duration = Duration::from_millis(600);
/// How long "Saved" shows after a change lands.
const SAVED_FOR: Duration = Duration::from_millis(1600);

/// The name an agent's prompt stack uses for it.
fn stack_name(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        "This agent".into()
    } else {
        name.to_owned()
    }
}

/// What stops an agent being saved, as the page says it.
pub(super) fn problem(agent: &StoredAgent, agents: &[StoredAgent]) -> Option<&'static str> {
    let name = agent.name.trim();
    let taken = agents.iter().any(|other| {
        other.id != agent.id && other.name.trim().to_lowercase() == name.to_lowercase()
    });
    if name.is_empty() {
        Some("Give it a name.")
    } else if taken {
        Some("That name is taken.")
    } else if name.len() > MAX_AGENT_NAME_BYTES {
        Some("Use a shorter name.")
    } else if agent.is_subagent && !has_own_model(agent) {
        Some("Subagents need a model or a pool.")
    } else if agent
        .tail
        .as_ref()
        .is_some_and(|tail| !TailFile::valid_path(&tail.path))
    {
        Some("Use a file inside the project.")
    } else if agent.description.len() > 8192 {
        Some("Use a shorter description.")
    } else {
        None
    }
}

/// "Chats · Subagent", or "Not in use".
pub(super) fn roles(agent: &StoredAgent) -> String {
    let mut parts = Vec::new();
    if agent.is_main_agent {
        parts.push("Chats");
    }
    if agent.is_subagent {
        parts.push("Subagent");
    }
    if parts.is_empty() {
        "Not in use".into()
    } else {
        parts.join(" · ")
    }
}

/// What deleting moves, as the confirmation says it.
pub(super) fn deletion_text(deletion: Option<&AgentDeletion>) -> String {
    let Some(deletion) = deletion else {
        return String::new();
    };
    let heir = deletion.successor.as_ref().map(|s| s.name.as_str());
    match (heir, deletion.bot_count) {
        (Some(heir), 1) => format!("Its bot moves to {heir}."),
        (Some(heir), n) if n > 1 => format!("Its {n} bots move to {heir}."),
        (None, 1) => "Its bot has no agent to move to.".into(),
        (None, n) if n > 1 => format!("Its {n} bots have no agent to move to."),
        (Some(heir), _) => format!("Chats using it move to {heir}."),
        (None, _) => String::new(),
    }
}

/// The saved configuration with one agent put in, or replaced.
fn with_agent(saved: &Configuration, agent: StoredAgent) -> Configuration {
    let mut next = saved.clone();
    match next.agents.iter_mut().find(|other| other.id == agent.id) {
        Some(slot) => *slot = agent,
        None => next.agents.push(agent),
    }
    next
}

impl EventEmitter<OpenPrompt> for AgentsPage {}
impl EventEmitter<super::prompt_stack::OpenMemory> for AgentsPage {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AddAction {
    New,
    Duplicate,
}

impl AddAction {
    fn failure(self) -> &'static str {
        match self {
            Self::New => AgentsPage::ADD_ERROR,
            Self::Duplicate => AgentsPage::DUPLICATE_ERROR,
        }
    }
}

/// The Agents page: the saved profiles, and one of them open as its own page.
pub struct AgentsPage {
    session: Session,
    /// The configuration as saved. Its revision is the one a save must name.
    saved: Option<Configuration>,
    editor: Option<AgentEditor>,
    trail: Entity<Trail>,
    _trail_changes: Subscription,
    /// Adding, duplicating or deleting is on its way.
    busy: bool,
    load_failed: bool,
    watch: Option<Task<()>>,
    catalogs: Vec<LabeledCatalog>,
    catalogs_loading: bool,
    catalogs_pending: bool,
    /// The catalogs and pools were read at least once, so a missing model is known.
    catalogs_read: bool,
    pools: Vec<PoolView>,
    /// The composer's runtime picker with Model and Effort, over the open agent.
    runtime: Entity<crate::composer::Composer>,
    _runtime_picks: Subscription,
}

impl AgentsPage {
    pub(super) const ADD_LABEL: &'static str = "Add agent";
    const ADD_ERROR: &'static str = "Couldn't add the agent.";
    const DUPLICATE_ERROR: &'static str = "Couldn't duplicate the agent.";
    const SAVE_ERROR: &'static str = "Couldn't save this agent.";
    const STACK_COPY_ERROR: &'static str = "Couldn't copy its prompts.";
    const DELETE_ERROR: &'static str = "Couldn't delete this agent.";
    const CHANGED_ELSEWHERE: &'static str = "Agents changed elsewhere.";

    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_none() {
            self.watch = Some(watch_model_changes(&self.session, Self::refresh, cx));
        }
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
        self.reload_catalogs(cx);
    }

    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        // A crumb above the agent closes it; what was typed saves first.
        let changes = cx.subscribe(&trail, |page, _, event: &TrailEvent, cx| {
            if matches!(
                event,
                TrailEvent::Close {
                    page: Page::Agents,
                    depth: 1,
                }
            ) {
                page.leave_editor(cx);
            }
        });
        let runtime = cx.new(crate::composer::Composer::model_field);
        let picks = cx.subscribe(&runtime, Self::runtime_event);
        Self {
            session,
            saved: None,
            editor: None,
            trail,
            _trail_changes: changes,
            busy: false,
            load_failed: false,
            watch: None,
            catalogs: Vec::new(),
            catalogs_loading: false,
            catalogs_pending: false,
            catalogs_read: false,
            pools: Vec::new(),
            runtime,
            _runtime_picks: picks,
        }
    }

    /// Reads the configuration, and with it the profiles.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                retry_read(|| connection.load_configuration())
                    .await
                    .map_err(|_| String::new())
            },
            Self::finish_reload,
        );
    }

    fn finish_reload(&mut self, result: Result<Configuration, String>, cx: &mut Context<Self>) {
        match result {
            Ok(configuration) => self.show(configuration, cx),
            Err(_) => self.load_failed = self.saved.is_none(),
        }
        cx.notify();
    }

    /// Takes a newer configuration. An open agent with nothing waiting to save follows it; one
    /// with edits keeps them for its next save.
    fn show(&mut self, configuration: Configuration, cx: &mut Context<Self>) {
        self.load_failed = false;
        if self
            .saved
            .as_ref()
            .is_some_and(|saved| saved.revision > configuration.revision)
        {
            return;
        }
        let before = self.saved.replace(configuration);
        cx.notify();
        let Some(editor) = &self.editor else {
            return;
        };
        if !editor.added || editor.saving || editor.pause.is_some() {
            return;
        }
        let id = editor.draft.id.clone();
        let was = before.and_then(|saved| saved.agents.into_iter().find(|a| a.id == id));
        let now = self.saved_agent(&id).cloned();
        if was.as_ref() == Some(&editor.current(cx)) && now != was {
            match now {
                Some(agent) => self.reset_editor(agent, cx),
                None => self.drop_editor(cx),
            }
        }
    }

    fn saved_agent(&self, id: &str) -> Option<&StoredAgent> {
        self.saved
            .as_ref()
            .and_then(|saved| saved.agents.iter().find(|agent| agent.id == id))
    }

    /// The agent new chats start with.
    fn default_agent(&self) -> Option<&str> {
        let saved = self.saved.as_ref()?;
        saved
            .default_runtime
            .as_ref()
            .map(|selection| selection.agent_id.as_str())
            .filter(|id| !id.is_empty())
            .or_else(|| {
                kanto_contracts::configuration::default_main_agent_id(
                    saved
                        .agents
                        .iter()
                        .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
                )
            })
    }

    /// Opens a saved agent as its own page.
    fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(agent) = self.saved_agent(id).cloned() else {
            return;
        };
        self.leave_editor(cx);
        let name = agent.name.clone();
        self.editor = Some(self.new_editor(agent, true, cx));
        self.trail
            .update(cx, |trail, cx| trail.open(Page::Agents, name, cx));
        cx.notify();
    }

    /// Opens a new agent's page; it is saved only by Add agent.
    fn open_draft(&mut self, agent: StoredAgent, cx: &mut Context<Self>) {
        let reopened = self.editor.is_some();
        self.leave_editor(cx);
        self.editor = Some(self.new_editor(agent, false, cx));
        self.trail.update(cx, |trail, cx| {
            if reopened && trail.on(Page::Agents).next().is_some() {
                trail.back_to(Page::Agents, 1, cx);
                trail.rename(Page::Agents, "New agent", cx);
            } else {
                trail.open(Page::Agents, "New agent", cx);
            }
        });
        cx.notify();
    }

    /// Asks the daemon for an id, then opens a new agent, or a copy of the open one.
    fn create(&mut self, source: Option<StoredAgent>, cx: &mut Context<Self>) {
        if self.busy || self.saved.is_none() {
            return;
        }
        let action = if source.is_some() {
            AddAction::Duplicate
        } else {
            AddAction::New
        };
        self.busy = true;
        let from = source.as_ref().map(|agent| agent.id.clone());
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                if super::capture_settings_failures() {
                    return Err(String::new());
                }
                connection
                    .task_operation_id()
                    .await
                    .map_err(|_| String::new())
            },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(allocated) => {
                        let id = rules::new_agent_id(&allocated);
                        let agent = match source {
                            Some(copy) => StoredAgent {
                                id,
                                name: format!("{} copy", copy.name.trim()),
                                ..copy
                            },
                            None => new_agent(id),
                        };
                        page.open_draft(agent, cx);
                        if let Some(editor) = &mut page.editor {
                            editor.stack_from = from;
                        }
                    }
                    Err(_) => crate::toast::show(action.failure(), cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Duplicate in the ⋯ menu: what was typed saves, then a copy opens unsaved.
    fn duplicate(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.menu = None;
        let copy = editor.current(cx);
        self.flush(cx);
        self.create(Some(copy), cx);
    }

    /// Typing saves an added agent after a pause.
    fn typed(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut().filter(|editor| editor.added) else {
            cx.notify();
            return;
        };
        editor.pause = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let _ = page.update(cx, |page, cx| {
                if let Some(editor) = &mut page.editor {
                    editor.pause = None;
                }
                page.save(cx);
            });
        }));
        cx.notify();
    }

    /// A switch or a pick changed the draft: an added agent saves now.
    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(|editor| editor.added) {
            self.flush(cx);
        }
        cx.notify();
    }

    /// Saves what is waiting now.
    fn flush(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut().filter(|editor| editor.added) {
            editor.pause = None;
            self.save(cx);
        }
    }

    /// Sends an added agent's change, or adds a new one, under the saved revision.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.saved.clone() else {
            return;
        };
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.saving || (!editor.added && self.busy) {
            return;
        }
        let agent = editor.current(cx);
        let base = saved.agents.iter().find(|a| a.id == agent.id).cloned();
        let unchanged = editor.added && base.as_ref() == Some(&agent);
        if unchanged || editor.failed.as_ref() == Some(&agent) {
            return;
        }
        if problem(&agent, &saved.agents).is_some() {
            cx.notify();
            return;
        }
        let adding = !editor.added;
        editor.saving = true;
        editor.error = None;
        if adding {
            self.busy = true;
        }
        let connection = self.session.connection.clone();
        let sent = agent.clone();
        let pending = crate::net::spawn(cx, async move {
            if super::capture_settings_failures() {
                return Err(ClientError::InvalidRequest);
            }
            match connection
                .save_configuration(with_agent(&saved, agent.clone()))
                .await
            {
                // Another change landed first. Unless it touched this agent, send this one
                // again on top of it.
                Err(ClientError::Conflict) => {
                    let latest = retry_read(|| connection.load_configuration()).await?;
                    if latest.agents.iter().find(|a| a.id == agent.id) != base.as_ref() {
                        return Err(ClientError::Conflict);
                    }
                    connection
                        .save_configuration(with_agent(&latest, agent))
                        .await
                }
                result => result,
            }
        });
        cx.spawn(async move |page, cx| {
            let result = pending.await;
            let _ = page.update(cx, |page, cx| page.finish_save(sent, adding, result, cx));
        })
        .detach();
        cx.notify();
    }

    /// An added duplicate gets the prompt stack of the agent it was copied from.
    fn copy_stack(&mut self, from: String, to: String, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move {
                let source = connection
                    .read_prompt_stack(StackOwner::Agent(from))
                    .await?;
                let target = connection
                    .read_prompt_stack(StackOwner::Agent(to.clone()))
                    .await?;
                connection
                    .save_prompt_stack(SaveStack {
                        expected_revision: target.revision,
                        owner: StackOwner::Agent(to),
                        stack: source.stack,
                    })
                    .await
            },
            |_: &mut Self, result, cx| {
                if result.is_err() {
                    crate::toast::show(Self::STACK_COPY_ERROR, cx);
                }
            },
        )
        .detach();
    }

    fn finish_save(
        &mut self,
        sent: StoredAgent,
        adding: bool,
        result: Result<Configuration, ClientError>,
        cx: &mut Context<Self>,
    ) {
        if adding {
            self.busy = false;
        }
        let open = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.draft.id == sent.id);
        match result {
            Ok(updated) => {
                let renamed = self.saved_agent(&sent.id).map(|a| &a.name) != Some(&sent.name);
                self.saved = Some(updated);
                if open && adding {
                    if let Some(from) = self
                        .editor
                        .as_mut()
                        .and_then(|editor| editor.stack_from.take())
                    {
                        self.copy_stack(from, sent.id.clone(), cx);
                    }
                    self.drop_editor(cx);
                } else if open {
                    if renamed {
                        let name = sent.name.clone();
                        self.trail
                            .update(cx, |trail, cx| trail.rename(Page::Agents, name, cx));
                    }
                    let editor = self.editor.as_mut().unwrap();
                    editor.saving = false;
                    editor.failed = None;
                    editor.saved_tick = Some(cx.spawn(async move |page, cx| {
                        cx.background_executor().timer(SAVED_FOR).await;
                        let _ = page.update(cx, |page, cx| {
                            if let Some(editor) = &mut page.editor {
                                editor.saved_tick = None;
                            }
                            cx.notify();
                        });
                    }));
                    // What was typed while this was on its way goes next.
                    if editor.pause.is_none() {
                        self.save(cx);
                    }
                }
            }
            Err(error) => {
                if let Some(editor) = self.editor.as_mut().filter(|_| open) {
                    editor.saving = false;
                    editor.failed = Some(sent);
                    if error == ClientError::Conflict {
                        editor.error = Some(Self::CHANGED_ELSEWHERE);
                    }
                }
                if error != ClientError::Conflict {
                    crate::toast::show(Self::SAVE_ERROR, cx);
                }
            }
        }
        cx.notify();
    }

    /// "Agents changed elsewhere." → Reload: reads the saved agents and shows this one as saved.
    fn reload_agent(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                retry_read(|| connection.load_configuration())
                    .await
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                let Ok(latest) = result else {
                    crate::toast::show("Couldn't reload the agents.", cx);
                    cx.notify();
                    return;
                };
                let id = page.editor.as_ref().map(|editor| editor.draft.id.clone());
                page.saved = Some(latest);
                match id.and_then(|id| page.saved_agent(&id).cloned()) {
                    Some(agent) => page.reset_editor(agent, cx),
                    None => page.drop_editor(cx),
                }
                cx.notify();
            },
        );
    }

    fn set_main(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let id = editor.draft.id.clone();
        let last = self.saved.as_ref().is_some_and(|saved| {
            saved
                .agents
                .iter()
                .all(|other| other.id == id || !other.is_main_agent)
        });
        if !on && editor.added && last {
            editor.ask = Some(Ask::LastChat);
            cx.notify();
            return;
        }
        editor.draft.is_main_agent = on;
        self.changed(cx);
    }

    fn set_subagent(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let last = self.saved.as_ref().is_some_and(|saved| {
            rules::is_last_subagent(
                saved
                    .agents
                    .iter()
                    .map(|agent| (agent.id.as_str(), agent.is_subagent)),
                &editor.draft.id,
            )
        });
        if !on && editor.added && last {
            editor.ask = Some(Ask::LastSubagent);
            cx.notify();
            return;
        }
        editor.draft.is_subagent = on;
        self.changed(cx);
    }

    /// "Turn off" in the last-agent questions.
    fn turn_off(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        match editor.ask.take() {
            Some(Ask::LastChat) => editor.draft.is_main_agent = false,
            Some(Ask::LastSubagent) => editor.draft.is_subagent = false,
            _ => return,
        }
        self.changed(cx);
    }

    /// "Delete <name>" in the ⋯ menu: asks first, with who takes over.
    fn ask_delete(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut().filter(|editor| editor.added) else {
            return;
        };
        editor.menu = None;
        editor.ask = Some(Ask::Delete);
        editor.deletion = None;
        let id = editor.draft.id.clone();
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.preview_agent_deletion(id).await },
            |page: &mut Self, result, cx| {
                if let (Some(editor), Ok(deletion)) = (&mut page.editor, result) {
                    if editor.ask == Some(Ask::Delete) {
                        editor.deletion = Some(deletion);
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        cx.notify();
    }

    /// Deletes at the machine's current revision; its bots and chats move to the agent the
    /// machine picks.
    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = self.editor.as_mut().filter(|editor| !editor.saving) else {
            return;
        };
        editor.ask = None;
        editor.error = None;
        editor.pause = None;
        let id = editor.draft.id.clone();
        self.busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                if super::capture_settings_failures() {
                    return Err(String::new());
                }
                let preview = connection
                    .preview_agent_deletion(id.clone())
                    .await
                    .map_err(|_| String::new())?;
                connection
                    .delete_agent(DeleteAgent {
                        id,
                        expected_revision: preview.revision,
                    })
                    .await
                    .map_err(|_| String::new())
            },
            Self::finish_delete,
        );
        cx.notify();
    }

    fn finish_delete(&mut self, result: Result<DeletedAgent, String>, cx: &mut Context<Self>) {
        self.busy = false;
        match result {
            Ok(deleted) => {
                self.saved = Some(deleted.configuration);
                self.drop_editor(cx);
            }
            Err(_) => crate::toast::show(Self::DELETE_ERROR, cx),
        }
        cx.notify();
    }

    /// Escape inside the page: a menu or a question closes first, then the prompt stack's own
    /// menus, then the agent's page.
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if editor.menu.is_some() || editor.ask.is_some() {
            editor.menu = None;
            if editor.ask.take() == Some(Ask::Discard) {
                self.trail
                    .update(cx, |trail, _| trail.set_discard_destination(None));
            }
            cx.notify();
            return true;
        }
        if let Some(stack) = editor.stack.clone() {
            // The full prompt is a crumb of its own, which Settings closes.
            if stack.read(cx).previewing() {
                return false;
            }
            if stack.update(cx, |stack, cx| stack.dismiss(cx)) {
                return true;
            }
        }
        self.request_close(None, cx);
        true
    }

    /// Back from the agent: an added agent saves what was typed and closes; a new one with
    /// changes asks first.
    pub(in crate::settings) fn request_close(
        &mut self,
        destination: Option<Page>,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = &mut self.editor else {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Agents, cx));
            return;
        };
        if let Some(stack) = editor.stack.clone() {
            if stack.read(cx).previewing() {
                self.trail
                    .update(cx, |trail, cx| trail.back_to(Page::Agents, 1, cx));
                if destination.is_none() {
                    return;
                }
            }
        }
        if self.busy {
            return;
        }
        let editor = self.editor.as_mut().unwrap();
        if !editor.added && editor.current(cx) != editor.opened {
            editor.menu = None;
            editor.ask = Some(Ask::Discard);
            self.trail
                .update(cx, |trail, _| trail.set_discard_destination(destination));
            cx.notify();
            return;
        }
        self.leave_editor(cx);
        self.trail
            .update(cx, |trail, cx| trail.close(Page::Agents, cx));
    }

    /// "Discard" for a new agent that was never added.
    fn discard(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.trail
            .update(cx, |trail, cx| trail.discard(Page::Agents, cx));
        cx.notify();
    }

    /// Leaves the open agent, saving what was typed.
    fn leave_editor(&mut self, cx: &mut Context<Self>) {
        self.runtime
            .update(cx, |picker, cx| picker.dismiss_menu(cx));
        if let Some(stack) = self.editor.as_ref().and_then(|editor| editor.stack.clone()) {
            stack.update(cx, |stack, cx| stack.flush(cx));
        }
        self.flush(cx);
        self.editor = None;
        cx.notify();
    }

    /// Closes the agent's page without saving, after it was added, deleted or removed elsewhere.
    fn drop_editor(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.trail
            .update(cx, |trail, cx| trail.close(Page::Agents, cx));
        cx.notify();
    }
}

/// A new agent: a subagent at Medium effort, until it is changed.
fn new_agent(id: String) -> StoredAgent {
    StoredAgent {
        id,
        name: String::new(),
        is_main_agent: false,
        is_subagent: true,
        description: String::new(),
        icon: "agent".to_owned(),
        provider: String::new(),
        model: String::new(),
        default_thinking_variant: "Medium".to_owned(),
        prompt: String::new(),
        tools: None,
        tail: None,
        model_selection: None,
    }
}

impl Render for AgentsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        self.sync_tail_check(cx);
        if let Some(stack) = self.editor.as_ref().and_then(|editor| editor.stack.clone()) {
            if stack.read(cx).previewing() {
                return stack.update(cx, |stack, cx| stack.preview_page(theme, cx));
            }
        }
        if self.editor.is_some() {
            return self.agent_page(theme, window, cx);
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(compact_section(
                "Agents",
                div(),
                self.agent_list(theme, cx),
                theme,
            ))
            .into_any_element()
    }
}

impl AgentsPage {
    /// One row per agent, then Add agent.
    fn agent_list(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(saved) = &self.saved else {
            if self.load_failed {
                return alert("Couldn't load agents.".into(), theme).into_any_element();
            }
            return div().into_any_element();
        };
        let mut list = card(theme);
        if saved.agents.is_empty() {
            list = list.child(
                empty("No agents yet", theme)
                    .border_b_1()
                    .border_color(theme.line),
            );
        }
        for (index, agent) in saved.agents.iter().enumerate() {
            list = list.child(self.agent_row(index, agent, theme, cx));
        }
        list.child(self.add_row(theme, cx)).into_any_element()
    }

    fn add_row(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = !self.busy;
        row(theme, true)
            .id("agent-add")
            .text_size(px(TEXT_BASE))
            .text_color(theme.secondary)
            .when(enabled, |s| {
                s.cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.create(None, cx)))
            })
            .when(!enabled, |s| s.opacity(0.45))
            .child(
                div()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icons::icon(icons::KIT_PLUS, px(15.), theme.muted)),
            )
            .child(
                div()
                    .child(Self::ADD_LABEL)
                    .debug_selector(|| Self::ADD_LABEL.into()),
            )
    }

    /// The name, then "Default · what it is for · its model · its effort"; Off when it is not
    /// in use, and a subagent's model problem.
    fn agent_row(
        &self,
        index: usize,
        agent: &StoredAgent,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = agent.id.clone();
        let flag = if !agent.is_main_agent && !agent.is_subagent {
            Some(super::schedules::chip("Off", None, theme))
        } else if agent.is_subagent && !has_own_model(agent) {
            Some(super::schedules::chip(
                "Needs a model",
                Some(theme.accent),
                theme,
            ))
        } else if agent.is_subagent && self.model_missing(agent) {
            Some(super::schedules::chip(
                "Model unavailable",
                Some(theme.accent),
                theme,
            ))
        } else {
            None
        };
        row(theme, false)
            .id(("agent-row", index))
            .cursor_pointer()
            .hover(move |style| style.bg(theme.hover))
            .active(move |style| style.bg(theme.hover))
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.open(&id, cx)))
            .child(row_text(agent.name.clone(), self.agent_meta(agent), theme))
            .children(flag)
            .child(chevron(theme))
    }

    fn agent_meta(&self, agent: &StoredAgent) -> String {
        let mut parts = Vec::new();
        if self.default_agent() == Some(agent.id.as_str()) {
            parts.push("Default".to_owned());
        }
        if agent.is_subagent {
            let line = agent
                .description
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty());
            parts.extend(line.map(str::to_owned));
        }
        if has_own_model(agent) {
            parts.push(self.selected_model_label(agent));
        }
        let efforts = self.efforts(agent);
        parts.push(model::shown_effort(
            &agent.default_thinking_variant,
            &efforts,
        ));
        parts.join(" · ")
    }
}
