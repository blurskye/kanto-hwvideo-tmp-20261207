//! Browser settings: profiles (each its own cookies and sign-ins), whether
//! and where agents browse, and clearing browsing data. A profile opens as its
//! own page with its name edited in place; changes save at once. The saved
//! roster, grants, the browser tool rule and clearing are separate daemon
//! operations.
use super::state::profile_name;
use crate::{
    components::shared::dropdown::{Dropdown, DropdownOption},
    features::{
        dialogs::ConfirmSettingsActionDialog,
        draft::Edit,
        run_view,
        session::OwnerIdentity,
        settings::kit::{
            BusyLabel, DetailAction, DetailPage, PhoneDetailPage, SkAddRow, SkCard, SkIcon, SkPage,
            SkRow, SkSaved, SkSection, SkSeg, SkSwitch,
        },
    },
    models::AppState,
    primitives::controls::Button,
};
use dioxus::prelude::*;
use kanto_client::{
    browser_sessions::BrowserSessionConnection, connection::ClientError,
    permissions_settings::PermissionsSettingsConnection, projects::ProjectConnection,
};
use kanto_contracts::browser::{
    BrowserGrant, BrowserProfileChange, BrowserProfiles, BrowserSessionAction,
    BrowserSessionRequest, ChangeBrowserProfiles, SavedBrowserProfile,
};
use kanto_contracts::tools::policy::{SaveToolPolicy, ToolPolicyView, ToolRule};
use std::{collections::BTreeMap, time::Duration};

mod adblock;

/// The browser tool's rule: the same switch as Tools › Permissions › Browser.
const BROWSER_TOOL: &str = "browser";

const ACCESS: [(BrowserGrant, &str); 3] = [
    (BrowserGrant::None, "Nothing"),
    (BrowserGrant::ReadOnly, "Look"),
    (BrowserGrant::Full, "Use"),
];

fn access_label(grant: BrowserGrant) -> &'static str {
    ACCESS
        .iter()
        .find(|(value, _)| *value == grant)
        .map_or("Nothing", |(_, label)| label)
}

#[derive(Clone, Debug, PartialEq)]
enum Change {
    Roster(BrowserProfileChange),
    Grant(String, BrowserGrant),
    /// Agents can browse: the browser tool's rule on or off.
    Browsing(bool),
    Clear,
}
impl Change {
    fn failure(&self) -> &'static str {
        match self {
            Self::Roster(BrowserProfileChange::Create { .. }) => "Couldn't add profile",
            Self::Roster(BrowserProfileChange::SetDefault { .. }) => {
                "Couldn't change default profile"
            }
            Self::Roster(BrowserProfileChange::SetAgent { .. }) => "Couldn't change agent profile",
            Self::Roster(BrowserProfileChange::Delete { .. }) => "Couldn't delete profile",
            Self::Roster(BrowserProfileChange::Rename { .. }) => "Couldn't save profile",
            Self::Grant(..) => "Couldn't change agent access",
            Self::Browsing(_) => "Couldn't change agent browsing",
            Self::Clear => "Couldn't clear browsing data",
        }
    }
}

#[derive(Clone, Default)]
struct Model {
    owner: Option<(OwnerIdentity, Edit)>,
    roster: Option<BrowserProfiles>,
    /// The machine's home folder, so profile folders read as ~/...
    home: Option<String>,
    refresh_roster: bool,
    grants: BTreeMap<String, BrowserGrant>,
    /// The tool policy, for the browser tool's rule.
    policy: Option<ToolPolicyView>,
    pending: Option<Change>,
    error: Option<&'static str>,
    dialog: Option<ProfileDialog>,
    /// The open profile's name as typed.
    name: String,
    /// Why the typed name can't be saved.
    problem: Option<&'static str>,
    /// Browsing data was cleared this visit.
    cleared: bool,
    saved: bool,
}
#[derive(Clone, PartialEq)]
enum ProfileDialog {
    Add,
    Existing(String),
}
enum Saved {
    Roster(BrowserProfiles),
    ReloadedRoster {
        roster: Option<BrowserProfiles>,
        rejected: bool,
    },
    Grant(String, BrowserGrant),
    Policy(ToolPolicyView),
    Cleared,
}

