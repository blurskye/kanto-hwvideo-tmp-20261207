//! One agent's page: one scroll, no tabs. Its name, then Use, When to use it (a subagent), Model,
//! its prompt stack with Re-read a file, and Tools. Agents have no face: the head is the name.
use super::model::{shown_effort, Pick};
use super::*;
use crate::settings::layout::{
    danger_button, footer, icon_button, input_box, note, outline_button, primary_action,
    primary_button, primary_button_off, row_icon, seg, switch, tall_box,
};
use crate::settings::prompt_stack::OpenMemory;
use crate::settings::{detail, modal};
use crate::theme::TEXT_SMALL;
use gpui::{App, Div, Focusable, FontWeight};
use kanto_contracts::configuration::{AGENT_TOOL_GROUPS, READ_ONLY_AGENT_TOOL_GROUPS};

const TOOL_MODES: [&str; 3] = ["All tools", "Read only", "Custom"];

/// The open menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Menu {
    More,
}

/// The open question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ask {
    Discard,
    LastChat,
    LastSubagent,
    Delete,
}

/// The open agent: its switches and picks, and the fields that hold its typed text.
pub(super) struct AgentEditor {
    /// Saved at least once; a new agent waits for Add agent.
    pub(super) added: bool,
    pub(super) draft: StoredAgent,
    /// A new agent as it opened, so leaving it unchanged discards nothing.
    pub(super) opened: StoredAgent,
    pub(super) name: Entity<TextInput>,
    pub(super) description: Entity<TextInput>,
    pub(super) prompt: Entity<TextInput>,
    pub(super) tail_path: Entity<TextInput>,
    /// An added agent's prompt stack; a new one writes its own words until it is added.
    pub(super) stack: Option<Entity<PromptStackEditor>>,
    /// A duplicate: the agent whose prompt stack it gets once it is added.
    pub(super) stack_from: Option<String>,
    pub(super) menu: Option<Menu>,
    pub(super) ask: Option<Ask>,
    pub(super) deletion: Option<AgentDeletion>,
    /// Custom stays chosen while its groups happen to match Read only.
    pub(super) custom_tools: bool,
    pub(super) pause: Option<Task<()>>,
    pub(super) saved_tick: Option<Task<()>>,
    pub(super) saving: bool,
    /// The draft whose save failed: it is not sent again until it changes.
    pub(super) failed: Option<StoredAgent>,
    pub(super) error: Option<&'static str>,
    /// The re-read path last looked up in the projects, and whether none of them has it.
    tail_checked: Option<String>,
    pub(super) tail_missing: bool,
    tail_check: Option<Task<()>>,
    _changes: Vec<Subscription>,
}

impl AgentEditor {
    /// The draft with what is typed in its fields, trimmed as it saves.
    pub(super) fn current(&self, cx: &App) -> StoredAgent {
        let mut agent = self.draft.clone();
        agent.name = self.name.read(cx).text().trim().to_owned();
        agent.description = self.description.read(cx).text().trim().to_owned();
        agent.prompt = self.prompt.read(cx).text().to_owned();
        if let Some(tail) = &mut agent.tail {
            tail.path = self.tail_path.read(cx).text().trim().to_owned();
        }
        agent
    }
}

/// After the path rests this long, the projects are asked whether they have it.
const TAIL_CHECK_PAUSE: Duration = Duration::from_millis(400);

/// No registered project has the file: every one answered and none has it. A project that
/// couldn't be asked keeps the line quiet.
pub(super) fn tail_missing(answers: &[Result<bool, ClientError>]) -> bool {
    answers.iter().all(|answer| matches!(answer, Ok(false)))
}

impl AgentsPage {
    /// Looks the file to re-read up in the projects whenever its path changes; render calls it.
    pub(super) fn sync_tail_check(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let path = editor
            .draft
            .tail
            .as_ref()
            .map(|_| editor.tail_path.read(cx).text().trim().to_owned())
            .filter(|path| TailFile::valid_path(path));
        if path == editor.tail_checked {
            return;
        }
        editor.tail_checked = path.clone();
        editor.tail_missing = false;
        let Some(path) = path else {
            editor.tail_check = None;
            return;
        };
        let connection = self.session.connection.clone();
        editor.tail_check = Some(crate::net::run_owned(
            cx,
            async move {
                tokio::time::sleep(TAIL_CHECK_PAUSE).await;
                let projects = connection.projects().await?;
                let mut answers = Vec::with_capacity(projects.len());
                for project in &projects {
                    answers.push(connection.prompt_file_exists(&project.id, &path).await);
                }
                Ok::<_, ClientError>(tail_missing(&answers))
            },
            |page: &mut Self, result, cx| {
                if let Some(editor) = &mut page.editor {
                    editor.tail_missing = result.unwrap_or(false);
                    cx.notify();
                }
            },
        ));
    }
}

