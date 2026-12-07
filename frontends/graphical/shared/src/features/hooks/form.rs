use crate::{
    features::draft::{Activity, Edit},
    primitives::controls::{Button, Div, Input, Select, Textarea},
};
use dioxus::prelude::*;
use kanto_contracts::hooks::*;
use kanto_frontend_shared::presentation::tool_policy::BUILTIN_TOOLS;

#[derive(Clone, PartialEq)]
pub(super) struct Editor {
    pub id: String,
    pub expected_revision: i64,
    pub baseline: HookDraft,
    pub activity: Activity,
    pub saved_edit: Edit,
    pub name: String,
    pub event: HookEventKind,
    /// "machine", "project" or "bot", as the Where menu shows them.
    pub scope: String,
    /// The project directory or bot that `scope` names.
    pub scope_id: String,
    pub action: String,
    /// The project directory a file check reads. A command runs where the hook applies.
    pub directory: String,
    pub path: String,
    /// The program and its arguments, typed as one command line.
    pub command: String,
    pub cwd: String,
    pub secrets: String,
    pub bot: String,
    pub destination: String,
    pub tools: Vec<String>,
    /// File patterns, one per line.
    pub globs: String,
    // The text representation cannot recover embedded newlines in saved patterns.
    original_globs: Vec<String>,
    pub outcomes: Vec<HookOriginalOutcome>,
    /// Text as typed; it is checked when the hook is saved.
    pub timeout: String,
    /// Not shown in the form, so a saved order stays as it is.
    pub order: i32,
    pub required: bool,
    pub pending: bool,
    /// The last save failed, so the saved version can be compared.
    pub save_failed: bool,
    pub uncertain: Option<HookSaveRequest>,
}
impl Editor {
    pub fn new(id: String, expected_revision: i64, draft: HookDraft) -> Self {
        let (scope, scope_id) = match &draft.scope {
            HookScope::Machine => ("machine", String::new()),
            HookScope::Project { directory_id } => ("project", directory_id.clone()),
            HookScope::Bot { bot_id } => ("bot", bot_id.clone()),
        };
        let activity = Activity::default();
        let mut editor = Self {
            id,
            expected_revision,
            baseline: draft.clone(),
            saved_edit: activity.edit.clone(),
            activity,
            name: draft.name.clone(),
            event: draft.event,
            scope: scope.into(),
            scope_id,
            action: String::new(),
            directory: String::new(),
            path: String::new(),
            command: String::new(),
            cwd: ".".into(),
            secrets: "[]".into(),
            bot: String::new(),
            destination: String::new(),
            tools: draft.filter.tool_kinds.clone(),
            globs: draft.filter.file_globs.join("\n"),
            original_globs: draft.filter.file_globs.clone(),
            outcomes: draft.filter.outcomes.clone(),
            timeout: draft.timeout_seconds.to_string(),
            order: draft.order,
            required: draft.failure_policy == HookFailurePolicy::Required,
            pending: false,
            save_failed: false,
            uncertain: None,
        };
        match &draft.action {
            HookAction::Check {
                check: HookCheck::FileExists { directory_id, path },
            } => {
                editor.action = "exists".into();
                editor.directory = directory_id.clone();
                editor.path = path.clone();
            }
            HookAction::Check {
                check: HookCheck::FileRevisionUnchanged,
            } => editor.action = "revision".into(),
            HookAction::ConnectorNotification {
                bot_id,
                destination,
            } => {
                editor.action = "notify".into();
                editor.bot = bot_id.clone();
                editor.destination = serde_json::to_string_pretty(destination).unwrap();
            }
            HookAction::Command { command }
            | HookAction::ManagedFormatter { command }
            | HookAction::Check {
                check: HookCheck::Command { command },
            } => {
                editor.action = match draft.action {
                    HookAction::Command { .. } => "command",
                    HookAction::ManagedFormatter { .. } => "formatter",
                    _ => "check",
                }
                .into();
                editor.command = join_command(&command.executable, &command.arguments);
                editor.cwd = command.cwd.clone();
                editor.secrets = serde_json::to_string_pretty(&command.secrets).unwrap();
            }
        }
        editor
    }
    pub fn value(&self) -> Result<HookDraft, String> {
        let parse = |label: &str| {
            format!(
                "{label} must be a bounded typed JSON array. No script expressions are evaluated."
            )
        };
        let scope = match self.scope.as_str() {
            "project" => HookScope::Project {
                directory_id: self.scope_id.clone(),
            },
            "bot" => HookScope::Bot {
                bot_id: self.scope_id.clone(),
            },
            _ => HookScope::Machine,
        };
        let command = || -> Result<HookCommand, String> {
            let mut words = split_command(&self.command)?.into_iter();
            let executable = words.next().ok_or("Enter a command.")?;
            Ok(HookCommand {
                executable,
                arguments: words.collect(),
                cwd: self.cwd.clone(),
                secrets: serde_json::from_str(&self.secrets)
                    .map_err(|_| parse("Secret references"))?,
            })
        };
        let action = match self.action.as_str() {
            "command" => HookAction::Command {
                command: command()?,
            },
            "check" => HookAction::Check {
                check: HookCheck::Command {
                    command: command()?,
                },
            },
            "formatter" => HookAction::ManagedFormatter {
                command: command()?,
            },
            "revision" => HookAction::Check {
                check: HookCheck::FileRevisionUnchanged,
            },
            "notify" => HookAction::ConnectorNotification {
                bot_id: self.bot.clone(),
                destination: serde_json::from_str(&self.destination).map_err(|_| {
                    "Destination needs source_id, conversation_id, thread_id and direct."
                        .to_string()
                })?,
            },
            _ => HookAction::Check {
                check: HookCheck::FileExists {
                    directory_id: self.directory.clone(),
                    path: self.path.clone(),
                },
            },
        };
        Ok(HookDraft {
            schema_version: HOOK_SCHEMA_VERSION,
            name: self.name.clone(),
            event: self.event,
            scope,
            filter: HookFilter {
                command_patterns: Vec::new(),
                tool_kinds: if self.event.has_tool_filters() {
                    self.tools.clone()
                } else {
                    vec![]
                },
                file_globs: if self.event.has_tool_filters() {
                    if self.globs == self.original_globs.join("\n") {
                        self.original_globs.clone()
                    } else {
                        file_patterns(&self.globs)
                    }
                } else {
                    vec![]
                },
                outcomes: if self.event == HookEventKind::AfterTool {
                    self.outcomes.clone()
                } else {
                    vec![]
                },
            },
            action,
            timeout_seconds: self
                .timeout
                .trim()
                .parse()
                .map_err(|_| "Enter the timeout in seconds.".to_string())?,
            order: self.order,
            failure_policy: if self.required {
                HookFailurePolicy::Required
            } else {
                HookFailurePolicy::Warn
            },
        })
    }
    pub fn dirty(&self) -> bool {
        self.value().is_ok_and(|value| value != self.baseline) || self.expected_revision == 0
    }
    pub fn has_unsaved_changes(&self) -> bool {
        self.expected_revision == 0 || self.activity.edit != self.saved_edit
    }
    pub fn accepts(&self, submitted: &Edit) -> bool {
        self.activity.accepts(submitted)
    }
    /// A Needs you hook (no run is going, so no run's project) or one that uses secrets
    /// runs in one project; the server refuses any other scope.
    pub fn needs_project(&self) -> bool {
        self.event == HookEventKind::NeedsYou
            || serde_json::from_str::<Vec<serde_json::Value>>(&self.secrets)
                .is_ok_and(|secrets| !secrets.is_empty())
    }
    /// Puts a hook that must be for one project on the first project when it applies
    /// anywhere else; one already for a project keeps it.
    pub fn keep_in_project(&mut self, projects: &[(String, String)]) {
        if self.needs_project() && self.scope != "project" {
            self.scope = "project".into();
            self.scope_id = projects
                .first()
                .map(|(id, _)| id.clone())
                .unwrap_or_default();
        }
    }
}
/// Where a command runs: a hook for one project runs there on this computer; any other in
/// each run's project, with that run's access.
pub(super) fn runs_where(scope: &str) -> &'static str {
    if scope == "project" {
        "Commands aren't sandboxed. Files an agent can edit can change what runs with the machine's permissions."
    } else {
        "Runs in each run's project, with that run's access. A run without a project skips it, or doesn't start if it's required."
    }
}
pub(super) fn initial(project: Option<String>) -> HookDraft {
    HookDraft {
        schema_version: HOOK_SCHEMA_VERSION,
        name: "New hook".into(),
        event: HookEventKind::BeforeRun,
        scope: project
            .clone()
            .map_or(HookScope::Machine, |directory_id| HookScope::Project {
                directory_id,
            }),
        filter: HookFilter::default(),
        action: HookAction::Check {
            check: HookCheck::FileExists {
                directory_id: project.unwrap_or_default(),
                path: String::new(),
            },
        },
        timeout_seconds: 30,
        failure_policy: HookFailurePolicy::Required,
        order: 0,
    }
}
pub(super) const TEMPLATES: [(&str, &str, &str); 3] = [
    ("Lint after edits", "Check changed files", "edit"),
    ("Run tests before finishing", "Stop if tests fail", "check"),
    ("Message me when a run ends", "To a connected chat", "send"),
];
/// Each template sets its own event, action and fields, so the opened form agrees with its name.
pub(super) fn template_editor(
    id: String,
    project: Option<String>,
    template: Option<usize>,
) -> Editor {
    let mut editor = Editor::new(id, 0, initial(project));
    let Some(index) = template.filter(|i| *i < TEMPLATES.len()) else {
        return editor;
    };
    editor.name = TEMPLATES[index].0.into();
    match index {
        0 => {
            editor.event = HookEventKind::AfterFileEdit;
            editor.action = "command".into();
            editor.command = "bun run lint".into();
            editor.required = false;
        }
        1 => {
            editor.event = HookEventKind::BeforeSuccess;
            editor.action = "check".into();
            editor.command = "bun test".into();
            editor.timeout = "300".into();
            editor.required = true;
        }
        _ => {
            editor.event = HookEventKind::Finished;
            editor.action = "notify".into();
            editor.required = false;
        }
    }
    editor
}

