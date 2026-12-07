//! Tools & permissions: what each tool may do. A switch turns a tool on or off; a tool's own
//! page (the mock's DetailPage) picks when it asks, which projects it applies to, and the
//! programs, folders or websites it is limited to. Everything saves as it changes, as the mock's
//! autosave: switches and pickers at once, the limit lists after a pause and on leaving. Reads and
//! saves use the permission calls the web makes; the daemon lists the tools that can take a rule.

use super::catalog::Page;
use super::detail::{self, Trail, TrailEvent};
use super::layout::{
    card, chevron, empty, group, outline_button, row, row_icon, row_text, run, segment, select,
    select_with_hint, switch, SelectMenu,
};
use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme, TEXT_BASE};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, Entity, EventEmitter, FontWeight,
    Render, SharedString, Subscription, Task, Window,
};
use kanto_client::browser_sessions::BrowserSessionConnection;
use kanto_client::connection::ClientError;
use kanto_client::extension_settings::ExtensionSettingsConnection;
use kanto_client::mcp_settings::McpSettingsConnection;
use kanto_client::permissions_settings::PermissionsSettingsConnection;
use kanto_client::projects::ProjectConnection;
use kanto_client::providers::ProviderAccountsConnection;
use kanto_contracts::extension_settings::ExtensionKind;
use kanto_contracts::projects::ProjectDirectory;
use kanto_contracts::providers::tools::{
    ExportedToolBindingView, UpdateExportedToolBindingRequest,
};
use kanto_contracts::tools::policy::{
    Restriction, SaveToolPolicy, ToolApproval, ToolPolicy, ToolPolicyView, ToolRule,
};
use kanto_frontend_shared::presentation::tool_policy as rules;
use std::collections::HashMap;
use std::time::Duration;

/// The fields that hold one tool's limit lists, one entry per line, by `Restriction` index. A
/// limit has a field only while it is on; projects are picked under Applies to instead.
type Lists = [Option<Entity<TextInput>>; 4];

const MAX_INVENTORY_PAGES: usize = 20;
const MAX_TOOL_CHOICES: usize = 2_000;
const SAVE_ERROR: &str = "Couldn't save tool rules";
const CHANGED: &str = "These rules changed elsewhere.";
/// Typing saves after this pause, as the mock's autosave.
const TYPING_PAUSE: Duration = Duration::from_millis(600);
/// How long "Saved" shows after a change lands.
const SAVED_FOR: Duration = Duration::from_millis(1600);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolInventory {
    Extensions,
    Mcp,
}

impl ToolInventory {
    const ALL: [Self; 2] = [Self::Extensions, Self::Mcp];

    fn label(self) -> &'static str {
        match self {
            Self::Extensions => "extension",
            Self::Mcp => "MCP",
        }
    }
}

#[derive(Default)]
struct ToolChoices {
    tools: Vec<String>,
    after: Option<String>,
    next: Option<String>,
    reading: bool,
    // A failed request may have been for the first batch (no cursor).
    failed_after: Option<Option<String>>,
}

impl ToolChoices {
    fn add_installation(
        &mut self,
        id: String,
        tools: impl ExactSizeIterator<Item = String>,
    ) -> bool {
        // Stop before this installation so the next request can start at it.
        if self.tools.len() + tools.len() > MAX_TOOL_CHOICES {
            return false;
        }
        self.tools.extend(tools);
        self.next = Some(id);
        true
    }
}

/// The one picker or menu open on a tool's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picker {
    Asks,
    AppliesTo,
    Menu,
}

/// The Tools & permissions page: the saved rules, and the rules as the page shows them.
pub struct PermissionsPage {
    session: Session,
    trail: Entity<Trail>,
    /// The policy as saved. Its revision is the one a save must name.
    saved: Option<ToolPolicyView>,
    /// The rules as the page shows them; each change saves.
    rules: Vec<ToolRule>,
    lists: HashMap<String, Lists>,
    /// One per limit field, so typing saves after a pause.
    list_watch: Vec<Subscription>,
    /// The tool whose page is open.
    editing: Option<String>,
    picker: Option<Picker>,
    base_revision: i64,
    tool_choices: [ToolChoices; 2],
    provider_tools: Vec<ExportedToolBindingView>,
    provider_busy: bool,
    provider_reading: bool,
    /// Whether the Web search provider menu is open.
    search_menu: bool,
    /// The browser profile agents use, by name, once read; Browser's row names it.
    browser_agent: Option<String>,
    /// This machine's projects, for Applies to.
    projects: Vec<ProjectDirectory>,
    /// Typing waiting for its pause.
    pause: Option<Task<()>>,
    saving: bool,
    /// A change made while a save was on its way, sent when it lands.
    again: bool,
    saved_tick: Option<Task<()>>,
    /// The list problem last said, so a list that can't save says so once.
    told: Option<String>,
    policy_reading: bool,
    policy_read_failed: bool,
    /// A save lost while a read was on its way: read again and show it.
    reread: bool,
    _crumbs: Subscription,
}

/// Browser's row opens Settings › Browser, where its profile and access are set.
pub struct OpenBrowser;
/// A provider tool with no account to use opens Settings › Providers.
pub struct OpenProviders;
impl EventEmitter<OpenBrowser> for PermissionsPage {}
impl EventEmitter<OpenProviders> for PermissionsPage {}

/// A provider tool that searches the web, by its name or label.
fn is_search(tool: &ExportedToolBindingView) -> bool {
    format!("{} {}", tool.name, tool.label)
        .to_lowercase()
        .contains("search")
}

