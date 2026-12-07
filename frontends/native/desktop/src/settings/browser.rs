//! Browser: profiles (each its own cookies and sign-ins), whether agents browse and with which
//! profile, and clearing browsing data. Profiles follow the selected machine. A profile opens as
//! its own page with its name edited in place, and changes save at once. A new profile keeps its
//! Add profile / Cancel bar. A profile choice is never a grant.
use super::{
    catalog::Page,
    detail::{self, Trail, TrailEvent},
    layout, modal,
};
use crate::{
    chat::browser::shield::{self, AdblockStore},
    composer::input::{InputEvent, TextInput},
    icons, net,
    session::Session,
    theme::{px, Theme, TEXT_BASE},
};
use futures_util::StreamExt;
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Entity, FocusHandle, Focusable, Render,
    SharedString, Subscription, Task, Window,
};
use kanto_client::{
    browser_sessions::BrowserSessionConnection,
    connection::ClientError,
    events::{subscribe, tokio_sleeper, Update},
    permissions_settings::PermissionsSettingsConnection,
};
use kanto_contracts::{
    browser::{
        BrowserError, BrowserGrant, BrowserProfileChange as Change, BrowserProfiles,
        ChangeBrowserProfiles, SavedBrowserProfile,
    },
    events::{AppEvent, ChangeDomain},
    tools::policy::{SaveToolPolicy, ToolPolicy, ToolPolicyView, ToolRule},
};
use std::time::Duration;

mod adblock;

const SANDBOX: &str = "Sandbox (signed out)";
/// Whether agents get the browser at all is its tool rule, the same switch as Tools.
const BROWSER_TOOL: &str = "browser";
const AUTOSAVE: Duration = Duration::from_millis(600);
const SAVED_FOR: Duration = Duration::from_millis(1600);
const ACCESS: [(BrowserGrant, &str); 3] = [
    (BrowserGrant::None, "Nothing"),
    (BrowserGrant::ReadOnly, "Look"),
    (BrowserGrant::Full, "Use"),
];

pub(crate) fn profile_label(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Why a profile can't take this name, if it can't.
fn name_problem(
    name: &str,
    profiles: &[SavedBrowserProfile],
    id: Option<&str>,
) -> Option<&'static str> {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        return Some("Give it a name.");
    }
    profiles
        .iter()
        .any(|profile| Some(profile.id.as_str()) != id && profile.name.to_lowercase() == name)
        .then_some("That name is taken.")
}

/// The tool policy with agent browsing switched, leaving no rule that only repeats the default.
fn with_browsing(mut policy: ToolPolicy, on: bool) -> ToolPolicy {
    policy.set_tool_on(BROWSER_TOOL, on);
    let default = ToolRule::unrestricted(BROWSER_TOOL.to_owned());
    policy.rules.retain(|rule| *rule != default);
    policy
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Create,
    Rename,
    Default,
    Agent,
    Delete,
    Grant,
    Browse,
}

impl Action {
    fn for_change(change: &Change) -> Self {
        match change {
            Change::Create { .. } => Self::Create,
            Change::Rename { .. } => Self::Rename,
            Change::SetDefault { .. } => Self::Default,
            Change::SetAgent { .. } => Self::Agent,
            Change::Delete { .. } => Self::Delete,
        }
    }

    fn failure(self) -> &'static str {
        match self {
            Self::Create => "Couldn't add profile",
            Self::Rename => "Couldn't rename profile",
            Self::Default => "Couldn't set default profile",
            Self::Agent => "Couldn't set agent profile",
            Self::Delete => "Couldn't delete profile",
            Self::Grant => "Couldn't change agent access",
            Self::Browse => "Couldn't change agent browsing",
        }
    }
}

/// Clear browsing data: asked first, then its result in the row. A failure goes to the toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clearing {
    Idle,
    Asking,
    Running,
    Cleared,
}

impl Clearing {
    fn meta(self) -> &'static str {
        match self {
            Self::Idle | Self::Asking => "",
            Self::Running => "Clearing…",
            Self::Cleared => "Cleared",
        }
    }
}

enum ReadFailure {
    Connection(ClientError),
    Browser(BrowserError),
}

impl ReadFailure {
    fn message(&self, stale: bool) -> &'static str {
        if stale {
            return "Couldn't refresh profiles";
        }
        match self {
            Self::Connection(ClientError::Unauthorized | ClientError::Forbidden)
            | Self::Browser(BrowserError::Unauthorized) => "Couldn't access profiles",
            _ => "Couldn't load profiles",
        }
    }
}