/// Outcome checkboxes, in display order.
pub(super) const OUTCOMES: [(HookOriginalOutcome, &str); 4] = [
    (HookOriginalOutcome::Succeeded, "Succeeded"),
    (HookOriginalOutcome::Failed, "Failed"),
    (HookOriginalOutcome::Cancelled, "Cancelled"),
    (HookOriginalOutcome::Unknown, "Interrupted or unknown"),
];

/// Turns one outcome on or off and keeps the display order, so no outcome appears twice.
pub(super) fn with_outcome(
    current: &[HookOriginalOutcome],
    outcome: HookOriginalOutcome,
    on: bool,
) -> Vec<HookOriginalOutcome> {
    OUTCOMES
        .iter()
        .map(|(value, _)| *value)
        .filter(|value| {
            if *value == outcome {
                on
            } else {
                current.contains(value)
            }
        })
        .collect()
}

/// Plain words for the built-in tools. A name without a label shows as it is.
pub(super) fn tool_label(id: &str) -> &str {
    match id {
        "list_projects" => "List projects",
        "tool_search" => "Search tools",
        "glob" => "Find files",
        "grep" => "Search file contents",
        "file_read" => "Read files",
        "read_attachment" => "Read attachments",
        "file_patch" => "Edit files",
        "command_run" => "Run commands",
        "command_output" => "Read command output",
        "command_stop" => "Stop command",
        "todo_write" => "Todo list",
        "set_chat_project" => "Set chat project",
        "propose_plan" => "Propose plan",
        "create_project" => "Create project",
        "create_task" => "Create task",
        "subagent_start" => "Start subagent",
        "subagent_list" => "List subagents",
        "subagent_stop" => "Stop subagent",
        "subagent_message" => "Message subagent",
        "memory" => "Memory",
        "web_fetch" => "Read web pages",
        "ask_user" => "Ask you a question",
        other => other,
    }
}