impl PermissionsPage {
    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        // A crumb above the tool's page closes it; what was typed saves first.
        let crumbs = cx.subscribe(&trail, |page: &mut Self, _, event: &TrailEvent, cx| {
            if matches!(
                event,
                TrailEvent::Close {
                    page: Page::Tools,
                    depth: 1,
                }
            ) {
                page.leave_tool(cx);
            }
        });
        Self {
            session,
            trail,
            saved: None,
            rules: Vec::new(),
            lists: HashMap::new(),
            list_watch: Vec::new(),
            editing: None,
            picker: None,
            base_revision: 0,
            tool_choices: Default::default(),
            provider_tools: Vec::new(),
            provider_busy: false,
            provider_reading: false,
            search_menu: false,
            browser_agent: None,
            projects: Vec::new(),
            pause: None,
            saving: false,
            again: false,
            saved_tick: None,
            told: None,
            policy_reading: false,
            policy_read_failed: false,
            reread: false,
            _crumbs: crumbs,
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.read_policy(false, cx);
        self.read_provider_tools(cx);
        self.read_browser_agent(cx);
        self.read_projects(cx);
        for inventory in ToolInventory::ALL {
            let after = self.tool_choices[inventory as usize].after.clone();
            self.read_tool_choices(inventory, after, cx);
        }
    }