#[derive(Default)]
struct ProfilesState {
    roster: Option<BrowserProfiles>,
    read_failure: Option<ReadFailure>,
    pending: Option<Action>,
}

impl ProfilesState {
    fn begin(&mut self, action: Action) -> bool {
        if self.pending.is_some() || self.roster.is_none() {
            return false;
        }
        self.pending = Some(action);
        true
    }

    /// Ends the pending change: what it did, or the failure for the toast.
    fn finish<T>(
        &mut self,
        result: Result<T, String>,
    ) -> Option<Result<(Action, T), &'static str>> {
        let action = self.pending.take()?;
        Some(
            result
                .map(|value| (action, value))
                .map_err(|_| action.failure()),
        )
    }
}

/// The open profile page: a saved profile, or a new one that isn't in the list yet.
struct Detail {
    id: Option<String>,
    name: Entity<TextInput>,
    /// A new profile's agent access, given once it is added.
    grant: BrowserGrant,
    problem: Option<&'static str>,
    pause: Option<Task<()>>,
    menu: bool,
    confirm_delete: bool,
    focus: FocusHandle,
    _typed: Subscription,
}

pub(super) struct BrowserPage {
    session: Session,
    trail: Entity<Trail>,
    state: ProfilesState,
    tools: Option<ToolPolicyView>,
    watch: Option<Task<()>>,
    reading: bool,
    // A read already in flight when a local write starts cannot replace its result.
    read_outdated: bool,
    refresh_pending: bool,
    agent_menu: bool,
    clearing: Clearing,
    detail: Option<Detail>,
    /// A rename typed while another change was on its way goes next.
    rename_after: Option<(String, String)>,
    saved: Option<Task<()>>,
    /// Settings › Browser › Filters, while open.
    filters: Option<adblock::Filters>,
    _trail_changes: Subscription,
    _adblock: Subscription,
}

