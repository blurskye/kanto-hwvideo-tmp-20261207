//! Settings › Projects: this machine's projects. Each opens as its own page
//! (`Projects / kanto` on the wide layout, over the list on the phone) with its
//! folder, the bots that may use it, its secrets and the other pages that hold
//! something for it.
use super::bots::grants::GrantRow;
use super::kit::{
    use_detail, DetailPage, MenuButton, MenuItem, PhoneDetailPage, SkAddRow, SkCard, SkField,
    SkIcon, SkPage, SkRow, SkSection, SkSeg,
};
use crate::components::shared::avatar::BadgedIcon;
use crate::features::secrets::{secret_icon, secret_line, SecretsSettingsPanel};
use crate::features::{notice, run_view, session::Endpoint};
use crate::models::AppState;
use crate::primitives::controls::{Button, Input};
use dioxus::prelude::*;
use kanto_client::{
    connection::ClientError, conversations::ConversationConnection, projects::ProjectConnection,
    secrets::SecretsConnection,
};
use kanto_contracts::bots::Bot;
#[cfg(test)]
use kanto_contracts::bots::BotProjects;
use kanto_contracts::conversations::sessions::StoredProject;
use kanto_contracts::projects::{
    ProjectDirectory, ProjectToolCounts, RelocateProject, RenameProject, SavedProjectIdentity,
};
use kanto_contracts::secrets::{
    SecretOwner, SecretRef, SecretState, SecretView, SetProjectSecretGrant,
};

/// The Add secret menu's "New secret…": one of the project's own.
const NEW_SECRET: &str = "\0new";

/// Pages a project's page links to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum ProjectLink {
    Hooks,
    Skills,
    Schedules,
    /// A bot's own page, by its id.
    Bot,
}

#[component]
pub(crate) fn ProjectsPanel(
    app: Signal<AppState>,
    active: bool,
    compact: bool,
    /// The phone's open project, from its route.
    #[props(default)]
    phone_item: Option<String>,
) -> Element {
    let detail = use_detail();
    let connection = try_consume_context::<crate::features::session::Connection>();
    let _ = crate::features::bots::use_bots(app, connection, active);
    let navigator = use_navigator();
    let item = if compact { phone_item } else { detail.item() };
    rsx! {
        ProjectsView { app, item: item.filter(|_| active), compact,
            on_open: move |id: String| if compact { super::open_phone_item(navigator, "projects", id) } else { detail.open(id) },
            on_close: move |_| super::close_phone_item(navigator, "projects"),
            on_link: move |(link, id): (ProjectLink, String)| open_link(app, navigator, link, id),
            // The same folder picker as the sidebar's New project, over the chat.
            on_add: move |_| {
                navigator.push(crate::routes::AppRoute::Chat {});
                crate::features::projects::open_create(app);
            } }
    }
}

fn open_link(
    mut app: Signal<AppState>,
    navigator: dioxus::router::Navigator,
    link: ProjectLink,
    id: String,
) {
    use crate::routes::AppRoute;
    let destination = match link {
        ProjectLink::Schedules => {
            app.with_mut(crate::features::workspace::tabs::show_scheduled);
            navigator.push(AppRoute::Chat {});
            return;
        }
        ProjectLink::Bot => AppRoute::SettingsDetail {
            section: "bots".into(),
            item: id,
        },
        ProjectLink::Skills => AppRoute::ProjectSkills { project: id },
        ProjectLink::Hooks => AppRoute::SettingsSection {
            section: "hooks".into(),
        },
    };
    navigator.push(destination);
}