impl Model {
    fn begin(&mut self, change: Change) -> Option<u64> {
        if self.pending.is_some() || self.refresh_roster {
            return None;
        }
        let revision = self.roster.as_ref()?.revision;
        self.pending = Some(change);
        self.error = None;
        Some(revision)
    }

    fn finish(&mut self, result: Option<Saved>) {
        let Some(change) = self.pending.take() else {
            return;
        };
        match result {
            Some(Saved::Roster(mut roster)) => {
                sort_profiles(&mut roster);
                if matches!(
                    change,
                    Change::Roster(
                        BrowserProfileChange::Create { .. } | BrowserProfileChange::Delete { .. }
                    )
                ) {
                    for profile in &roster.profiles {
                        if self.roster.as_ref().is_some_and(|before| {
                            !before.profiles.iter().any(|p| p.id == profile.id)
                        }) {
                            self.grants.insert(profile.id.clone(), BrowserGrant::None);
                        }
                    }
                    self.dialog = None;
                }
                self.roster = Some(roster);
            }
            Some(Saved::ReloadedRoster { roster, rejected }) => {
                if let Some(mut roster) = roster {
                    sort_profiles(&mut roster);
                    self.roster = Some(roster);
                }
                self.error = Some(if rejected {
                    change.failure()
                } else {
                    "Couldn't confirm profile change"
                });
            }
            Some(Saved::Grant(id, grant)) => {
                self.grants.insert(id, grant);
            }
            Some(Saved::Policy(view)) => self.policy = Some(view),
            Some(Saved::Cleared) => self.cleared = true,
            None => {
                self.refresh_roster = matches!(change, Change::Roster(_));
                self.error = Some(change.failure());
            }
        }
    }

    fn open(&mut self, dialog: ProfileDialog) {
        if self.pending.is_some() {
            return;
        }
        self.name = match &dialog {
            ProfileDialog::Add => String::new(),
            ProfileDialog::Existing(id) => self
                .roster
                .as_ref()
                .and_then(|roster| roster.profiles.iter().find(|profile| profile.id == *id))
                .map(|profile| profile_name(&profile.name))
                .unwrap_or_default(),
        };
        self.problem = None;
        self.error = None;
        self.dialog = Some(dialog);
    }

    /// Agents can browse: the browser tool isn't switched off.
    fn browsing(&self) -> Option<bool> {
        Some(self.policy.as_ref()?.policy.approval(BROWSER_TOOL).is_on())
    }
}

/// Why a profile name can't be saved: empty, too long or taken by another.
fn name_problem(name: &str, roster: &BrowserProfiles, id: Option<&str>) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Some("Give it a name.");
    }
    if name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Some("Use up to 64 letters.");
    }
    roster
        .profiles
        .iter()
        .any(|profile| Some(profile.id.as_str()) != id && profile.name.eq_ignore_ascii_case(name))
        .then_some("That name is taken.")
}

/// The policy with the browser tool switched on or off; a rule that says only
/// what the tool does anyway goes.
fn browsing_policy(view: &ToolPolicyView, on: bool) -> SaveToolPolicy {
    let mut policy = view.policy.clone();
    policy.set_tool_on(BROWSER_TOOL, on);
    policy.rules.retain(|rule| {
        rule.tool != BROWSER_TOOL || *rule != ToolRule::unrestricted(BROWSER_TOOL.into())
    });
    SaveToolPolicy {
        expected_revision: view.revision,
        policy,
    }
}

fn confirms_change(
    before: &BrowserProfiles,
    after: &BrowserProfiles,
    change: &BrowserProfileChange,
) -> bool {
    if after.revision <= before.revision {
        return false;
    }
    let find = |id: &str| after.profiles.iter().find(|profile| profile.id == id);
    match change {
        BrowserProfileChange::Create { name } => {
            before.revision.checked_add(1) == Some(after.revision)
                && after.profiles.iter().any(|profile| {
                    profile.name == name.trim()
                        && !before.profiles.iter().any(|old| old.id == profile.id)
                })
        }
        BrowserProfileChange::Rename { id, name } => {
            find(id).is_some_and(|profile| profile.name == name.trim())
        }
        BrowserProfileChange::Delete { id } => find(id).is_none(),
        BrowserProfileChange::SetDefault { id } => after.default_profile == *id,
        BrowserProfileChange::SetAgent { id } => &after.agent_profile == id,
    }
}

