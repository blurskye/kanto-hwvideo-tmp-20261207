//! The Skills page, wide and phone: personal skills, then each project's, with a switch each.
//! A skill opens as its own page (`settings/skills/<name>`) listing its copies,
//! each with Update, Copy or move, and Remove. Install reads a git URL or a
//! folder first and shows what it holds.
use super::scope_label as skill_scope_label;
use super::settings::{apply, Change};
use crate::{
    components::shared::dropdown::{Dropdown, DropdownOption},
    features::{
        dialogs::ConfirmSettingsActionDialog,
        run_view, session,
        settings::{
            catalog::SettingsScope,
            close_phone_item,
            kit::{
                use_detail, DetailPage, FilterChips, MenuButton, MenuItem, MoreMenu,
                PhoneDetailPage, SkCard, SkIcon, SkRow, SkSwitch,
            },
            open_phone_item,
            ownership::PanelOwner,
        },
        settings_controls::SettingsModal,
    },
    models::AppState,
    primitives::controls::{Button, Div, Input},
    routes::AppRoute,
};
use dioxus::{core::Runtime, prelude::*};
use kanto_client::{connection::ClientError, skills::SkillsConnection};
use kanto_contracts::skills::*;
use std::collections::HashSet;

/// One skill folder: personal (`project` is None) or in one project.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Folder {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) project: Option<String>,
    pub(crate) path: String,
    pub(crate) updatable: bool,
}

/// Every skill folder on the machine, and the names switched off.
#[derive(Clone, PartialEq, Default, Debug)]
pub(crate) struct Listing {
    pub(crate) folders: Vec<Folder>,
    pub(crate) disabled: Vec<String>,
}

impl Listing {
    fn add(&mut self, entries: Vec<SkillListingEntry>) {
        for entry in entries {
            let target = entry.target;
            if !entry.enabled && !self.disabled.contains(&target.name) {
                self.disabled.push(target.name.clone());
            }
            self.folders.push(Folder {
                name: target.name,
                description: entry.description,
                project: target.project_directory_id,
                path: entry.path,
                updatable: entry.updatable,
            });
        }
    }
    fn enabled(&self, name: &str) -> bool {
        !self.disabled.iter().any(|entry| entry == name)
    }
    fn has(&self, name: &str, place: &Option<String>) -> bool {
        self.folders
            .iter()
            .any(|folder| folder.name == name && &folder.project == place)
    }
    /// A project copy wins over a personal one with the same name.
    pub(crate) fn overrides_personal(&self, folder: &Folder) -> bool {
        folder.project.is_some() && self.has(&folder.name, &None)
    }
    /// Copies move between personal and one project, never project to project.
    pub(crate) fn targets(
        &self,
        folder: &Folder,
        projects: &[(String, String)],
    ) -> Vec<DropdownOption> {
        if folder.project.is_some() {
            return if self.has(&folder.name, &None) {
                vec![]
            } else {
                vec![option("", skill_scope_label(SkillScope::Personal))]
            };
        }
        projects
            .iter()
            .filter(|(id, _)| !self.has(&folder.name, &Some(id.clone())))
            .map(|(id, label)| option(id, label))
            .collect()
    }
    fn description(&self, name: &str) -> String {
        let copies = || self.folders.iter().filter(|folder| folder.name == name);
        copies()
            .find(|folder| folder.project.is_none())
            .or_else(|| copies().next())
            .map(|folder| folder.description.clone())
            .unwrap_or_default()
    }
}

fn option(value: &str, label: &str) -> DropdownOption {
    DropdownOption {
        value: value.to_owned(),
        label: label.to_owned(),
    }
}

/// A dropdown value: "" is personal, anything else a project id.
fn place(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

fn place_label(project: &Option<String>, projects: &[(String, String)]) -> String {
    match project {
        None => skill_scope_label(SkillScope::Personal).to_owned(),
        Some(id) => projects
            .iter()
            .find(|(entry, _)| entry == id)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| id.clone()),
    }
}