    /// This machine's projects, for Applies to. A failed read leaves the list as it was.
    fn read_projects(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move { connection.projects().await.map_err(|e| e.to_string()) },
            |page, result, cx| {
                if let Ok(projects) = result {
                    page.projects = projects;
                    cx.notify();
                }
            },
        );
    }

    fn read_provider_tools(&mut self, cx: &mut Context<Self>) {
        if self.provider_busy || self.provider_reading {
            return;
        }
        self.provider_reading = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move { connection.exported_tools().await.map_err(|e| e.to_string()) },
            |page, result, cx| {
                page.provider_reading = false;
                if let Ok(tools) = result {
                    page.provider_tools = tools;
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// The browser profile agents use, for Browser's second line. A failed read leaves it out.
    fn read_browser_agent(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .browser_profiles()
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("{e:?}"))
            },
            |page, result, cx| {
                if let Ok(roster) = result {
                    page.browser_agent = Some(
                        roster
                            .agent_profile
                            .as_ref()
                            .and_then(|id| roster.profiles.iter().find(|p| &p.id == id))
                            .map_or_else(
                                || "Sandbox".to_owned(),
                                |profile| super::browser::profile_label(&profile.name),
                            ),
                    );
                }
                cx.notify();
            },
        );
    }

    /// Reads the saved policy. `replace` shows it even over changes still on their way, as after
    /// a save that lost to another change.
    fn read_policy(&mut self, replace: bool, cx: &mut Context<Self>) {
        if self.policy_reading {
            self.reread |= replace;
            return;
        }
        self.policy_reading = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .load_tool_policy()
                    .await
                    .map_err(|error| error.to_string())
            },
            move |page, result, cx| page.policy_read_finished(result, replace, cx),
        );
        cx.notify();
    }

    fn policy_read_finished(
        &mut self,
        result: Result<ToolPolicyView, String>,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        self.policy_reading = false;
        match result {
            Ok(view) => {
                self.policy_read_failed = false;
                if replace {
                    self.pause = None;
                    self.again = false;
                    self.apply_saved(view, cx);
                } else {
                    self.apply(view, cx);
                }
            }
            Err(_) => self.policy_read_failed = self.saved.is_none(),
        }
        // A save lost while this read was on its way: read again, and show what it finds.
        if std::mem::take(&mut self.reread) {
            self.read_policy(true, cx);
        }
        cx.notify();
    }

    fn read_tool_choices(
        &mut self,
        inventory: ToolInventory,
        after: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let choices = &mut self.tool_choices[inventory as usize];
        if choices.reading {
            return;
        }
        choices.reading = true;
        let connection = self.session.connection.clone();
        let requested_after = after.clone();
        run(
            cx,
            async move {
                let mut batch = ToolChoices {
                    after: after.clone(),
                    ..Default::default()
                };
                let mut cursor = after;
                'pages: for _ in 0..MAX_INVENTORY_PAGES {
                    cursor = match inventory {
                        ToolInventory::Extensions => {
                            let page = connection
                                .list_extensions(cursor)
                                .await
                                .map_err(|error| error.to_string())?;
                            for extension in page.items {
                                let reference = &extension.reference;
                                if extension.kind != ExtensionKind::Wasm {
                                    batch.next = Some(reference.id.clone());
                                    continue;
                                }
                                let tools = extension
                                    .available_tools
                                    .iter()
                                    .map(|name| reference.tool_policy_key(name));
                                if !batch.add_installation(reference.id.clone(), tools) {
                                    break 'pages;
                                }
                            }
                            page.next_after
                        }
                        ToolInventory::Mcp => {
                            let page = connection
                                .list_mcp_settings(cursor)
                                .await
                                .map_err(|error| error.to_string())?;
                            for server in page.items {
                                let reference = &server.reference;
                                let tools = server
                                    .tools
                                    .iter()
                                    .map(|tool| reference.tool_policy_key(&tool.name));
                                if !batch.add_installation(reference.id.clone(), tools) {
                                    break 'pages;
                                }
                            }
                            page.next_after
                        }
                    };
                    batch.next = cursor.clone();
                    if cursor.is_none() {
                        break;
                    }
                }
                batch.tools.sort_unstable();
                batch.tools.dedup();
                Ok(batch)
            },
            move |page, result, cx| {
                let choices = &mut page.tool_choices[inventory as usize];
                choices.reading = false;
                match result {
                    Ok(batch) => *choices = batch,
                    Err(_) => choices.failed_after = Some(requested_after),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn available(&self) -> impl Iterator<Item = (ToolInventory, &ToolChoices, &String)> {
        ToolInventory::ALL.into_iter().flat_map(move |inventory| {
            let choices = &self.tool_choices[inventory as usize];
            choices
                .tools
                .iter()
                .map(move |tool| (inventory, choices, tool))
        })
    }

    /// Shows a newer saved policy. Changes still on their way keep showing; their save names the
    /// older revision, loses, and then shows the saved one.
    fn apply(&mut self, view: ToolPolicyView, cx: &mut Context<Self>) {
        if self
            .saved
            .as_ref()
            .is_some_and(|saved| view.revision <= saved.revision)
        {
            return;
        }
        if self.pause.is_some() || self.saving {
            self.saved = Some(view);
            cx.notify();
            return;
        }
        self.apply_saved(view, cx);
    }

    /// Shows a saved policy, with a field for each limit that is on.
    fn apply_saved(&mut self, view: ToolPolicyView, cx: &mut Context<Self>) {
        self.base_revision = view.revision;
        self.rules = view.policy.rules.clone();
        self.lists.clear();
        self.list_watch.clear();
        let fields: Vec<(String, Restriction, String)> = self
            .rules
            .iter()
            .flat_map(|rule| {
                LIMITS.into_iter().filter_map(move |restriction| {
                    rules::restriction_list(rule, restriction)
                        .map(|values| (rule.tool.clone(), restriction, values.join("\n")))
                })
            })
            .collect();
        for rule in &self.rules {
            self.lists
                .insert(rule.tool.clone(), [None, None, None, None]);
        }
        for (tool, restriction, text) in fields {
            let input = self.list_input(restriction, &text, cx);
            if let Some(lists) = self.lists.get_mut(&tool) {
                lists[restriction as usize] = Some(input);
            }
        }
        self.saved = Some(view);
        cx.notify();
    }

    /// A field for one limit's entries, one per line; typing saves after a pause.
    fn list_input(
        &mut self,
        restriction: Restriction,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let hint = limit_presentation(restriction).2;
        let input = cx.new(|cx| TextInput::new(cx, hint, true, false).faint_placeholder());
        input.update(cx, |input, cx| input.set_text(text, cx));
        self.list_watch
            .push(cx.subscribe(&input, |page, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    page.typed(cx);
                }
            }));
        input
    }

    /// Opens a tool's page over the list.
    fn open_tool(&mut self, tool: String, cx: &mut Context<Self>) {
        self.flush(cx);
        self.picker = None;
        let title = tool_presentation(&tool).0;
        self.editing = Some(tool);
        self.trail.update(cx, |trail, cx| {
            if trail.on(Page::Tools).next().is_some() {
                trail.rename(Page::Tools, title, cx);
            } else {
                trail.open(Page::Tools, title, cx);
            }
        });
        cx.notify();
    }

    /// The tool's page closed: what was typed saves.
    fn leave_tool(&mut self, cx: &mut Context<Self>) {
        self.flush(cx);
        self.editing = None;
        self.picker = None;
        cx.notify();
    }

    /// Changes one rule, adding it when the tool has none, and saves.
    fn edit_rule(
        &mut self,
        tool: &str,
        change: impl FnOnce(&mut ToolRule),
        cx: &mut Context<Self>,
    ) {
        if let Some(rule) = self.rules.iter_mut().find(|rule| rule.tool == tool) {
            change(rule);
        } else {
            let mut rule = default_rule(tool);
            change(&mut rule);
            self.rules.push(rule);
            self.lists
                .entry(tool.to_owned())
                .or_insert([None, None, None, None]);
        }
        self.commit(cx);
        cx.notify();
    }

    /// Turns a limit on (an empty list, which permits nothing, until entries are typed) or off.
    fn toggle_restriction(
        &mut self,
        tool: &str,
        restriction: Restriction,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let index = restriction as usize;
        let field = on.then(|| self.list_input(restriction, "", cx));
        self.lists
            .entry(tool.to_owned())
            .or_insert([None, None, None, None])[index] = field;
        let values = on.then(Vec::new);
        self.edit_rule(
            tool,
            |rule| rules::set_restriction(rule, restriction, values),
            cx,
        );
    }

    /// A tool's switch. Off remembers Always allow, so on brings it back.
    fn toggle_tool(&mut self, tool: &str, enabled: bool, cx: &mut Context<Self>) {
        self.edit_rule(tool, |rule| rule.set_on(enabled), cx);
    }

    /// Reset to default: the tool's rule goes, and its page shows the default.
    fn reset_rule(&mut self, tool: &str, cx: &mut Context<Self>) {
        self.picker = None;
        self.rules.retain(|rule| rule.tool != tool);
        self.lists.remove(tool);
        self.commit(cx);
        cx.notify();
    }

    /// Typing saves after a pause.
    fn typed(&mut self, cx: &mut Context<Self>) {
        self.pause = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let _ = page.update(cx, |page, cx| {
                page.pause = None;
                page.commit(cx);
            });
        }));
    }

    /// Saves typing that is still waiting for its pause: leaving the page or the tool.
    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        if self.pause.take().is_some() {
            self.commit(cx);
        }
    }

    /// The rules to save: each list as typed, or, while it can't be read, as saved. A list that
    /// can't be read says why once.
    fn rules_to_save(&mut self, saved: &ToolPolicyView, cx: &mut Context<Self>) -> Vec<ToolRule> {
        let mut problem = None;
        let mut next = Vec::with_capacity(self.rules.len());
        for rule in &mut self.rules {
            let mut out = rule.clone();
            if let Some(lists) = self.lists.get(&rule.tool) {
                for restriction in LIMITS {
                    let Some(input) = &lists[restriction as usize] else {
                        continue;
                    };
                    match rules::parse_entries(restriction, input.read(cx).text()) {
                        Ok(values) => {
                            rules::set_restriction(rule, restriction, Some(values.clone()));
                            rules::set_restriction(&mut out, restriction, Some(values));
                        }
                        Err(error) => {
                            let kept = saved
                                .policy
                                .rules
                                .iter()
                                .find(|saved| saved.tool == rule.tool)
                                .and_then(|saved| rules::restriction_list(saved, restriction))
                                .cloned();
                            rules::set_restriction(&mut out, restriction, kept);
                            problem.get_or_insert_with(|| {
                                format!("{}: {error}", limit_presentation(restriction).0)
                            });
                        }
                    }
                }
            }
            // A rule that says only what the tool does anyway is no rule at all.
            if out != default_rule(&out.tool) {
                next.push(out);
            }
        }
        if problem != self.told {
            if let Some(problem) = &problem {
                crate::toast::show(problem.clone(), cx);
            }
            self.told = problem;
        }
        next
    }

    /// Saves the rules under the revision they were read at, unless nothing changed. One save at
    /// a time; a change made meanwhile goes when it lands.
    fn commit(&mut self, cx: &mut Context<Self>) {
        self.pause = None;
        let Some(saved) = self.saved.clone() else {
            return;
        };
        if self.saving {
            self.again = true;
            return;
        }
        let next = self.rules_to_save(&saved, cx);
        if next == saved.policy.rules {
            return;
        }
        self.saving = true;
        let request = SaveToolPolicy {
            expected_revision: self.base_revision,
            policy: ToolPolicy {
                rules: next,
                internet: saved.policy.internet,
            },
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                match connection.save_tool_policy(request).await {
                    Ok(view) => Ok(Some(view)),
                    Err(ClientError::Conflict) => Ok(None),
                    Err(error) => Err(error.to_string()),
                }
            },
            |page, result, cx| page.finish_commit(result, cx),
        );
        cx.notify();
    }

    fn finish_commit(
        &mut self,
        result: Result<Option<ToolPolicyView>, String>,
        cx: &mut Context<Self>,
    ) {
        self.saving = false;
        match result {
            Ok(Some(view)) => {
                self.base_revision = view.revision;
                if self
                    .saved
                    .as_ref()
                    .is_none_or(|saved| saved.revision <= view.revision)
                {
                    self.saved = Some(view);
                }
                self.saved_tick = Some(cx.spawn(async move |page, cx| {
                    cx.background_executor().timer(SAVED_FOR).await;
                    let _ = page.update(cx, |page, cx| {
                        page.saved_tick = None;
                        cx.notify();
                    });
                }));
                if std::mem::take(&mut self.again) && self.pause.is_none() {
                    self.commit(cx);
                }
            }
            Ok(None) => {
                // The saved rules win: they replace the page.
                self.again = false;
                crate::toast::show(CHANGED, cx);
                self.read_policy(true, cx);
            }
            Err(_) => {
                self.again = false;
                crate::toast::show(SAVE_ERROR, cx);
            }
        }
        cx.notify();
    }

    /// Opens or closes a picker on the tool's page; opening one closes any other.
    fn set_picker(&mut self, picker: Picker, on: bool, cx: &mut Context<Self>) {
        if on {
            self.picker = Some(picker);
        } else if self.picker == Some(picker) {
            self.picker = None;
        }
        cx.notify();
    }

    /// Escape closes an open picker or menu before the tool's page.
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.picker.take().is_some() || std::mem::take(&mut self.search_menu);
        if closed {
            cx.notify();
        }
        closed
    }
}