fn sort_profiles(roster: &mut BrowserProfiles) {
    roster
        .profiles
        .sort_by_cached_key(|profile| (profile.name.to_lowercase(), profile.id.clone()));
}

fn settings_owner(state: &AppState) -> Option<(OwnerIdentity, Edit)> {
    Some((
        state
            .auth
            .owner_identity()
            .filter(OwnerIdentity::is_valid)?,
        state.chat_sessions.authority.clone(),
    ))
}

async fn refresh(mut model: Signal<Model>, source: &run_view::Source) {
    let Ok(endpoint) = source.owner_endpoint() else {
        return;
    };
    if source.revalidate_retained().await.is_err() || source.owner_endpoint().is_err() {
        return;
    }
    let Ok(Ok(mut roster)) = endpoint.browser_profiles().await else {
        return;
    };
    super::adblock::load(endpoint).await;
    if source.owner_endpoint().is_err() || model.peek().pending.is_some() {
        return;
    }
    sort_profiles(&mut roster);
    let home = match model.peek().home.clone() {
        Some(home) => Some(home),
        None => endpoint
            .browse_folders(None)
            .await
            .ok()
            .map(|listing| listing.path),
    };
    let policy = match source.endpoint() {
        Ok(endpoint) => endpoint.load_tool_policy().await.ok(),
        Err(_) => None,
    };
    if source.owner_endpoint().is_err() || model.peek().pending.is_some() {
        return;
    }
    {
        let mut state = model.write();
        if policy.is_some() {
            state.policy = policy;
        }
        if home.is_some() {
            state.home = home;
        }
        state
            .grants
            .retain(|id, _| roster.profiles.iter().any(|profile| profile.id == *id));
        state.roster = Some(roster.clone());
        state.refresh_roster = false;
    }
    for profile in roster.profiles {
        let result = endpoint
            .browser_session(BrowserSessionRequest {
                profile: profile.id.clone(),
                action: BrowserSessionAction::View,
            })
            .await;
        if source.owner_endpoint().is_err() || model.peek().pending.is_some() {
            return;
        }
        if let Ok(Ok(view)) = result {
            model.write().grants.insert(profile.id, view.agent_grant);
        }
    }
}