fn scope(project: &Option<String>) -> SkillScope {
    if project.is_some() {
        SkillScope::Project
    } else {
        SkillScope::Personal
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Source {
    Git,
    Folder,
}

/// What a typed source looks like: an https or ssh git URL, or a full path.
pub(crate) fn source_kind(text: &str) -> Option<Source> {
    let text = text.trim();
    if ["https://", "ssh://", "git@"]
        .iter()
        .any(|start| text.starts_with(start))
    {
        return (!text.contains(char::is_whitespace)).then_some(Source::Git);
    }
    // Folder paths are on the selected machine, not on the client.
    text.starts_with('/').then_some(Source::Folder)
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..10240 => format!("{kb:.1} KB"),
        10240..1048576 => format!("{kb:.0} KB"),
        _ => format!("{:.1} MB", kb / 1024.0),
    }
}

async fn load(endpoint: &session::Endpoint, projects: &[String]) -> Result<Listing, ClientError> {
    let mut listing = Listing::default();
    let mut request = SkillListingScope::AllProjects.first_page();
    let mut cursors = HashSet::new();
    let mut total = 0usize;
    for _ in 0..256 {
        let mut page = endpoint.list_skills(request.clone()).await?;
        total = total.saturating_add(page.entries.len());
        if total > kanto_client::skills::MAX_LISTED_SKILL_COPIES {
            return Err(ClientError::InvalidResponse);
        }
        // AllProjects can return copies from forgotten directories.
        page.entries.retain(|entry| {
            entry
                .target
                .project_directory_id
                .as_ref()
                .is_none_or(|id| projects.contains(id))
        });
        listing.add(page.entries);
        let Some(cursor) = page.next_cursor else {
            listing.folders.sort_by(|a, b| a.name.cmp(&b.name));
            return Ok(listing);
        };
        if cursor.is_empty() || !cursors.insert(cursor.clone()) {
            return Err(ClientError::InvalidResponse);
        }
        request.cursor = Some(cursor);
    }
    Err(ClientError::InvalidResponse)
}

/// Sends one change; on success reloads the list and runs `done`.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Ops {
    app: Signal<AppState>,
    pending: Signal<bool>,
    refresh: Signal<u64>,
    scope: ScopeId,
}
impl Ops {
    fn run(self, change: Change, done: impl FnOnce() + 'static) {
        let Self {
            app,
            mut pending,
            mut refresh,
            scope,
        } = self;
        if *pending.peek() {
            return;
        }
        let source = run_view::capture(app);
        let owner = PanelOwner::capture(app, SettingsScope::Machine);
        pending.set(true);
        Runtime::current().spawn(scope, async move {
            let result = match source.endpoint() {
                Ok(endpoint) => apply(endpoint, change).await,
                Err(e) => Err(e),
            };
            pending.set(false);
            if !owner.current(&app.peek(), SettingsScope::Machine) {
                return;
            }
            match result {
                Ok(()) => {
                    refresh += 1;
                    done();
                }
                Err(e) => crate::features::notice::show(app, e.to_string()),
            }
        });
    }
    fn busy(&self) -> bool {
        (self.pending)()
    }
}

fn projects_of(app: Signal<AppState>) -> Vec<(String, String)> {
    app.read()
        .projects
        .registered
        .iter()
        .map(|project| (project.id.clone(), project.label.clone()))
        .collect()
}

/// The phone opens a skill by route (`settings/skills/<name>`); `scoped_project`
/// is the phone's own per-project Skills link.
#[component]
pub(crate) fn SkillsPage(
    app: Signal<AppState>,
    active: bool,
    #[props(default)] compact: bool,
    #[props(default)] phone_item: Option<String>,
    #[props(default)] scoped_project: Option<String>,
) -> Element {
    session::provide();
    let mut listing = use_signal(|| None::<Result<Listing, String>>);
    let refresh = use_signal(|| 0u64);
    let ids = use_memo(move || {
        app.read()
            .projects
            .registered
            .iter()
            .map(|project| project.id.clone())
            .collect::<Vec<_>>()
    });
    let is_active = use_callback(move |()| active);
    use_resource(use_reactive!(|active| {
        let requested_refresh = refresh();
        let projects = ids();
        let source = run_view::capture(app);
        let owner = PanelOwner::capture(app, SettingsScope::Machine);
        async move {
            if !active {
                return;
            }
            let result = match source.owner_endpoint() {
                Ok(endpoint) => load(endpoint, &projects).await,
                Err(e) => Err(e),
            };
            let state = app.peek();
            if is_active.call(())
                && requested_refresh == *refresh.peek()
                && state
                    .projects
                    .registered
                    .iter()
                    .map(|project| &project.id)
                    .eq(projects.iter())
                && owner.current(&state, SettingsScope::Machine)
            {
                listing.set(Some(result.map_err(|e| e.to_string())));
            }
        }
    }));
    let detail = use_detail();
    let navigator = use_navigator();
    let route_project = match use_route::<AppRoute>() {
        AppRoute::ProjectSkills { project } | AppRoute::ProjectSkillDetail { project, .. } => {
            active.then_some(project)
        }
        _ => None,
    };
    let project_filter = if compact {
        scoped_project
    } else {
        route_project
    };
    let item = if compact { phone_item } else { detail.item() };
    let open_project = project_filter.clone();
    let close_project = project_filter.clone();
    rsx! {
        style { dangerous_inner_html: crate::features::permissions_settings::TOOLS_CSS }
        SkillsView { app, listing, refresh, item, project_filter, compact,
            on_open: move |item: String| {
                if let Some(project) = &open_project {
                    navigator.push(AppRoute::ProjectSkillDetail { project: project.clone(), item });
                } else if compact {
                    open_phone_item(navigator, "skills", item);
                } else {
                    detail.open(item);
                }
            },
            on_close: move |_| {
                if let Some(project) = &close_project {
                    navigator.push(AppRoute::ProjectSkills { project: project.clone() });
                } else if compact {
                    close_phone_item(navigator, "skills");
                } else {
                    detail.close();
                }
            } }
    }
}