impl BrowserPage {
    pub(super) fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        // A crumb above the profile closes it; a typed name saves first.
        let changes = cx.subscribe(&trail, |page, _, event: &TrailEvent, cx| {
            if matches!(
                event,
                TrailEvent::Close {
                    page: Page::Browser,
                    depth: 1,
                }
            ) {
                page.leave(cx);
            }
        });
        Self {
            session,
            trail,
            state: ProfilesState::default(),
            tools: None,
            watch: None,
            reading: false,
            read_outdated: false,
            refresh_pending: false,
            agent_menu: false,
            clearing: Clearing::Idle,
            detail: None,
            rename_after: None,
            saved: None,
            filters: None,
            _trail_changes: changes,
            // The shield in the address box changes the same settings.
            _adblock: cx.observe_global::<AdblockStore>(|_, cx| cx.notify()),
        }
    }

    pub(super) fn on_open(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_none() {
            let connection = self.session.connection.clone();
            let (mut send, mut changes) = futures_channel::mpsc::channel(1);
            let stream = net::spawn(cx, async move {
                let mut events = subscribe(move || Ok(connection.clone()), tokio_sleeper());
                while let Some(update) = events.next().await {
                    if matches!(
                        update,
                        Update::Event(AppEvent::DataChanged {
                            domain: ChangeDomain::All,
                        })
                    ) && send
                        .try_send(())
                        .is_err_and(|error| error.is_disconnected())
                    {
                        break;
                    }
                }
            });
            self.watch = Some(cx.spawn(async move |this, cx| {
                let _stream = stream;
                while changes.next().await.is_some() {
                    let reloaded = this.update(cx, |page, cx| {
                        page.load(cx);
                        page.load_tools(cx);
                        shield::load(page.session.connection.clone(), cx);
                    });
                    if reloaded.is_err() {
                        break;
                    }
                }
            }));
        }
        if self.state.pending.is_none() {
            self.agent_menu = false;
        }
        if self.clearing != Clearing::Running {
            self.clearing = Clearing::Idle;
        }
        self.load(cx);
        self.load_tools(cx);
        shield::load(self.session.connection.clone(), cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.reading || self.state.pending.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.reading = true;
        self.refresh_pending = false;
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move {
            connection
                .browser_profiles()
                .await
                .map_err(ReadFailure::Connection)?
                .map_err(ReadFailure::Browser)
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                page.reading = false;
                if !std::mem::take(&mut page.read_outdated) {
                    match result {
                        Ok(roster) => {
                            page.state.roster = Some(roster);
                            page.state.read_failure = None;
                        }
                        Err(error) => page.state.read_failure = Some(error),
                    }
                }
                if page.refresh_pending && page.state.pending.is_none() {
                    page.load(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The tool policy, for the Agents can browse switch. Without it the switch stays hidden.
    fn load_tools(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .load_tool_policy()
                    .await
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                if page.state.pending != Some(Action::Browse) {
                    if let Ok(view) = result {
                        page.tools = Some(view);
                        cx.notify();
                    }
                }
            },
        );
    }

    fn browsing(&self) -> Option<bool> {
        self.tools
            .as_ref()
            .map(|view| view.policy.approval(BROWSER_TOOL).is_on())
    }

    fn set_browsing(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(view) = &self.tools else {
            return;
        };
        let request = SaveToolPolicy {
            expected_revision: view.revision,
            policy: with_browsing(view.policy.clone(), on),
        };
        if !self.state.begin(Action::Browse) {
            return;
        }
        let connection = self.session.connection.clone();
        cx.notify();
        net::run(
            cx,
            async move {
                connection
                    .save_tool_policy(request)
                    .await
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                if let Some((_, view)) = page.finish(result, cx) {
                    page.tools = Some(view);
                    page.show_saved(cx);
                } else {
                    page.load_tools(cx);
                }
                page.after_change(cx);
            },
        );
    }

    fn profile(&self, id: &str) -> Option<&SavedBrowserProfile> {
        self.state
            .roster
            .as_ref()?
            .profiles
            .iter()
            .find(|profile| profile.id == id)
    }

    fn show_saved(&mut self, cx: &mut Context<Self>) {
        self.saved = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = page.update(cx, |page, cx| {
                page.saved = None;
                cx.notify();
            });
        }));
    }

    /// Opens a saved profile's page, or a new profile's when `id` is None.
    fn open(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.roster.is_none() {
            return;
        }
        let saved = id
            .as_deref()
            .and_then(|id| self.profile(id))
            .map(|profile| profile.name.clone());
        let name = cx.new(|cx| {
            let mut input = TextInput::new(cx, "Name your profile", false, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(saved.as_deref().unwrap_or_default(), cx);
            input
        });
        let typed = cx.subscribe(
            &name,
            |page: &mut Self, _, event: &InputEvent, cx| match event {
                InputEvent::Changed => page.typed(cx),
                InputEvent::Submit => page.submit(cx),
                _ => {}
            },
        );
        window.focus(&name.focus_handle(cx));
        if self.detail.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Browser, cx));
        }
        let title = saved.map_or_else(|| "New profile".to_owned(), |name| profile_label(&name));
        self.detail = Some(Detail {
            id,
            name,
            grant: BrowserGrant::None,
            problem: None,
            pause: None,
            menu: false,
            confirm_delete: false,
            focus: cx.focus_handle(),
            _typed: typed,
        });
        self.agent_menu = false;
        self.trail
            .update(cx, |trail, cx| trail.open(Page::Browser, title, cx));
        cx.notify();
    }

    /// A saved profile's name saves after a pause once it is valid; a bad one stays in the field
    /// with the reason under it.
    fn typed(&mut self, cx: &mut Context<Self>) {
        let profiles = self
            .state
            .roster
            .as_ref()
            .map_or(&[][..], |roster| roster.profiles.as_slice());
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.id.is_none() {
            detail.problem = None;
            cx.notify();
            return;
        }
        let name = detail.name.read(cx).text().to_owned();
        detail.problem = name_problem(&name, profiles, detail.id.as_deref());
        detail.pause = detail.problem.is_none().then(|| {
            cx.spawn(async move |page, cx| {
                cx.background_executor().timer(AUTOSAVE).await;
                let _ = page.update(cx, |page, cx| page.rename(cx));
            })
        });
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.detail.as_ref().map(|detail| detail.id.is_some()) {
            Some(true) => self.rename(cx),
            Some(false) => self.add(cx),
            None => {}
        }
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.pause = None;
        let Some(id) = detail.id.clone() else {
            return;
        };
        let name = detail.name.read(cx).text().trim().to_owned();
        self.rename_to(id, name, cx);
    }

    fn rename_to(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        let Some(roster) = &self.state.roster else {
            return;
        };
        let unchanged = roster
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .is_none_or(|profile| profile.name == name);
        if unchanged || name_problem(&name, &roster.profiles, Some(&id)).is_some() {
            return;
        }
        if self.state.pending.is_some() {
            self.rename_after = Some((id, name));
            return;
        }
        self.change(Change::Rename { id, name }, cx);
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Some(roster) = &self.state.roster else {
            return;
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.id.is_some() {
            return;
        }
        let name = detail.name.read(cx).text().trim().to_owned();
        detail.problem = name_problem(&name, &roster.profiles, None);
        if detail.problem.is_some() {
            cx.notify();
            return;
        }
        self.change(Change::Create { name }, cx);
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(roster) = &self.state.roster else {
            return;
        };
        let expected_revision = roster.revision;
        let known: Vec<String> = roster
            .profiles
            .iter()
            .map(|profile| profile.id.clone())
            .collect();
        if !self.state.begin(Action::for_change(&change)) {
            return;
        }
        self.read_outdated = self.reading;
        self.agent_menu = false;
        let connection = self.session.connection.clone();
        cx.notify();
        net::run(
            cx,
            async move {
                connection
                    .change_browser_profiles(ChangeBrowserProfiles {
                        expected_revision,
                        change,
                    })
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .ok_or_else(String::new)
            },
            move |page, result, cx| {
                if let Some((action, roster)) = page.finish(result, cx) {
                    let added = roster
                        .profiles
                        .iter()
                        .find(|profile| !known.contains(&profile.id))
                        .map(|profile| profile.id.clone());
                    page.state.roster = Some(roster);
                    page.state.read_failure = None;
                    page.show_saved(cx);
                    page.changed(action, added, cx);
                } else if let Some(detail) = &mut page.detail {
                    detail.confirm_delete = false;
                }
                page.after_change(cx);
            },
        );
    }

    /// What a landed change does to the open profile page.
    fn changed(&mut self, action: Action, added: Option<String>, cx: &mut Context<Self>) {
        match action {
            Action::Create => {
                let grant = self
                    .detail
                    .as_ref()
                    .map_or(BrowserGrant::None, |detail| detail.grant);
                self.close(cx);
                if let Some(id) = added.filter(|_| grant != BrowserGrant::None) {
                    self.set_grant(id, grant, cx);
                }
            }
            Action::Delete => self.close(cx),
            Action::Rename => {
                let name = self
                    .detail
                    .as_ref()
                    .and_then(|detail| detail.id.as_deref())
                    .and_then(|id| self.profile(id))
                    .map(|profile| profile_label(&profile.name));
                if let Some(name) = name {
                    self.trail
                        .update(cx, |trail, cx| trail.rename(Page::Browser, name, cx));
                }
            }
            _ => {}
        }
    }

    /// Any change finished: a rename that waited goes next, then the list is read again.
    /// Ends the pending change; a failed one says so in the toast.
    fn finish<T>(
        &mut self,
        result: Result<T, String>,
        cx: &mut Context<Self>,
    ) -> Option<(Action, T)> {
        match self.state.finish(result)? {
            Ok(done) => Some(done),
            Err(message) => {
                crate::toast::show(message, cx);
                None
            }
        }
    }

    fn after_change(&mut self, cx: &mut Context<Self>) {
        if self.state.pending.is_none() {
            if let Some((id, name)) = self.rename_after.take() {
                self.rename_to(id, name, cx);
            }
        }
        self.load(cx);
        cx.notify();
    }

    fn set_grant(&mut self, id: String, grant: BrowserGrant, cx: &mut Context<Self>) {
        if !self.state.begin(Action::Grant) {
            return;
        }
        self.read_outdated = self.reading;
        let connection = self.session.connection.clone();
        let profile = id.clone();
        cx.notify();
        net::run(
            cx,
            async move {
                connection
                    .set_browser_grant(profile, grant)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .filter(|saved| *saved == grant)
                    .ok_or_else(String::new)
            },
            move |page, result, cx| {
                if let Some((_, grant)) = page.finish(result, cx) {
                    if let Some(profile) = page.state.roster.as_mut().and_then(|roster| {
                        roster.profiles.iter_mut().find(|profile| profile.id == id)
                    }) {
                        profile.agent_grant = grant;
                    }
                    page.show_saved(cx);
                }
                page.after_change(cx);
            },
        );
    }

    fn clear_data(&mut self, cx: &mut Context<Self>) {
        if self.clearing == Clearing::Running {
            return;
        }
        self.clearing = Clearing::Running;
        let connection = self.session.connection.clone();
        cx.notify();
        net::run(
            cx,
            async move {
                connection
                    .clear_browsing_data()
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .map(|_| ())
                    .ok_or_else(String::new)
            },
            |page, result, cx| {
                page.clearing = if result.is_ok() {
                    Clearing::Cleared
                } else {
                    crate::toast::show("Couldn't clear browsing data", cx);
                    Clearing::Idle
                };
                cx.notify();
            },
        );
    }

    /// Leaves the profile page; a typed name saves first.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.filters.is_some() {
            self.close_filters(cx);
            return;
        }
        if self
            .detail
            .as_ref()
            .is_some_and(|detail| detail.id.is_some())
        {
            self.rename(cx);
        }
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.detail.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Browser, cx));
        }
        cx.notify();
    }

    /// Escape closes this page's menu or dialog first.
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.filters.is_some() {
            return self.cancel_adding(cx);
        }
        if let Some(detail) = &mut self.detail {
            if detail.menu || detail.confirm_delete {
                detail.menu = false;
                if self.state.pending != Some(Action::Delete) {
                    detail.confirm_delete = false;
                }
                cx.notify();
                return true;
            }
            return false;
        }
        if self.agent_menu || self.clearing == Clearing::Asking {
            self.agent_menu = false;
            if self.clearing == Clearing::Asking {
                self.clearing = Clearing::Idle;
            }
            cx.notify();
            return true;
        }
        false
    }

    fn dismiss_clear(&mut self, cx: &mut Context<Self>) {
        if self.clearing == Clearing::Asking {
            self.clearing = Clearing::Idle;
            cx.notify();
        }
    }

    fn dismiss_delete(&mut self, cx: &mut Context<Self>) {
        if self.state.pending == Some(Action::Delete) {
            return;
        }
        if let Some(detail) = &mut self.detail {
            detail.confirm_delete = false;
            cx.notify();
        }
    }

    /// Nothing / Look / Use for a saved profile, or for the new one before it is added.
    fn access(
        &self,
        profile: Option<&SavedBrowserProfile>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let enabled = self.state.pending.is_none();
        let current = profile.map_or_else(
            || {
                self.detail
                    .as_ref()
                    .map_or(BrowserGrant::None, |detail| detail.grant)
            },
            |profile| profile.agent_grant,
        );
        let id = profile.map(|profile| profile.id.clone());
        let mut choices = layout::segments(theme);
        for (index, (grant, label)) in ACCESS.into_iter().enumerate() {
            let id = id.clone();
            choices = choices.child(
                layout::segment(("browser-access", index), label, current == grant, theme)
                    .when(!enabled, |button| button.cursor_default().opacity(0.5))
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if !enabled || current == grant {
                            return;
                        }
                        match &id {
                            Some(id) => page.set_grant(id.clone(), grant, cx),
                            None => {
                                if let Some(detail) = &mut page.detail {
                                    detail.grant = grant;
                                    cx.notify();
                                }
                            }
                        }
                    })),
            );
        }
        choices
    }

    fn profiles_card(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut card = layout::card(theme);
        if let Some(roster) = &self.state.roster {
            for (index, profile) in roster.profiles.iter().enumerate() {
                let name = profile_label(&profile.name);
                let default = profile.id == roster.default_profile && name != "Default";
                let id = profile.id.clone();
                card = card.child(
                    layout::row(theme, false)
                        .id(("browser-profile", index))
                        .cursor_pointer()
                        .hover(move |row| row.bg(theme.hover))
                        .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                            page.open(Some(id.clone()), window, cx)
                        }))
                        .child(layout::row_icon(icons::KIT_WINDOW, theme))
                        .child(layout::row_text(
                            name,
                            profile_meta(default, profile.folder_path.as_deref()),
                            theme,
                        ))
                        .child(self.access(Some(profile), theme, cx))
                        .child(layout::chevron(theme)),
                );
            }
        }
        let enabled = self.state.roster.is_some();
        card.child(
            layout::add_row("browser-profile-add", "Add profile", theme)
                .when(enabled, |row| {
                    row.on_click(
                        cx.listener(|page, _: &ClickEvent, window, cx| page.open(None, window, cx)),
                    )
                })
                .when(!enabled, |row| row.opacity(0.5).cursor_default()),
        )
    }

    fn agents_card(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.state.pending.is_none();
        let browsing = self.browsing();
        let mut card = layout::card(theme);
        if let Some(on) = browsing {
            card = card.child(
                layout::row(theme, false)
                    .child(layout::row_icon(icons::KIT_GLOBE, theme))
                    .child(layout::row_text("Agents can browse", "", theme))
                    .child(
                        layout::switch("browser-agents-browse", on, theme)
                            .when(!idle, |switch| switch.cursor_default().opacity(0.5))
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.set_browsing(!on, cx)
                            })),
                    ),
            );
        }
        let Some(roster) = &self.state.roster else {
            return card;
        };
        let options: Vec<_> = std::iter::once(None)
            .chain(roster.profiles.iter().map(|entry| Some(entry.id.clone())))
            .collect();
        let labels: Vec<SharedString> = std::iter::once(SANDBOX.into())
            .chain(
                roster
                    .profiles
                    .iter()
                    .map(|entry| profile_label(&entry.name).into()),
            )
            .collect();
        let selected = options.iter().position(|id| id == &roster.agent_profile);
        let picker = layout::select(
            "agent-browser-profile",
            225.,
            &labels,
            selected,
            self.agent_menu,
            !idle || browsing == Some(false),
            theme,
            cx,
            |page, open, cx| {
                page.agent_menu = open;
                cx.notify();
            },
            move |page, index, cx| {
                page.agent_menu = false;
                if let Some(id) = options.get(index) {
                    if page
                        .state
                        .roster
                        .as_ref()
                        .is_some_and(|roster| &roster.agent_profile != id)
                    {
                        page.change(Change::SetAgent { id: id.clone() }, cx);
                    }
                }
                cx.notify();
            },
        );
        card.child(
            layout::row(theme, true)
                .child(layout::row_icon(icons::AGENT, theme))
                .child(layout::row_text(
                    "Agent profile",
                    "Unless a bot or project picks another",
                    theme,
                ))
                .child(picker),
        )
    }

    fn data_card(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.clearing == Clearing::Running;
        layout::card(theme).child(
            layout::row(theme, true)
                .id("browser-clear-data")
                .when(!running, |row| {
                    row.cursor_pointer()
                        .hover(move |row| row.bg(theme.hover))
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                            page.clearing = Clearing::Asking;
                            cx.notify();
                        }))
                })
                .child(layout::row_icon(icons::KIT_TRASH, theme))
                .child(layout::row_text(
                    "Clear browsing data",
                    self.clearing.meta(),
                    theme,
                ))
                .when(!running, |row| row.child(layout::chevron(theme))),
        )
    }

    fn list(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let saved = self.saved.is_some().then(|| detail::saved_tick(theme));
        let failure = self.state.read_failure.as_ref().map(|error| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(layout::note(
                    error.message(self.state.roster.is_some()),
                    theme,
                ))
                .child(
                    layout::outline_button("retry-browser-profiles", "Retry", theme)
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.load(cx))),
                )
        });
        let ask = (self.clearing == Clearing::Asking).then(|| {
            let buttons = layout::footer()
                .child(
                    layout::ghost_button("browser-clear-cancel", "Cancel", theme).on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| page.dismiss_clear(cx)),
                    ),
                )
                .child(
                    layout::danger_button("browser-clear-confirm", "Clear", theme)
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.clear_data(cx))),
                );
            modal::render(
                "Clear browsing data?",
                layout::note(
                    "Saved pages and history in the Kanto browser are removed. Sign-ins stay.",
                    theme,
                )
                .text_size(px(TEXT_BASE)),
                buttons,
                theme,
                window,
                cx,
                Self::dismiss_clear,
            )
        });
        layout::page()
            .children(failure)
            .child(layout::titled(
                "Profiles",
                saved,
                self.profiles_card(theme, cx),
            ))
            .child(layout::group("Agents", self.agents_card(theme, cx)))
            .child(layout::group("Ad blocking", self.adblock_card(theme, cx)))
            .child(layout::group("Browsing data", self.data_card(theme, cx)))
            .children(ask)
            .into_any_element()
    }

    fn detail_page(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = &self.detail else {
            return div().into_any_element();
        };
        let roster = self.state.roster.as_ref();
        let profile = detail.id.as_deref().and_then(|id| self.profile(id));
        let idle = self.state.pending.is_none();
        let focused = detail.name.focus_handle(cx).is_focused(window);
        let lead = div()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised)
            .child(icons::icon(icons::KIT_WINDOW, px(20.), theme.secondary));
        let name = div()
            .flex()
            .flex_col()
            .child(detail::hero_name(detail.name.clone(), focused, theme))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child("Its own cookies and sign-ins"),
            );
        let mut end = Vec::new();
        if self.saved.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        if profile.is_some() && roster.is_some_and(|roster| roster.profiles.len() > 1) {
            end.push(self.menu(detail, theme, cx));
        }
        let mut rows = layout::card(theme);
        if let Some(profile) = profile {
            let on = roster.is_some_and(|roster| roster.default_profile == profile.id);
            let id = profile.id.clone();
            rows = rows.child(
                layout::row(theme, false)
                    .child(layout::row_icon(icons::KIT_CHECK, theme))
                    .child(layout::row_text(
                        "Default profile",
                        "Opens when you start the browser",
                        theme,
                    ))
                    .child(
                        layout::switch("browser-profile-default", on, theme)
                            .when(on || !idle, |switch| switch.cursor_default().opacity(0.5))
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                if !on {
                                    page.change(Change::SetDefault { id: id.clone() }, cx);
                                }
                            })),
                    ),
            );
        }
        rows = rows.child(
            layout::row(theme, true)
                .child(layout::row_icon(icons::AGENT, theme))
                .child(layout::row_text("Agents can", "", theme))
                .child(self.access(profile, theme, cx)),
        );
        let body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(detail::hero(Some(lead.into_any_element()), name, end))
            .child(
                layout::group("Profile", rows).children(
                    detail
                        .problem
                        .map(|message| layout::alert(message.into(), theme).mt(px(8.))),
                ),
            );
        let footer = detail.id.is_none().then(|| {
            let cancel = layout::ghost_button("browser-profile-cancel", "Cancel", theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.close(cx)));
            let ready = idle && !detail.name.read(cx).text().trim().is_empty();
            let add = if ready {
                layout::primary_button("browser-profile-add-confirm", "Add profile", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.add(cx)))
                    .into_any_element()
            } else {
                layout::primary_button_off("browser-profile-add-confirm", "Add profile", theme)
                    .into_any_element()
            };
            layout::footer().child(cancel).child(add).into_any_element()
        });
        let page = detail::view(body, footer, theme)
            .id("browser-profile-detail")
            .track_focus(&detail.focus);
        let dialog = profile.filter(|_| detail.confirm_delete).map(|profile| {
            let id = profile.id.clone();
            let buttons = layout::footer()
                .child(
                    layout::ghost_button("browser-delete-cancel", "Cancel", theme).on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| page.dismiss_delete(cx)),
                    ),
                )
                .child(
                    layout::danger_button("browser-delete-confirm", "Delete", theme)
                        .when(!idle, |button| button.cursor_default().opacity(0.5))
                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.change(Change::Delete { id: id.clone() }, cx)
                        })),
                );
            modal::render(
                &format!("Delete {}?", profile_label(&profile.name)),
                layout::note("Its cookies, sign-ins and passwords are removed.", theme)
                    .text_size(px(TEXT_BASE)),
                buttons,
                theme,
                window,
                cx,
                Self::dismiss_delete,
            )
        });
        div()
            .size_full()
            .child(page)
            .children(dialog)
            .into_any_element()
    }

    /// The ⋯ menu on a saved profile: Delete profile, while another profile is left.
    fn menu(&self, detail: &Detail, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let more = layout::icon_button("browser-profile-menu", icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.menu = !detail.menu;
                    cx.notify();
                }
            }));
        let menu = detail.menu.then(|| {
            crate::dropdown::surface(theme)
                .min_w(px(180.))
                .child(
                    crate::dropdown::row("browser-profile-delete", theme)
                        .foreground(theme.danger, theme.danger, theme.danger)
                        .child(icons::icon(icons::KIT_TRASH, px(14.), theme.danger))
                        .child(crate::dropdown::label("Delete profile", None, theme))
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                            if let Some(detail) = &mut page.detail {
                                detail.menu = false;
                                detail.confirm_delete = true;
                                cx.notify();
                            }
                        })),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            more,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|page, _, _, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.menu = false;
                    cx.notify();
                }
            }),
        )
        .into_any_element()
    }
}