fn use_profiles(
    app: Signal<AppState>,
    active: bool,
) -> (Signal<Model>, EventHandler<Change>, bool) {
    let mut model = use_signal(Model::default);
    let owner = use_memo(move || settings_owner(&app.read()));
    let source = run_view::capture(app);
    let current = owner.read().is_some()
        && model.read().owner == *owner.read()
        && source.owner_endpoint().is_ok();
    let mut reader = use_resource(use_reactive!(|active| {
        let owner = owner();
        let source = run_view::capture(app);
        async move {
            if model.peek().owner != owner {
                model.set(Model {
                    owner: owner.clone(),
                    ..Model::default()
                });
            }
            if !active || owner.is_none() || model.peek().pending.is_some() {
                return;
            }
            // Grant updates on other devices don't reach a unary Settings reader.
            // Refresh only while this section is open, including idle profiles.
            while source.owner_endpoint().is_ok() && model.peek().pending.is_none() {
                refresh(model, &source).await;
                futures_timer::Delay::new(Duration::from_secs(10)).await;
            }
        }
    }));
    let change = use_callback(move |change: Change| {
        if !active
            || source.owner_endpoint().is_err()
            || model.peek().owner != settings_owner(&app.peek())
        {
            return;
        }
        let Some(before) = model.peek().roster.clone() else {
            return;
        };
        if model.write().begin(change.clone()).is_none() {
            return;
        }
        reader.cancel();
        let source = source.clone();
        let recent = try_consume_context::<super::view::RecentPages>();
        let identity = app.peek().auth.owner_identity();
        spawn(async move {
            let result = async {
                source.revalidate_retained().await?;
                let endpoint = source.owner_endpoint()?;
                let saved = match change {
                    Change::Roster(change) => {
                        let reply = endpoint
                            .change_browser_profiles(ChangeBrowserProfiles {
                                expected_revision: before.revision,
                                change: change.clone(),
                            })
                            .await;
                        match reply {
                            Ok(Ok(roster)) => Some(Saved::Roster(roster)),
                            result => {
                                let roster =
                                    endpoint.browser_profiles().await.ok().and_then(Result::ok);
                                match roster {
                                    Some(after)
                                        if result.is_err()
                                            && confirms_change(&before, &after, &change) =>
                                    {
                                        Some(Saved::Roster(after))
                                    }
                                    roster => Some(Saved::ReloadedRoster {
                                        roster,
                                        rejected: result.is_ok(),
                                    }),
                                }
                            }
                        }
                    }
                    Change::Grant(id, grant) => endpoint
                        .set_browser_grant(id.clone(), grant)
                        .await?
                        .ok()
                        .map(|saved| Saved::Grant(id, saved)),
                    Change::Browsing(on) => {
                        let policies = source.endpoint()?;
                        let current = policies.load_tool_policy().await?;
                        let saved = policies
                            .save_tool_policy(browsing_policy(&current, on))
                            .await?;
                        Some(Saved::Policy(saved))
                    }
                    Change::Clear => endpoint.clear_browsing_data().await?.ok().map(|_| {
                        // The phone's recent pages are part of the history.
                        if let Some((store, who)) = recent.zip(identity) {
                            store.forget(who.runtime_id, who.principal_id);
                        }
                        Saved::Cleared
                    }),
                };
                Ok::<_, ClientError>(saved)
            }
            .await
            .ok()
            .flatten();
            if source.owner_endpoint().is_err() {
                return;
            }
            let error = {
                let mut state = model.write();
                state.finish(result);
                state.saved = state.error.is_none();
                state.error
            };
            if let Some(message) = error {
                crate::features::notice::show(app, message);
            } else {
                spawn(async move {
                    futures_timer::Delay::new(Duration::from_millis(1600)).await;
                    model.write().saved = false;
                });
            }
            // Read the current roster after a conflict or lost reply without
            // discarding the editor name or resubmitting the change.
            reader.restart();
        });
    });
    (model, change, current)
}

#[component]
pub(crate) fn DesktopBrowserSettings(app: Signal<AppState>, active: bool) -> Element {
    let (model, change, current) = use_profiles(app, active);
    if !current {
        return VNode::empty();
    }
    rsx! { BrowserView { app, model, change, current, compact: false } }
}

/// Compact Browser settings, in the phone's Browsing group.
#[component]
pub(crate) fn PhoneBrowserSettings(app: Signal<AppState>, active: bool) -> Element {
    let (model, change, current) = use_profiles(app, active);
    if !current {
        return VNode::empty();
    }
    rsx! { BrowserView { app, model, change, current, compact: true } }
}

