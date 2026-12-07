//! Rows for each section, built from the last saved snapshot. A row never keeps a
//! second copy of a value, so a failed write leaves the old value on screen.
use super::*;
use kanto_contracts::{
    configuration::Codemode,
    providers::{
        accounts::ProviderAccountView, inventory::find_provider, metadata::ConnectionMethod,
    },
    runs::access::AccessScope,
    tools::policy::{ToolApproval, ToolRule},
};
use kanto_frontend_shared::presentation::{
    connection_methods::connection_label,
    provider_accounts::{account_detail, account_status_text, pause_label},
    tool_policy::rule_label,
    tool_summary::sentence_case_tool_name,
};

// Presentation groups only: saves still name the runtime's actual tool identities.
const COMMAND_TOOLS: &[&str] = &[
    "command_run",
    "command_list",
    "command_output",
    "command_stop",
];
const EDIT_TOOLS: &[&str] = &["file_patch", "file_write"];
const SEARCH_TOOLS: &[&str] = &["web_search", "web_fetch"];
const SUBAGENT_TOOLS: &[&str] = &[
    "subagent_start",
    "subagent_list",
    "subagent_message",
    "subagent_stop",
];

const TOOL_GROUPS: [(&str, &[&str]); 6] = [
    ("Run commands", COMMAND_TOOLS),
    ("Edit files", EDIT_TOOLS),
    ("Web search", SEARCH_TOOLS),
    ("Browser", &["browser"]),
    ("Subagents", SUBAGENT_TOOLS),
    ("Todo list", &["todo_list", "todo_write"]),
];

pub(super) const AGENT_TOOL_GROUPS: [(&str, &[&str]); 5] = [
    ("Read files", &["file_read", "glob", "grep"]),
    ("Edit files", EDIT_TOOLS),
    ("Run commands", COMMAND_TOOLS),
    ("Search the web", SEARCH_TOOLS),
    ("Start subagents", SUBAGENT_TOOLS),
];

pub(super) fn agent_read_tools() -> Vec<String> {
    [0, 3]
        .into_iter()
        .flat_map(|index| AGENT_TOOL_GROUPS[index].1)
        .map(|tool| (*tool).to_owned())
        .collect()
}

pub(super) fn agent_tool_mode(profile: &StoredAgent) -> &'static str {
    match &profile.tools {
        None => "all",
        Some(tools) if tools == &agent_read_tools() => "read",
        Some(_) => "custom",
    }
}

impl Id {
    pub(super) fn tool_members(&self, view: &ToolPolicyView) -> Vec<String> {
        view.tools
            .iter()
            .filter(|tool| match self {
                Self::Tool(id) => *tool == id,
                Self::ToolGroup(index) => TOOL_GROUPS[*index].1.contains(&tool.as_str()),
                _ => false,
            })
            .cloned()
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    /// Space and Enter both flip it.
    Toggle,
    /// Enter opens the list of values; Left and Right cycle the static ones.
    Choice,
    /// Enter opens an editable list.
    List,
    /// Enter opens a one-line input.
    Text,
    /// Enter does the thing the row names.
    Action,
    /// A heading or an immutable value. The cursor skips it.
    Read,
    /// A plain muted line, never a section heading.
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) id: Id,
    pub(super) label: String,
    pub(super) hint: Option<String>,
    pub(super) changed: bool,
    pub(super) value: String,
    pub(super) control: Control,
    /// The current key of a choice, which Left and Right move from.
    pub(super) choice: Option<String>,
    /// A disabled row shows its hint as the value and explains itself when chosen.
    pub(super) enabled: bool,
    pub(super) error: Option<String>,
}

impl Row {
    pub(super) fn new(
        id: Id,
        label: impl Into<String>,
        value: impl Into<String>,
        control: Control,
    ) -> Self {
        Self {
            id,
            label: label.into(),
            hint: None,
            changed: false,
            value: value.into(),
            control,
            choice: None,
            enabled: true,
            error: None,
        }
    }
    pub(super) fn read(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self::new(Id::Note, label, value, Control::Read)
    }
    pub(super) fn note(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self::new(Id::Note, label, value, Control::Note)
    }
    pub(super) fn locked(mut self) -> Self {
        self.enabled = false;
        self
    }
    fn choice(id: Id, label: &str, key: &str, value: impl Into<String>) -> Self {
        let mut row = Self::new(id, label, value, Control::Choice);
        row.choice = Some(key.to_owned());
        row
    }
    fn toggle(id: Id, label: &str, on: bool) -> Self {
        Self::new(id, label, if on { "On" } else { "Off" }, Control::Toggle)
    }
    pub(super) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
    fn changed(mut self, changed: bool) -> Self {
        self.changed = changed;
        self
    }
    pub(super) fn disabled(mut self, hint: &str) -> Self {
        self.enabled = false;
        self.hint = Some(hint.into());
        self
    }
    pub(super) fn selectable(&self) -> bool {
        !matches!(self.control, Control::Read | Control::Note)
    }
}

fn tool_status(rule: &ToolRule) -> &'static str {
    rule_label(rule.approval)
}

fn hook_summary(draft: &HookDraft) -> String {
    let event = match draft.event {
        HookEventKind::BeforeTool => "Before a command",
        HookEventKind::AfterFileEdit => "After a file edit",
        HookEventKind::BeforeSuccess => "Before the agent finishes",
        HookEventKind::Finished => "When a run ends",
        other => other.label(),
    };
    let action = match draft.action {
        HookAction::Command { .. } | HookAction::ManagedFormatter { .. } => "Run a command",
        HookAction::ConnectorNotification { .. } => "Send a message",
        HookAction::Check { .. } => "Check",
    };
    format!("{event} · {action}")
}

impl TranscriptRow {
    fn label(self) -> &'static str {
        match self {
            Self::Tools => "Tool calls",
            Self::Thinking => "Thinking",
            Self::Codemode => "Codemode calls",
        }
    }

    pub(super) fn options(self) -> &'static [&'static str] {
        match self {
            Self::Tools => &["Full", "Minimal", "Compressed"],
            Self::Thinking => &["Compressed", "Compact", "Full"],
            Self::Codemode => &["Tools", "Script"],
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Tools => "How tool calls appear in chat",
            Self::Thinking => "How much thinking to show",
            Self::Codemode => "Show tool calls or the script",
        }
    }

    fn value(self, saved: &DevicePreferences) -> &'static str {
        match self {
            Self::Tools => match saved.chat.tool_calls {
                ToolCallView::Full => "Full",
                ToolCallView::Minimal => "Minimal",
                ToolCallView::Compressed => "Compressed",
            },
            Self::Thinking => match saved.chat.thinking {
                ThinkingView::Compressed => "Compressed",
                ThinkingView::Compact => "Compact",
                ThinkingView::Full => "Full",
            },
            Self::Codemode => match saved.chat.codemode_calls {
                CodemodeCallView::Tools => "Tools",
                CodemodeCallView::Script => "Script",
            },
        }
    }

    pub(super) fn change(
        self,
        saved: &DevicePreferences,
        value: &str,
    ) -> Option<DevicePreferences> {
        let mut next = saved.clone();
        match (self, value) {
            (Self::Tools, "Full") => next.chat.tool_calls = ToolCallView::Full,
            (Self::Tools, "Minimal") => next.chat.tool_calls = ToolCallView::Minimal,
            (Self::Tools, "Compressed") => next.chat.tool_calls = ToolCallView::Compressed,
            (Self::Thinking, "Compressed") => next.chat.thinking = ThinkingView::Compressed,
            (Self::Thinking, "Compact") => next.chat.thinking = ThinkingView::Compact,
            (Self::Thinking, "Full") => next.chat.thinking = ThinkingView::Full,
            (Self::Codemode, "Tools") => next.chat.codemode_calls = CodemodeCallView::Tools,
            (Self::Codemode, "Script") => next.chat.codemode_calls = CodemodeCallView::Script,
            _ => return None,
        }
        Some(next)
    }
}

const EFFORTS: [ThinkingVariant; 8] = [
    ThinkingVariant::Default,
    ThinkingVariant::None,
    ThinkingVariant::Minimal,
    ThinkingVariant::Low,
    ThinkingVariant::Medium,
    ThinkingVariant::High,
    ThinkingVariant::XHigh,
    ThinkingVariant::Max,
];
const ACCESS: [AccessScope; 4] = [
    AccessScope::ReadOnly,
    AccessScope::WorkspaceWrite,
    AccessScope::AutoReview,
    AccessScope::FullAccess,
];
const CODEMODE: [Codemode; 3] = [Codemode::Off, Codemode::On, Codemode::Only];

fn effort_key(variant: ThinkingVariant) -> String {
    variant.label().to_ascii_lowercase()
}
pub(super) fn effort_from_key(key: &str) -> Option<ThinkingVariant> {
    EFFORTS
        .iter()
        .copied()
        .find(|variant| effort_key(*variant) == key)
}
fn access_label(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "Read only",
        AccessScope::WorkspaceWrite => "Workspace write",
        AccessScope::AutoReview => "Auto-review",
        AccessScope::FullAccess => "Full access",
    }
}
fn codemode_key(mode: Codemode) -> &'static str {
    match mode {
        Codemode::Off => "off",
        Codemode::On => "on",
        Codemode::Only => "only",
    }
}
fn codemode_label(mode: Codemode) -> &'static str {
    match mode {
        Codemode::Off => "Off",
        Codemode::On => "On",
        Codemode::Only => "Only",
    }
}
/// A short plain hint for each choice, shown beside its name in the picker.
fn codemode_hint(mode: Codemode) -> &'static str {
    match mode {
        Codemode::Off => "Call tools directly",
        Codemode::On => "Call tools directly or from a script",
        Codemode::Only => "Call tools only from a script",
    }
}
pub(super) fn codemode_from_key(key: &str) -> Option<Codemode> {
    CODEMODE.into_iter().find(|mode| codemode_key(*mode) == key)
}

/// The connection methods a provider offers, but only when there is a real choice.
/// Labels and hints come from the same provider contract the backend serves.
fn connect_choices(provider: &str) -> Option<&'static [ConnectionMethod]> {
    find_provider(provider)
        .map(|provider| provider.methods)
        .filter(|methods| {
            methods.len() > 1 || methods.iter().any(|method| method.regions.len() > 1)
        })
}