/// The list and, when one is open, the project's page over it.
#[component]
pub(super) fn ProjectsView(
    app: Signal<AppState>,
    item: Option<String>,
    #[props(default)] compact: bool,
    on_open: EventHandler<String>,
    #[props(default)] on_close: EventHandler<()>,
    on_link: EventHandler<(ProjectLink, String)>,
    #[props(default)] on_add: EventHandler<()>,
) -> Element {
    let state = app.read();
    let projects = state
        .projects
        .registered
        .iter()
        .cloned()
        .map(|project| {
            let record = project.record_id.and_then(|id| {
                state
                    .projects
                    .items
                    .iter()
                    .find(|item| item.id == id as usize)
            });
            let title = record
                .map(|record| record.title.clone())
                .unwrap_or_else(|| project.label.clone());
            let maker = record
                .and_then(|record| record.made_by.as_deref())
                .and_then(|id| maker_of(&state.bots.items, id));
            (project, title, maker)
        })
        .collect::<Vec<_>>();
    let open = item.and_then(|id| {
        projects
            .iter()
            .find(|(project, ..)| project.id == id)
            .cloned()
    });
    let bots = open
        .as_ref()
        .map(|(project, _, maker)| {
            with_access(
                &state.bots.items,
                &project.id,
                maker.as_ref().map(|(id, _)| id.as_str()),
            )
        })
        .unwrap_or_default();
    drop(state);
    rsx! {
        style { dangerous_inner_html: super::MACHINE_DATA_STYLE }
        SkPage { label: "Projects",
            SkSection { title: "Projects",
                div { class: "sk-card",
                    for (project, title, _) in projects {
                        SkRow { key: "{project.id}", title, meta: project.path.clone(), icon: "folder",
                            onclick: { let id = project.id.clone(); move |_| on_open.call(id.clone()) } }
                    }
                    if app.read().projects.registered.is_empty() { div { class: "sk-empty", "No projects" } }
                    SkAddRow { label: "Add project", on_click: move |_| on_add.call(()) }
                }
            }
        }
        if let Some((project, title, maker)) = open {
            ProjectPage { key: "{project.id}-{project.record_id:?}", app, project, title, maker, bots, compact, on_close, on_link }
        }
    }
}