/// The limits a tool's page offers, as the mock's toolLimits; projects are Applies to.
const LIMITS: [Restriction; 3] = [
    Restriction::Programs,
    Restriction::Paths,
    Restriction::Hosts,
];

fn default_rule(tool: &str) -> ToolRule {
    ToolRule::unrestricted(tool.to_owned())
}

/// When it asks, in the mock's order: an MCP or extension tool starts Off, so Default reads On.
fn approval_choices(tool: &str) -> [(ToolApproval, &'static str); 3] {
    if external_tool(tool) {
        [
            (ToolApproval::Off, "Off"),
            (ToolApproval::Default, "On"),
            (ToolApproval::AlwaysAllow, "Always allow"),
        ]
    } else {
        [
            (ToolApproval::Default, "Default"),
            (ToolApproval::AlwaysAllow, "Always allow"),
            (ToolApproval::Off, "Off"),
        ]
    }
}

/// The limits a tool takes, then any other one its rule has on, so it can be turned off.
fn shown_limits(rule: &ToolRule) -> Vec<Restriction> {
    let mut limits: Vec<Restriction> = match rule.tool.as_str() {
        "command_run" => vec![Restriction::Programs, Restriction::Paths],
        "file_patch" => vec![Restriction::Paths],
        "web_fetch" => vec![Restriction::Hosts],
        _ => Vec::new(),
    };
    for restriction in LIMITS {
        let listed = limits
            .iter()
            .any(|shown| *shown as usize == restriction as usize);
        if !listed && rules::restriction_list(rule, restriction).is_some() {
            limits.push(restriction);
        }
    }
    limits
}

/// A limit's name, its icon and its field's hint.
fn limit_presentation(restriction: Restriction) -> (&'static str, &'static str, &'static str) {
    match restriction {
        Restriction::Programs => (
            "Programs",
            icons::KIT_TERMINAL,
            "One per line, like /usr/bin/git",
        ),
        Restriction::Paths => ("Folders", icons::KIT_FOLDER, "One per line, like src/"),
        Restriction::Hosts => (
            "Websites",
            icons::KIT_GLOBE,
            "One per line, like github.com",
        ),
        Restriction::Projects => ("Projects", icons::KIT_FOLDER, ""),
    }
}

impl Render for PermissionsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let open = self.trail.read(cx).on(Page::Tools).next().is_some();
        if let Some(tool) = self.editing.clone().filter(|_| open) {
            return self.tool_page(&tool, theme, cx);
        }
        self.grants(theme, cx).into_any_element()
    }
}