/// The "Connect with" choices for a provider: the method id is the value, and the label
/// carries its hint so the choice explains itself.
fn connect_options(provider: &str) -> Vec<Opt> {
    connect_choices(provider)
        .unwrap_or(&[])
        .iter()
        .flat_map(|method| {
            if method.regions.len() > 1 {
                method
                    .regions
                    .iter()
                    .map(|region| Opt {
                        hint: Some(method.hint.into()),
                        value: format!("{}@{}", method.id, region.id),
                        label: format!("{} · {}", method.label, region.label),
                    })
                    .collect::<Vec<_>>()
            } else {
                vec![Opt {
                    hint: Some(method.hint.into()),
                    value: method.id.to_owned(),
                    label: method.label.into(),
                }]
            }
        })
        .collect()
}

/// The current choice of an account's connection: the method, with its region when the
/// method offers several regions.
fn connect_key(method: &ConnectionMethod, view: &ProviderAccountView) -> String {
    if method.regions.len() > 1 {
        format!("{}@{}", method.id, view.region)
    } else {
        method.id.to_owned()
    }
}

fn account_value(view: &ProviderAccountView) -> String {
    let state = account_status_text(view);
    match account_detail(view) {
        Some(detail) => format!("{detail} · {state}"),
        None => state.to_owned(),
    }
}

fn attempt_rows(attempt: &Attempt, busy: bool) -> Vec<Row> {
    let has_link = attempt
        .view
        .as_ref()
        .is_some_and(|view| view.verification_uri.is_some());
    let mut link = Row::new(
        Id::Attempt(AttemptRow::Link),
        "Sign-in link",
        "Show the full link",
        Control::Action,
    );
    if !has_link {
        link = link.disabled("Waiting for the sign-in link");
    }
    let mut rows = vec![
        link,
        Row::new(
            Id::Attempt(AttemptRow::Check),
            "Check sign-in",
            "",
            Control::Action,
        ),
    ];
    if attempt.flow == OAuthFlow::Browser {
        rows.push(Row::new(
            Id::Attempt(AttemptRow::Paste),
            "Paste redirect URL",
            "",
            Control::Action,
        ));
    }
    if busy {
        for row in &mut rows[1..] {
            row.enabled = false;
        }
    }
    rows
}

fn rule_key(choice: ToolApproval) -> &'static str {
    match choice {
        ToolApproval::Default => "allow",
        ToolApproval::Off => "block",
        ToolApproval::AlwaysAllow => "always_allow",
    }
}

fn rule_options() -> Vec<Opt> {
    [
        ToolApproval::Default,
        ToolApproval::AlwaysAllow,
        ToolApproval::Off,
    ]
    .into_iter()
    .map(|choice| Opt {
        hint: None,
        value: rule_key(choice).into(),
        label: rule_label(choice).into(),
    })
    .collect()
}

const POOL_STRATEGIES: [(RoutingStrategy, &str); 5] = [
    (RoutingStrategy::QuotaAware, "Most quota left"),
    (RoutingStrategy::Ordered, "In order"),
    (RoutingStrategy::Weighted, "Weighted share"),
    (RoutingStrategy::RoundRobin, "Take turns"),
    (RoutingStrategy::SoonestReset, "Soonest reset"),
];
const POOL_RESETS: [(
    kanto_contracts::providers::usage::reporting::ResetPolicy,
    &str,
); 3] = {
    use kanto_contracts::providers::usage::reporting::ResetPolicy::*;
    [
        (ManualOnly, "Manual only"),
        (OnAccountExhaustion, "When the account's quota runs out"),
        (OnPoolExhaustion, "When the pool's quota runs out"),
    ]
};
const POOL_ALTERNATES: [&str; 3] = ["None", "One account", "Two accounts"];

impl PoolRouting {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Strategy => "Pick accounts by",
            Self::Alternates => "Try other accounts",
            Self::Concurrency => "Requests at once",
            Self::Reset => "Use a saved reset",
        }
    }

    pub(super) fn value(self, draft: &PoolDraft) -> String {
        match self {
            Self::Strategy => POOL_STRATEGIES
                .iter()
                .find(|(strategy, _)| *strategy == draft.strategy)
                .unwrap()
                .1
                .into(),
            Self::Alternates => POOL_ALTERNATES
                .get(usize::from(draft.max_alternates))
                .copied()
                .unwrap_or("")
                .into(),
            Self::Concurrency => draft.limits.concurrent_operations.to_string(),
            Self::Reset => POOL_RESETS
                .iter()
                .find(|(policy, _)| *policy == draft.reset_policy)
                .unwrap()
                .1
                .into(),
        }
    }

    fn options(self) -> Vec<Opt> {
        let labels: Vec<_> = match self {
            Self::Strategy => POOL_STRATEGIES.iter().map(|(_, label)| *label).collect(),
            Self::Alternates => POOL_ALTERNATES.to_vec(),
            Self::Reset => POOL_RESETS.iter().map(|(_, label)| *label).collect(),
            _ => Vec::new(),
        };
        labels
            .into_iter()
            .map(|label| Opt {
                hint: None,
                value: label.into(),
                label: label.into(),
            })
            .collect()
    }

    pub(super) fn choose(self, draft: &mut PoolDraft, value: &str) {
        match self {
            Self::Strategy => {
                if let Some((strategy, _)) =
                    POOL_STRATEGIES.iter().find(|(_, label)| *label == value)
                {
                    draft.strategy = *strategy;
                }
            }
            Self::Alternates => {
                if let Some(index) = POOL_ALTERNATES.iter().position(|label| *label == value) {
                    draft.max_alternates = index as u8;
                }
            }
            Self::Reset => {
                if let Some((policy, _)) = POOL_RESETS.iter().find(|(_, label)| *label == value) {
                    draft.reset_policy = *policy;
                }
            }
            _ => {}
        }
    }
}

impl Owner {
    /// Every row of the selected section, before the filter.
    pub(super) fn rows(&self, access: AccessScope) -> Vec<Row> {
        let mut rows = match self.section {
            Section::General => self.general_rows(access),
            Section::Agents => self.agent_rows(),
            Section::Bots => self.people_rows(),
            Section::Extensions => self.extension_rows(),
            Section::Hooks => self.hooks_rows(),
            Section::Accounts => self.account_rows(),
            Section::ModelDefaults => self.model_defaults(),
            Section::Pools => self.pool_rows(),
            Section::Search => self.search_rows(),
            Section::Tools => self.tool_rows(),
            Section::Chat => self.transcript_rows(),
            Section::Shortcuts => {
                let row = Row::new(
                    Id::LeaderKey,
                    "Leader key",
                    &self.leader_label,
                    Control::Action,
                )
                .hint("Show the menu of single-key commands");
                vec![if self.leader_pending {
                    row.locked()
                } else {
                    row
                }]
            }
            Section::Appearance => vec![Row::choice(
                Id::ReduceMotion,
                "Reduce motion",
                self.motion.label(),
                self.motion.label(),
            )
            .hint("Use fewer animations")
            .changed(self.motion != MotionChoice::System)],
            Section::Editor => self.editor_rows(),
            Section::Network => self.network_rows(),
            Section::Machines => self.machine_rows(),
            Section::Updates => self.update_rows(),
            Section::Diagnostics => self.diagnostics_rows(),
            Section::Backup => self.backup.rows(),
            Section::Browser => self.browser.rows(),
            Section::Mcp | Section::Skills | Section::Memory | Section::Context => Vec::new(),
        };
        if self.config_retry_available && !self.config_checking {
            rows.push(Row::new(
                Id::RetryConfig,
                "Retry settings save",
                "",
                Control::Action,
            ));
        }
        if self.tools_can_abandon && self.tools_request.is_some() && !self.tools_loading {
            rows.push(Row::new(
                Id::AbandonToolsSave,
                "Stop checking tool settings",
                "The save could not be confirmed",
                Control::Action,
            ));
        }
        if self.can_abandon_account_write() {
            rows.push(Row::new(
                Id::AbandonAccountWrite,
                "Stop checking the account change",
                "The change could not be confirmed",
                Control::Action,
            ));
        }
        for row in &mut rows {
            row.error = self.error_of(&row.id);
        }
        rows
    }

    fn machine_rows(&self) -> Vec<Row> {
        let ready = self.can_write().is_ok();
        let mut rows = Vec::new();
        if let Some(config) = &self.config {
            let mut row = Row::new(
                Id::MachineName,
                "Name",
                config.machine_name.as_deref().unwrap_or(""),
                Control::Text,
            );
            row.enabled = ready && !self.config_loading;
            rows.push(row);
        }
        rows.push(Row::read("Paired devices", ""));
        let mut refresh = Row::new(Id::PairedDevices, "Refresh", "", Control::Action);
        refresh.enabled = ready && self.paired_read.is_none();
        rows.push(refresh);
        if let Some(devices) = &self.paired_devices {
            if devices.is_empty() {
                rows.push(Row::note("No paired devices", ""));
            }
            for device in devices {
                if device.enabled {
                    let mut row = Row::new(
                        Id::RevokeDevice(device.id.clone()),
                        &device.name,
                        "Revoke",
                        Control::Action,
                    );
                    row.enabled = ready;
                    rows.push(row);
                } else {
                    rows.push(Row::read(&device.name, "Revoked"));
                }
            }
        }
        rows
    }

    fn hooks_rows(&self) -> Vec<Row> {
        let state = &self.hooks;
        let mut rows = Vec::new();
        if state.importing {
            rows.push(Row::read("Import hooks", ""));
            if state.retry.is_none() {
                rows.push(Row::new(Id::HooksJson, "Hooks as JSON", "", Control::Text));
            }
            if let Some(preview) = &state.preview {
                for draft in preview {
                    rows.push(Row::read(&draft.name, hook_summary(draft)));
                }
            }
            rows.push(Row::new(
                Id::HooksCancel,
                if state.retry.is_some() {
                    "Back"
                } else {
                    "Cancel"
                },
                "",
                Control::Action,
            ));
            rows.push(if let Some(preview) = &state.preview {
                Row::new(
                    Id::HooksCommit,
                    if state.retry.is_some() {
                        "Retry import".into()
                    } else {
                        format!("Import {}", preview.len())
                    },
                    "",
                    Control::Action,
                )
            } else {
                Row::new(Id::HooksPreview, "Preview", "", Control::Action)
            });
            if state.retry.is_some() {
                rows.push(
                    Row::new(
                        Id::HooksDiscard,
                        "Stop checking and discard",
                        "",
                        Control::Action,
                    )
                    .hint("The import may already have happened."),
                );
            }
        } else if let Some(page) = &state.page {
            rows.push(Row::new(
                Id::HooksImport,
                if state.retry.is_some() {
                    "Unconfirmed import"
                } else {
                    "Import"
                },
                "",
                Control::Action,
            ));
            for hook in page {
                rows.push(
                    Row::read(&hook.draft.name, if hook.enabled { "On" } else { "Off" }).hint(
                        crate::tui::widgets::fit_text(&hook_summary(&hook.draft), 50),
                    ),
                );
            }
        }
        if state.write.is_some() {
            for row in &mut rows {
                row.enabled = false;
            }
        }
        rows
    }