/// Options for a Project or Bot menu. A saved ID that is no longer listed stays selectable,
/// so the menu never shows one choice while saving another.
pub(super) fn choices(
    listed: &[(String, String)],
    saved: &str,
    placeholder: &str,
    missing: &str,
) -> Vec<(String, String)> {
    let mut options = vec![(String::new(), placeholder.to_owned())];
    options.extend(listed.iter().cloned());
    if !saved.is_empty() && !listed.iter().any(|(id, _)| id == saved) {
        options.push((saved.to_owned(), missing.to_owned()));
    }
    options
}

/// One literal pattern per line; only empty lines are dropped.
fn file_patterns(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Splits a typed command line into words. Spaces separate words. Double quotes keep spaces
/// inside one word, and inside quotes `\"`, `\\`, `\n`, `\r` and `\t` stand for characters.
pub(crate) fn split_command(text: &str) -> Result<Vec<String>, String> {
    const UNCLOSED: &str = "Close the double quote in the command.";
    let mut words = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            return Ok(words);
        }
        let mut word = String::new();
        while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
            if c != '"' {
                word.push(c);
                continue;
            }
            loop {
                match chars.next() {
                    None => return Err(UNCLOSED.into()),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        None => return Err(UNCLOSED.into()),
                        Some('n') => word.push('\n'),
                        Some('r') => word.push('\r'),
                        Some('t') => word.push('\t'),
                        Some(escaped @ ('"' | '\\')) => word.push(escaped),
                        Some(other) => {
                            word.push('\\');
                            word.push(other);
                        }
                    },
                    Some(c) => word.push(c),
                }
            }
        }
        words.push(word);
    }
}