impl PermissionsPage {
    fn change_provider_tool(
        &mut self,
        index: usize,
        account_id: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.provider_busy || self.provider_reading {
            return;
        }
        let Some(tool) = self.provider_tools.get(index) else {
            return;
        };
        let disabling_saved = !enabled && tool.account_id.as_deref() == Some(account_id.as_str());
        if !disabling_saved && !tool.accounts.iter().any(|a| a.id == account_id) {
            return;
        }
        let request = UpdateExportedToolBindingRequest {
            tool_name: tool.name.clone(),
            expected_account_id: tool.account_id.clone(),
            expected_enabled: tool.enabled,
            account_id,
            enabled,
        };
        self.provider_busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .update_exported_tool(request)
                    .await
                    .map_err(|e| e.to_string())
            },
            |page, result, cx| {
                page.provider_busy = false;
                match result {
                    Ok(tool) => {
                        if let Some(saved) = page
                            .provider_tools
                            .iter_mut()
                            .find(|t| t.provider_id == tool.provider_id && t.name == tool.name)
                        {
                            *saved = tool;
                        }
                    }
                    Err(_) => {
                        crate::toast::show("Couldn't save.", cx);
                        page.read_provider_tools(cx);
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// The account a provider tool would use: its saved one, or the only one there is.
    fn provider_account(tool: &ExportedToolBindingView) -> Option<String> {
        tool.account_id
            .as_ref()
            .filter(|id| tool.accounts.iter().any(|a| &a.id == *id))
            .cloned()
            .or_else(|| {
                (tool.account_id.is_none() && tool.accounts.len() == 1)
                    .then(|| tool.accounts[0].id.clone())
            })
    }

    /// The provider tools that search the web share Web search's row as one provider choice.
    fn search_tools(&self) -> impl Iterator<Item = (usize, &ExportedToolBindingView)> {
        self.provider_tools
            .iter()
            .enumerate()
            .filter(|(_, tool)| is_search(tool))
    }

    /// Picks the provider Web search uses, or none: the chosen tool turns on, the others off.
    fn choose_search(&mut self, choice: Option<usize>, cx: &mut Context<Self>) {
        if self.provider_busy || self.provider_reading {
            return;
        }
        let mut requests = Vec::new();
        for (index, tool) in self.search_tools() {
            let chosen = Some(index) == choice;
            let account = if chosen {
                Self::provider_account(tool)
            } else {
                tool.account_id.clone()
            };
            let Some(account_id) = account else {
                continue;
            };
            if tool.enabled != chosen {
                requests.push(UpdateExportedToolBindingRequest {
                    tool_name: tool.name.clone(),
                    expected_account_id: tool.account_id.clone(),
                    expected_enabled: tool.enabled,
                    account_id,
                    enabled: chosen,
                });
            }
        }
        if requests.is_empty() {
            return;
        }
        self.provider_busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let mut saved = Vec::new();
                for request in requests {
                    saved.push(
                        connection
                            .update_exported_tool(request)
                            .await
                            .map_err(|e| e.to_string())?,
                    );
                }
                Ok::<_, String>(saved)
            },
            |page, result, cx| {
                page.provider_busy = false;
                if result.is_err() {
                    crate::toast::show("Couldn't save.", cx);
                }
                page.read_provider_tools(cx);
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Web search's provider menu, or a Connect button when no account offers one.
    fn search_control(&self, theme: Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let tools: Vec<(usize, &ExportedToolBindingView)> = self.search_tools().collect();
        if tools.is_empty() {
            return None;
        }
        if !tools
            .iter()
            .any(|(_, tool)| tool.enabled || Self::provider_account(tool).is_some())
        {
            return Some(
                outline_button("web-search-connect", "Connect", theme)
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(OpenProviders)))
                    .into_any_element(),
            );
        }
        let choices: Vec<Option<usize>> = std::iter::once(None)
            .chain(tools.iter().map(|(index, _)| Some(*index)))
            .collect();
        let labels: Vec<SharedString> = std::iter::once("Off".into())
            .chain(
                tools
                    .iter()
                    .map(|(_, tool)| tool.provider_label.clone().into()),
            )
            .collect();
        let selected = tools
            .iter()
            .position(|(_, tool)| tool.enabled)
            .map_or(0, |at| at + 1);
        Some(
            div()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(select(
                    "web-search-provider",
                    170.,
                    &labels,
                    Some(selected),
                    self.search_menu,
                    self.provider_busy || self.provider_reading,
                    theme,
                    cx,
                    |page, open, cx| {
                        page.search_menu = open;
                        cx.notify();
                    },
                    move |page, index, cx| {
                        page.search_menu = false;
                        if let Some(choice) = choices.get(index) {
                            page.choose_search(*choice, cx);
                        }
                        cx.notify();
                    },
                ))
                .into_any_element(),
        )
    }

    /// One provider tool that isn't a web search, as a Built-in row: its account choice when
    /// there are several, Connect when there are none, and its switch.
    fn provider_row(
        &self,
        index: usize,
        tool: &ExportedToolBindingView,
        last: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let account = Self::provider_account(tool);
        let enabled = tool.enabled;
        let mut controls = div().flex().items_center().gap(px(8.));
        if tool.experimental {
            controls = controls.child(
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(5.))
                    .bg(theme.hover)
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child("Beta"),
            );
        }
        if tool.accounts.is_empty() {
            controls = controls.child(
                outline_button(("provider-tool-connect", index), "Connect", theme)
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(OpenProviders))),
            );
        } else if tool.accounts.len() > 1 || account.is_none() {
            for (i, candidate) in tool.accounts.iter().enumerate() {
                let id = candidate.id.clone();
                controls = controls.child(
                    segment(
                        ("provider-tool-account", index * 100 + i),
                        &candidate.label,
                        account.as_ref() == Some(&candidate.id),
                        theme,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.change_provider_tool(index, id.clone(), enabled, cx)
                        },
                    )),
                );
            }
        }
        if !tool.accounts.is_empty() || enabled {
            let toggle_account = if enabled {
                tool.account_id.clone()
            } else {
                account
            };
            let toggle = switch(("provider-tool-toggle", index), enabled, theme);
            controls = controls.child(match toggle_account {
                Some(account) if !self.provider_busy && !self.provider_reading => {
                    toggle.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.change_provider_tool(index, account.clone(), !enabled, cx);
                    }))
                }
                _ => toggle.opacity(0.5),
            });
        }
        row(theme, last)
            .child(row_text(&tool.label, &tool.provider_label, theme))
            .child(controls)
    }

    /// The tools: the built-in ones, then every MCP and extension tool.
    fn grants(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col().gap(px(24.));
        if self.policy_read_failed && !self.policy_reading {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .child("Couldn't load tool rules."),
                    )
                    .child(outline_button("policy-retry", "Retry", theme).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.read_policy(false, cx)),
                    )),
            );
        }
        let Some(saved) = &self.saved else {
            return body;
        };
        // The mock's six built-in tools in its order. Another agent tool shows only while it
        // has a saved rule, so that rule can still be changed or removed.
        let builtin: Vec<&str> = MAIN_TOOLS
            .iter()
            .copied()
            .filter(|tool| saved.tools.iter().any(|id| id == tool))
            .chain(
                saved
                    .tools
                    .iter()
                    .map(String::as_str)
                    .filter(|tool| !MAIN_TOOLS.contains(tool) && !external_tool(tool))
                    .filter(|tool| self.rules.iter().any(|rule| rule.tool == *tool)),
            )
            .collect();
        // Provider tools that don't search follow, like the mock; a search tool is a choice on
        // Web search's row instead.
        let others: Vec<(usize, &ExportedToolBindingView)> = self
            .provider_tools
            .iter()
            .enumerate()
            .filter(|(_, tool)| !is_search(tool))
            .collect();
        let mut builtins = card(theme);
        for (index, tool) in builtin.iter().enumerate() {
            let last = index + 1 == builtin.len() && others.is_empty();
            builtins = builtins.child(self.tool_row(index, tool, last, theme, cx));
        }
        for (at, (index, tool)) in others.iter().enumerate() {
            builtins =
                builtins.child(self.provider_row(*index, tool, at + 1 == others.len(), theme, cx));
        }
        // The mock's section head: Built-in, and Saved for a moment after a switch saves.
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .child(super::layout::section_title("Built-in", theme))
            .when(self.saved_tick.is_some(), |head| {
                head.child(detail::saved_tick(theme))
            });
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(head)
                .child(builtins),
        );
        // Every MCP and extension tool, with a rule or not; a saved rule for a tool no server
        // lists any more stays so it can be removed.
        let mut external: Vec<String> = self.available().map(|(_, _, tool)| tool.clone()).collect();
        for rule in self.rules.iter().filter(|rule| external_tool(&rule.tool)) {
            if !external.contains(&rule.tool) {
                external.push(rule.tool.clone());
            }
        }
        let count = external.len();
        let mut extra = card(theme);
        for (index, tool) in external.iter().enumerate() {
            extra = extra.child(self.tool_row(
                builtin.len() + index,
                tool,
                index + 1 == count,
                theme,
                cx,
            ));
        }
        let inventory_reading = self.tool_choices.iter().any(|choices| choices.reading);
        if count == 0 && inventory_reading && self.available().next().is_none() {
            extra = extra.child(crate::motion::loading(
                "Loading MCP and extension tools",
                theme,
            ));
        } else if count == 0 {
            extra = extra.child(empty("No MCP or extension tools", theme).pl(px(40.)));
        }
        for inventory in ToolInventory::ALL {
            let index = inventory as usize;
            let state = &self.tool_choices[index];
            if let Some(after) = &state.failed_after {
                let after = after.clone();
                let label = inventory.label();
                extra = extra.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .p(px(8.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .child(format!("Couldn't load {label} tools.")),
                        )
                        .child(
                            outline_button(("retry-tools", index), "Retry", theme)
                                .when(state.reading, |button| button.opacity(0.5))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.read_tool_choices(inventory, after.clone(), cx);
                                })),
                        ),
                );
            }
        }
        body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(super::layout::section_title(
                    "MCP and extension tools",
                    theme,
                ))
                .child(extra)
                .child(self.tool_choice_pages(theme, cx)),
        )
    }

    fn tool_choice_pages(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut paging = div().flex().flex_wrap().gap(px(8.));
        for inventory in ToolInventory::ALL {
            let index = inventory as usize;
            let choices = &self.tool_choices[index];
            let label = inventory.label();
            for (id, direction, after) in [
                ("first-tools", "First", choices.after.as_ref().map(|_| None)),
                ("more-tools", "More", choices.next.clone().map(Some)),
            ] {
                if let Some(after) = after {
                    paging = paging.child(
                        outline_button((id, index), &format!("{direction} {label} tools"), theme)
                            .when(choices.reading, |button| button.opacity(0.5))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.read_tool_choices(inventory, after.clone(), cx);
                            })),
                    );
                }
            }
        }
        paging
    }

    fn tool_row(
        &self,
        index: usize,
        tool: &str,
        last: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rule = self.rules.iter().find(|rule| rule.tool == tool);
        // A tool without a rule has its default: built-ins on, MCP and extension tools off.
        let enabled = rule.map_or(ToolApproval::for_tool(tool).is_on(), |rule| {
            rule.approval.is_on()
        });
        let toggle_tool = tool.to_owned();
        let open_tool = tool.to_owned();
        let control = switch(("tool-enabled", index), enabled, theme).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_tool(&toggle_tool, !enabled, cx);
            },
        ));
        let (title, icon) = tool_presentation(tool);
        // The mock's second line says only what differs from the default; Browser's names the
        // profile agents use, set under Settings › Browser.
        let browser = tool == "browser";
        let meta = match rule {
            _ if browser => self
                .browser_agent
                .as_ref()
                .map(|name| format!("Agent profile: {name}"))
                .unwrap_or_default(),
            Some(rule) => summary(rule),
            None => String::new(),
        };
        let mut base = row(theme, last)
            .child(row_icon(icon, theme))
            .child(row_text(title, meta, theme));
        if tool == "web_fetch" {
            if let Some(provider) = self.search_control(theme, cx) {
                base = base.child(provider);
            }
        }
        let base = base.child(control);
        // To-dos has nothing to set, so it doesn't open; the chevron's room keeps its switch in
        // line with the others.
        if tool == "todo_write" {
            return base.child(div().w(px(15.)).flex_none()).into_any_element();
        }
        base.child(chevron(theme))
            .id(("permission-tool", index))
            .cursor_pointer()
            .hover(move |style| style.bg(theme.hover))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if browser {
                    cx.emit(OpenBrowser);
                    return;
                }
                this.open_tool(open_tool.clone(), cx);
            }))
            .into_any_element()
    }

    /// A tool's page: its mark, name and kind, then Approval (when it asks, which projects) and
    /// Limit to (the programs, folders or websites it may use).
    fn tool_page(&self, tool: &str, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let default = default_rule(tool);
        let rule = self
            .rules
            .iter()
            .find(|rule| rule.tool == tool)
            .unwrap_or(&default);
        let (title, icon) = tool_presentation(tool);
        let lead = div()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised)
            .child(icons::icon(icon, px(20.), theme.secondary));
        let kind = if external_tool(tool) {
            "MCP or extension tool"
        } else {
            "Built-in tool"
        };
        let name = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(kind),
            );
        let mut end = Vec::new();
        if self.saved_tick.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        if *rule != default {
            end.push(self.tool_menu(tool, theme, cx));
        }
        let approval = card(theme)
            .child(
                row(theme, false)
                    .child(row_icon(icons::SHIELD, theme))
                    .child(row_text("When it asks", "", theme))
                    .child(self.asks_picker(rule, theme, cx)),
            )
            .child(
                row(theme, true)
                    .child(row_icon(icons::KIT_FOLDER, theme))
                    .child(row_text("Applies to", "", theme))
                    .child(self.applies_picker(rule, theme, cx)),
            );
        let limits = shown_limits(rule);
        let mut limit_cards = div().flex().flex_col().gap(px(8.));
        for restriction in &limits {
            limit_cards = limit_cards.child(self.limit_card(rule, *restriction, theme, cx));
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(detail::hero(Some(lead.into_any_element()), name, end))
            .child(group("Approval", approval))
            .when(!limits.is_empty(), |body| {
                body.child(group("Limit to", limit_cards))
            });
        detail::view(body, None, theme).into_any_element()
    }

    /// The page's menu: Reset to default, while the rule differs from it.
    fn tool_menu(&self, tool: &str, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let more = super::layout::icon_button("tool-menu", icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                let on = page.picker != Some(Picker::Menu);
                page.set_picker(Picker::Menu, on, cx);
            }));
        let reset = tool.to_owned();
        let menu = (self.picker == Some(Picker::Menu)).then(|| {
            crate::dropdown::surface(theme)
                .min_w(px(200.))
                .child(
                    crate::dropdown::row("tool-reset", theme)
                        .child(crate::dropdown::row_icon(icons::KIT_REFRESH, theme))
                        .child(crate::dropdown::label("Reset to default", None, theme))
                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.reset_rule(&reset, cx)
                        })),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            more,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|page, _, _, cx| page.set_picker(Picker::Menu, false, cx)),
        )
    }

    /// When it asks: Default, Always allow or Off (Off, On or Always allow for an added tool).
    fn asks_picker(&self, rule: &ToolRule, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let choices = approval_choices(&rule.tool);
        let labels: Vec<SharedString> = choices.iter().map(|(_, label)| (*label).into()).collect();
        let tool = rule.tool.clone();
        select_with_hint(
            "tool-asks",
            260.,
            &labels,
            choices
                .iter()
                .position(|(approval, _)| *approval == rule.approval),
            self.picker == Some(Picker::Asks),
            false,
            "",
            None,
            SelectMenu::Control,
            theme,
            cx,
            |page: &mut Self, open, cx| page.set_picker(Picker::Asks, open, cx),
            move |page: &mut Self, index, cx| {
                page.picker = None;
                if let Some((approval, _)) = approval_choices(&tool).get(index).copied() {
                    let tool = tool.clone();
                    page.edit_rule(&tool, |rule| rule.set_approval(approval), cx);
                }
            },
        )
    }

    /// Applies to: every project on this machine, or one of them.
    fn applies_picker(&self, rule: &ToolRule, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let labels: Vec<SharedString> = std::iter::once("All projects".into())
            .chain(self.projects.iter().map(|project| {
                if project.label.trim().is_empty() {
                    project.path.clone().into()
                } else {
                    project.label.clone().into()
                }
            }))
            .collect();
        let (selected, placeholder) = match &rule.projects {
            None => (Some(0), ""),
            Some(ids) => match ids
                .first()
                .and_then(|id| self.projects.iter().position(|project| &project.id == id))
            {
                Some(at) => (Some(at + 1), ""),
                None if ids.is_empty() => (None, "No projects"),
                None => (None, "Another project"),
            },
        };
        let ids: Vec<String> = self
            .projects
            .iter()
            .map(|project| project.id.clone())
            .collect();
        let tool = rule.tool.clone();
        select_with_hint(
            "tool-applies",
            260.,
            &labels,
            selected,
            self.picker == Some(Picker::AppliesTo),
            false,
            placeholder,
            None,
            SelectMenu::Control,
            theme,
            cx,
            |page: &mut Self, open, cx| page.set_picker(Picker::AppliesTo, open, cx),
            move |page: &mut Self, index, cx| {
                page.picker = None;
                let projects = match index {
                    0 => None,
                    at => match ids.get(at - 1) {
                        Some(id) => Some(vec![id.clone()]),
                        None => return,
                    },
                };
                let tool = tool.clone();
                page.edit_rule(&tool, |rule| rule.projects = projects, cx);
            },
        )
    }

    /// One limit: its switch (Any or Only these), and while it is on, its list.
    fn limit_card(
        &self,
        rule: &ToolRule,
        restriction: Restriction,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let on = rules::restriction_list(rule, restriction).is_some();
        let (label, icon, _) = limit_presentation(restriction);
        let tool = rule.tool.clone();
        let field = self
            .lists
            .get(&rule.tool)
            .and_then(|lists| lists[restriction as usize].clone());
        card(theme)
            .child(
                row(theme, true)
                    .child(row_icon(icon, theme))
                    .child(row_text(
                        label,
                        if on { "Only these" } else { "Any" },
                        theme,
                    ))
                    .child(
                        switch(("tool-limit", restriction as usize), on, theme).on_click(
                            cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.toggle_restriction(&tool, restriction, !on, cx)
                            }),
                        ),
                    ),
            )
            .when_some(field, |card, input| {
                card.child(
                    div().px(px(12.)).pb(px(12.)).child(
                        div()
                            .min_h(px(56.))
                            .px(px(10.))
                            .py(px(6.))
                            .border_1()
                            .border_color(theme.line_strong)
                            .rounded(px(8.))
                            .text_size(px(TEXT_BASE))
                            .font_family(theme.mono)
                            .child(input),
                    ),
                )
            })
    }
}