    fn extension_rows(&self) -> Vec<Row> {
        let state = &self.extensions;
        let Some(page) = &state.page else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if let Some(preview) = &state.preview {
            let (name, version, tools) = match &preview.request.bundle {
                ExtensionBundle::Instructions { name, version, .. } => (name, version, Vec::new()),
                ExtensionBundle::Wasm { manifest, .. } => (
                    &manifest.name,
                    &manifest.version,
                    manifest
                        .contributes
                        .tools
                        .iter()
                        .map(|t| t.title.clone())
                        .collect(),
                ),
            };
            rows.push(Row::read("Name", name));
            rows.push(Row::read("Version", version));
            rows.push(Row::read("File", &preview.source));
            rows.push(Row::read("On", "Off"));
            rows.push(Row::read("Instructions", "Off"));
            for tool in tools {
                rows.push(Row::read(tool, "Off"));
            }
            rows.push(Row::new(
                Id::ExtensionAdd,
                if preview.request.expected_revision.is_some() {
                    "Save"
                } else {
                    "Add"
                },
                "",
                Control::Action,
            ));
            rows.push(Row::new(Id::ExtensionCancel, "Cancel", "", Control::Action));
        } else if let Some(view) = &state.selected {
            rows.push(Row::new(
                Id::ExtensionBack,
                "Extensions",
                "",
                Control::Action,
            ));
            rows.push(Row::read(&view.name, &view.version));
            rows.push(Row::toggle(Id::ExtensionEnabled, "Enabled", view.enabled));
            if view.kind == ExtensionKind::Instructions {
                rows.push(Row::toggle(
                    Id::ExtensionInstructions,
                    "Allow instructions",
                    view.instructions_granted,
                ));
            }
            for tool in &view.available_tools {
                rows.push(Row::toggle(
                    Id::ExtensionTool(tool.clone()),
                    tool,
                    view.allowed_tools.contains(tool),
                ));
            }
            rows.push(Row::new(Id::ExtensionUpdate, "Update", "", Control::Action));
            if !state.source.is_empty() {
                rows.push(Row::new(Id::ExtensionCancel, "Cancel", "", Control::Action));
            }
            rows.push(Row::new(
                Id::ExtensionVersions,
                "Versions",
                "",
                Control::Action,
            ));
            if let Some(versions) = &state.versions {
                // Configuring advances the reference without adding an install.
                for revision in &versions.revisions {
                    if Some(revision) == versions.revisions.first() {
                        rows.push(Row::read(format!("Install {revision}"), "Current"));
                    } else {
                        rows.push(Row::new(
                            Id::ExtensionRestore(*revision),
                            format!("Install {revision}"),
                            "Restore",
                            Control::Action,
                        ));
                    }
                }
                if versions.next_before.is_some() {
                    rows.push(Row::new(
                        Id::ExtensionOlder,
                        "Load older versions",
                        "",
                        Control::Action,
                    ));
                }
            }
            rows.push(Row::new(
                Id::ExtensionUninstall,
                "Uninstall",
                "",
                Control::Action,
            ));
        } else {
            rows.push(Row::new(Id::ExtensionFile, "Add", "", Control::Action));
            if !state.source.is_empty() {
                rows.push(Row::new(Id::ExtensionCancel, "Cancel", "", Control::Action));
            }
            if page.items.is_empty() {
                rows.push(Row::read("No extensions", ""));
            }
            for view in &page.items {
                rows.push(Row::new(
                    Id::Extension(view.reference.id.clone()),
                    &view.name,
                    format!(
                        "{} · {}",
                        view.version,
                        if view.enabled { "On" } else { "Off" }
                    ),
                    Control::Action,
                ));
            }
            if page.next_after.is_some() {
                rows.push(Row::new(
                    Id::ExtensionMore,
                    "Show more",
                    "",
                    Control::Action,
                ));
            }
        }
        if state.read.is_some() || state.write.is_some() {
            for row in &mut rows {
                row.enabled = false;
            }
        }
        rows
    }

    fn people_rows(&self) -> Vec<Row> {
        let Some(people) = &self.people else {
            let Some(connections) = &self.connections else {
                return Vec::new();
            };
            if connections.is_empty() {
                return vec![Row::read("No connections", "")];
            }
            return connections
                .iter()
                .map(|view| {
                    let bot = self
                        .bots
                        .iter()
                        .find(|bot| bot.id == view.definition.draft.bot_id);
                    Row::new(
                        Id::Connection(view.definition.id.clone()),
                        &view.definition.draft.label,
                        format!(
                            "{} · {}",
                            bot.map_or("", |bot| bot.name.as_str()),
                            view.definition.draft.service.label()
                        ),
                        Control::Action,
                    )
                })
                .collect();
        };
        let mut rows = vec![
            Row::new(Id::PeopleBack, "Connections", "", Control::Action),
            Row::choice(
                Id::ConnectionField(people.key.clone(), ConnectionField::Tab),
                &people.connection.definition.draft.label,
                people.inspection.tab.label(),
                people.inspection.tab.label(),
            ),
        ];
        if people.inspection.tab != ConnectionTab::People {
            rows.extend(self.inspection_rows(people));
        } else if let Some(draft) = &people.draft {
            let value = &draft.request.restrictions;
            let field = |f| Id::PersonField(draft.key.clone(), f);
            rows.push(Row::new(
                field(PersonField::Sender),
                "User ID",
                &value.sender_id,
                if draft.id.is_some() {
                    Control::Read
                } else {
                    Control::Text
                },
            ));
            rows.push(Row::new(
                field(PersonField::Chat),
                "Chat",
                destination_label(&value.destination),
                if draft.id.is_some() {
                    Control::Read
                } else {
                    Control::Choice
                },
            ));
            rows.push(Row::new(
                field(PersonField::Model),
                "Model",
                &value.inference.model_id,
                Control::Choice,
            ));
            let project = value.project_directory_id.as_deref().map(|id| {
                people
                    .projects
                    .iter()
                    .find(|project| project.id == id)
                    .map_or(id, |project| project.label.as_str())
            });
            let mut row = Row::new(
                field(PersonField::Project),
                "Project",
                project.unwrap_or("No project"),
                Control::Choice,
            );
            row.enabled = people.options_loaded;
            rows.push(row);
            rows.push(Row::read("Tools", ""));
            for (tool, label) in PERSON_TOOLS {
                rows.push(Row::toggle(
                    field(PersonField::Tool(tool)),
                    label,
                    value.tools.contains(&tool),
                ));
            }
            for (f, label, count) in [
                (
                    PersonField::ModelCalls,
                    "Model calls",
                    value.limits.model_attempts,
                ),
                (
                    PersonField::ToolCalls,
                    "Tool calls",
                    value.limits.tool_calls,
                ),
                (
                    PersonField::Seconds,
                    "Time limit",
                    value.limits.elapsed_seconds,
                ),
            ] {
                rows.push(Row::new(field(f), label, count.to_string(), Control::Text));
            }
            rows.push(Row::new(
                field(PersonField::Save),
                "Save",
                "",
                Control::Action,
            ));
            rows.push(Row::new(
                field(PersonField::Cancel),
                "Cancel",
                "",
                Control::Action,
            ));
            if draft.id.is_some() {
                rows.push(Row::new(
                    field(PersonField::Revoke),
                    "Revoke",
                    "",
                    Control::Action,
                ));
            }
        } else {
            rows.push(Row::read(
                "People",
                people
                    .connection
                    .definition
                    .draft
                    .access
                    .sender_ids
                    .join(", "),
            ));
            rows.push(Row::read("Chats", ""));
            for destination in &people.connection.definition.draft.access.destinations {
                rows.push(Row::read(destination_label(destination), ""));
            }
            for action in &people.connection.definition.draft.access.actions {
                rows.push(Row::read(
                    match action {
                        ConnectorAction::ReceiveText => "Receive text",
                        ConnectorAction::SendText => "Send text",
                        ConnectorAction::ReplyInThread => "Reply in thread",
                        ConnectorAction::Attachments => "Attachments",
                    },
                    "",
                ));
            }
            rows.push(Row::read("Who can start work", ""));
            if let Some(page) = &people.grants {
                rows.push(Row::new(Id::AddPerson, "Add person", "", Control::Action));
                for grant in &page.items {
                    rows.push(Row::new(
                        Id::Person(grant.id.clone()),
                        &grant.restrictions.sender_id,
                        format!(
                            "{} · {}{}",
                            destination_label(&grant.restrictions.destination),
                            grant.restrictions.inference.model_id,
                            if grant.enabled { "" } else { " · Revoked" }
                        ),
                        Control::Action,
                    ));
                }
                if page.items.is_empty() {
                    rows.push(Row::read("No people", ""));
                }
                if page.has_more {
                    rows.push(Row::new(Id::MorePeople, "Show more", "", Control::Action));
                }
            }
        }
        for row in &mut rows {
            if row.control != Control::Read {
                row.enabled &= self.people_write.is_none()
                    && self.connector_write.is_none()
                    && !people.loading;
            }
            if (row.id == Id::PeopleBack && (people.draft.is_some() || people.inspection.dirty()))
                || (row.id == Id::ConnectionField(people.key.clone(), ConnectionField::Tab)
                    && people.draft.is_some())
            {
                row.enabled = false;
            }
            if row.id == Id::AddPerson
                && people
                    .connection
                    .definition
                    .draft
                    .access
                    .destinations
                    .is_empty()
            {
                row.enabled = false;
            }
        }
        rows
    }