#[component]
fn BrowserView(
    app: Signal<AppState>,
    mut model: Signal<Model>,
    change: EventHandler<Change>,
    current: bool,
    compact: bool,
) -> Element {
    let mut asking = use_signal(|| false);
    let mut filters = use_signal(|| false);
    if filters() {
        return rsx! { adblock::FiltersPage { app, compact, on_close: move |()| filters.set(false) } };
    }
    let view = model.read();
    let blocked =
        !current || view.roster.is_none() || view.pending.is_some() || view.refresh_roster;
    let page_open = match (&view.dialog, &view.roster) {
        (Some(ProfileDialog::Add), Some(_)) => true,
        (Some(ProfileDialog::Existing(id)), Some(roster)) => {
            roster.profiles.iter().any(|profile| profile.id == *id)
        }
        _ => false,
    };
    if page_open {
        drop(view);
        return rsx! { ProfilePage { model, change, blocked, compact } };
    }
    let roster = view.roster.clone();
    let home = view.home.clone();
    let grants = view.grants.clone();
    let browsing = view.browsing();
    let saved = view.saved;
    let cleared = view.cleared;
    let agent_busy = matches!(
        view.pending,
        Some(Change::Roster(BrowserProfileChange::SetAgent { .. }))
    );
    let pending_grant = match &view.pending {
        Some(Change::Grant(id, _)) => Some(id.clone()),
        _ => None,
    };
    drop(view);
    rsx! {
        SkPage { label: "Browser",
            SkSection { title: "Profiles", actions: rsx! { SkSaved { on: saved } },
                SkCard {
                    if let Some(roster) = roster.as_ref() {
                        for profile in roster.profiles.iter().cloned() {
                            ProfileRow { key: "{profile.id}", is_default: roster.default_profile == profile.id,
                                grant: grants.get(&profile.id).copied(), home: home.clone(),
                                busy: pending_grant.as_deref() == Some(profile.id.as_str()),
                                profile, model, change, blocked, compact }
                        }
                    }
                    SkAddRow { label: "Add profile", disabled: blocked, on_click: move |_| model.write().open(ProfileDialog::Add) }
                }
            }
            SkSection { title: "Agents",
                SkCard {
                    SkRow { title: "Agents can browse", icon: "globe",
                        end: rsx! {
                            SkSwitch { label: "Agents can browse", value: browsing.unwrap_or(false), disabled: blocked || browsing.is_none(),
                                on_change: move |on: bool| change.call(Change::Browsing(on)) }
                        } }
                    if let Some(roster) = roster.as_ref() {
                        AgentProfile { roster: roster.clone(), change, blocked: blocked || browsing != Some(true), busy: agent_busy, compact }
                    }
                }
            }
            adblock::AdblockSection { app, on_filters: move |()| filters.set(true) }
            SkSection { title: "Browsing data",
                SkCard {
                    SkRow { title: "Clear browsing data", icon: "trash", meta: if cleared { "Cleared" } else { "" }, disabled: blocked,
                        onclick: move |_| asking.set(true) }
                }
            }
            if asking() {
                ConfirmSettingsActionDialog { title: "Clear browsing data?",
                    description: "Saved pages and history in the Kanto browser are removed. Sign-ins stay.", action: "Clear",
                    on_cancel: move |_| asking.set(false),
                    on_confirm: move |_| {
                        asking.set(false);
                        change.call(Change::Clear);
                    } }
            }
        }
    }
}