fn all_groups() -> Vec<String> {
    AGENT_TOOL_GROUPS
        .iter()
        .map(|(id, _)| (*id).to_owned())
        .collect()
}

fn read_only_groups() -> Vec<String> {
    READ_ONLY_AGENT_TOOL_GROUPS
        .iter()
        .map(|id| (*id).to_owned())
        .collect()
}

/// All tools (no list), Read only (exactly the read-only groups), else Custom.
pub(super) fn tool_mode(tools: Option<&[String]>) -> usize {
    match tools {
        None => 0,
        Some(list)
            if list.len() == READ_ONLY_AGENT_TOOL_GROUPS.len()
                && READ_ONLY_AGENT_TOOL_GROUPS
                    .iter()
                    .all(|id| list.iter().any(|tool| tool == id)) =>
        {
            1
        }
        Some(_) => 2,
    }
}

/// Turns one group on or off; an agent with every tool starts from all groups. Names that are
/// not groups stay as they were saved.
pub(super) fn set_group(tools: &mut Option<Vec<String>>, group: &str, on: bool) {
    let list = tools.get_or_insert_with(all_groups);
    list.retain(|tool| tool != group);
    if on {
        list.push(group.to_owned());
    }
}

fn tool_icon(group: &str) -> &'static str {
    match group {
        "read" => icons::KIT_FILE,
        "edit" => icons::KIT_EDIT,
        "shell" => icons::KIT_TERMINAL,
        "web" => icons::KIT_SEARCH,
        "browser" => icons::KIT_GLOBE,
        "subagents" => icons::KIT_USERS,
        _ => icons::KIT_PLUG,
    }
}

/// A label above its control, and a quiet hint under it.
fn field(
    label: &'static str,
    hint: Option<&'static str>,
    control: impl IntoElement,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.secondary)
                .child(label),
        )
        .child(control)
        .when_some(hint, |s, hint| s.child(note(hint, theme)))
}

impl AgentsPage {
    pub(super) fn new_editor(
        &mut self,
        agent: StoredAgent,
        added: bool,
        cx: &mut Context<Self>,
    ) -> AgentEditor {
        let placeholder = if added { "Name" } else { "Name your agent" };
        let name = cx.new(|cx| TextInput::new(cx, placeholder, false, false).faint_placeholder());
        let description = cx.new(|cx| {
            let hint = "When other agents should hand it work, like “Reviews code after a change”";
            TextInput::new(cx, hint, true, false).faint_placeholder()
        });
        let prompt =
            cx.new(|cx| TextInput::new(cx, "What it should do", true, false).faint_placeholder());
        let tail_path =
            cx.new(|cx| TextInput::new(cx, "tail.md", false, false).faint_placeholder());
        name.update(cx, |input, cx| input.set_text(&agent.name, cx));
        description.update(cx, |input, cx| input.set_text(&agent.description, cx));
        prompt.update(cx, |input, cx| input.set_text(&agent.prompt, cx));
        let path = agent
            .tail
            .as_ref()
            .map_or("tail.md", |tail| tail.path.as_str());
        tail_path.update(cx, |input, cx| input.set_text(path, cx));
        let stack = added.then(|| {
            let session = self.session.clone();
            let trail = self.trail.clone();
            let owner = StackOwner::Agent(agent.id.clone());
            let name = stack_name(&agent.name);
            let own = prompt.clone();
            cx.new(|cx| PromptStackEditor::new(session, owner, name, Page::Agents, trail, own, cx))
        });
        let mut changes: Vec<Subscription> = [
            name.clone(),
            description.clone(),
            prompt.clone(),
            tail_path.clone(),
        ]
        .into_iter()
        .map(|input| {
            cx.subscribe(
                &input,
                |page: &mut Self, _, event: &InputEvent, cx| match event {
                    InputEvent::Changed => page.typed(cx),
                    InputEvent::Submit => page.flush(cx),
                    _ => {}
                },
            )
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
        }
        let mut editor = AgentEditor {
            added,
            draft: agent.clone(),
            opened: agent,
            name,
            description,
            prompt,
            tail_path,
            stack,
            stack_from: None,
            menu: None,
            ask: None,
            deletion: None,
            custom_tools: false,
            pause: None,
            saved_tick: None,
            saving: false,
            failed: None,
            error: None,
            tail_checked: None,
            tail_missing: false,
            tail_check: None,
            _changes: changes,
        };
        editor.opened = editor.current(cx);
        editor
    }

    /// Shows the agent as saved, dropping what was waiting.
    pub(super) fn reset_editor(&mut self, agent: StoredAgent, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let path = agent
            .tail
            .as_ref()
            .map_or("tail.md", |tail| tail.path.as_str());
        for (input, text) in [
            (&editor.name, agent.name.as_str()),
            (&editor.description, agent.description.as_str()),
            (&editor.prompt, agent.prompt.as_str()),
            (&editor.tail_path, path),
        ] {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
        let name = agent.name.clone();
        editor.draft = agent;
        editor.failed = None;
        editor.error = None;
        editor.custom_tools = false;
        editor.pause = None;
        self.trail
            .update(cx, |trail, cx| trail.rename(Page::Agents, name, cx));
        cx.notify();
    }

    pub(super) fn set_menu(&mut self, menu: Option<Menu>, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.menu = menu;
        }
        cx.notify();
    }

    pub(super) fn dismiss_ask(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            if editor.ask.take() == Some(Ask::Discard) {
                self.trail
                    .update(cx, |trail, _| trail.set_discard_destination(None));
            }
        }
        cx.notify();
    }