/// The bot that made a project, as its id and name; none once that bot is gone.
fn maker_of(bots: &[Bot], id: &str) -> Option<(String, String)> {
    bots.iter()
        .find(|bot| bot.id == id)
        .map(|bot| (bot.id.clone(), bot.name.clone()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum BotAccess {
    Made,
    Given,
    AnyProject,
}

fn with_access(bots: &[Bot], project: &str, maker: Option<&str>) -> Vec<(Bot, BotAccess)> {
    let mut rows: Vec<_> = bots
        .iter()
        .filter_map(|bot| {
            let access = if maker == Some(bot.id.as_str()) {
                BotAccess::Made
            } else if bot
                .projects
                .rows
                .iter()
                .any(|row| row.project_id == project)
            {
                BotAccess::Given
            } else if bot.projects.any_project {
                BotAccess::AnyProject
            } else {
                return None;
            };
            Some((bot.clone(), access))
        })
        .collect();
    rows.sort_by_key(|(_, access)| *access);
    rows
}

#[component]
fn ProjectPage(
    app: Signal<AppState>,
    project: ProjectDirectory,
    title: String,
    /// The bot that made it: its id and name.
    maker: Option<(String, String)>,
    bots: Vec<(Bot, BotAccess)>,
    compact: bool,
    on_close: EventHandler<()>,
    on_link: EventHandler<(ProjectLink, String)>,
) -> Element {
    let owner = use_hook(move || run_view::capture(app));
    let identity = project.record_id.map(|project_id| SavedProjectIdentity {
        project_id,
        directory_id: project.id.clone(),
    });
    let mut name = use_signal(|| title.clone());
    let mut saved_name = use_signal(|| title.clone());
    let mut pending = use_signal(|| false);
    let mut reread_name = use_signal(|| false);
    let mut path = use_signal(|| project.path.clone());
    let mut saved_path = use_signal(|| project.path.clone());
    let mut moving = use_signal(|| false);
    let mut path_error = use_signal(|| None::<&'static str>);
    let mut counts = use_signal(|| None::<ProjectToolCounts>);
    let mut secrets = use_signal(|| None::<Result<ProjectSecrets, ()>>);
    let mut secrets_read = use_signal(|| 0u32);
    let mut secret_busy = use_signal(|| false);
    let new_secret = use_signal(|| 0u32);
    let reader = owner.clone();
    let copy_id = identity.clone();
    use_effect(move || {
        let owner = reader.clone();
        let Some(identity) = copy_id.clone() else {
            return;
        };
        spawn(async move {
            let result = async {
                project_endpoint(&owner, &identity)
                    .await?
                    .project_tool_counts(identity.clone())
                    .await
            }
            .await;
            if let (Ok(result), true) = (result, project_current(&owner, &identity)) {
                counts.set(Some(result));
            }
        });
    });
    // Its own secrets and the ones of yours given to it; read again after each change.
    let secrets_owner = owner.clone();
    let secrets_dir = project.id.clone();
    use_effect(move || {
        let _ = secrets_read();
        let owner = secrets_owner.clone();
        let directory = secrets_dir.clone();
        spawn(async move {
            let result = read_secrets(&owner, directory).await;
            if owner.owner_endpoint().is_ok() {
                secrets.set(Some(result.map_err(|_| ())));
            }
        });
    });
    let grant_owner = owner.clone();
    let grant_id = identity.clone();
    let grant = EventHandler::new(move |(reference, granted): (SecretRef, bool)| {
        let Some(identity) = grant_id.clone() else {
            return;
        };
        if *secret_busy.peek() {
            return;
        }
        let owner = grant_owner.clone();
        secret_busy.set(true);
        spawn(async move {
            let request = SetProjectSecretGrant {
                reference,
                project: identity.clone(),
                granted,
            };
            let result = async {
                project_endpoint(&owner, &identity)
                    .await?
                    .set_project_secret_grant(request)
                    .await
            }
            .await;
            if !project_current(&owner, &identity) {
                return;
            }
            if result.is_err() {
                notice::show(
                    app,
                    if granted {
                        "Couldn't add the secret."
                    } else {
                        "Couldn't remove the secret."
                    },
                );
            }
            secret_busy.set(false);
            secrets_read += 1;
        });
    });
    let move_owner = owner.clone();
    let move_id = identity.clone();
    let mut move_folder = move || {
        let Some(project) = move_id.clone() else {
            return;
        };
        let target = path.peek().trim().to_owned();
        let expected_path = saved_path.peek().clone();
        if *moving.peek() || target.is_empty() || target == expected_path {
            return;
        }
        let request = RelocateProject {
            project: project.clone(),
            expected_path,
            path: target.clone(),
        };
        let owner = move_owner.clone();
        moving.set(true);
        path_error.set(None);
        spawn(async move {
            let result = async {
                project_endpoint(&owner, &project)
                    .await?
                    .relocate_project(request)
                    .await
            }
            .await;
            if !project_current(&owner, &project) {
                return;
            }
            match result {
                Ok(selection) => {
                    if let Some(directory) = selection.directory {
                        path.set(directory.path.clone());
                        saved_path.set(directory.path.clone());
                        publish_directory(app, directory);
                    }
                    if let Some(record) = selection.record {
                        publish_title(app, record);
                    }
                }
                Err(ClientError::Conflict) => notice::show(app, "The folder changed elsewhere."),
                Err(e) if e.definitely_rejected() => {
                    path_error.set(Some("Couldn't use that folder."))
                }
                Err(_) => {
                    // The move may have landed: read the saved folder back.
                    let latest = async {
                        project_endpoint(&owner, &project)
                            .await?
                            .list_projects()
                            .await
                    }
                    .await;
                    if !project_current(&owner, &project) {
                        return;
                    }
                    let record = latest.ok().and_then(|rows| {
                        rows.into_iter()
                            .find(|record| record.id == project.project_id)
                    });
                    match record.as_ref().and_then(|record| record.location.clone()) {
                        Some(location) => {
                            if location != target {
                                notice::show(app, "Couldn't move the folder.");
                            }
                            saved_path.set(location.clone());
                            publish_location(app, &project.directory_id, location);
                        }
                        None => notice::show(app, "Couldn't check the saved folder."),
                    }
                    if let Some(record) = record {
                        publish_title(app, record);
                    }
                }
            }
            moving.set(false);
        });
    };
    let can_edit = identity
        .as_ref()
        .is_some_and(|id| project_current(&owner, id));
    let dirty = name().trim() != saved_name();
    let path_dirty = path().trim() != saved_path();
    let save_id = identity.clone();
    let save = move |_| {
        let Some(project) = save_id.clone() else {
            return;
        };
        let title = name.peek().trim().to_owned();
        let expected_title = saved_name.peek().clone();
        let reload_only = *reread_name.peek();
        move_folder();
        if *pending.peek() || (!reload_only && (title.is_empty() || title == expected_title)) {
            return;
        }
        let request = RenameProject {
            project: project.clone(),
            title: title.clone(),
            expected_title,
        };
        let owner = owner.clone();
        pending.set(true);
        spawn(async move {
            let result: Result<_, ClientError> = async {
                if reload_only {
                    return Ok(None);
                }
                project_endpoint(&owner, &project)
                    .await?
                    .rename_project(request)
                    .await?
                    .record
                    .map(Some)
                    .ok_or(ClientError::InvalidResponse)
            }
            .await;
            if !project_current(&owner, &project) {
                return;
            }
            match result {
                Ok(Some(record)) => {
                    name.set(record.title.clone());
                    saved_name.set(record.title.clone());
                    publish_title(app, record);
                }
                Err(e) if e.definitely_rejected() => notice::show(app, "Couldn't save the name."),
                result => {
                    let latest = async {
                        project_endpoint(&owner, &project)
                            .await?
                            .list_projects()
                            .await
                    }
                    .await;
                    if !project_current(&owner, &project) {
                        return;
                    }
                    match latest.ok().and_then(|rows| {
                        rows.into_iter()
                            .find(|record| record.id == project.project_id)
                    }) {
                        Some(record) => {
                            let confirmed = record.title == title;
                            saved_name.set(record.title.clone());
                            publish_title(app, record);
                            reread_name.set(false);
                            if !confirmed {
                                if let Err(e) = result {
                                    notice::show(
                                        app,
                                        if e == ClientError::Conflict {
                                            "The name changed elsewhere."
                                        } else {
                                            "Couldn't confirm the new name."
                                        },
                                    );
                                }
                            }
                        }
                        None => {
                            reread_name.set(true);
                            notice::show(app, "Couldn't check the saved name.");
                        }
                    }
                }
            }
            pending.set(false);
        });
    };
    let id = project.id.clone();
    let link = move |link: ProjectLink| {
        let id = id.clone();
        EventHandler::new(move |_| on_link.call((link, id.clone())))
    };
    let busy = pending() || moving();
    let name_ok = !dirty || !name().trim().is_empty();
    let path_ok = !path_dirty || !path().trim().is_empty();
    let footer = can_edit.then(|| rsx! {
                span { class: "grow" }
                Button { r#type: "button", class: "sk-btn", disabled: busy, onclick: move |_| {
                    name.set(saved_name.peek().clone());
                    path.set(saved_path.peek().clone());
                    path_error.set(None);
                }, "Cancel" }
                Button { r#type: "button", class: "sk-btn primary", disabled: busy || (!reread_name() && (!(dirty || path_dirty) || !name_ok || !path_ok)), onclick: save,
                    if reread_name() { "Reload name" } else if busy { "Saving…" } else { "Save" } }
    });
    // Its own secrets come first (the panel draws them), then yours given to it.
    let loaded = secrets().and_then(Result::ok);
    let secrets_failed = matches!(secrets(), Some(Err(())));
    let given = loaded
        .as_ref()
        .map(|list| list.given.clone())
        .unwrap_or_default();
    let addable_secrets: Vec<MenuItem> = loaded
        .as_ref()
        .map(addable)
        .unwrap_or_default()
        .into_iter()
        .map(|secret| {
            MenuItem::new(secret.reference.id.clone(), secret.definition.name.clone())
                .icon(secret_icon(&secret.definition))
        })
        .chain(std::iter::once(
            MenuItem::new(NEW_SECRET, "New secret…").icon("key"),
        ))
        .collect();
    let yours = loaded
        .as_ref()
        .map(|list| list.yours.clone())
        .unwrap_or_default();
    let remove_label = format!("Remove from {title}");
    let lead = rsx! {
        span { class: "sk-hero-icon",
            if let Some((bot, _)) = maker.clone() { BadgedIcon { icon: "folder", size: 20, bot } }
            else { SkIcon { name: "folder", size: 20 } }
        }
    };
    let subtitle = maker.as_ref().map_or_else(
        || "Project".to_owned(),
        |(_, name)| format!("Made by {name}"),
    );
    let count = counts();
    let body = rsx! {
            SkSection { title: "Project",
                SkCard {
                    SkRow { title: "Name", end: rsx! {
                        if can_edit {
                            Input { class: "sk-input", aria_label: "Name", value: name(), disabled: pending(), maxlength: "256",
                                oninput: move |event: FormEvent| {
                                    if !*pending.peek() {
                                        name.set(event.value());
                                    }
                                } }
                        } else { span { class: "sk-value", "{title}" } }
                    } }
                }
            }
            SkSection { title: "Folder",
                div { class: "sk-form",
                    SkField { label: "Path", error: path_error().map(str::to_owned),
                        Input { class: "sk-input mono", aria_label: "Path", title: path(), value: path(), disabled: !can_edit || moving(), spellcheck: "false",
                            oninput: move |event: FormEvent| {
                                if !*moving.peek() {
                                    path.set(event.value());
                                    path_error.set(None);
                                }
                            } }
                    }
                }
            }
            SkSection { title: "Bots",
                div { class: "sk-card",
                    for (bot, access) in bots.iter().cloned() {
                        SkRow { key: "{bot.id}", title: bot.name.clone(), icon: "bot",
                            meta: match access {
                                BotAccess::Made => "Made this project".to_owned(),
                                BotAccess::Given => bot.tag.clone().unwrap_or_default(),
                                BotAccess::AnyProject => "Through Any project".to_owned(),
                            },
                            onclick: { let bot = bot.id.clone(); move |_| on_link.call((ProjectLink::Bot, bot.clone())) } }
                    }
                    if bots.is_empty() { div { class: "sk-empty", "No bots" } }
                }
            }
            SkSection { title: "Secrets",
                div { class: "sk-card",
                    SecretsSettingsPanel { key: "{project.id}", app, compact, project: project.id.clone(), create: new_secret, show_empty: given.is_empty() }
                    for secret in given.iter().cloned() {
                        GrantRow { key: "{secret.reference.id}", title: secret.definition.name.clone(), icon: secret_icon(&secret.definition),
                            sub: format!("{} · Yours", secret_line(&secret.definition)), compact, disabled: secret_busy() || !can_edit,
                            remove_label: remove_label.clone(),
                            on_remove: { let reference = secret.reference.clone(); move |_| grant.call((reference.clone(), false)) } }
                    }
                    if secrets_failed { p { role: "status", class: "sk-note", "Couldn't load the secrets given to it." } }
                    if can_edit {
                        MenuButton { label: "Add secret", row: true, items: addable_secrets.clone(), disabled: secret_busy(),
                            on_pick: { let mut new_secret = new_secret; move |id: String| if id == NEW_SECRET { new_secret += 1 } else if let Some(secret) = yours.iter().find(|secret| secret.reference.id == id) {
                                grant.call((secret.reference.clone(), true))
                            } } }
                    }
                }
            }
            SkSection { title: "Also for this project",
                SkCard {
                    SkRow { title: "Hooks", meta: count.as_ref().map(|c| count_line(c.hooks, "hook", false)).unwrap_or_default(), icon: "bolt", onclick: link(ProjectLink::Hooks) }
                    SkRow { title: "Skills", meta: count.as_ref().map(|c| count_line(u64::from(c.skills), "skill", c.skills_truncated)).unwrap_or_default(), icon: "book", onclick: link(ProjectLink::Skills) }
                    SkRow { title: "Schedules", icon: "calendar", onclick: link(ProjectLink::Schedules) }
                }
            }
    };
    if compact {
        return rsx! { PhoneDetailPage { title: title.clone(), lead, subtitle, on_back: on_close, footer, {body} } };
    }
    rsx! {
        DetailPage { title: title.clone(), lead, subtitle, footer, {body} }
    }
}

async fn machine_endpoint(owner: &run_view::Source) -> Result<&Endpoint, ClientError> {
    owner.owner_endpoint()?;
    owner.revalidate_retained().await?;
    owner.owner_endpoint()
}

fn project_current(owner: &run_view::Source, identity: &SavedProjectIdentity) -> bool {
    owner.owner_endpoint().is_ok()
        && owner.app.try_peek().is_ok_and(|state| {
            state.projects.registered.iter().any(|project| {
                project.id == identity.directory_id
                    && project.record_id == Some(identity.project_id)
            })
        })
}

async fn project_endpoint<'a>(
    owner: &'a run_view::Source,
    identity: &SavedProjectIdentity,
) -> Result<&'a Endpoint, ClientError> {
    let endpoint = machine_endpoint(owner).await?;
    if !project_current(owner, identity) {
        return Err(ClientError::StaleContext);
    }
    Ok(endpoint)
}

/// A project's own secrets' names and the secrets of yours: given to it, and all.
#[derive(Clone, PartialEq, Debug, Default)]
struct ProjectSecrets {
    given: Vec<SecretView>,
    own: Vec<String>,
    yours: Vec<SecretView>,
}

/// Yours it could be given: in use, not given yet, and not shadowed by one of
/// its own with the same name (its own wins).
fn addable(list: &ProjectSecrets) -> Vec<SecretView> {
    list.yours
        .iter()
        .filter(|secret| secret.state == SecretState::Configured)
        .filter(|secret| {
            !list
                .given
                .iter()
                .any(|given| given.reference.id == secret.reference.id)
        })
        .filter(|secret| !list.own.contains(&secret.definition.name))
        .cloned()
        .collect()
}

/// Sorts one project's list into its own and yours given to it, next to all of yours.
fn sort_secrets(
    directory: &str,
    project: Vec<SecretView>,
    yours: Vec<SecretView>,
) -> ProjectSecrets {
    let live = |secret: &SecretView| secret.state != SecretState::Revoked;
    let (own, given): (Vec<_>, Vec<_>) = project
        .into_iter()
        .filter(live)
        .partition(|secret| secret.definition.owner.project_id() == Some(directory));
    ProjectSecrets {
        given: given
            .into_iter()
            .filter(|secret| secret.definition.owner == SecretOwner::You)
            .collect(),
        own: own
            .into_iter()
            .map(|secret| secret.definition.name)
            .collect(),
        yours: yours
            .into_iter()
            .filter(live)
            .filter(|secret| secret.definition.owner == SecretOwner::You)
            .collect(),
    }
}

async fn read_secrets(
    owner: &run_view::Source,
    directory: String,
) -> Result<ProjectSecrets, ClientError> {
    const MAX_PAGES: usize = 20;
    let endpoint = machine_endpoint(owner).await?;
    let mut lists = [Vec::new(), Vec::new()];
    for (list, scope) in lists.iter_mut().zip([Some(directory.clone()), None]) {
        let mut after = None;
        for _ in 0..MAX_PAGES {
            let page = endpoint.list_secrets(scope.clone(), after).await?;
            list.extend(page.items);
            after = page.next_after;
            if after.is_none() {
                break;
            }
        }
    }
    let [project, yours] = lists;
    Ok(sort_secrets(&directory, project, yours))
}

/// "3 hooks"; nothing for none; "20+ skills" when the count stopped early.
fn count_line(count: u64, one: &str, more: bool) -> String {
    let plus = if more { "+" } else { "" };
    match count {
        0 if !more => String::new(),
        1 if !more => format!("1 {one}"),
        n => format!("{n}{plus} {one}s"),
    }
}

/// A moved folder: its row in the machine's project list.
fn publish_directory(mut app: Signal<AppState>, directory: ProjectDirectory) {
    let mut state = app.write();
    if let Some(row) = state
        .projects
        .registered
        .iter_mut()
        .find(|row| row.id == directory.id)
    {
        *row = directory;
    }
}

/// The saved folder read back after an unknown outcome.
fn publish_location(mut app: Signal<AppState>, directory: &str, location: String) {
    let mut state = app.write();
    if let Some(row) = state
        .projects
        .registered
        .iter_mut()
        .find(|row| row.id == directory)
    {
        row.path = location;
    }
}

fn publish_title(mut app: Signal<AppState>, record: StoredProject) {
    let Some(record) = crate::features::projects::state::sidebar_project_from_store(record) else {
        return;
    };
    let mut state = app.write();
    if let Some(item) = state
        .projects
        .items
        .iter_mut()
        .find(|item| item.id == record.id)
    {
        item.title = record.title;
        item.location = record.location;
    } else {
        state.projects.items.push(record);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::bots::ProjectGrant;

    fn project(id: &str, label: &str, path: &str) -> ProjectDirectory {
        ProjectDirectory {
            id: id.into(),
            label: label.into(),
            path: path.into(),
            record_id: None,
        }
    }

    fn bot(id: &str, name: &str, projects: BotProjects) -> Bot {
        Bot {
            id: id.into(),
            name: name.into(),
            icon: String::new(),
            avatar_seed: String::new(),
            instructions: String::new(),
            agent_id: String::new(),
            model_selection: None,
            provider: String::new(),
            model: String::new(),
            thinking_variant: String::new(),
            engine: Default::default(),
            ask_first: Default::default(),
            tag: None,
            browser: false,
            secrets: Vec::new(),

            projects,
            memory: kanto_contracts::memory::MemoryLayers::bot_default(),
            revision: 0,
            created_at: 0,
        }
    }

    fn render(item: Option<String>) -> String {
        fn scene(item: Option<String>) -> Element {
            let app = use_signal(|| {
                let mut s = AppState::default();
                let mut kanto = project("p-kanto", "kanto", "/home/me/dev/kanto");
                kanto.record_id = Some(1);
                s.projects.registered =
                    vec![kanto, project("p-site", "website", "/home/me/dev/site")];
                // A bot made it.
                s.projects.items = vec![crate::features::projects::state::SidebarItem {
                    id: 1,
                    directory_id: Some("p-kanto".into()),
                    title: "kanto".into(),
                    location: Some("/home/me/dev/kanto".into()),
                    made_by: Some("b-maker".into()),
                }];
                s.bots.items = vec![
                    bot("b-maker", "Reviewer", BotProjects::chosen(vec![])),
                    Bot {
                        tag: Some("Checks projects".into()),
                        ..bot(
                            "b-given",
                            "Inspector",
                            BotProjects::chosen(vec![ProjectGrant::new("p-kanto".into())]),
                        )
                    },
                    bot(
                        "b-all",
                        "Janitor",
                        BotProjects {
                            any_project: true,
                            ..Default::default()
                        },
                    ),
                    bot("b-none", "Elsewhere", BotProjects::chosen(vec![])),
                ];
                s
            });
            rsx! { ProjectsView { app, item, on_open: |_| {}, on_link: |_| {} } }
        }
        let mut dom = VirtualDom::new_with_props(scene, item);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn projects_list_rows_show_name_and_folder() {
        let html = render(None);
        for text in [
            "kanto",
            "/home/me/dev/kanto",
            "website",
            "/home/me/dev/site",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        assert!(!html.contains("<h2>Bots</h2>"), "{html}");
        assert!(!html.contains("<select"), "{html}");
    }

    #[test]
    fn projects_detail_shows_folder_bots_with_access_and_links() {
        let html = render(Some("p-kanto".into()));
        for text in [
            "<h2>Bots</h2>",
            "Made by Reviewer",
            "Folder",
            "Path",
            "/home/me/dev/kanto",
            "Secrets",
            "Also for this project",
            "Hooks",
            "Skills",
            "Schedules",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        let (_, rows) = html.split_once("<h2>Bots</h2>").unwrap();
        let mut rest = rows;
        for text in [
            "Reviewer",
            "Made this project",
            "Inspector",
            "Checks projects",
            "Janitor",
            "Through Any project",
        ] {
            rest = rest
                .split_once(text)
                .unwrap_or_else(|| panic!("missing or out of order: {text}"))
                .1;
        }
        assert!(!html.contains(">Live<"), "{html}");
        assert!(!html.contains("Elsewhere"), "{html}");
        assert!(!html.contains("Other settings"), "{html}");
        // One no bot made is just a project.
        let site = render(Some("p-site".into()));
        assert!(!site.contains("Made by"), "{site}");
        // An unknown id shows the list only.
        assert!(!render(Some("gone".into())).contains("<h2>Bots</h2>"));
    }

    fn secret(id: &str, name: &str, project: Option<&str>, state: SecretState) -> SecretView {
        use kanto_contracts::secrets::{SecretDefinition, SecretMetadata};
        SecretView {
            reference: SecretRef {
                id: id.into(),
                revision: 1,
            },
            definition: SecretDefinition {
                name: name.into(),
                metadata: Some(SecretMetadata::Token),
                owner: project.map_or(SecretOwner::You, |id| SecretOwner::Project {
                    id: id.into(),
                }),
                consumers: vec![],
                expires_at: None,
            },
            state,
            updated_at: 0,
        }
    }

    #[test]
    fn a_project_lists_yours_given_to_it_and_offers_the_rest_unless_its_own_has_the_name() {
        let ok = SecretState::Configured;
        let project = vec![
            secret("own", "DEPLOY_KEY", Some("p-kanto"), ok),
            secret("gh", "GITHUB_TOKEN", None, ok),
            secret("gone", "OLD", Some("p-kanto"), SecretState::Revoked),
        ];
        let yours = vec![
            secret("gh", "GITHUB_TOKEN", None, ok),
            secret("npm", "NPM_TOKEN", None, ok),
            secret("shadow", "DEPLOY_KEY", None, ok),
            secret("late", "EXPIRED", None, SecretState::Expired),
        ];
        let list = sort_secrets("p-kanto", project, yours);
        assert_eq!(list.own, vec!["DEPLOY_KEY".to_owned()]);
        let given: Vec<_> = list.given.iter().map(|s| s.reference.id.as_str()).collect();
        assert_eq!(given, ["gh"]);
        let offered: Vec<_> = addable(&list).into_iter().map(|s| s.reference.id).collect();
        assert_eq!(offered, ["npm"]);
    }

    #[test]
    fn counts_read_like_the_mock() {
        assert_eq!(count_line(0, "hook", false), "");
        assert_eq!(count_line(1, "hook", false), "1 hook");
        assert_eq!(count_line(3, "skill", false), "3 skills");
        assert_eq!(count_line(20, "skill", true), "20+ skills");
    }

    #[test]
    fn projects_detail_route_parses_as_a_project_page() {
        use super::super::catalog::DesktopPage;
        let mut nav = super::super::Navigation::new("", false);
        nav.route("projects", true, false, Some("p-kanto".into()));
        assert_eq!(nav.page, DesktopPage::Projects);
        assert_eq!(nav.item.as_deref(), Some("p-kanto"));
        match "/settings/projects/p-kanto".parse::<crate::routes::AppRoute>() {
            Ok(crate::routes::AppRoute::SettingsDetail { section, item }) => {
                assert_eq!((section.as_str(), item.as_str()), ("projects", "p-kanto"))
            }
            _ => panic!("/settings/projects/p-kanto did not parse as a project page"),
        }
    }
}