/// A folder under the machine's home as ~/..., the way the app shows paths.
fn home_relative(folder: &str, home: Option<&str>) -> String {
    let home = home
        .map(|home| home.trim_end_matches('/'))
        .filter(|home| !home.is_empty());
    match home.and_then(|home| folder.strip_prefix(home)) {
        Some("") => "~".to_owned(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => folder.to_owned(),
    }
}

/// A profile row's line: Default (unless that is its name), its folder on the
/// machine, and on the phone what agents can do with it.
fn profile_meta(
    profile: &SavedBrowserProfile,
    is_default: bool,
    grant: Option<BrowserGrant>,
    home: Option<&str>,
    compact: bool,
) -> String {
    let name = profile_name(&profile.name);
    let mut meta = Vec::new();
    if is_default && name != "Default" {
        meta.push("Default".to_owned());
    }
    if let Some(folder) = profile
        .folder_path
        .as_deref()
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
    {
        meta.push(home_relative(folder, home));
    }
    if compact {
        if let Some(grant) = grant {
            meta.push(format!(
                "Agents can: {}",
                access_label(grant).to_lowercase()
            ));
        }
    }
    meta.join(" · ")
}

#[component]
fn ProfileRow(
    profile: SavedBrowserProfile,
    is_default: bool,
    grant: Option<BrowserGrant>,
    home: Option<String>,
    busy: bool,
    mut model: Signal<Model>,
    change: EventHandler<Change>,
    blocked: bool,
    compact: bool,
) -> Element {
    let name = profile_name(&profile.name);
    let meta = profile_meta(&profile, is_default, grant, home.as_deref(), compact);
    let id = profile.id.clone();
    let end = match grant {
        Some(grant) if !compact => Some(rsx! {
            GrantControl { label: format!("Agent access to {name}"), id: profile.id.clone(), grant, change, blocked, busy }
        }),
        _ => None,
    };
    rsx! {
        SkRow { title: name.clone(), icon: "window", meta, disabled: blocked, end,
            onclick: move |_| model.write().open(ProfileDialog::Existing(id.clone())) }
    }
}

#[component]
fn GrantControl(
    label: String,
    id: String,
    grant: BrowserGrant,
    change: EventHandler<Change>,
    blocked: bool,
    busy: bool,
) -> Element {
    rsx! { div { class: "browser-grant-control sk-busy-control", aria_busy: busy,
        SkSeg { label, labels: ACCESS.iter().map(|(_, s)| *s).collect::<Vec<_>>(),
            disabled: blocked || busy, selected: ACCESS.iter().position(|(g, _)| *g == grant),
            on_change: move |index: usize| change.call(Change::Grant(id.clone(), ACCESS[index].0)) }
        if busy { span { class: "sk-busy-spinner", aria_hidden: "true" } }
    } }
}

fn agent_options(roster: &BrowserProfiles) -> Vec<DropdownOption> {
    std::iter::once(DropdownOption {
        value: String::new(),
        label: "Sandbox (signed out)".into(),
    })
    .chain(roster.profiles.iter().map(|profile| DropdownOption {
        value: profile.id.clone(),
        label: profile_name(&profile.name),
    }))
    .collect()
}

#[component]
fn AgentProfile(
    roster: BrowserProfiles,
    change: EventHandler<Change>,
    blocked: bool,
    busy: bool,
    compact: bool,
) -> Element {
    let options = agent_options(&roster);
    let value = roster.agent_profile.unwrap_or_default();
    // The phone's picker is the value row itself, opening its sheet (mock Dropdown with a title).
    if compact {
        return rsx! {
            Dropdown { value: value.clone(), options, aria_label: "Agent profile", disabled: blocked, busy,
                row: "Agent profile", row_icon: "agent", row_meta: "Unless a bot or project picks another",
                on_change: move |id: String| if id != value {
                    change.call(Change::Roster(BrowserProfileChange::SetAgent { id: (!id.is_empty()).then_some(id) }));
                }
            }
        };
    }
    rsx! { div { class: "browser-agent-row",
        SkRow { title: "Agent profile", icon: "agent", meta: "Unless a bot or project picks another",
            end: rsx! {
                div { class: "sk-control",
                    Dropdown { value: value.clone(), options, aria_label: "Agent profile", disabled: blocked, busy,
                        on_change: move |id: String| if id != value {
                            change.call(Change::Roster(BrowserProfileChange::SetAgent { id: (!id.is_empty()).then_some(id) }));
                        }
                    }
                }
            } }
    } }
}

/// One profile as its own page: its name edited in place, Default profile and
/// what agents may do in it. A new profile keeps its Add profile / Cancel bar.
#[component]
fn ProfilePage(
    mut model: Signal<Model>,
    change: EventHandler<Change>,
    blocked: bool,
    compact: bool,
) -> Element {
    let state = model.read();
    let (Some(dialog), Some(roster)) = (state.dialog.clone(), state.roster.clone()) else {
        return rsx! {};
    };
    let existing = match &dialog {
        ProfileDialog::Add => None,
        ProfileDialog::Existing(id) => {
            let Some(profile) = roster.profiles.iter().find(|profile| profile.id == *id) else {
                return rsx! {};
            };
            Some(profile.clone())
        }
    };
    let name = state.name.clone();
    let problem = state.problem;
    let saved = state.saved;
    let saving = state.pending.is_some();
    let grant = existing
        .as_ref()
        .and_then(|profile| state.grants.get(&profile.id).copied());
    let grant_busy = matches!(&state.pending, Some(Change::Grant(..)));
    let creating_busy = matches!(
        state.pending,
        Some(Change::Roster(BrowserProfileChange::Create { .. }))
    );
    drop(state);
    let id = existing.as_ref().map(|profile| profile.id.clone());
    // A saved profile's name saves once typing ends and it is valid; a bad one
    // stays in the field with the reason under it.
    let flush = EventHandler::new({
        let roster = roster.clone();
        let id = id.clone();
        move |()| {
            let Some(id) = id.clone() else {
                return;
            };
            let Some(profile) = roster.profiles.iter().find(|profile| profile.id == id) else {
                return;
            };
            let typed = model.peek().name.trim().to_owned();
            if name_problem(&typed, &roster, Some(id.as_str())).is_none()
                && typed != profile_name(&profile.name)
                && typed != profile.name
            {
                change.call(Change::Roster(BrowserProfileChange::Rename {
                    id,
                    name: typed,
                }));
            }
        }
    });
    let on_name = EventHandler::new({
        let roster = roster.clone();
        let id = id.clone();
        move |value: String| {
            let mut state = model.write();
            state.problem = id
                .as_deref()
                .and_then(|id| name_problem(&value, &roster, Some(id)));
            state.name = value;
        }
    });
    let close = EventHandler::new(move |()| {
        flush.call(());
        let mut state = model.write();
        state.dialog = None;
        state.problem = None;
    });
    let add = EventHandler::new({
        let roster = roster.clone();
        move |()| {
            let typed = model.peek().name.trim().to_owned();
            match name_problem(&typed, &roster, None) {
                Some(problem) => model.write().problem = Some(problem),
                None => change.call(Change::Roster(BrowserProfileChange::Create { name: typed })),
            }
        }
    });
    let title = match &existing {
        Some(profile) => profile_name(&profile.name),
        None => "New profile".to_owned(),
    };
    let menu = match &existing {
        Some(profile) if roster.profiles.len() > 1 => {
            let delete = profile.id.clone();
            vec![DetailAction::new(
                "Delete profile",
                EventHandler::new(move |()| {
                    change.call(Change::Roster(BrowserProfileChange::Delete {
                        id: delete.clone(),
                    }))
                }),
            )
            .icon("trash")
            .danger(
                format!("Delete {title}?"),
                "Its cookies, sign-ins and passwords are removed.",
                "Delete",
            )]
        }
        _ => Vec::new(),
    };
    let footer = existing.is_none().then(|| {
        rsx! {
            Button { r#type: "button", class: "sk-btn", disabled: saving, onclick: move |_| close.call(()), "Cancel" }
            Button { r#type: "button", class: "sk-btn primary sk-busy-control", disabled: blocked, aria_busy: creating_busy,
                onclick: move |_| add.call(()),
                BusyLabel { label: "Add profile", busy: creating_busy } }
        }
    });
    let lead = rsx! { span { class: "sk-hero-icon", SkIcon { name: "window", size: 20 } } };
    let body = rsx! {
        if let Some(profile) = existing.clone() {
            SkSection { title: "Profile",
                SkCard {
                    SkRow { title: "Default profile", icon: "check", meta: "Opens when you start the browser",
                        end: rsx! {
                            SkSwitch { label: "Default profile", value: roster.default_profile == profile.id,
                                disabled: blocked || roster.default_profile == profile.id,
                                on_change: {
                                    let id = profile.id.clone();
                                    move |on: bool| if on {
                                        change.call(Change::Roster(BrowserProfileChange::SetDefault { id: id.clone() }));
                                    }
                                } }
                        } }
                    if let Some(grant) = grant {
                        SkRow { title: "Agents can", icon: "agent",
                            end: rsx! { GrantControl { label: "Agents can", id: profile.id.clone(), grant, change, blocked, busy: grant_busy } } }
                    }
                }
            }
        }
        if let Some(problem) = problem { p { class: "sk-alert", role: "alert", "{problem}" } }
    };
    if compact {
        rsx! {
            PhoneDetailPage { title, on_back: close, name, name_placeholder: "Name your profile", on_name, on_flush: flush,
                subtitle: "Its own cookies and sign-ins", lead, menu, saved, footer, {body} }
        }
    } else {
        rsx! {
            DetailPage { title, on_close: close, name, name_placeholder: "Name your profile", on_name, on_flush: flush,
                subtitle: "Its own cookies and sign-ins", lead, menu, saved, footer, {body} }
        }
    }
}

#[cfg(test)]
mod tests;