    fn with_draft(&mut self, change: impl FnOnce(&mut AgentEditor), cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            change(editor);
        }
        self.changed(cx);
    }

    pub(super) fn pick_model(&mut self, pick: Option<Pick>, cx: &mut Context<Self>) {
        self.with_draft(|editor| Pick::apply(pick, &mut editor.draft), cx);
    }

    pub(super) fn pick_effort(&mut self, effort: String, cx: &mut Context<Self>) {
        self.with_draft(|editor| editor.draft.default_thinking_variant = effort, cx);
    }

    pub(super) fn set_reread(&mut self, on: bool, cx: &mut Context<Self>) {
        let path = self
            .editor
            .as_ref()
            .map(|editor| editor.tail_path.read(cx).text().trim().to_owned());
        let path = path.filter(|path| !path.is_empty());
        if on && path.is_none() {
            if let Some(editor) = &self.editor {
                editor
                    .tail_path
                    .update(cx, |input, cx| input.set_text("tail.md", cx));
            }
        }
        self.with_draft(
            |editor| {
                editor.draft.tail = on.then(|| TailFile {
                    path: path.unwrap_or_else(|| "tail.md".to_owned()),
                    ..editor.opened.tail.clone().unwrap_or_default()
                });
            },
            cx,
        );
    }

    pub(super) fn set_tool_mode(&mut self, mode: usize, cx: &mut Context<Self>) {
        self.with_draft(
            |editor| {
                editor.custom_tools = mode == 2;
                editor.draft.tools = match mode {
                    0 => None,
                    1 => Some(read_only_groups()),
                    _ => Some(editor.draft.tools.clone().unwrap_or_else(all_groups)),
                };
            },
            cx,
        );
    }

    pub(super) fn set_tool(&mut self, group: &str, on: bool, cx: &mut Context<Self>) {
        self.with_draft(|editor| set_group(&mut editor.draft.tools, group, on), cx);
    }

    fn saved_name(&self, editor: &AgentEditor) -> String {
        self.saved_agent(&editor.draft.id)
            .map_or_else(|| editor.draft.name.clone(), |agent| agent.name.clone())
    }

    pub(super) fn agent_page(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let agent = editor.current(cx);
        let agents = self
            .saved
            .as_ref()
            .map_or(&[][..], |saved| saved.agents.as_slice());
        let found = problem(&agent, agents);
        let locked = self.saved.is_none() || self.busy;

        let focused = editor.name.read(cx).focus_handle(cx).is_focused(window);
        let title = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(detail::hero_name(editor.name.clone(), focused, theme))
            .child(
                div()
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.muted)
                    .child(roles(&agent)),
            );
        let mut end = Vec::new();
        if editor.saved_tick.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        if editor.added {
            end.push(self.more_menu(editor, theme, cx));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(detail::hero(None, title, end))
            .child(self.use_section(&agent, locked, theme, cx));
        if agent.is_subagent {
            let when = tall_box(editor.description.clone(), theme)
                .min_h(px(72.))
                .h(px(72.));
            body = body.child(compact_section("When to use it", div(), when, theme));
        }
        body = body.child(self.model_section(&agent, theme, cx));
        body = body.child(match &editor.stack {
            Some(stack) => stack.clone().into_any_element(),
            None => {
                let words = tall_box(editor.prompt.clone(), theme).h(px(160.));
                field("Instructions", None, words, theme).into_any_element()
            }
        });
        body = body
            .child(self.reread(editor, &agent, locked, theme, cx))
            .child(self.tools_section(editor, &agent, theme, cx));

        let message = editor
            .error
            .or(found.filter(|_| editor.added || !agent.name.is_empty()));
        if let Some(message) = message {
            let mut line = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(alert(message.into(), theme)));
            if message == Self::CHANGED_ELSEWHERE {
                line = line
                    .child(outline_button("agent-reload", "Reload", theme).on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| page.reload_agent(cx)),
                    ));
            }
            body = body.child(line);
        }

        let buttons = (!editor.added).then(|| {
            let add = if self.busy {
                primary_action("agent-add", "Adding…", true, theme).into_any_element()
            } else if found.is_some() || locked {
                primary_button_off("agent-add", "Add agent", theme).into_any_element()
            } else {
                primary_button("agent-add", "Add agent", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.save(cx)))
                    .into_any_element()
            };
            footer()
                .child(outline_button("agent-cancel", "Cancel", theme).on_click(
                    cx.listener(|page, _: &ClickEvent, _, cx| page.request_close(None, cx)),
                ))
                .child(add)
                .into_any_element()
        });
        let dialog = self.ask_dialog(editor, theme, window, cx);
        div()
            .size_full()
            .child(detail::view(body, buttons, theme).id("agent-detail"))
            .children(dialog)
            .into_any_element()
    }

    /// ⋯ beside the name: Duplicate, and Delete.
    fn more_menu(&self, editor: &AgentEditor, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = editor.menu == Some(Menu::More);
        let trigger = icon_button("agent-menu", icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                page.set_menu((!open).then_some(Menu::More), cx)
            }));
        let name = self.saved_name(editor);
        let busy = self.busy || editor.saving;
        let menu = open.then(|| {
            crate::dropdown::surface(theme)
                .min_w(px(180.))
                .child(
                    crate::dropdown::row("agent-duplicate", theme)
                        .child(crate::dropdown::row_icon(icons::KIT_COPY, theme))
                        .child(crate::dropdown::label("Duplicate", None, theme))
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.duplicate(cx))),
                )
                .child(
                    crate::dropdown::row("agent-delete", theme)
                        .foreground(theme.danger, theme.danger, theme.danger)
                        .when(busy, |s| s.opacity(0.45))
                        .child(icons::icon(icons::KIT_TRASH, px(14.), theme.danger))
                        .child(crate::dropdown::label(
                            format!("Delete {name}"),
                            None,
                            theme,
                        ))
                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            if !busy {
                                page.ask_delete(cx);
                            }
                        })),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|page, _, _, cx| page.set_menu(None, cx)),
        )
    }

    fn use_section(
        &self,
        agent: &StoredAgent,
        locked: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let main = agent.is_main_agent;
        let sub = agent.is_subagent;
        let chats = switch("agent-use-chats", main, theme).when(!locked, |s| {
            s.on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.set_main(!main, cx)))
        });
        let delegated = switch("agent-use-subagent", sub, theme).when(!locked, |s| {
            s.on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.set_subagent(!sub, cx)))
        });
        let rows = card(theme)
            .child(
                row(theme, false)
                    .child(row_icon(icons::KIT_CHAT, theme))
                    .child(row_text("Use in chats", "Pick it in the composer", theme))
                    .child(chats),
            )
            .child(
                row(theme, true)
                    .child(row_icon(icons::KIT_USERS, theme))
                    .child(row_text(
                        "Use as a subagent",
                        "Other agents can hand it work",
                        theme,
                    ))
                    .child(delegated),
            );
        compact_section("Use", div(), rows, theme)
    }

    /// "Model": the composer's picker with Model and Effort, listing "Chat's model" first for
    /// a chat agent.
    fn model_section(&self, agent: &StoredAgent, theme: Theme, cx: &mut Context<Self>) -> Div {
        let meta = if agent.is_subagent {
            "What it runs on when it is handed work"
        } else {
            "Keep the chat's model, or give it its own"
        };
        let efforts = self.efforts(agent);
        let effort = shown_effort(&agent.default_thinking_variant, &efforts);
        let state = self.runtime_state(agent);
        self.runtime
            .update(cx, |picker, cx| picker.set_state(state, cx));
        let rows = card(theme).child(
            row(theme, true)
                .child(row_icon(icons::KIT_BRAIN, theme))
                .child(row_text("Model", meta, theme))
                .child(self.runtime.clone()),
        );
        let mut section =
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(compact_section("Model", div(), rows, theme));
        if !efforts.is_empty() && !efforts.iter().any(|listed| *listed == effort) {
            section = section.child(note(format!("This model doesn't list {effort}."), theme));
        }
        if self.model_missing(agent) {
            section = section.child(note("This model isn't available. Choose another.", theme));
        }
        section
    }

    /// Re-read a file, sent with the reminder prompt; its path once on.
    fn reread(
        &self,
        editor: &AgentEditor,
        agent: &StoredAgent,
        locked: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let on = agent.tail.is_some();
        let control = switch("agent-reread", on, theme).when(!locked, |s| {
            s.on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.set_reread(!on, cx)))
        });
        let meta = if on && editor.tail_missing {
            "File not found"
        } else {
            "A project file, sent with the reminder prompt"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                card(theme).child(
                    row(theme, true)
                        .child(row_icon(icons::KIT_FILE, theme))
                        .child(row_text("Re-read a file", meta, theme))
                        .child(control),
                ),
            )
            .when(on, |s| {
                let path = input_box(editor.tail_path.clone(), theme);
                s.child(field("File", Some("A path in the project"), path, theme))
            })
    }

    fn tools_section(
        &self,
        editor: &AgentEditor,
        agent: &StoredAgent,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let mode = if editor.custom_tools {
            2
        } else {
            tool_mode(agent.tools.as_deref())
        };
        let modes = seg(
            "agent-tools",
            &TOOL_MODES,
            Some(mode),
            theme,
            cx,
            |page, mode, cx| page.set_tool_mode(mode, cx),
        );
        let mut rows = card(theme).child(
            row(theme, mode != 2)
                .child(row_icon(icons::KIT_WRENCH, theme))
                .child(row_text("Can use", "", theme))
                .child(modes),
        );
        if mode == 2 {
            let allowed = agent.tools.clone().unwrap_or_else(all_groups);
            for (index, (group, label)) in AGENT_TOOL_GROUPS.into_iter().enumerate() {
                let on = allowed.iter().any(|tool| tool == group);
                let control = switch(("agent-tool", index), on, theme).on_click(
                    cx.listener(move |page, _: &ClickEvent, _, cx| page.set_tool(group, !on, cx)),
                );
                rows = rows.child(
                    row(theme, index + 1 == AGENT_TOOL_GROUPS.len())
                        .child(row_icon(tool_icon(group), theme))
                        .child(row_text(label, "", theme))
                        .child(control),
                );
            }
        }
        compact_section("Tools", div(), rows, theme)
    }

    fn ask_dialog(
        &self,
        editor: &AgentEditor,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ask = editor.ask?;
        let (title, text, action) = match ask {
            Ask::Discard => (
                "Discard this agent?".to_owned(),
                "It hasn't been added yet.".to_owned(),
                "Discard",
            ),
            Ask::LastChat => (
                "Turn off the last chat agent?".to_owned(),
                "New chats won't have an agent to run.".to_owned(),
                "Turn off",
            ),
            Ask::LastSubagent => (
                "Turn off the last subagent?".to_owned(),
                "Agents won't be able to delegate work.".to_owned(),
                "Turn off",
            ),
            Ask::Delete => (
                format!("Delete {}?", self.saved_name(editor)),
                deletion_text(editor.deletion.as_ref()),
                "Delete",
            ),
        };
        let cancel = outline_button("agent-ask-cancel", "Cancel", theme)
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.dismiss_ask(cx)));
        let confirm = danger_button("agent-ask-confirm", action, theme).on_click(cx.listener(
            move |page, _: &ClickEvent, _, cx| match ask {
                Ask::Discard => page.discard(cx),
                Ask::Delete => page.delete(cx),
                Ask::LastChat | Ask::LastSubagent => page.turn_off(cx),
            },
        ));
        let buttons = footer().child(cancel).child(confirm);
        Some(if text.is_empty() {
            modal::confirm(&title, buttons, theme, window, cx, Self::dismiss_ask)
        } else {
            let text = div()
                .text_size(px(TEXT_BASE))
                .text_color(theme.secondary)
                .child(text);
            modal::render(&title, text, buttons, theme, window, cx, Self::dismiss_ask)
        })
    }
}