    fn inspection_rows(&self, people: &People) -> Vec<Row> {
        let inspection = &people.inspection;
        let field = |f| Id::ConnectionField(people.key.clone(), f);
        match inspection.tab {
            ConnectionTab::General => vec![Row::new(
                field(ConnectionField::Check),
                "Check connection",
                if inspection.check_failed {
                    "Couldn't check."
                } else if inspection.check.is_some() {
                    "Connection works."
                } else {
                    ""
                },
                Control::Action,
            )],
            ConnectionTab::Test => {
                if people
                    .connection
                    .definition
                    .draft
                    .access
                    .destinations
                    .is_empty()
                {
                    return vec![Row::read("No chats", "")];
                }
                let mut rows = vec![
                    Row::choice(
                        field(ConnectionField::Destination),
                        "Send to",
                        "",
                        inspection
                            .destination
                            .as_ref()
                            .map(destination_label)
                            .unwrap_or_default(),
                    ),
                    Row::new(
                        field(ConnectionField::Message),
                        "Message",
                        &inspection.text,
                        Control::Text,
                    ),
                    Row::new(
                        field(ConnectionField::Send),
                        "Send",
                        match inspection.delivery.as_ref().map(|d| d.state) {
                            Some(DeliveryState::Sent) => "Sent. Check the chat.",
                            Some(DeliveryState::Rejected | DeliveryState::Blocked) => "Not sent",
                            Some(DeliveryState::Unknown) | None
                                if inspection.submitted.is_some() =>
                            {
                                "Not confirmed yet. It won't be sent again."
                            }
                            _ => "",
                        },
                        Control::Action,
                    ),
                    Row::new(
                        field(ConnectionField::Cancel),
                        "Cancel",
                        "",
                        Control::Action,
                    ),
                ];
                rows[0].enabled = !inspection.test_locked();
                rows[1].enabled = !inspection.test_locked();
                rows[2].enabled = !inspection.test_locked()
                    && inspection.destination.is_some()
                    && !inspection.text.trim().is_empty()
                    && inspection.text.chars().count()
                        <= people.connection.definition.draft.service.message_limit()
                    && people.connection.status == ConnectorStatus::Connected
                    && people.connection.binding.connection_id.as_ref()
                        == Some(&people.connection.definition.id)
                    && people
                        .connection
                        .definition
                        .draft
                        .access
                        .actions
                        .contains(&ConnectorAction::SendText);
                if inspection.test_finished() {
                    let mut new_test = Row::new(
                        field(ConnectionField::NewTest),
                        "New test",
                        "",
                        Control::Action,
                    );
                    new_test.enabled = !inspection.reading;
                    rows.insert(3, new_test);
                }
                rows
            }
            ConnectionTab::Activity => {
                let Some(page) = &inspection.activity else {
                    return Vec::new();
                };
                let mut rows: Vec<Row> = page
                    .items
                    .iter()
                    .map(|entry| {
                        Row::read(
                            match entry.kind.as_str() {
                                "configuration_saved" => "Saved",
                                "binding_switched" => "Switched",
                                "lifecycle_changed" => "Reconnected",
                                "credentials_checked" => "Connection checked",
                                "send_pending" | "pending" => "Message waiting",
                                "claimed" => "Sending message",
                                "sent" | "sent_reconciled" => "Message sent",
                                "rejected" | "blocked" => "Message not sent",
                                "unknown" | "reply_unconfirmed" => "Not confirmed",
                                "inbound_received" => "Message received",
                                "inbound_denied" | "denied" => "Message not allowed",
                                "admitted" => "Work started",
                                "reply_too_long" => "Not sent",
                                _ => "Activity",
                            },
                            kanto_frontend_shared::presentation::relative_time::relative_time(
                                Some(entry.at),
                                kanto_platform::clock::unix_timestamp(),
                            ),
                        )
                    })
                    .collect();
                if page.items.is_empty() {
                    rows.push(Row::read("No activity", ""));
                }
                if page.has_more {
                    let mut row = Row::new(
                        field(ConnectionField::More),
                        "Show more",
                        "",
                        Control::Action,
                    );
                    row.enabled = !inspection.reading;
                    rows.push(row);
                }
                rows
            }
            ConnectionTab::People => Vec::new(),
        }
    }

    pub(super) fn agent_model(&self, profile: &StoredAgent) -> Option<&AgentModelChoice> {
        self.agent_models
            .iter()
            .find(|choice| match &profile.model_selection {
                Some(selection) => &choice.selection == selection,
                None => matches!(
                    &choice.selection,
                    ModelSelection::Direct { provider_id, model_id, .. }
                        if provider_id == &profile.provider && model_id == &profile.model
                ),
            })
    }

    fn agent_rows(&self) -> Vec<Row> {
        let Some(draft) = &self.agent_draft else {
            return self.config.as_ref().map_or_else(Vec::new, |config| {
                let mut rows: Vec<_> = config
                    .agents
                    .iter()
                    .map(|agent| {
                        let mut facts = Vec::new();
                        if agent.is_main_agent {
                            facts.push("Chats".to_owned());
                        }
                        if agent.is_subagent {
                            facts.push("Subagent".to_owned());
                            if let Some(model) = self.agent_model(agent) {
                                facts.push(model.label.clone());
                            } else if agent.model_selection.is_none() && agent.model.is_empty() {
                                facts.push("Needs a model".into());
                            } else if self.agent_models_ready {
                                facts.push("Model unavailable".into());
                            }
                        }
                        if !agent.is_main_agent && !agent.is_subagent {
                            facts.push("Off".into());
                        }
                        Row::new(
                            Id::Agent(agent.id.clone()),
                            agent.name.clone(),
                            facts.join(" · "),
                            Control::Action,
                        )
                    })
                    .collect();
                if rows.is_empty() {
                    rows.push(Row::read("No agents", ""));
                }
                let mut add = Row::new(Id::AddAgent, "Add agent", "", Control::Action);
                add.enabled = self.can_write().is_ok() && config.agents.len() < 128;
                rows.push(add);
                rows
            });
        };
        let profile = &draft.profile;
        let id = |field| Id::AgentField(draft.key.clone(), field);
        let mut rows = vec![
            Row::read("General", ""),
            Row::new(id(AgentField::Name), "Name", &profile.name, Control::Text),
            Row::toggle(id(AgentField::Main), "Use in chats", profile.is_main_agent),
            Row::toggle(
                id(AgentField::Subagent),
                "Use as a subagent",
                profile.is_subagent,
            ),
        ];
        if profile.is_subagent {
            rows.push(Row::new(
                id(AgentField::Description),
                "When to use it",
                &profile.description,
                Control::Text,
            ));
            rows.push(Row::read("Model", ""));
            let model = self.agent_model(profile);
            let label = model.map_or_else(
                || {
                    if profile.model_selection.is_some() {
                        "Model unavailable"
                    } else if profile.model.is_empty() {
                        "Choose a model"
                    } else {
                        &profile.model
                    }
                },
                |choice| choice.label.as_str(),
            );
            let mut row = Row::new(id(AgentField::Model), "Model", label, Control::Choice);
            row.enabled = self.agent_models_loading.is_none() && !self.agent_models.is_empty();
            rows.push(row);
            if model.is_some() {
                rows.push(Row::choice(
                    id(AgentField::Effort),
                    "Reasoning",
                    &profile.default_thinking_variant,
                    if profile.default_thinking_variant.is_empty() {
                        "Default"
                    } else {
                        &profile.default_thinking_variant
                    },
                ));
            }
        }
        rows.push(Row::new(
            id(AgentField::Instructions),
            "Instructions",
            &profile.prompt,
            Control::Text,
        ));
        rows.push(Row::toggle(
            id(AgentField::Reminder),
            "Reminder file",
            profile.tail.is_some(),
        ));
        if let Some(tail) = &profile.tail {
            rows.push(Row::new(
                id(AgentField::ReminderPath),
                "Path",
                &tail.path,
                Control::Text,
            ));
            rows.push(Row::new(
                id(AgentField::ReminderEvery),
                "Re-read every",
                format!("{} turns", tail.every_turns),
                Control::Text,
            ));
        }
        let mut tools = Row::choice(
            id(AgentField::Tools),
            "Tools",
            draft.tool_mode,
            match draft.tool_mode {
                "all" => "All tools",
                "read" => "Read only",
                _ => "Custom",
            },
        );
        tools.enabled = self.tools.is_some();
        rows.push(tools);
        for (index, (label, members)) in AGENT_TOOL_GROUPS.iter().enumerate() {
            let count = profile.tools.as_ref().map_or(members.len(), |tools| {
                members
                    .iter()
                    .filter(|member| tools.iter().any(|tool| tool == **member))
                    .count()
            });
            let id = id(AgentField::ToolGroup(index));
            let mut row = if count > 0 && count < members.len() {
                Row::new(id, *label, "Mixed", Control::Action)
            } else {
                Row::toggle(id, *label, count > 0)
            };
            row.enabled = draft.tool_mode == "custom"
                && self.tools.as_ref().is_some_and(|view| {
                    count > 0
                        || view
                            .tools
                            .iter()
                            .any(|tool| members.contains(&tool.as_str()))
                });
            rows.push(row);
        }
        for (field, label) in [
            (AgentField::Delete, "Delete"),
            (AgentField::Duplicate, "Duplicate"),
        ] {
            let mut row = Row::new(id(field), label, "", Control::Action);
            row.enabled = draft
                .baseline
                .agents
                .iter()
                .any(|agent| agent.id == profile.id)
                && (field != AgentField::Duplicate
                    || (draft.baseline.agents.len() < 128 && profile.name.len() <= 507));
            rows.push(row);
        }
        rows.push(Row::new(id(AgentField::Save), "Save", "", Control::Action));
        rows.push(Row::new(
            id(AgentField::Cancel),
            "Cancel",
            "",
            Control::Action,
        ));
        if self.config_writing {
            for row in &mut rows {
                row.enabled = false;
            }
        }
        rows
    }