/// The list, or one skill's page when `item` names it.
#[component]
pub(crate) fn SkillsView(
    app: Signal<AppState>,
    listing: Signal<Option<Result<Listing, String>>>,
    refresh: Signal<u64>,
    item: Option<String>,
    #[props(default)] project_filter: Option<String>,
    /// The phone puts the override note in the row's line.
    #[props(default)]
    compact: bool,
    on_open: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let pending = use_signal(|| false);
    let ops = Ops {
        app,
        pending,
        refresh,
        scope: dioxus::core::current_scope_id(),
    };
    let mut filter = use_signal(String::new);
    let mut installing = use_signal(|| None::<Source>);
    let projects = projects_of(app);
    let mut refresh = refresh;
    let state = listing();
    let list = match state {
        None => {
            return rsx! { section { class: "sk-page", aria_label: "Skills", crate::components::shared::loading::Loading { label: "Loading" } } }
        }
        Some(Err(message)) => {
            return rsx! {
                section { class: "sk-page", aria_label: "Skills",
                    p { class: "sk-alert", role: "alert", "Couldn't load skills. {message}" }
                    div { Button { r#type: "button", class: "sk-btn", onclick: move |_| refresh += 1, "Reload" } }
                }
            }
        }
        Some(Ok(list)) => list,
    };
    if let Some(name) = item {
        return rsx! { SkillDetail { key: "{name}", name, listing: list, projects, ops, compact, on_close } };
    }
    let scoped = project_filter.is_some();
    let chosen = project_filter.unwrap_or_else(|| filter());
    let mut groups = vec![(
        None::<String>,
        skill_scope_label(SkillScope::Personal).to_owned(),
    )];
    groups.extend(
        projects
            .iter()
            .filter(|(id, _)| chosen.is_empty() || *id == chosen)
            .map(|(id, label)| (Some(id.clone()), label.clone())),
    );
    let groups: Vec<_> = groups
        .into_iter()
        .map(|(project, label)| {
            let rows: Vec<Folder> = list
                .folders
                .iter()
                .filter(|folder| folder.project == project)
                .cloned()
                .collect();
            (project, label, rows)
        })
        .filter(|(project, _, rows)| project.is_none() || !rows.is_empty() || !chosen.is_empty())
        .collect();
    let mut filters = vec![(String::new(), "All".to_owned())];
    filters.extend(
        projects
            .iter()
            .map(|(id, label)| (id.clone(), label.clone())),
    );
    let busy = ops.busy();
    rsx! {
        section { class: "sk-page", aria_label: "Skills",
            if filters.len() > 1 {
                FilterChips { label: "Show skills for", options: filters.clone(), value: chosen.clone(), disabled: scoped,
                    on_change: move |value: String| filter.set(value) }
            }
            for (index, (project, label, rows)) in groups.into_iter().enumerate() {
                section { key: "{project:?}", aria_label: label.clone(),
                    Div { class: "sk-section-head sk-group-head",
                        h2 {
                            span { class: "sk-group-icon", SkIcon { name: if project.is_some() { "folder" } else { "user" }, size: 15 } }
                            "{label}"
                            if !rows.is_empty() { span { class: "sk-count", "{rows.len()}" } }
                        }
                    }
                    SkCard {
                        for folder in rows.clone() {
                            SkRow { key: "{folder.path}", title: folder.name.clone(), icon: "book",
                                meta: if compact && list.overrides_personal(&folder) { format!("Replaces your personal skill · {}", folder.description) } else { folder.description.clone() },
                                onclick: { let name = folder.name.clone(); move |_| on_open.call(name.clone()) },
                                end: rsx! {
                                    if !compact && list.overrides_personal(&folder) { span { class: "sk-note", "Replaces your personal skill" } }
                                    SkSwitch { label: format!("Turn {} on or off", folder.name), value: list.enabled(&folder.name), disabled: busy,
                                        on_change: { let name = folder.name.clone(); move |enabled: bool| ops.run(Change::Enable(SetSkillEnabled { name: name.clone(), enabled }), || {}) } }
                                } }
                        }
                        if rows.is_empty() { p { class: "sk-empty-line", "No skills yet" } }
                        if index == 0 {
                            MenuButton { label: "Add skill", row: true, pick_moves_focus: true,
                                items: vec![
                                    MenuItem::new("git", "From git URL…").icon("branch"),
                                    MenuItem::new("folder", "From folder…").icon("folder"),
                                ],
                                on_pick: move |value: String| installing.set(Some(if value == "git" { Source::Git } else { Source::Folder })) }
                        }
                    }
                }
            }
        }
        if let Some(kind) = installing() {
            SkillInstall { kind, to: chosen.clone(), listing: list.clone(), projects: projects.clone(), ops, compact, on_close: move |_| installing.set(None) }
        }
    }
}

#[derive(Clone, PartialEq)]
struct Moving {
    folder: Folder,
    to: String,
    remove: bool,
}

/// `Skills / <name>`: the skill's switch, then each copy.
#[component]
fn SkillDetail(
    name: String,
    listing: Listing,
    projects: Vec<(String, String)>,
    ops: Ops,
    compact: bool,
    on_close: EventHandler<()>,
) -> Element {
    let mut moving = use_signal(|| None::<Moving>);
    let mut removing = use_signal(|| None::<Folder>);
    let mut updated = use_signal(|| None::<String>);
    let mut copies: Vec<Folder> = listing
        .folders
        .iter()
        .filter(|folder| folder.name == name)
        .cloned()
        .collect();
    copies.sort_by_key(|folder| {
        (
            folder.project.is_some(),
            place_label(&folder.project, &projects),
        )
    });
    if copies.is_empty() {
        let missing = rsx! { div { class: "sk-empty", "This skill is no longer installed." } };
        return if compact {
            rsx! { PhoneDetailPage { title: name.clone(), hero: false, on_back: on_close, {missing} } }
        } else {
            rsx! { DetailPage { title: name.clone(), {missing} } }
        };
    }
    let busy = ops.busy();
    let description = listing.description(&name);
    let count = copies.len();
    let first = place_label(&copies[0].project, &projects);
    let subtitle = if count == 1 {
        first
    } else {
        format!("{first} and {} more", count - 1)
    };
    let lead = rsx! { span { class: "sk-hero-icon", SkIcon { name: "book", size: 20 } } };
    let body = rsx! {
            section { aria_label: "Skill",
                SkCard {
                    SkRow { title: name.clone(), meta: description,
                        end: rsx! {
                            SkSwitch { label: format!("Turn {name} on or off"), value: listing.enabled(&name), disabled: busy,
                                on_change: { let name = name.clone(); move |enabled: bool| ops.run(Change::Enable(SetSkillEnabled { name: name.clone(), enabled }), || {}) } }
                        } }
                }
            }
            section { aria_label: "Copies",
                Div { class: "sk-section-head", h2 { "Copies" } }
                SkCard {
                    for folder in copies {
                        {
                            let label = place_label(&folder.project, &projects);
                            let targets = listing.targets(&folder, &projects);
                            let movable = !targets.is_empty();
                            let done = updated.read().as_ref() == Some(&folder.path);
                            let target = SkillTarget { name: name.clone(), scope: scope(&folder.project), project_directory_id: folder.project.clone() };
                            rsx! {
                                SkRow { key: "{folder.path}", title: label.clone(), meta: folder.path.clone(),
                                    icon: Some(if folder.project.is_none() { "user" } else { "folder" }.to_owned()),
                                    end: rsx! {
                                        if listing.overrides_personal(&folder) { span { class: "sk-note", "Replaces your personal skill" } }
                                        if folder.updatable {
                                            if done {
                                                span { class: "sk-chip", role: "status", "Updated" }
                                            }
                                            Button { r#type: "button", class: "sk-btn", disabled: busy,
                                                onclick: { let path = folder.path.clone(); move |_| {
                                                    let path = path.clone();
                                                    updated.set(None);
                                                    ops.run(Change::Update(target.clone()), move || {
                                                        if let Ok(mut updated) = updated.try_write() {
                                                            *updated = Some(path);
                                                        }
                                                    });
                                                } },
                                                "Update"
                                            }
                                        }
                                        MoreMenu { label: format!("More for the {label} copy"), disabled: busy, pick_moves_focus: true,
                                            items: vec![
                                                MenuItem::new("move", "Copy or move…").icon("copy"),
                                                MenuItem::new("remove", "Remove").icon("trash").danger(),
                                            ],
                                            off: if movable { vec![] } else { vec!["move".to_owned()] },
                                            on_pick: { let folder = folder.clone(); move |value: String| {
                                                if value == "remove" {
                                                    removing.set(Some(folder.clone()));
                                                } else if let Some(first) = targets.first() {
                                                    moving.set(Some(Moving { folder: folder.clone(), to: first.value.clone(), remove: false }));
                                                }
                                            } } }
                                    } }
                            }
                        }
                    }
                }
            }
    };
    rsx! {
        if compact {
            PhoneDetailPage { title: name.clone(), on_back: on_close, lead, subtitle, {body} }
        } else {
            DetailPage { title: name.clone(), lead, subtitle, {body} }
        }
        if let Some(m) = moving() {
            {
                let targets = listing.targets(&m.folder, &projects);
                let verb = if m.remove { "Move" } else { "Copy" };
                let from = place_label(&m.folder.project, &projects);
                let request = {
                    let m = m.clone();
                    // Personal → project names the project; project → personal names where it came from.
                    let project = m.folder.project.clone().or_else(|| place(&m.to));
                    TransferSkill { name: name.clone(), from: scope(&m.folder.project), to: scope(&place(&m.to)), project_directory_id: project, remove_original: m.remove }
                };
                rsx! {
                    SettingsModal { title: format!("{verb} {name}"), open: true, compact, on_close: move |_| if !busy { moving.set(None) },
                        footer: rsx! {
                            span { class: "settings-modal-grow" }
                            Button { r#type: "button", class: "sk-btn", disabled: busy, onclick: move |_| moving.set(None), "Cancel" }
                            Button { r#type: "button", class: "sk-btn primary", disabled: busy || targets.is_empty(),
                                onclick: move |_| ops.run(Change::Transfer(request.clone()), move || {
                                    if let Ok(mut moving) = moving.try_write() {
                                        *moving = None;
                                    }
                                }), "{verb}" }
                        },
                        div { class: "sk-form",
                            label { class: "sk-field", span { "From" } Input { class: "sk-input", aria_label: "From", disabled: true, value: from } }
                            div { class: "sk-field", span { "To" }
                                Dropdown { aria_label: "To", value: m.to.clone(), options: targets.clone(),
                                    on_change: move |value: String| moving.with_mut(|m| if let Some(m) = m { m.to = value }) }
                            }
                            div { class: "sk-field", span { "Original" }
                                crate::features::settings::kit::SkSeg { label: "Original", labels: vec!["Keep", "Remove"], selected: Some(usize::from(m.remove)),
                                    on_change: move |index: usize| moving.with_mut(|m| if let Some(m) = m { m.remove = index == 1 }) }
                            }
                        }
                    }
                }
            }
        }
        crate::primitives::motion::Presented { open: removing().is_some(),
            if let Some(folder) = removing() {
                ConfirmSettingsActionDialog {
                    title: format!("Remove {name}?"),
                    description: format!("Deletes the {} copy.", place_label(&folder.project, &projects)),
                    action: "Remove".to_owned(),
                    on_cancel: move |_| removing.set(None),
                    on_confirm: {
                        let target = SkillTarget { name: name.clone(), scope: scope(&folder.project), project_directory_id: folder.project.clone() };
                        move |_| {
                            removing.set(None);
                            // Removing the last copy leaves nothing to show.
                            ops.run(Change::Remove(target.clone()), move || {
                                if count == 1 && removing.try_peek().is_ok() {
                                    on_close.call(());
                                }
                            });
                        }
                    },
                }
            }
        }
    }
}

/// Install from a git URL or a folder: preview what the source holds, pick one, install.
#[component]
fn SkillInstall(
    kind: Source,
    to: String,
    listing: Listing,
    projects: Vec<(String, String)>,
    ops: Ops,
    compact: bool,
    on_close: EventHandler<()>,
) -> Element {
    let mut source = use_signal(String::new);
    let mut found = use_signal(|| None::<(String, Vec<SkillPreview>)>);
    let mut picked = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let mut reading = use_signal(|| false);
    let mut to = use_signal(move || to);
    let git = kind == Source::Git;
    let field = if git { "Git URL" } else { "Folder" };
    let app = ops.app;
    let mut preview = move || {
        let text = source.peek().trim().to_owned();
        if text.is_empty() || *reading.peek() || *ops.pending.peek() {
            return;
        }
        found.set(None);
        if source_kind(&text) != Some(kind) {
            error.set(Some(
                if git {
                    "Use an https or ssh git URL."
                } else {
                    "Use a full folder path."
                }
                .to_owned(),
            ));
            return;
        }
        error.set(None);
        reading.set(true);
        let endpoint = run_view::capture(app);
        let owner = PanelOwner::capture(app, SettingsScope::Machine);
        spawn(async move {
            let result = match endpoint.endpoint() {
                Ok(endpoint) => {
                    endpoint
                        .preview_skills(SkillSource {
                            source: text.clone(),
                        })
                        .await
                }
                Err(e) => Err(e),
            };
            reading.set(false);
            if source.peek().trim() != text.as_str()
                || !owner.current(&app.peek(), SettingsScope::Machine)
            {
                return;
            }
            match result {
                Ok(items) => {
                    picked.set(
                        items
                            .first()
                            .map(|item| item.name.clone())
                            .unwrap_or_default(),
                    );
                    found.set(Some((text, items)));
                }
                Err(e) => crate::features::notice::show(app, e.to_string()),
            }
        });
    };
    let mut places = vec![option("", skill_scope_label(SkillScope::Personal))];
    places.extend(projects.iter().map(|(id, label)| option(id, label)));
    let target = place(&to());
    let installed = |name: &str| listing.has(name, &target);
    let found_now = found();
    let chosen = found_now
        .as_ref()
        .and_then(|(_, items)| items.iter().find(|item| item.name == picked()).cloned());
    let blocked = chosen.as_ref().is_none_or(|item| installed(&item.name)) || ops.busy();
    let install = {
        let chosen = chosen.clone();
        let origin = found_now
            .as_ref()
            .map(|(origin, _)| origin.clone())
            .unwrap_or_default();
        let target = target.clone();
        move |_: MouseEvent| {
            let Some(item) = chosen.clone() else { return };
            if *reading.peek()
                || found
                    .peek()
                    .as_ref()
                    .is_none_or(|(text, _)| text != &origin)
            {
                return;
            }
            ops.run(
                Change::Install(InstallSkill {
                    source: origin.clone(),
                    name: item.name,
                    git_commit: item.git_commit,
                    scope: scope(&target),
                    project_directory_id: target.clone(),
                }),
                move || {
                    if found.try_peek().is_ok() {
                        on_close.call(());
                    }
                },
            );
        }
    };
    rsx! {
        SettingsModal { title: if git { "Install from git URL" } else { "Install from folder" }, open: true, large: true, compact, on_close: move |_| on_close.call(()),
            footer: rsx! {
                if found_now.is_some() {
                    div { class: "ski-to", span { "Install to" }
                        Dropdown { aria_label: "Install to", value: to(), options: places, on_change: move |value: String| to.set(value) }
                    }
                }
                span { class: "settings-modal-grow" }
                Button { r#type: "button", class: "sk-btn", onclick: move |_| on_close.call(()), "Cancel" }
                Button { r#type: "button", class: "sk-btn primary", disabled: blocked, onclick: install, "Install" }
            },
            div { class: "sk-form",
                div { class: "sk-field", span { "{field}" }
                    div { class: "sk-toolbar",
                        Input { class: "sk-input mono", aria_label: field, value: source(), disabled: ops.busy(),
                            placeholder: if git { "https://github.com/owner/skills.git" } else { "/home/you/skills/my-skill" },
                            oninput: move |event: FormEvent| {
                                if !*ops.pending.peek() {
                                    source.set(event.value());
                                    found.set(None);
                                    error.set(None);
                                }
                            },
                            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Enter { preview() } }
                        Button { r#type: "button", class: "sk-btn sk-busy-control", disabled: source().trim().is_empty() || reading() || ops.busy(), aria_busy: reading(), onclick: move |_| preview(),
                            crate::features::settings::kit::BusyLabel { label: "Preview", busy: reading() } }
                    }
                }
                if let Some(message) = error() { p { class: "sk-alert", role: "alert", "{message}" } }
                if let Some((_, items)) = found_now {
                    div { class: "sk-field",
                        span { {if items.len() == 1 { "Skill".to_owned() } else { format!("{} skills", items.len()) }} }
                        SkCard {
                            if items.is_empty() { div { class: "sk-empty", "No skills found" } }
                            for item in items {
                                SkRow { key: "{item.name}", title: item.name.clone(), meta: item.description.clone(),
                                    onclick: { let name = item.name.clone(); move |_| picked.set(name.clone()) },
                                    end: rsx! {
                                        if item.has_scripts { span { class: "sk-chip warn", "Has scripts" } }
                                        if installed(&item.name) { span { class: "sk-chip", "Installed" } }
                                        span { class: if picked() == item.name { "ski-pick on" } else { "ski-pick" },
                                            if picked() == item.name { SkIcon { name: "check", size: 15 } } }
                                    } }
                            }
                        }
                    }
                    if let Some(item) = chosen {
                        div { class: "sk-field", span { "Files ({item.total_files})" }
                            div { class: "sk-card ski-files",
                                for file in item.files.iter() {
                                    div { key: "{file.path}", class: "ski-file", span { class: "mono", "{file.path}" } small { {format_bytes(file.bytes)} } }
                                }
                                if item.total_files > item.files.len() {
                                    div { class: "ski-file ski-more", "{item.total_files - item.files.len()} more" }
                                }
                            }
                        }
                        div { class: "sk-field", span { "SKILL.md" } pre { class: "sk-code ski-instructions", "{item.instructions}" } }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, enabled: bool, project: Option<&str>, path: &str) -> SkillListingEntry {
        SkillListingEntry {
            target: SkillTarget {
                name: name.into(),
                scope: if project.is_some() {
                    SkillScope::Project
                } else {
                    SkillScope::Personal
                },
                project_directory_id: project.map(str::to_owned),
            },
            project_id: None,
            path: path.into(),
            precedence: u8::from(project.is_none()),
            description: format!("{name} help"),
            enabled,
            updatable: true,
            personal_copy: None,
        }
    }

    fn sample() -> Listing {
        let mut listing = Listing::default();
        listing.add(vec![entry("pdf", true, None, "/home/u/skills/pdf")]);
        listing.add(vec![
            entry("deploy", false, Some("p1"), "/p/.agents/skills/deploy"),
            entry("pdf", true, Some("p1"), "/p/.agents/skills/pdf"),
        ]);
        listing
    }

    fn render(item: Option<String>) -> String {
        render_on(item, false)
    }

    fn render_on(item: Option<String>, compact: bool) -> String {
        fn scene((item, compact): (Option<String>, bool)) -> Element {
            let owner = dioxus::core::current_scope_id();
            use_context_provider(|| session::Connection {
                endpoint: Err(ClientError::Offline),
                owner,
                run_observer: Default::default(),
            });
            let app = use_signal(|| {
                let mut state = AppState::default();
                state.projects.registered = vec![kanto_contracts::projects::ProjectDirectory {
                    id: "p1".into(),
                    label: "Kanto".into(),
                    path: "/p".into(),
                    record_id: None,
                }];
                state
            });
            let listing = use_signal(|| Some(Ok(sample())));
            let refresh = use_signal(|| 0u64);
            rsx! { SkillsView { app, listing, refresh, item, compact, on_open: move |_| {}, on_close: move |_| {} } }
        }
        let mut dom = VirtualDom::new_with_props(scene, (item, compact));
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn listing_keeps_each_place_once_and_reads_switches_and_overrides() {
        let listing = sample();
        assert_eq!(listing.folders.len(), 3);
        assert!(!listing.enabled("deploy") && listing.enabled("pdf"));
        let project_pdf = listing
            .folders
            .iter()
            .find(|f| f.name == "pdf" && f.project.is_some())
            .unwrap();
        assert!(listing.overrides_personal(project_pdf));
        let projects = vec![
            ("p1".to_owned(), "Kanto".to_owned()),
            ("p2".to_owned(), "Site".to_owned()),
        ];
        // Both places already hold pdf: nothing to copy to except the other project.
        let personal_pdf = listing
            .folders
            .iter()
            .find(|f| f.name == "pdf" && f.project.is_none())
            .unwrap();
        let to: Vec<_> = listing
            .targets(personal_pdf, &projects)
            .into_iter()
            .map(|o| o.value)
            .collect();
        assert_eq!(to, vec!["p2".to_owned()]);
        assert!(listing.targets(project_pdf, &projects).is_empty());
        let deploy = listing.folders.iter().find(|f| f.name == "deploy").unwrap();
        assert_eq!(listing.targets(deploy, &projects)[0].label, "Yours");
    }

    #[test]
    fn sources_are_git_urls_or_full_paths() {
        assert_eq!(
            source_kind("https://github.com/anthropics/skills.git"),
            Some(Source::Git)
        );
        assert_eq!(source_kind("git@github.com:o/s.git"), Some(Source::Git));
        assert_eq!(source_kind("/home/me/skills/x"), Some(Source::Folder));
        assert_eq!(source_kind("C:\\skills\\x"), None);
        assert_eq!(source_kind("skills/x"), None);
        assert_eq!(format_bytes(900), "900 B");
        assert_eq!(format_bytes(9412), "9.2 KB");
        assert_eq!(format_bytes(168402), "164 KB");
    }

    #[test]
    fn skills_page_groups_personal_then_projects_with_switches() {
        let html = render(None);
        for text in [
            "Yours",
            "Kanto",
            "Show skills for",
            "Add skill",
            "pdf",
            "deploy",
            "Replaces your personal skill",
            "Turn deploy on or off",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        // The filter chips name the projects first; the groups put yours first.
        assert!(
            html.find("aria-label=\"Yours\"").unwrap() < html.find("aria-label=\"Kanto\"").unwrap(),
            "{html}"
        );
        assert!(!html.contains("<select"), "{html}");
        assert!(!html.contains("Loading"), "{html}");
    }

    #[test]
    fn a_skill_opens_as_its_own_page_listing_each_copy() {
        let html = render(Some("pdf".into()));
        for text in [
            "Copies",
            "/home/u/skills/pdf",
            "/p/.agents/skills/pdf",
            "Update",
            "More for the Kanto copy",
            "Turn pdf on or off",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        // The list is not drawn under the skill's page.
        assert!(!html.contains("Show skills for"), "{html}");
        assert!(render(Some("gone".into())).contains("This skill is no longer installed."));
    }

    #[test]
    fn phone_skills_put_the_override_in_the_line_and_open_as_a_phone_page() {
        let html = render_on(None, true);
        assert!(
            html.contains("Replaces your personal skill · pdf help"),
            "{html}"
        );
        assert!(!html.contains("class=\"sk-note\""), "{html}");
        assert!(html.contains("Add skill"), "{html}");
        let html = render_on(Some("pdf".into()), true);
        for text in [
            "aria-label=\"Back\"",
            "Yours and 1 more",
            "Copies",
            "/p/.agents/skills/pdf",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
    }

    #[test]
    fn skill_detail_route_opens_the_skills_page_with_the_item() {
        match "/settings/skills/pdf".parse::<crate::routes::AppRoute>() {
            Ok(crate::routes::AppRoute::SettingsDetail { section, item }) => {
                assert_eq!((section.as_str(), item.as_str()), ("skills", "pdf"));
            }
            _ => panic!("skill detail did not parse"),
        }
        let mut nav = crate::features::settings::Navigation::new("skills", true);
        nav.route("skills", true, false, Some("pdf".into()));
        assert_eq!(
            nav.page,
            crate::features::settings::catalog::DesktopPage::Skills
        );
        assert_eq!(nav.item.as_deref(), Some("pdf"));
    }
}