impl Render for BrowserPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if self.filters.is_some() && self.trail.read(cx).on(Page::Browser).next().is_some() {
            return self.filters_page(theme, cx);
        }
        if self.detail.is_some() && self.trail.read(cx).on(Page::Browser).next().is_some() {
            return self.detail_page(theme, window, cx);
        }
        self.list(theme, window, cx)
    }
}

/// A profile row's line: "Default" when it is the default and not named so, then the folder its
/// cookies and sign-ins live in on the machine, as `~/…` under the home folder.
fn profile_meta(default: bool, folder: Option<&str>) -> String {
    let folder = folder
        .filter(|folder| !folder.trim().is_empty())
        .map(crate::composer::project::home_relative);
    [default.then(|| "Default".to_owned()), folder]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, name: &str) -> SavedBrowserProfile {
        SavedBrowserProfile {
            id: id.into(),
            name: name.into(),
            agent_grant: BrowserGrant::None,
            folder_path: None,
        }
    }

    #[test]
    fn a_profile_row_says_default_then_its_folder() {
        assert_eq!(profile_meta(false, None), "");
        assert_eq!(profile_meta(true, None), "Default");
        assert_eq!(
            profile_meta(true, Some("/home/me/.kanto/browser/work")),
            "Default · ~/.kanto/browser/work"
        );
        assert_eq!(
            profile_meta(false, Some("/srv/kanto/browser/work")),
            "/srv/kanto/browser/work"
        );
        assert_eq!(profile_meta(false, Some(" ")), "");
    }

    #[test]
    fn each_browser_mutation_locks_controls_and_reports_only_its_action() {
        for action in [
            Action::Create,
            Action::Rename,
            Action::Default,
            Action::Agent,
            Action::Delete,
            Action::Grant,
            Action::Browse,
        ] {
            let mut state = ProfilesState {
                roster: Some(BrowserProfiles {
                    revision: 1,
                    profiles: vec![],
                    default_profile: "work".into(),
                    agent_profile: None,
                }),
                ..Default::default()
            };
            assert!(state.begin(action));
            assert!(!state.begin(action));
            assert_eq!(
                state.finish::<()>(Err("private error".into())),
                Some(Err(action.failure()))
            );
            assert!(state.begin(action));
            assert_eq!(state.finish(Ok(2)), Some(Ok((action, 2))));
            assert!(state.pending.is_none());
        }
    }

    #[test]
    fn a_profile_needs_a_name_no_other_profile_has() {
        let profiles = [profile("default", "Default"), profile("work", "Work")];
        assert_eq!(name_problem("  ", &profiles, None), Some("Give it a name."));
        assert_eq!(
            name_problem("work ", &profiles, None),
            Some("That name is taken.")
        );
        assert_eq!(
            name_problem("Work", &profiles, Some("default")),
            Some("That name is taken.")
        );
        assert_eq!(name_problem("Work", &profiles, Some("work")), None);
        assert_eq!(name_problem("Personal", &profiles, None), None);
    }

    #[test]
    fn agents_can_browse_is_the_browser_tool_rule() {
        let off = with_browsing(ToolPolicy::default(), false);
        assert!(!off.approval(BROWSER_TOOL).is_on());
        assert_eq!(off.rules.len(), 1);
        // Switching it back leaves no rule that only repeats the default.
        let on = with_browsing(off, true);
        assert!(on.approval(BROWSER_TOOL).is_on());
        assert!(on.rules.is_empty());
        // A restricted rule keeps its restrictions through the switch.
        let mut restricted = ToolPolicy::default();
        restricted.rules.push(ToolRule {
            hosts: Some(vec!["example.com".into()]),
            ..ToolRule::unrestricted(BROWSER_TOOL.to_owned())
        });
        let switched = with_browsing(with_browsing(restricted, false), true);
        assert!(switched.approval(BROWSER_TOOL).is_on());
        assert_eq!(
            switched.rules[0].hosts.as_deref(),
            Some(&["example.com".to_owned()][..])
        );
    }

    #[test]
    fn clearing_shows_its_result_in_the_row() {
        assert_eq!(Clearing::Asking.meta(), "");
        assert_eq!(Clearing::Cleared.meta(), "Cleared");
    }
}