/// The command line that shows a saved program and its arguments. `split_command` reads it back
/// unchanged, including empty arguments, spaces and line breaks.
pub(crate) fn join_command(executable: &str, arguments: &[String]) -> String {
    std::iter::once(executable)
        .chain(arguments.iter().map(String::as_str))
        .map(quote_word)
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_word(word: &str) -> String {
    // A backslash outside quotes is an ordinary character, so `C:\bin\tool` stays plain.
    if !word.is_empty() && !word.contains(|c: char| c.is_whitespace() || c == '"') {
        return word.to_owned();
    }
    let mut quoted = String::from('"');
    for c in word.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

#[component]
pub(super) fn HookForm(
    mut editor: Signal<Editor>,
    active: bool,
    #[props(default = true)] compact: bool,
    projects: Vec<(String, String)>,
    bots: Vec<(String, String)>,
    on_back: EventHandler<()>,
) -> Element {
    let value = editor();
    let disabled = !active || value.pending;
    let gate = value.event.is_gate();
    let runs_command = matches!(value.action.as_str(), "command" | "check" | "formatter");
    let uses_project = value.action == "exists";
    let runs_where = runs_where(&value.scope);
    // Needs you hooks and hooks with secrets are for one project only.
    let one_project = value.needs_project();
    let event_projects = projects.clone();
    macro_rules! field { ($label:literal, $name:ident) => { rsx! { HookText { label: $label, value: value.$name.clone(), disabled,
        onchange: move |text| { let mut e = editor.write(); e.$name = text; e.activity.edited(); } } } }; }
    macro_rules! area { ($label:literal, $name:ident) => { rsx! { HookArea { label: $label, value: value.$name.clone(), disabled,
        onchange: move |text| { let mut e = editor.write(); e.$name = text; e.activity.edited(); } } } }; }
    let event_value = serde_json::to_string(&value.event)
        .unwrap()
        .trim_matches('"')
        .to_owned();
    rsx! {
        Div { class: if compact { "space-y-3" } else { "settings-hook-form" }, oncompositionstart: move |_| editor.write().activity.composition(true), oncompositionend: move |_| editor.write().activity.composition(false),
            if compact { Div { class: "flex items-center gap-3", Button { disabled: disabled || value.activity.composing, onclick: move |_| on_back.call(()), "Back" }, h2 { class: "m-0 text-lg", "Edit hook" } } }
            {field!("Name", name)}
            label { class: "grid gap-1 text-sm", "When"
                Select { class: "hooks-control", value: event_value.clone(), disabled, onchange: move |e: FormEvent| {
                    if let Ok(event) = serde_json::from_str::<HookEventKind>(&format!("\"{}\"", e.value())) {
                        let mut draft = editor.write();
                        draft.event = event;
                        if event.is_gate() { draft.outcomes.clear(); } else { draft.required = false; }
                        draft.keep_in_project(&event_projects);
                        draft.activity.edited();
                    }
                },
                    for event in HookEventKind::ALL {
                        { let id = serde_json::to_string(&event).unwrap().trim_matches('"').to_owned(); rsx! { option { selected: id == event_value, value: id, "{event.label()}" } } }
                    }
                }
            }
            label { class: "grid gap-1 text-sm", "Where"
                Select { class: "hooks-control", value: value.scope.clone(), disabled, onchange: move |e: FormEvent| { let mut d = editor.write(); d.scope = e.value(); d.scope_id = String::new(); d.activity.edited(); },
                    for (id, name) in [("machine", "Everywhere"), ("project", "One project"), ("bot", "One bot")].into_iter().filter(|(id, _)| !one_project || *id == "project" || *id == value.scope) { option { value: id, selected: value.scope == id, "{name}" } }
                }
            }
            if value.scope == "project" { label { class: "grid gap-1 text-sm", "Project"
                Select { class: "hooks-control", value: value.scope_id.clone(), disabled, onchange: move |e: FormEvent| { let mut d = editor.write(); d.scope_id = e.value(); d.activity.edited(); },
                    for (id, name) in choices(&projects, &value.scope_id, "Choose a project", "Project not found") { option { selected: id == value.scope_id, value: id, "{name}" } }
                }
            } }
            if value.scope == "bot" { label { class: "grid gap-1 text-sm", "Bot"
                Select { class: "hooks-control", value: value.scope_id.clone(), disabled, onchange: move |e: FormEvent| { let mut d = editor.write(); d.scope_id = e.value(); d.activity.edited(); },
                    for (id, name) in choices(&bots, &value.scope_id, "Choose a bot", "Bot not found") { option { selected: id == value.scope_id, value: id, "{name}" } }
                }
            } }
            label { class: "grid gap-1 text-sm", "Do"
                Select { class: "hooks-control", value: value.action.clone(), disabled, onchange: move |e: FormEvent| { let mut d = editor.write(); d.action = e.value(); d.activity.edited(); },
                    for (id, name) in [("exists", "Check: project file exists"), ("revision", "Check: file unchanged"), ("command", "Run a command"), ("check", "Check with a command"), ("formatter", "Format edited file"), ("notify", "Send a message")] {
                        option { value: id, selected: value.action == id, "{name}" }
                    }
                }
            }
            if uses_project { label { class: "grid gap-1 text-sm", "In project"
                Select { class: "hooks-control", value: value.directory.clone(), disabled, onchange: move |e: FormEvent| { let mut d = editor.write(); d.directory = e.value(); d.activity.edited(); },
                    for (id, name) in choices(&projects, &value.directory, "Choose a project", "Project not found") { option { selected: id == value.directory, value: id, "{name}" } }
                }
            } }
            if value.action == "exists" { {field!("File path (in project)", path)} }
            if runs_command {
                {field!("Command", command)}
                {field!("Working directory (in project)", cwd)}
                p { class: "text-xs text-kanto-muted", "{runs_where}" }
            }
            if value.action == "formatter" {
                p { class: "text-xs text-kanto-muted", "The first formatter that changes the file wins." }
            }
            if value.action == "notify" {
                label { class: "grid gap-1 text-sm", "Send through bot"
                    Select { class: "hooks-control", value: value.bot.clone(), disabled, onchange: move |e: FormEvent| { let mut d = editor.write(); d.bot = e.value(); d.activity.edited(); },
                        for (id, name) in choices(&bots, &value.bot, "Choose a bot", "Bot not found") { option { selected: id == value.bot, value: id, "{name}" } }
                    }
                }
                {area!("Allowed destination (source, conversation, thread, direct)", destination)}
            }
            if gate {
                label { class: "flex min-h-11 items-center gap-2", Input { r#type: "checkbox", checked: value.required, disabled,
                    onchange: move |e: FormEvent| { let mut d = editor.write(); d.required = e.checked(); d.activity.edited(); } }, "Stop if this fails" }
            }
            details { summary { "More options" }
                if value.event.has_tool_filters() {
                    Div { class: "grid gap-2",
                        span { class: "text-xs text-kanto-muted", "Tools (none = all)" }
                        Div { class: "hooks-check-grid",
                            for id in BUILTIN_TOOLS.iter().copied() {
                                label { class: "flex min-h-11 items-center gap-2", Input { r#type: "checkbox", checked: value.tools.iter().any(|tool| tool.as_str() == id), disabled,
                                    onchange: move |e: FormEvent| { let mut d = editor.write(); d.tools.retain(|tool| tool.as_str() != id); if e.checked() { d.tools.push(id.to_owned()); } d.activity.edited(); } },
                                    "{tool_label(id)}" }
                            }
                        }
                    }
                    {area!("Files (optional, one pattern per line)", globs)}
                }
                if runs_command { HookSecrets { editor, disabled, projects: projects.clone() } }
                if value.event == HookEventKind::AfterTool {
                    Div { class: "grid gap-2",
                        span { class: "text-xs text-kanto-muted", "Run result (none = any)" }
                        Div { class: "hooks-check-grid",
                            for (outcome, name) in OUTCOMES {
                                label { class: "flex min-h-11 items-center gap-2", Input { r#type: "checkbox", checked: value.outcomes.contains(&outcome), disabled,
                                    onchange: move |e: FormEvent| { let mut d = editor.write(); let next = with_outcome(&d.outcomes, outcome, e.checked()); d.outcomes = next; d.activity.edited(); } },
                                    "{name}" }
                            }
                        }
                    }
                }
                label { class: "grid gap-1 text-sm", "Timeout (seconds)"
                    Input { class: "hooks-control", r#type: "number", min: "1", max: "300", value: value.timeout.clone(), disabled,
                        oninput: move |e: FormEvent| { let mut d = editor.write(); d.timeout = e.value(); d.activity.edited(); } }
                }
            }
        }
    }
}

/// Cancel, Discard changes and Save. The desktop dialog shows these in its pinned footer.
#[component]
pub(super) fn HookActions(
    mut editor: Signal<Editor>,
    active: bool,
    #[props(default = true)] compact: bool,
    on_save: EventHandler<()>,
    on_back: EventHandler<()>,
) -> Element {
    let value = editor();
    let disabled = !active || value.pending;
    let save_label = if value.pending {
        "Saving…"
    } else if value.expected_revision == 0 {
        "Create"
    } else {
        "Save"
    };
    rsx! {
        Div { class: "flex flex-wrap justify-end gap-2",
            if !compact { Button { class: "kanto-button", disabled: disabled || value.activity.composing, onclick: move |_| on_back.call(()), "Cancel" } }
            Button { class: if compact { "" } else { "kanto-button" }, disabled: disabled || value.activity.composing, onclick: move |_| { let snapshot = editor().baseline; let id = editor().id; let revision = editor().expected_revision; editor.set(Editor::new(id, revision, snapshot)); }, "Discard changes" }
            Button { class: if compact { "" } else { "kanto-button settings-primary" }, disabled: disabled || value.activity.composing || !editor().dirty() || editor().uncertain.is_some(), onclick: move |_| on_save.call(()), "{save_label}" }
        }
    }
}

#[component]
fn HookText(
    label: &'static str,
    value: String,
    disabled: bool,
    #[props(default = "text")] input_type: &'static str,
    onchange: EventHandler<String>,
) -> Element {
    rsx! { label { class: "grid gap-1 text-sm", "{label}", Input { class: "hooks-control", r#type: input_type, value, disabled, oninput: move |e: FormEvent| onchange.call(e.value()) } } }
}
#[component]
fn HookArea(
    label: &'static str,
    value: String,
    disabled: bool,
    onchange: EventHandler<String>,
) -> Element {
    rsx! { label { class: "grid gap-1 text-sm", "{label}", Textarea { class: "hooks-control min-h-20 font-mono", rows: "3", value, disabled, spellcheck: "false", oninput: move |e: FormEvent| onchange.call(e.value()) } } }
}

#[component]
pub(super) fn HookSecrets(
    mut editor: Signal<Editor>,
    disabled: bool,
    #[props(default = true)] compact: bool,
    /// A hook with secrets moves to the first project when it applies anywhere else.
    projects: Vec<(String, String)>,
) -> Element {
    let value = editor.read().secrets.clone();
    let mut change = move |text: String| {
        let mut draft = editor.write();
        draft.secrets = text;
        draft.keep_in_project(&projects);
        draft.activity.edited();
    };
    if compact {
        return rsx! { HookArea { label: "Secrets", value, disabled, onchange: change } };
    }
    rsx! {
        label { class: "sk-field", span { "Secrets" }
            Textarea { class: "sk-input mono", rows: "3", value, disabled, spellcheck: "false",
                oninput: move |e: FormEvent| change(e.value()) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn templates_open_with_their_own_event_action_and_fields() {
        let lint = template_editor("lint".into(), Some("project".into()), Some(0));
        assert_eq!(lint.event, HookEventKind::AfterFileEdit);
        assert_eq!(lint.action, "command");
        assert_eq!(lint.command, "bun run lint");
        let draft = lint.value().unwrap();
        assert_eq!(draft.failure_policy, HookFailurePolicy::Warn);
        assert_eq!(lint.expected_revision, 0);
        assert!(lint.dirty());
        let HookAction::Command { command } = draft.action else {
            panic!("command expected")
        };
        assert_eq!(command.executable, "bun");
        assert_eq!(command.arguments, ["run", "lint"]);
        let tests = template_editor("tests".into(), Some("project".into()), Some(1));
        let draft = tests.value().unwrap();
        assert_eq!(draft.event, HookEventKind::BeforeSuccess);
        assert_eq!(draft.failure_policy, HookFailurePolicy::Required);
        assert_eq!(draft.timeout_seconds, 300);
        assert!(matches!(
            draft.action,
            HookAction::Check {
                check: HookCheck::Command { .. }
            }
        ));
        let notification = template_editor("notify".into(), None, Some(2));
        assert_eq!(notification.event, HookEventKind::Finished);
        assert_eq!(notification.action, "notify");
        assert!(
            notification.value().is_err(),
            "A connected destination must be chosen before saving"
        );
    }
    #[test]
    fn exact_arguments_crlf_unicode_and_a_b_a_edit_identity_survive() {
        let mut editor = Editor::new("h".into(), 1, initial(Some("project".into())));
        editor.action = "command".into();
        editor.command = r#"/bin/program "日本\r\n" é "" "a  b" "\n""#.into();
        let expected = editor.value().unwrap();
        let submitted = editor.activity.edit.clone();
        editor.name = "b".into();
        editor.activity.edited();
        editor.name = "New hook".into();
        editor.activity.edited();
        assert!(!editor.accepts(&submitted));
        let HookAction::Command { command } = expected.action else {
            panic!("command expected")
        };
        assert_eq!(command.executable, "/bin/program");
        assert_eq!(command.arguments, ["日本\r\n", "é", "", "a  b", "\n"]);
        editor.activity.composition(true);
        assert!(!editor.accepts(&editor.activity.edit));
    }
    #[test]
    fn command_line_reads_back_every_argument_exactly() {
        let arguments: Vec<String> = [
            "日本\r\n",
            "é",
            "",
            "a  b",
            "\n",
            "say \"hi\"",
            "C:\\dir\\x",
            "tab\there",
        ]
        .iter()
        .map(|argument| (*argument).to_owned())
        .collect();
        let line = join_command("/bin/program", &arguments);
        let words = split_command(&line).unwrap();
        assert_eq!(words[0], "/bin/program");
        assert_eq!(&words[1..], &arguments[..]);
        assert_eq!(split_command("  run   lint ").unwrap(), ["run", "lint"]);
        assert_eq!(
            join_command("C:\\bin\\tool.exe", &["--flag".to_owned()]),
            "C:\\bin\\tool.exe --flag"
        );
        assert!(split_command("echo \"open").is_err());
    }
    #[test]
    fn a_saved_hook_reads_back_as_the_same_draft() {
        let draft = HookDraft {
            schema_version: HOOK_SCHEMA_VERSION,
            name: "Format".into(),
            event: HookEventKind::AfterTool,
            scope: HookScope::Project {
                directory_id: "dir-1".into(),
            },
            filter: HookFilter {
                command_patterns: Vec::new(),
                tool_kinds: vec!["file_patch".into(), "command_run".into()],
                file_globs: vec![
                    " src/**/*.rs ".into(),
                    "tail\r".into(),
                    "line\nbreak".into(),
                ],
                outcomes: vec![HookOriginalOutcome::Succeeded, HookOriginalOutcome::Unknown],
            },
            action: HookAction::Command {
                command: HookCommand {
                    executable: "cargo".into(),
                    arguments: vec!["fmt".into(), "two words".into(), String::new()],
                    cwd: ".".into(),
                    secrets: vec![HookSecretBinding {
                        secret_id: "token".into(),
                        expected_revision: 2,
                        environment_name: "TOKEN".into(),
                    }],
                },
            },
            timeout_seconds: 20,
            failure_policy: HookFailurePolicy::Warn,
            order: 3,
        };
        let editor = Editor::new("h".into(), 4, draft.clone());
        assert_eq!(editor.value().unwrap(), draft);
        assert!(!editor.dirty());
    }
    #[test]
    fn project_and_bot_menus_keep_a_saved_choice_that_is_gone() {
        let listed = vec![("dir-1".to_owned(), "Kanto".to_owned())];
        assert_eq!(
            choices(&listed, "dir-1", "Choose a project", "Project not found"),
            vec![
                (String::new(), "Choose a project".to_owned()),
                ("dir-1".to_owned(), "Kanto".to_owned()),
            ]
        );
        assert_eq!(
            choices(&listed, "dir-9", "Choose a project", "Project not found").last(),
            Some(&("dir-9".to_owned(), "Project not found".to_owned()))
        );
    }
    #[test]
    fn outcome_checkboxes_keep_the_display_order() {
        assert_eq!(
            with_outcome(
                &[HookOriginalOutcome::Unknown],
                HookOriginalOutcome::Succeeded,
                true
            ),
            [HookOriginalOutcome::Succeeded, HookOriginalOutcome::Unknown]
        );
        assert_eq!(
            with_outcome(
                &[HookOriginalOutcome::Succeeded, HookOriginalOutcome::Failed],
                HookOriginalOutcome::Succeeded,
                false
            ),
            [HookOriginalOutcome::Failed]
        );
    }
}