    pub(super) fn pool_route_options(&self, id: &Id) -> Vec<Opt> {
        let Some(editor) = &self.pool_editor else {
            return Vec::new();
        };
        let (key, route) = match id {
            Id::PoolAdd(key) => (key, None),
            Id::PoolRoute(key, alias, target) => (key, Some((*alias, *target))),
            _ => return Vec::new(),
        };
        if key != &editor.key
            || self.pool_routes_loading.is_some()
            || editor.request.draft.label.trim().is_empty()
        {
            return Vec::new();
        }
        let draft = &editor.request.draft;
        self.pool_routes
            .iter()
            .enumerate()
            .filter(|(_, choice)| {
                if editor
                    .default_provider
                    .as_ref()
                    .is_some_and(|p| p != &choice.provider)
                {
                    return false;
                }
                let alias = if let Some((alias, target)) = route {
                    let Some(alias) = draft.aliases.get(alias) else {
                        return false;
                    };
                    if alias
                        .targets
                        .get(target)
                        .is_none_or(|t| t.model_id != choice.model)
                    {
                        return false;
                    }
                    Some(alias)
                } else if draft.aliases.is_empty() {
                    None
                } else {
                    // Only exact pins establish a match; display names never imply the same model.
                    match draft.aliases.iter().find(|a| {
                        a.targets.iter().any(|t| t.model_id == choice.model)
                            || (a.targets.is_empty() && a.declared_identity == choice.model)
                    }) {
                        Some(alias) => Some(alias),
                        None => return false,
                    }
                };
                alias.is_none_or(|alias| {
                    !alias.targets.iter().enumerate().any(|(index, target)| {
                        route.is_none_or(|(_, edited)| edited != index)
                            && target.account_id == choice.account
                            && target.model_id == choice.model
                    })
                })
            })
            .map(|(index, choice)| Opt {
                hint: None,
                value: index.to_string(),
                label: choice.label.clone(),
            })
            .collect()
    }

    fn pool_rows(&self) -> Vec<Row> {
        let Some(editor) = &self.pool_editor else {
            let mut rows = vec![Row::new(Id::AddPool, "Add pool", "", Control::Action)];
            for pool in self.pools.iter().flatten() {
                rows.push(Row::new(
                    Id::Pool(pool.id.clone()),
                    &pool.configuration.label,
                    {
                        let count = pool
                            .configuration
                            .aliases
                            .iter()
                            .map(|a| a.targets.len())
                            .sum::<usize>();
                        format!(
                            "{count} {}",
                            if count == 1 { "account" } else { "accounts" }
                        )
                    },
                    Control::Action,
                ));
            }
            if self.pools.as_ref().is_some_and(Vec::is_empty) {
                rows.push(Row::read("No pools", ""));
            }
            return rows;
        };
        let mut rows = vec![
            Row::new(
                Id::PoolName(editor.key.clone()),
                "Name",
                &editor.request.draft.label,
                Control::Text,
            ),
            Row::read("Accounts", ""),
            Row::new(
                Id::PoolAdd(editor.key.clone()),
                "Add account",
                "",
                Control::Action,
            ),
        ];
        let mut count = 0;
        for (alias_index, alias) in editor.request.draft.aliases.iter().enumerate() {
            for (index, target) in alias.targets.iter().enumerate() {
                count += 1;
                rows.push(Row::new(
                    Id::PoolRoute(editor.key.clone(), alias_index, index),
                    format!("Account {count}"),
                    format!(
                        "{} · {}",
                        self.pool_routes
                            .iter()
                            .find(|r| r.provider == target.provider_id
                                && r.account == target.account_id
                                && r.model == target.model_id
                                && r.protocol == target.protocol)
                            .map_or(target.model_id.as_str(), |r| r.label.as_str()),
                        if target.enabled { "On" } else { "Off" }
                    ),
                    Control::Action,
                ));
            }
        }
        if count == 0 {
            rows.push(Row::read("No accounts", ""));
        }
        rows.push(Row::read("Routing", ""));
        for field in [
            PoolRouting::Strategy,
            PoolRouting::Alternates,
            PoolRouting::Concurrency,
            PoolRouting::Reset,
        ] {
            let value = field.value(&editor.request.draft);
            let id = Id::PoolRouting(editor.key.clone(), field);
            rows.push(match field {
                PoolRouting::Concurrency => Row::new(id, field.label(), value, Control::Text),
                _ => Row::choice(id, field.label(), &value, &value),
            });
        }
        if editor.request.pool_id.is_some() {
            rows.push(Row::new(Id::PoolDelete, "Delete", "", Control::Action));
        }
        rows.push(Row::new(Id::PoolCancel, "Cancel", "", Control::Action));
        rows.push(Row::new(Id::PoolSave, "Save", "", Control::Action));
        for row in &mut rows {
            row.enabled = self.can_write().is_ok()
                && match &row.id {
                    Id::PoolAdd(_) => !self.pool_route_options(&row.id).is_empty(),
                    Id::PoolSave => {
                        !editor.request.draft.label.trim().is_empty()
                            && !editor.request.draft.slug.is_empty()
                    }
                    _ => true,
                };
        }
        rows
    }

    /// Facts come only from the returned redacted contract. Each can be opened
    /// in the existing wrapped detail panel when it is wider than a terminal row.
    pub(super) fn diagnostics_facts(&self) -> Vec<(String, String)> {
        let Some(view) = &self.diagnostics else {
            return Vec::new();
        };
        let mut facts = vec![
            ("Version".into(), view.runtime_version.clone()),
            ("Last check".into(), view.observed_at.to_string()),
        ];
        for check in view
            .checks
            .iter()
            .filter(|check| !matches!(check.state.as_str(), "ok" | "passed"))
        {
            facts.push((
                check.name.clone(),
                format!("{} · {}", check.state, check.explanation),
            ));
        }
        for event in &view.events {
            facts.push((
                format!("{} · {}", event.at, event.operation),
                event.outcome.clone(),
            ));
        }
        facts
    }