/// A tool row's second line: only what differs from the default, as the mock's summary.
fn summary(rule: &ToolRule) -> String {
    let limited = rule.projects.is_some()
        || rule.paths.is_some()
        || rule.programs.is_some()
        || rule.hosts.is_some();
    [
        (rule.approval == ToolApproval::AlwaysAllow).then_some("Always allow"),
        limited.then_some("Limited"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

const MAIN_TOOLS: [&str; 6] = [
    "command_run",
    "file_patch",
    "web_fetch",
    "browser",
    "subagent_start",
    "todo_write",
];

fn external_tool(tool: &str) -> bool {
    tool.starts_with("mcp:") || tool.starts_with("extension:")
}

fn tool_presentation(tool: &str) -> (String, &'static str) {
    let (title, icon) = match tool {
        "command_run" => ("Run commands", icons::SET_PROMPT),
        "file_patch" => ("Edit files", icons::TOOL_EDIT),
        "web_fetch" => ("Web search", icons::SEARCH),
        "browser" => ("Browser", icons::KIT_GLOBE),
        "subagent_start" => ("Subagents", icons::SET_USERS),
        "todo_write" => ("To-dos", icons::LU_CHECKS),
        _ if external_tool(tool) => return (external_title(tool), icons::KIT_PLUG),
        _ => return (tool_title(tool), icons::SET_EXTENSIONS),
    };
    (title.to_owned(), icon)
}

/// An MCP or extension tool as the mock names it: "MCP GitHub · Create issue".
fn external_title(tool: &str) -> String {
    let mut parts = tool.splitn(3, ':');
    let kind = parts.next().unwrap_or_default();
    let (server, name) = match (parts.next(), parts.next()) {
        (Some(server), Some(name)) => (server, name),
        (Some(name), None) => ("", name),
        _ => ("", tool),
    };
    let server = capitalized(&server.replace(['_', '-'], " "));
    let name = capitalized(&name.replace(['_', '-'], " "));
    let source = if kind == "mcp" {
        format!("MCP {server}")
    } else {
        server
    };
    match (source.trim().is_empty(), name.is_empty()) {
        (true, _) => name,
        (false, true) => source,
        (false, false) => format!("{} · {name}", source.trim()),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn tool_title(tool: &str) -> String {
    match tool {
        "command_run" => "Run commands",
        "file_patch" => "Edit files",
        "file_read" => "Read files",
        "web_fetch" => "Web search",
        "subagent_start" => "Subagents",
        "todo_write" => "To-dos",
        _ => return tool.replace('_', " "),
    }
    .to_owned()
}

#[cfg(test)]
mod tests;