    fn diagnostics_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::new(
            Id::CheckDiagnostics,
            if self.diagnostics.is_some() {
                "Check again"
            } else {
                "Run check"
            },
            "",
            Control::Action,
        )];
        if self.diagnostics.is_some() {
            rows.push(Row::new(
                Id::ExportDiagnostics,
                "Export",
                "",
                Control::Action,
            ));
        }
        rows.extend(self.diagnostics_facts().into_iter().enumerate().map(
            |(index, (label, value))| {
                if index < 2 {
                    Row::read(label, value)
                } else {
                    Row::new(Id::DiagnosticFact(index), label, value, Control::Action)
                }
            },
        ));
        rows
    }

    /// The rows the cursor can reach: the section's rows, narrowed by the filter.
    pub(super) fn visible_rows(&self, access: AccessScope) -> Vec<Row> {
        let rows = self.rows(access);
        match self
            .filter
            .as_ref()
            .map(|filter| filter.text().trim().to_lowercase())
            .filter(|query| !query.is_empty())
        {
            Some(query) => rows
                .into_iter()
                .filter(|row| {
                    row.selectable()
                        && (row.label.to_lowercase().contains(&query)
                            || row
                                .hint
                                .as_ref()
                                .is_some_and(|hint| hint.to_lowercase().contains(&query)))
                })
                .collect(),
            None => rows,
        }
    }

    fn update_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::read("Version", "")];
        let Some(metadata) = &self.installation else {
            return rows;
        };
        let version = match &self.update_check {
            Some(UpdateCheck::Available { candidate, .. }) => {
                format!("{} → {}", metadata.daemon.version, candidate.version)
            }
            _ => metadata.daemon.version.clone(),
        };
        rows.push(Row::read("Kanto server", version));
        match &metadata.update_support {
            UpdateSupport::Manual { reason } => rows.push(Row::read("Updates", reason)),
            UpdateSupport::InstallationOwner { .. } => {
                let mut check = Row::new(Id::CheckUpdate, "Check for updates", "", Control::Action);
                check.enabled = self.update_request.is_none();
                rows.push(check);
            }
        }
        match &self.update_check {
            Some(UpdateCheck::Current { .. }) => {
                rows.push(Row::read("You're up to date", ""));
            }
            Some(UpdateCheck::Unavailable { .. }) => {
                rows.push(Row::read("No update for this install", ""));
            }
            _ => {}
        }
        rows
    }

    fn transcript_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::read("Transcript", "")];
        if let Some(saved) = &self.device {
            rows.extend(
                [
                    TranscriptRow::Tools,
                    TranscriptRow::Thinking,
                    TranscriptRow::Codemode,
                ]
                .into_iter()
                .map(|row| {
                    Row::choice(
                        Id::Transcript(row),
                        row.label(),
                        row.value(saved),
                        row.value(saved),
                    )
                    .hint(row.hint())
                    .changed(row.value(saved) != row.value(&DevicePreferences::default()))
                }),
            );
        }
        rows
    }

    fn general_rows(&self, access: AccessScope) -> Vec<Row> {
        let Some(config) = self.config() else {
            return vec![Row::read("", "")];
        };
        vec![
            Row::read("You", ""),
            Row::new(
                Id::DisplayName,
                "Your name",
                &config.preferences.display_name,
                Control::Text,
            ),
            Row::new(
                Id::ThisDevice,
                "This device",
                config.machine_name.as_deref().unwrap_or("Machines"),
                Control::Action,
            ),
            Row::read("Access", ""),
            Row::choice(
                Id::Access,
                "Access",
                crate::access::label(access),
                access_label(access),
            )
            .hint("What the agent may change in this chat"),
        ]
    }

    fn model_defaults(&self) -> Vec<Row> {
        let Some(config) = self.config() else {
            return Vec::new();
        };
        let default = config.default_runtime.as_ref();
        let model = match default {
            Some(selection) => self
                .catalog()
                .and_then(|models| {
                    models.iter().find(|choice| {
                        choice.provider == selection.provider_id
                            && choice.model == selection.model_id
                    })
                })
                .map_or_else(
                    || selection.model_id.clone(),
                    |choice| format!("{} · {}", choice.label, choice.provider_label),
                ),
            None => "Not set".to_owned(),
        };
        let mut effort = match default {
            Some(selection) => Row::choice(
                Id::Effort,
                "Default effort",
                &effort_key(selection.thinking_variant),
                selection.thinking_variant.label(),
            ),
            None => Row::new(Id::Effort, "Default effort", "", Control::Choice)
                .disabled("Choose a default model first"),
        };
        if default.is_none() {
            effort.choice = None;
        }
        vec![
            Row::read("Defaults", ""),
            Row::new(Id::Model, "Default model", model, Control::Choice)
                .hint("Choose the model for new chats")
                .changed(default.is_some()),
            if effort.enabled {
                effort.hint("How much the model thinks by default")
            } else {
                effort
            },
            Row::choice(
                Id::Codemode,
                "Codemode",
                codemode_key(config.preferences.model_rules.all.codemode()),
                codemode_label(config.preferences.model_rules.all.codemode()),
            )
            .hint("Choose how the agent calls tools")
            .changed(config.preferences.model_rules.all.codemode() != Codemode::default()),
        ]
    }

    fn network_rows(&self) -> Vec<Row> {
        if let Some(draft) = &self.proxy_draft {
            let proxy = &draft.endpoint;
            let mut rows = vec![Row::read(
                if draft.index.is_none() {
                    "Add proxy"
                } else {
                    &proxy.label
                },
                "",
            )];
            for (field, value) in [
                (ProxyField::Name, proxy.label.clone()),
                (ProxyField::Address, proxy.url.clone()),
                (
                    ProxyField::Username,
                    proxy.username.clone().unwrap_or_default(),
                ),
                (
                    ProxyField::Password,
                    proxy
                        .password
                        .as_ref()
                        .and_then(|reference| {
                            self.proxy_secrets
                                .iter()
                                .find(|secret| &secret.reference == reference)
                        })
                        .map(|secret| secret.definition.name.clone())
                        .unwrap_or_else(|| {
                            if proxy.password.is_some() {
                                "Saved secret not listed (check Secrets)"
                            } else {
                                "None"
                            }
                            .into()
                        }),
                ),
                (ProxyField::Bypass, proxy.bypass_hosts.join(", ")),
                (ProxyField::Save, String::new()),
                (ProxyField::Cancel, String::new()),
            ] {
                rows.push(Row::new(
                    Id::ProxyField(field),
                    if field == ProxyField::Save && draft.index.is_none() {
                        "Add"
                    } else {
                        field.label()
                    },
                    value,
                    Control::Action,
                ));
            }
            if draft.index.is_some() {
                let used =
                    |binding: &EgressBinding| *binding == EgressBinding::Proxy(proxy.id.clone());
                let in_use = used(&draft.baseline.configuration.default_egress)
                    || draft
                        .baseline
                        .configuration
                        .overrides
                        .iter()
                        .any(|route| used(&route.binding));
                let mut remove = Row::new(
                    Id::ProxyField(ProxyField::Remove),
                    "Remove",
                    "",
                    Control::Action,
                );
                remove.enabled = !in_use;
                rows.push(remove);
            }
            for row in &mut rows {
                row.enabled &= self.can_write().is_ok();
                if matches!(
                    row.id,
                    Id::ProxyField(ProxyField::Save | ProxyField::Remove)
                ) {
                    row.enabled &=
                        !self.network_loading && self.network.as_ref() == Some(&draft.baseline);
                }
                if row.id == Id::ProxyField(ProxyField::Save) {
                    row.enabled &= !proxy.label.trim().is_empty() && !proxy.url.is_empty();
                }
            }
            return rows;
        }
        let Some(saved) = &self.network else {
            return Vec::new();
        };
        let key = match &saved.configuration.default_egress {
            EgressBinding::Inherit => "inherit".to_owned(),
            EgressBinding::Direct => "direct".to_owned(),
            EgressBinding::Proxy(id) => format!("proxy:{id}"),
        };
        let label = self
            .choice_options(&Id::Proxy)
            .into_iter()
            .find(|option| option.value == key)
            .map(|option| option.label)
            .unwrap_or_default();
        let mut route = Row::choice(Id::Proxy, "Proxy", &key, label);
        route.enabled = self.can_write().is_ok() && !self.network_loading;
        let mut add = Row::new(Id::AddProxy, "Add proxy", "", Control::Action);
        add.enabled = route.enabled && saved.configuration.proxies.len() < 32;
        let mut rows = vec![route, Row::read("Proxies", ""), add];
        if saved.configuration.proxies.is_empty() {
            rows.push(Row::note("No proxies", ""));
        }
        for (index, proxy) in saved.configuration.proxies.iter().enumerate() {
            rows.push(Row::new(
                Id::ProxyEndpoint(index),
                &proxy.label,
                &proxy.url,
                Control::Action,
            ));
        }
        rows.push(Row::read("Per-service proxies", ""));
        let mut add = Row::new(Id::AddService, "Add service", "", Control::Action);
        add.enabled = self.can_write().is_ok()
            && !self.network_loading
            && self.network_targets_read.is_none()
            && !self.choice_options(&Id::AddService).is_empty();
        rows.push(add);
        if saved.configuration.overrides.is_empty() {
            rows.push(Row::note("No services", ""));
        }
        for route in &saved.configuration.overrides {
            let id = Id::ServiceRoute(route.scope.clone());
            let label = self
                .network_targets
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|target| target.scope == route.scope)
                .map_or("Saved service", |target| target.label.as_str());
            let key = match &route.binding {
                EgressBinding::Inherit => "inherit".to_owned(),
                EgressBinding::Direct => "direct".to_owned(),
                EgressBinding::Proxy(id) => format!("proxy:{id}"),
            };
            let value = self
                .choice_options(&id)
                .into_iter()
                .find(|option| option.value == key)
                .map(|option| option.label)
                .unwrap_or_default();
            let mut row = Row::choice(id, label, &key, value);
            row.enabled = self.can_write().is_ok() && !self.network_loading;
            rows.push(row);
        }
        let mut check = Row::new(
            Id::CheckNetwork,
            "Check",
            self.network_check
                .as_ref()
                .map_or("", |check| if check.valid { "✓" } else { "×" }),
            Control::Action,
        );
        check.enabled = self.can_write().is_ok() && !self.network_loading && !self.network_checking;
        rows.push(check);
        rows
    }

    fn editor_rows(&self) -> Vec<Row> {
        if let Some(draft) = &self.program_draft {
            let mut rows = vec![
                Row::read(
                    if draft.shell {
                        "Shell"
                    } else {
                        "Custom editor"
                    },
                    "",
                ),
                Row::new(
                    Id::ProgramField(ProgramField::Program),
                    "Program",
                    &draft.command.executable,
                    Control::Text,
                ),
                Row::new(
                    Id::ProgramField(ProgramField::Arguments),
                    "Arguments",
                    super::program_arguments_text(&draft.command.arguments),
                    Control::Text,
                ),
                Row::new(
                    Id::ProgramField(ProgramField::Save),
                    "Save",
                    "",
                    Control::Action,
                ),
                Row::new(
                    Id::ProgramField(ProgramField::Cancel),
                    "Cancel",
                    "",
                    Control::Action,
                ),
            ];
            for row in &mut rows {
                row.enabled = self.can_write().is_ok();
                if row.id == Id::ProgramField(ProgramField::Save) {
                    row.enabled &= !self.config_loading
                        && self.config.as_ref() == Some(&draft.baseline)
                        && (draft.command.valid()
                            || (draft.command.executable.is_empty()
                                && draft.command.arguments.is_empty()));
                }
            }
            return rows;
        }
        if let Some(draft) = &self.language_draft {
            let choice = &draft.choice;
            let mut rows = vec![
                Row::read(
                    if draft.index.is_some() {
                        &choice.language
                    } else {
                        "Add language"
                    },
                    "",
                ),
                Row::new(
                    Id::LanguageField(LanguageField::Language),
                    "Language",
                    &choice.language,
                    Control::Action,
                ),
                Row::new(
                    Id::LanguageField(LanguageField::Server),
                    "Server",
                    choice.server_id.as_deref().unwrap_or("Off"),
                    Control::Action,
                ),
                Row::toggle(
                    Id::LanguageField(LanguageField::Formatting),
                    "Formatting",
                    choice.formatting,
                ),
                Row::toggle(
                    Id::LanguageField(LanguageField::Diagnostics),
                    "Diagnostics",
                    choice.diagnostics,
                ),
                Row::new(
                    Id::LanguageField(LanguageField::Save),
                    "Save",
                    "",
                    Control::Action,
                ),
                Row::new(
                    Id::LanguageField(LanguageField::Cancel),
                    "Cancel",
                    "",
                    Control::Action,
                ),
            ];
            if draft.index.is_some() {
                rows.push(Row::new(
                    Id::LanguageField(LanguageField::Remove),
                    "Remove",
                    "",
                    Control::Action,
                ));
            }
            for row in &mut rows {
                row.enabled = self.can_write().is_ok();
                if matches!(
                    row.id,
                    Id::LanguageField(LanguageField::Save | LanguageField::Remove)
                ) {
                    row.enabled &=
                        !self.config_loading && self.config.as_ref() == Some(&draft.baseline);
                }
                if row.id == Id::LanguageField(LanguageField::Save) {
                    row.enabled &= !choice.language.is_empty()
                        && (draft.index.is_some()
                            || draft.baseline.preferences.editor.language_servers.len() < 32);
                }
            }
            return rows;
        }
        let Some(config) = self.config() else {
            return vec![Row::read("", "")];
        };
        let editor = &config.preferences.editor;
        let kind = match editor.external_editor.as_ref() {
            None => "builtin",
            Some(command) if command.executable == "code" && command.arguments == ["--wait"] => {
                "code"
            }
            Some(command) if command.executable == "zed" && command.arguments == ["--wait"] => {
                "zed"
            }
            Some(_) => "custom",
        };
        let label = match kind {
            "builtin" => "Built-in",
            "code" => "VS Code",
            "zed" => "Zed",
            _ => "Custom…",
        };
        let defaults = kanto_contracts::configuration::EditorPreferences::default();
        let mut rows = vec![
            Row::read("Editor", ""),
            Row::choice(Id::EditorChoice, "Editor", kind, label)
                .hint("Choose where files open")
                .changed(editor.external_editor.is_some()),
        ];
        if kind == "custom" {
            let command = editor.external_editor.as_ref().unwrap();
            rows.push(Row::new(
                Id::EditorCommand,
                "Command",
                format!("{} {}", command.executable, command.arguments.join(" ")).trim(),
                Control::Action,
            ));
        }
        rows.extend([
            Row::toggle(Id::Editor(EditorFlag::Vim), "Vim keys", editor.vim_mode)
                .hint("Use Vim shortcuts in the editor")
                .changed(editor.vim_mode != defaults.vim_mode),
            Row::toggle(
                Id::Editor(EditorFlag::CodeTools),
                "Code tools",
                editor.code_tools,
            )
            .hint("Show suggestions and checks in the editor")
            .changed(editor.code_tools != defaults.code_tools),
            Row::toggle(
                Id::Editor(EditorFlag::FormatAfterEdits),
                "Format after edits",
                editor.format_after_edits,
            )
            .hint("Tidy code after the agent edits it")
            .changed(editor.format_after_edits != defaults.format_after_edits),
            Row::read("Terminal", ""),
            Row::new(
                Id::Shell,
                "Shell",
                editor
                    .shell
                    .as_ref()
                    .map_or("System default", |command| command.executable.as_str()),
                Control::Action,
            )
            .hint("Choose what opens in your terminal")
            .changed(editor.shell.is_some()),
            Row::read("Language servers", ""),
            Row::new(Id::AddLanguage, "Add language", "", Control::Action),
        ]);
        if editor.language_servers.is_empty() {
            rows.push(Row::note("No overrides", ""));
        }
        for (index, choice) in editor.language_servers.iter().enumerate() {
            rows.push(Row::new(
                Id::Language(index),
                &choice.language,
                choice.server_id.as_deref().unwrap_or("Off"),
                Control::Action,
            ));
        }
        rows
    }

    fn tool_rows(&self) -> Vec<Row> {
        if let Some(draft) = &self.rule_draft {
            let mut rule = draft.rule.clone();
            let mut rows = vec![
                Row::read(sentence_case_tool_name(&rule.tool), ""),
                Row::choice(
                    Id::RuleApproval,
                    "Rule",
                    rule_key(rule.approval),
                    rule_label(rule.approval),
                ),
                Row::read("Status", tool_status(&rule)),
            ];
            for target in RuleTarget::ALL {
                let values = target.values(&mut rule);
                let value = match values {
                    None if target == RuleTarget::Projects => "All projects".into(),
                    None => "Any".into(),
                    Some(values) if values.is_empty() => "Only these".into(),
                    Some(values) => values.join(", "),
                };
                rows.push(Row::choice(
                    Id::RuleTarget(target),
                    target.label(),
                    if values.is_some() { "only" } else { "any" },
                    value,
                ));
            }
            rows.push(Row::new(Id::RuleSave, "Save", "", Control::Action));
            rows.push(Row::new(Id::RuleCancel, "Cancel", "", Control::Action));
            if draft
                .baseline
                .policy
                .rules
                .iter()
                .any(|saved| saved.tool == rule.tool)
            {
                rows.push(Row::new(Id::RuleRemove, "Remove", "", Control::Action));
            }
            for row in &mut rows {
                row.enabled = self.can_write().is_ok() && !self.tools_loading;
                if matches!(row.id, Id::RuleSave | Id::RuleRemove) {
                    row.enabled &= self.tools.as_ref() == Some(&draft.baseline);
                }
            }
            return rows;
        }
        let Some(view) = self.tools() else {
            return vec![Row::read("", "")];
        };
        let mut rows = vec![Row::read("Built-in", "")];
        for (index, (label, _)) in TOOL_GROUPS.iter().enumerate() {
            let id = Id::ToolGroup(index);
            let members = id.tool_members(view);
            let mut statuses = members
                .iter()
                .map(|tool| tool_status(&Self::tool_rule(view, tool)));
            if let Some(first) = statuses.next() {
                let status = if statuses.all(|status| status == first) {
                    first
                } else {
                    "Mixed"
                };
                rows.push(Row::new(id, *label, status, Control::Choice).changed(status != "Allow"));
            }
        }
        rows.push(Row::read("Tool rules", ""));
        rows.extend(
            view.tools
                .iter()
                .filter(|tool| {
                    !TOOL_GROUPS
                        .iter()
                        .any(|(_, members)| members.contains(&tool.as_str()))
                })
                .map(|tool| {
                    let status = tool_status(&Self::tool_rule(view, tool));
                    Row::new(
                        Id::Tool(tool.clone()),
                        sentence_case_tool_name(tool),
                        status,
                        Control::Choice,
                    )
                    .changed(status != "Allow")
                }),
        );
        if view
            .tools
            .iter()
            .any(|tool| !view.policy.rules.iter().any(|rule| &rule.tool == tool))
        {
            rows.push(Row::new(
                Id::AddToolRule,
                "Add rule",
                "Choose a tool",
                Control::Choice,
            ));
        }
        for rule in &view.policy.rules {
            rows.push(Row::new(
                Id::ToolRule(rule.tool.clone()),
                sentence_case_tool_name(&rule.tool),
                tool_status(rule),
                Control::Action,
            ));
        }
        rows
    }

    fn account_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::new(
            Id::AddAccount,
            "Add account",
            "Choose a provider",
            Control::Action,
        )];
        if let Some(attempt) = self.attempt() {
            rows.extend(attempt_rows(
                attempt,
                self.accounts_writing || self.oauth_checking,
            ));
        }
        let Some(groups) = self.groups() else {
            return rows;
        };
        let before = rows.len();
        for group in groups {
            if group.load_failed {
                let message = if group.accounts.is_ok() {
                    "Couldn't refresh accounts"
                } else {
                    "Couldn't load accounts"
                };
                rows.push(Row::read(&group.label, message));
            }
            match &group.accounts {
                Ok(list) if list.is_empty() => {}
                Ok(list) => {
                    if !group.load_failed {
                        rows.push(Row::read(&group.label, ""));
                    }
                    for view in list {
                        rows.push(Row::new(
                            Id::Account {
                                provider: group.provider.clone(),
                                id: view.id.clone(),
                            },
                            view.label.clone(),
                            account_value(view),
                            Control::Action,
                        ));
                        if self.usage_target.as_ref()
                            == Some(&(group.provider.clone(), view.id.clone()))
                        {
                            rows.extend(self.usage_rows(view));
                        }
                        // Only an account whose provider has more than one method can switch.
                        if let Some(methods) = connect_choices(&group.provider) {
                            let id = Id::Connect {
                                provider: group.provider.clone(),
                                id: view.id.clone(),
                            };
                            rows.push(
                                if let Some(method) =
                                    methods.iter().find(|method| method.id == view.method)
                                {
                                    Row::choice(
                                        id,
                                        "Connect with",
                                        &connect_key(method, view),
                                        connection_label(method, &view.region),
                                    )
                                } else {
                                    Row::new(id, "Connect with", "Not set", Control::Choice)
                                },
                            );
                        }
                    }
                }
                Err(_) => {}
            }
        }
        if rows.len() == before && groups.iter().all(|group| group.accounts.is_ok()) {
            rows.push(Row::read("Accounts", "No accounts yet"));
        }
        rows
    }

    fn usage_rows(&self, account: &ProviderAccountView) -> Vec<Row> {
        use kanto_contracts::providers::{payg, quota};
        use kanto_frontend_shared::presentation::relative_time::relative_time;
        let usage = self.usage.as_ref().filter(|view| {
            view.provider_id == account.provider_id && view.account_id == account.id
        });
        let updated = usage
            .filter(|view| view.cached_at > 0)
            .map_or_else(String::new, |view| {
                format!(
                    "Updated {}",
                    relative_time(
                        Some(view.cached_at),
                        kanto_platform::clock::unix_timestamp()
                    )
                )
            });
        let mut rows = vec![Row::read("Account info", updated)];
        if let Some(view) = usage {
            if let quota::Status::Available(snapshot) = &view.usage.subscription_quota {
                if let Some(plan) = &snapshot.plan {
                    rows.push(Row::read(format!("{plan} plan"), ""));
                }
                for window in &snapshot.windows {
                    let unit = match window.kind {
                        quota::WindowKind::Requests => "requests",
                        quota::WindowKind::Tokens => "tokens",
                        quota::WindowKind::Credits => "credits",
                        quota::WindowKind::ToolCalls => "tool calls",
                        quota::WindowKind::Other => "",
                    };
                    let mut values = Vec::new();
                    if !unit.is_empty() {
                        match (window.used, window.limit) {
                            (Some(used), Some(limit)) => {
                                values.push(format!("{used}/{limit} {unit}"))
                            }
                            (Some(used), None) => values.push(format!("{used} {unit}")),
                            (None, Some(limit)) => values.push(format!("{limit} {unit}")),
                            _ => {}
                        }
                        if let Some(left) = window.remaining {
                            values.push(format!("{left} {unit} left"));
                        }
                    }
                    if let Some(percent) = window.used_percent {
                        values.push(format!("{percent}%"));
                    }
                    if !values.is_empty() {
                        rows.push(Row::read(&window.label, values.join(" · ")));
                    }
                    if let Some(reset) = &window.reset_at {
                        rows.push(Row::read("", format!("Resets {reset}")));
                    }
                }
            }
            if let payg::Status::Available(snapshot) = &view.usage.payg {
                for balance in &snapshot.balances {
                    rows.push(Row::read(
                        &balance.label,
                        format!("{} {}", balance.available, balance.currency),
                    ));
                }
                if let Some(credits) = snapshot.unpriced_credit_quantity {
                    rows.push(Row::read("Balance", format!("{credits} credits")));
                }
                for spend in &snapshot.spend {
                    rows.push(Row::read(
                        &spend.label,
                        format!("{} {}", spend.amount, spend.currency),
                    ));
                }
                for budget in &snapshot.budgets {
                    rows.push(Row::read(
                        &budget.label,
                        format!("{} {} left", budget.remaining, budget.currency),
                    ));
                }
            }
        }
        if !account.claim_required && account.revision.is_some() {
            let mut refresh = Row::new(
                Id::Refresh {
                    provider: account.provider_id.clone(),
                    account: account.id.clone(),
                },
                "Refresh",
                "",
                Control::Action,
            );
            refresh.enabled = self.can_write_account().is_ok()
                && self.usage_load.is_none()
                && !self.accounts_loading;
            rows.push(refresh);
        }
        rows
    }

    fn search_rows(&self) -> Vec<Row> {
        let Some(saved) = self.search() else {
            return vec![Row::read("", "")];
        };
        vec![
            Row::choice(
                Id::Search(SearchRow::Mode),
                "Mode",
                search::mode_key(saved.mode),
                search::mode_label(saved.mode),
            ),
            Row::new(
                Id::Search(SearchRow::Providers),
                "Providers",
                if saved.providers.is_empty() {
                    "None".to_owned()
                } else {
                    saved.providers.join(" › ")
                },
                Control::List,
            ),
            Row::new(
                Id::Search(SearchRow::Combine),
                "Combine model",
                match search::combine_text(saved.combine_model.as_ref()) {
                    text if text.is_empty() => "Not set".to_owned(),
                    text => text,
                },
                Control::Text,
            ),
            Row::new(
                Id::Search(SearchRow::Overrides),
                "Overrides",
                saved.model_overrides.len().to_string(),
                Control::List,
            ),
        ]
    }

    /// The options a row's modal lists, and the ones Left and Right cycle through.
    pub(super) fn choice_options(&self, id: &Id) -> Vec<Opt> {
        match id {
            Id::ImportBot | Id::ImportCollision(_) => self.backup.options(id),
            Id::BrowserDefault | Id::BrowserAgent => self.browser.options(id),
            Id::ReduceMotion => ["System", "On", "Off"]
                .into_iter()
                .map(|value| Opt {
                    hint: None,
                    value: value.into(),
                    label: value.into(),
                })
                .collect(),
            Id::ConnectionField(key, field) => {
                let Some(people) = self.people.as_ref().filter(|p| &p.key == key) else {
                    return Vec::new();
                };
                match field {
                    ConnectionField::Tab if people.draft.is_none() => ConnectionTab::ALL
                        .iter()
                        .map(|tab| Opt {
                            hint: None,
                            value: tab.label().into(),
                            label: tab.label().into(),
                        })
                        .collect(),
                    ConnectionField::Destination if !people.inspection.test_locked() => people
                        .connection
                        .definition
                        .draft
                        .access
                        .destinations
                        .iter()
                        .enumerate()
                        .map(|(i, d)| Opt {
                            hint: None,
                            value: i.to_string(),
                            label: destination_label(d),
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            }
            Id::PersonField(key, field) => {
                let Some(people) = &self.people else {
                    return Vec::new();
                };
                if !people.draft.as_ref().is_some_and(|d| &d.key == key) {
                    return Vec::new();
                }
                match field {
                    PersonField::Chat => people
                        .connection
                        .definition
                        .draft
                        .access
                        .destinations
                        .iter()
                        .enumerate()
                        .map(|(i, destination)| Opt {
                            hint: None,
                            value: i.to_string(),
                            label: destination_label(destination),
                        })
                        .collect(),
                    PersonField::Model => people
                        .routes
                        .iter()
                        .map(|route| Opt {
                            hint: None,
                            value: serde_json::to_string(&ExactInference {
                                provider_id: route.provider.clone(),
                                account_id: route.account.clone(),
                                model_id: route.model.clone(),
                            })
                            .expect("model route contains only strings"),
                            label: route.label.clone(),
                        })
                        .collect(),
                    PersonField::Project if people.options_loaded => std::iter::once(Opt {
                        hint: None,
                        value: String::new(),
                        label: "No project".into(),
                    })
                    .chain(people.projects.iter().map(|p| Opt {
                        hint: None,
                        value: p.id.clone(),
                        label: p.label.clone(),
                    }))
                    .collect(),
                    _ => Vec::new(),
                }
            }
            Id::AgentField(key, field) => {
                let Some(draft) = self.agent_draft.as_ref().filter(|draft| &draft.key == key)
                else {
                    return Vec::new();
                };
                match field {
                    AgentField::Tools => [
                        ("all", "All tools"),
                        ("read", "Read only"),
                        ("custom", "Custom"),
                    ]
                    .into_iter()
                    .map(|(value, label)| Opt {
                        hint: None,
                        value: value.into(),
                        label: label.into(),
                    })
                    .collect(),
                    AgentField::Model => self
                        .agent_models
                        .iter()
                        .enumerate()
                        .map(|(index, choice)| Opt {
                            hint: None,
                            value: index.to_string(),
                            label: choice.label.clone(),
                        })
                        .collect(),
                    AgentField::Effort => self
                        .agent_model(&draft.profile)
                        .into_iter()
                        .flat_map(|choice| &choice.efforts)
                        .map(|variant| Opt {
                            hint: None,
                            value: variant.label().into(),
                            label: variant.label().into(),
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            }
            Id::PoolRouting(key, field) => {
                if self
                    .pool_editor
                    .as_ref()
                    .is_some_and(|editor| &editor.key == key)
                {
                    field.options()
                } else {
                    Vec::new()
                }
            }
            Id::AddService => self
                .network_targets
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|target| {
                    self.network.as_ref().is_some_and(|saved| {
                        !saved
                            .configuration
                            .overrides
                            .iter()
                            .any(|route| route.scope == target.scope)
                    })
                })
                .map(|target| Opt {
                    hint: None,
                    value: serde_json::to_string(&target.scope).expect("network target"),
                    label: target.label.clone(),
                })
                .collect(),
            Id::ServiceRoute(_) => {
                let mut options = self.choice_options(&Id::Proxy);
                options.push(Opt {
                    hint: None,
                    value: "remove".into(),
                    label: "Remove route".into(),
                });
                options
            }
            Id::Proxy => {
                let mut options = vec![
                    Opt {
                        hint: None,
                        value: "inherit".into(),
                        label: "System default".into(),
                    },
                    Opt {
                        hint: None,
                        value: "direct".into(),
                        label: "Direct".into(),
                    },
                ];
                if let Some(saved) = &self.network {
                    options.extend(saved.configuration.proxies.iter().map(|proxy| Opt {
                        hint: None,
                        value: format!("proxy:{}", proxy.id),
                        label: proxy.label.clone(),
                    }));
                }
                options
            }
            Id::ProxyField(ProxyField::Password) => {
                let mut options = vec![Opt {
                    hint: None,
                    value: String::new(),
                    label: "None".into(),
                }];
                if let Some(draft) = &self.proxy_draft {
                    options.extend(
                        self.proxy_secrets
                            .iter()
                            .filter(|secret| secret.can_supply_proxy_password(&draft.endpoint.id))
                            .map(|secret| Opt {
                                hint: None,
                                value: secret.reference.id.clone(),
                                label: secret.definition.name.clone(),
                            }),
                    );
                }
                options
            }
            Id::EditorChoice => [
                ("builtin", "Built-in"),
                ("code", "VS Code"),
                ("zed", "Zed"),
                ("custom", "Custom…"),
            ]
            .into_iter()
            .map(|(value, label)| Opt {
                hint: None,
                value: value.into(),
                label: label.into(),
            })
            .collect(),
            Id::Model => self.model_options(),
            Id::Transcript(row) => row
                .options()
                .iter()
                .map(|value| Opt {
                    hint: None,
                    value: (*value).into(),
                    label: (*value).into(),
                })
                .collect(),
            Id::Effort => EFFORTS
                .iter()
                .map(|variant| Opt {
                    hint: None,
                    value: effort_key(*variant),
                    label: variant.label().to_owned(),
                })
                .collect(),
            Id::Access => ACCESS
                .iter()
                .map(|scope| Opt {
                    hint: None,
                    value: crate::access::label(*scope).to_owned(),
                    label: access_label(*scope).to_owned(),
                })
                .collect(),
            Id::Codemode => CODEMODE
                .into_iter()
                .map(|mode| Opt {
                    hint: Some(codemode_hint(mode).into()),
                    value: codemode_key(mode).to_owned(),
                    label: codemode_label(mode).into(),
                })
                .collect(),
            Id::AddToolRule => self
                .tools
                .iter()
                .flat_map(|view| {
                    view.tools
                        .iter()
                        .filter(|tool| !view.policy.rules.iter().any(|rule| &rule.tool == *tool))
                        .map(|tool| Opt {
                            hint: None,
                            value: tool.clone(),
                            label: sentence_case_tool_name(tool),
                        })
                })
                .collect(),
            Id::RuleApproval => rule_options(),
            Id::RuleTarget(target) => vec![
                Opt {
                    hint: None,
                    value: "any".into(),
                    label: if *target == RuleTarget::Projects {
                        "All projects"
                    } else {
                        "Any"
                    }
                    .into(),
                },
                Opt {
                    hint: None,
                    value: "only".into(),
                    label: "Only these".into(),
                },
            ],
            Id::Tool(_) | Id::ToolGroup(_) => rule_options(),
            Id::Search(SearchRow::Mode) => search::MODES
                .into_iter()
                .map(|mode| Opt {
                    hint: None,
                    value: search::mode_key(mode).to_owned(),
                    label: search::mode_label(mode).to_owned(),
                })
                .collect(),
            Id::Connect { provider, .. } => connect_options(provider),
            Id::AddAccount => inventory()
                .into_iter()
                .map(|group| Opt {
                    hint: None,
                    value: group.provider,
                    label: group.label,
                })
                .collect(),
            Id::Account { provider, id } => self.account_menu(provider, id),
            _ => Vec::new(),
        }
    }

    /// Choices Left and Right can move through without opening a list.
    pub(super) fn cyclable(id: &Id) -> bool {
        matches!(
            id,
            Id::Effort
                | Id::Access
                | Id::Codemode
                | Id::Transcript(_)
                | Id::ReduceMotion
                | Id::Search(SearchRow::Mode)
        )
    }

    /// What can be done to an account, in the order the window offers it.
    fn account_menu(&self, provider: &str, id: &str) -> Vec<Opt> {
        let Some(group) = self.accounts_for_provider(provider) else {
            return Vec::new();
        };
        let Ok(list) = &group.accounts else {
            return Vec::new();
        };
        let Some(view) = list.iter().find(|view| view.id == id) else {
            return Vec::new();
        };
        let mut options = Vec::new();
        if view.claim_required {
            options.push(Opt {
                hint: None,
                value: "claim".into(),
                label: "Claim account".into(),
            });
        } else {
            options.push(Opt {
                hint: None,
                value: if view.enabled { "pause" } else { "resume" }.into(),
                label: pause_label(view).into(),
            });
        }
        options.push(Opt {
            hint: None,
            value: "signin".into(),
            label: if view.credential_present {
                "Sign in again".into()
            } else {
                "Sign in".into()
            },
        });
        if !view.claim_required {
            options.push(Opt {
                hint: None,
                value: "rename".into(),
                label: "Rename".into(),
            });
        }
        options.push(Opt {
            hint: None,
            value: "info".into(),
            label: "Account info".into(),
        });
        options.push(Opt {
            hint: None,
            value: "remove".into(),
            label: "Sign out and remove".into(),
        });
        options
    }

    /// The tool rule a change starts from. A tool with no rule is on and uses the default.
    pub(super) fn tool_rule(view: &ToolPolicyView, tool: &str) -> ToolRule {
        view.policy
            .rules
            .iter()
            .find(|rule| rule.tool == tool)
            .cloned()
            .unwrap_or_else(|| ToolRule::unrestricted(tool.to_owned()))
    }
}
