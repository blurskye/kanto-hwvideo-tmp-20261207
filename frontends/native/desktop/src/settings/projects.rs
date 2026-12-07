//! Settings › Projects: this machine's projects. Each opens its own page with its name, its
//! folder, its chats, the bots that can work in it, its secrets and what else belongs to it.

use super::catalog::Page;
use super::context_memory::known::{memories, Known};
use super::detail::{self, Trail, TrailEvent};
use super::layout::{
    self, add_row, alert, card, compact_section, empty, input_box, link_row, row, row_icon,
    row_text, run,
};
use super::modal;
use super::pick::{PickDialog, PickEvent, PickItem, PickSection};
use super::prompt_stack::menu_action;
use super::secrets::{field, secret_line, Kind, NewSecretDialog, NewSecretEvent, Owner};
use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::net::run_owned;
use crate::session::Session;
use crate::theme::{px, Theme, TEXT_BASE};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, Entity, EventEmitter, Focusable,
    KeyDownEvent, Render, SharedString, Stateful, Subscription, Task, Window,
};
use kanto_client::bots::BotConnection;
use kanto_client::conversations::ConversationConnection;
use kanto_client::native::NativeConnection;
use kanto_client::projects::ProjectConnection;
use kanto_client::secrets::{SecretSpacesConnection, SecretsConnection};
use kanto_contracts::bots::{Bot, BotProjects, NewBot, ProjectGrant, UpdateBot};
use kanto_contracts::conversations::sessions::{StoredChatSummary, StoredProject};
use kanto_contracts::projects::{
    ForgetProject, ProjectDirectory, ProjectSelection, ProjectToolCounts, RelocateProject,
    RenameProject, SavedProjectIdentity,
};
use kanto_contracts::secrets::{
    ChangeSecretRequest, ProjectSecretSpaces, SecretOwner, SecretRef, SecretSpace, SecretState,
    SecretView, SetProjectSecretGrant,
};
use kanto_frontend_shared::presentation::relative_time::{parse_timestamp, relative_time};
use std::collections::HashMap;
use std::time::Duration;

const SAVED_FOR: Duration = Duration::from_millis(1600);
/// A project page lists this many chats before "Show all N".
const CHATS: usize = 6;

/// What the Projects page asks Settings, or the app, to do.
pub(super) enum ProjectsEvent {
    /// Add project: the sidebar's Add project palette.
    NewProject,
    OpenChat(i64),
    OpenBot(String),
    Show(Page),
    Schedules,
    /// A project was renamed or removed, so the sidebar reads its list again.
    Changed,
}

/// A project the sidebar lists, with the folder it was registered from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Project {
    record: StoredProject,
    directory: Option<ProjectDirectory>,
}

impl Project {
    fn path(&self) -> String {
        match &self.directory {
            Some(directory) => directory.path.clone(),
            None => self.record.location.clone().unwrap_or_default(),
        }
    }

    /// Renaming and removing need the folder it was registered from.
    fn identity(&self) -> Option<SavedProjectIdentity> {
        self.directory
            .as_ref()
            .map(|directory| SavedProjectIdentity {
                project_id: self.record.id,
                directory_id: directory.id.clone(),
            })
    }
}

/// Each project the sidebar lists, joined to its registered folder.
fn joined(records: Vec<StoredProject>, directories: &[ProjectDirectory]) -> Vec<Project> {
    let mut projects = records
        .into_iter()
        .map(|record| {
            let directory = directories
                .iter()
                .find(|directory| directory.record_id == Some(record.id))
                .cloned();
            Project { record, directory }
        })
        .collect::<Vec<_>>();
    // Your own projects first, then the ones bots made; each in the order they were added.
    projects.sort_by_key(|project| (project.record.made_by.is_some(), project.record.id));
    projects
}

/// The name's problem: empty, or another project's name in any case.
fn name_problem(name: &str, id: i64, projects: &[Project]) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Some("Give the project a name.");
    }
    let taken = projects
        .iter()
        .any(|project| project.record.id != id && project.record.title.eq_ignore_ascii_case(name));
    taken.then_some("That name is taken.")
}

/// How a bot reaches a project: it made it, its own row for it, or Any project. The page lists
/// them in this order. A bot always works in its own copy, so there is no level to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    Made,
    Own,
    Any,
}

fn reach(projects: &BotProjects, directory: &str, made: bool) -> Option<Reach> {
    if made {
        Some(Reach::Made)
    } else if projects.rows.iter().any(|row| row.project_id == directory) {
        Some(Reach::Own)
    } else {
        projects.any_project.then_some(Reach::Any)
    }
}

/// A bot row's second line: why it reaches the project, or its tag.
fn reach_line(reach: Reach, bot: &Bot) -> String {
    match reach {
        Reach::Made => "Made this project".into(),
        Reach::Any => "Through Any project".into(),
        Reach::Own => bot.tag.clone().unwrap_or_default(),
    }
}

/// The bot's grants with its own row for this project added, as a copy, or taken away.
fn changed_grants(projects: &BotProjects, directory: &str, add: bool) -> BotProjects {
    let mut projects = projects.clone();
    projects.rows.retain(|grant| grant.project_id != directory);
    if add {
        projects.rows.push(ProjectGrant::new(directory.to_owned()));
    }
    projects
}

/// The bots that can work in the project, the one that made it first, then those with their own
/// row, then those reaching it through Any project; and the rest by name, for Add bot. A bot
/// whose settings couldn't be read (revision 0) can't be saved, so it isn't offered.
fn place_bots(
    all: Vec<Bot>,
    directory: &str,
    made_by: Option<&str>,
) -> (Vec<(Bot, Reach)>, Vec<Bot>) {
    let mut here = Vec::new();
    let mut rest = Vec::new();
    for bot in all {
        let made = made_by == Some(bot.id.as_str());
        match reach(&bot.projects, directory, made) {
            Some(reach) => here.push((bot, reach)),
            None if bot.revision != 0 => rest.push(bot),
            None => {}
        }
    }
    here.sort_by_key(|(_, reach)| *reach);
    rest.sort_by_cached_key(|bot| bot.name.to_lowercase());
    (here, rest)
}

/// A project's chats, newest first.
fn project_chats(chats: Vec<StoredChatSummary>, id: i64) -> Vec<StoredChatSummary> {
    let mut chats: Vec<_> = chats
        .into_iter()
        .filter(|chat| chat.project_id == Some(id))
        .collect();
    chats.sort_by_key(|chat| {
        let at = parse_timestamp(&chat.updated_at).unwrap_or(0);
        std::cmp::Reverse((at, chat.id))
    });
    chats
}

/// What belongs to a project: its chats, the bots that can work in it, its own secrets, the
/// secrets given to it, and its hooks and skills.
struct Belongings {
    chats: Vec<StoredChatSummary>,
    bots: Vec<(Bot, Reach)>,
    /// Bots that can't work in it yet, for Add bot.
    addable_bots: Vec<Bot>,
    secrets: Vec<SecretView>,
    /// This machine's secrets given to it.
    given: Vec<SecretView>,
    /// Every namespace you made, with how many secrets it holds, for Add secret.
    spaces: Vec<(SecretSpace, usize)>,
    /// The namespaces given to it whole, in the order they were given.
    given_spaces: Vec<String>,
    counts: Option<ProjectToolCounts>,
}

/// A secret of yours: neither a project's nor a bot's own.
fn personal(secret: &SecretView) -> bool {
    secret.definition.owner == SecretOwner::You && secret.state != SecretState::Revoked
}

/// The Add secret list's value for a new secret only this project can use; any other value is a
/// namespace's id.
const NEW_SECRET: &str = "\u{1d}new";

fn secret_count(count: usize) -> String {
    if count == 1 {
        "1 secret".to_owned()
    } else {
        format!("{count} secrets")
    }
}

/// Add secret: a new one of its own leads, then each namespace, given whole; one it has is
/// greyed.
fn secret_sections(belongings: &Belongings) -> Vec<PickSection> {
    let new = PickItem::new(NEW_SECRET, "New secret")
        .meta("Only this project can use it")
        .icon(icons::KIT_PLUS);
    let mut sections = vec![PickSection::new("This project", vec![new])];
    for (space, count) in &belongings.spaces {
        let whole = belongings.given_spaces.contains(&space.id);
        let item = PickItem::new(space.id.clone(), format!("All of {}", space.name))
            .meta(if whole {
                "Added".to_owned()
            } else {
                secret_count(*count)
            })
            .icon(icons::KIT_LAYERS)
            .disabled(whole);
        sections.push(PickSection::new(space.name.clone(), vec![item]));
    }
    sections
}

/// "3 hooks", "1 skill", or nothing when there are none; a scan that stopped early says "12+".
fn tool_count(count: u64, truncated: bool, one: &str) -> String {
    match (count, truncated) {
        (0, false) => String::new(),
        (count, false) => format!("{count} {one}{}", if count == 1 { "" } else { "s" }),
        (count, true) => format!("{count}+ {one}s"),
    }
}

/// "Made by Scout", for a project a bot registered.
fn maker_line(project: &StoredProject, bots: &HashMap<String, Bot>) -> Option<String> {
    let maker = project.made_by.as_ref()?;
    let name = bots.get(maker).map_or("a bot", |bot| bot.name.as_str());
    Some(format!("Made by {name}"))
}

/// The folder, with the bot that made it as a badge on its lower-right corner on a 2px ring of
/// the surface it sits on, so it never reads as the bot itself.
pub(super) fn badged_folder(size: f32, maker: Option<&Bot>, ring: gpui::Hsla, theme: Theme) -> Div {
    let badge = (size * 0.85).round().max(14.);
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(icons::icon(icons::KIT_FOLDER, px(size), theme.secondary))
        .children(maker.map(|bot| {
            div()
                .absolute()
                .right(px(-9.))
                .bottom(px(-8.))
                .p(px(2.))
                .rounded_full()
                .bg(ring)
                .child(crate::avatar::avatar(
                    SharedString::from(format!("project-maker-{}-{size}", bot.id)),
                    crate::avatar::Look::of(bot),
                    badge,
                    theme,
                ))
        }))
}

async fn belongings(connection: NativeConnection, project: Project) -> Result<Belongings, String> {
    let (chats, bots) = futures_util::join!(connection.all_chats(), connection.bots());
    let chats = project_chats(chats.map_err(|_| String::new())?, project.record.id);
    let mut bots_here = Vec::new();
    let mut addable_bots = Vec::new();
    let mut secrets = Vec::new();
    let mut given = Vec::new();
    let mut spaces = Vec::new();
    let mut given_spaces = Vec::new();
    let mut counts = None;
    if let Some(directory) = &project.directory {
        let bots = bots.map_err(|_| String::new())?;
        let made_by = project.record.made_by.as_deref();
        (bots_here, addable_bots) = place_bots(bots, &directory.id, made_by);
        let mut after = None;
        loop {
            let page = connection
                .list_secrets(Some(directory.id.clone()), after)
                .await
                .map_err(|_| String::new())?;
            for secret in page.items {
                if secret.definition.owner.project_id() == Some(directory.id.as_str())
                    && secret.state != SecretState::Revoked
                {
                    secrets.push(secret);
                } else if personal(&secret) {
                    // The project's list holds the personal secrets given to it.
                    given.push(secret);
                }
            }
            match page.next_after {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        // Without the counts the rows still open their pages; without the namespaces the
        // project's own secrets and the given ones still show.
        spaces = super::secret_spaces::read_spaces(&connection)
            .await
            .unwrap_or_default();
        if let Some(identity) = project.identity() {
            if !spaces.is_empty() {
                given_spaces = connection
                    .project_secret_spaces(identity.clone())
                    .await
                    .map_or_else(|_| Vec::new(), |view| view.spaces);
            }
            counts = connection.project_tool_counts(identity).await.ok();
        }
    }
    Ok(Belongings {
        chats,
        bots: bots_here,
        addable_bots,
        secrets,
        given,
        spaces,
        given_spaces,
        counts,
    })
}

/// One project's own page.
struct ProjectDetail {
    id: i64,
    name: Entity<TextInput>,
    path: Entity<TextInput>,
    /// The name the project holds; an unchanged field doesn't save.
    held: String,
    /// The folder path it is registered at; a changed path moves the project there.
    held_path: String,
    moving: bool,
    problem: Option<&'static str>,
    saving: bool,
    menu: bool,
    /// The Add bot menu is open, and the row the arrow keys are on.
    adding_bot: bool,
    highlight: usize,
    /// A secret or namespace is being given, taken back or deleted.
    granting: bool,
    /// A bot's grants are being saved.
    bot_saving: bool,
    /// Add secret's list.
    picking: Option<(Entity<PickDialog>, Subscription)>,
    /// New secret, for one only this project can use.
    new_secret: Option<(Entity<NewSecretDialog>, Subscription)>,
    /// Its own secret that Delete is asking about.
    deleting: Option<SecretView>,
    confirm_remove: bool,
    removing: bool,
    belongings: Option<Result<Belongings, ()>>,
    all_chats: bool,
    /// What the memory agent learned in this project, its count on the Memory card.
    knows: Entity<Known>,
    /// "What it knows", open over the page.
    knowing: bool,
    _read: Task<()>,
    _subscriptions: Vec<Subscription>,
}

pub struct ProjectsPage {
    session: Session,
    trail: Entity<Trail>,
    projects: Option<Vec<Project>>,
    /// Bots by id, for "Made by" and its face.
    bots: HashMap<String, Bot>,
    load_failed: bool,
    _load: Option<Task<()>>,
    detail: Option<ProjectDetail>,
    /// A folder whose project opens once the list is read: "Open project" on a bot's grant.
    pending: Option<String>,
    saved: Option<Task<()>>,
    _trail_changes: Subscription,
}

impl EventEmitter<ProjectsEvent> for ProjectsPage {}

impl ProjectsPage {
    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        // A crumb above the project's page closes it; a typed name saves first.
        let trail_changes = cx.subscribe(&trail, |page, _, event: &TrailEvent, cx| {
            if matches!(
                event,
                TrailEvent::Close {
                    page: Page::Projects,
                    depth: 1,
                }
            ) {
                page.leave(cx);
            }
        });
        Self {
            session,
            trail,
            projects: None,
            bots: HashMap::new(),
            load_failed: false,
            _load: None,
            detail: None,
            pending: None,
            saved: None,
            _trail_changes: trail_changes,
        }
    }

    pub(super) fn detail_open(&self) -> bool {
        self.detail.is_some()
    }

    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        self._load = Some(run_owned(
            cx,
            async move {
                let (records, directories, bots) = futures_util::join!(
                    connection.list_projects(),
                    connection.projects(),
                    connection.bots()
                );
                let records = records.map_err(|_| ())?;
                let directories = directories.map_err(|_| ())?;
                // Without the bots a made project still lists; it reads "Made by a bot".
                let bots = bots.unwrap_or_default();
                Ok::<_, ()>((joined(records, &directories), bots))
            },
            |page, result, cx| {
                page._load = None;
                match result {
                    Ok((projects, bots)) => {
                        page.projects = Some(projects);
                        page.bots = bots.into_iter().map(|bot| (bot.id.clone(), bot)).collect();
                        page.load_failed = false;
                    }
                    Err(()) => page.load_failed = true,
                }
                cx.notify();
            },
        ));
    }

    /// Opens the project registered from this folder, as soon as the list is read.
    pub(super) fn open_folder(&mut self, directory: String, cx: &mut Context<Self>) {
        self.pending = Some(directory);
        cx.notify();
    }

    fn open_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(directory), Some(projects)) = (&self.pending, &self.projects) else {
            return;
        };
        let id = projects
            .iter()
            .find(|project| {
                let folder = project.directory.as_ref();
                folder.is_some_and(|folder| &folder.id == directory)
            })
            .map(|project| project.record.id);
        self.pending = None;
        if let Some(id) = id {
            self.open_detail(id, window, cx);
        }
    }

    fn project(&self, id: i64) -> Option<&Project> {
        self.projects
            .as_ref()?
            .iter()
            .find(|project| project.record.id == id)
    }

    fn open_detail(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(id).cloned() else {
            return;
        };
        if self.detail.is_some() {
            self.leave(cx);
        }
        let held = project.record.title.clone();
        let named = project.identity().is_some();
        let name = cx.new(|cx| {
            let mut input = TextInput::new(cx, "Project name", false, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(&held, cx);
            input.set_read_only(!named);
            input
        });
        let held_path = project.path();
        let path = cx.new(|cx| {
            let mut input = TextInput::new(cx, "", false, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(&held_path, cx);
            input.set_read_only(!named);
            input
        });
        let path_typed =
            cx.subscribe(
                &path,
                |page: &mut Self, _, event: &InputEvent, cx| match event {
                    InputEvent::Changed => {
                        if let Some(detail) = &mut page.detail {
                            detail.problem = None;
                            cx.notify();
                        }
                    }
                    InputEvent::Submit => page.save_path(cx),
                    _ => {}
                },
            );
        let path_handle = path.read(cx).focus_handle(cx);
        let path_left = cx.on_blur(&path_handle, window, |page, _, cx| page.save_path(cx));
        let typed = cx.subscribe(
            &name,
            |page: &mut Self, _, event: &InputEvent, cx| match event {
                InputEvent::Changed => {
                    if let Some(detail) = &mut page.detail {
                        detail.problem = None;
                        cx.notify();
                    }
                }
                InputEvent::Submit => page.save_name(cx),
                _ => {}
            },
        );
        let handle = name.read(cx).focus_handle(cx);
        let left = cx.on_blur(&handle, window, |page, _, cx| page.save_name(cx));
        let read = self.read_belongings(project, cx);
        // Its own memory layer; bots working here get it too.
        let session = self.session.clone();
        let knows = cx.new(|cx| Known::of(session, format!("project:{id}"), cx));
        knows.update(cx, |known, cx| known.reload(cx));
        let known = cx.observe(&knows, |_, _, cx| cx.notify());
        self.detail = Some(ProjectDetail {
            id,
            name,
            path,
            held: held.clone(),
            held_path,
            moving: false,
            problem: None,
            saving: false,
            menu: false,
            adding_bot: false,
            highlight: 0,
            granting: false,
            bot_saving: false,
            picking: None,
            new_secret: None,
            deleting: None,
            confirm_remove: false,
            removing: false,
            belongings: None,
            all_chats: false,
            knows,
            knowing: false,
            _read: read,
            _subscriptions: vec![typed, left, path_typed, path_left, known],
        });
        self.trail
            .update(cx, |trail, cx| trail.open(Page::Projects, held, cx));
        cx.notify();
    }

    /// Reads what belongs to the project; the page keeps showing the last read until it lands.
    fn read_belongings(&self, project: Project, cx: &mut Context<Self>) -> Task<()> {
        let id = project.record.id;
        run_owned(
            cx,
            belongings(self.session.connection.clone(), project),
            move |page, result, cx| {
                if let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) {
                    detail.belongings = Some(result.map_err(|_| ()));
                    cx.notify();
                }
            },
        )
    }

    /// Moves the project to the folder typed in Path, once the folder itself has moved: Kanto
    /// updates where it is registered and never moves files.
    fn save_path(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        let next = detail.path.read(cx).text().trim().to_owned();
        if detail.moving || next == detail.held_path {
            return;
        }
        let id = detail.id;
        let identity = self.project(id).and_then(Project::identity);
        let Some(detail) = &mut self.detail else {
            return;
        };
        if next.is_empty() {
            detail.problem = Some("Add the folder path.");
            return cx.notify();
        }
        let Some(identity) = identity else {
            return;
        };
        detail.moving = true;
        let request = RelocateProject {
            project: identity,
            expected_path: detail.held_path.clone(),
            path: next.clone(),
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .relocate_project(request)
                    .await
                    .map_err(|_| String::new())
            },
            move |page, result, cx| page.path_saved(id, next, result, cx),
        );
        cx.notify();
    }

    fn path_saved(
        &mut self,
        id: i64,
        sent: String,
        result: Result<ProjectSelection, String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(detail) = self.detail.as_mut().filter(|detail| detail.id == id) {
            detail.moving = false;
            match &result {
                Ok(selection) => {
                    let path = selection
                        .directory
                        .as_ref()
                        .map_or_else(|| sent.clone(), |directory| directory.path.clone());
                    detail.held_path = path.clone();
                    // The stored path replaces the one sent, so it isn't sent again.
                    let field = detail.path.clone();
                    if field.read(cx).text().trim() == sent {
                        field.update(cx, |input, cx| input.set_text(&path, cx));
                    }
                }
                Err(_) => crate::toast::show("Couldn't move the project", cx),
            }
        }
        let Ok(selection) = result else {
            cx.notify();
            return;
        };
        if let Some(project) = self
            .projects
            .as_mut()
            .and_then(|projects| projects.iter_mut().find(|project| project.record.id == id))
        {
            if let Some(record) = selection.record {
                project.record = record;
            }
            if let Some(directory) = selection.directory {
                project.directory = Some(directory);
            }
        }
        self.show_saved(cx);
        cx.emit(ProjectsEvent::Changed);
        // The field may have changed again while the move was on its way.
        self.save_path(cx);
        cx.notify();
    }

    /// Gives a secret of yours to the project, or takes it back. Yours stays yours.
    fn set_grant(&mut self, reference: SecretRef, granted: bool, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.granting {
            return cx.notify();
        }
        let id = detail.id;
        let Some(project) = self.project(id).cloned() else {
            return;
        };
        let Some(identity) = project.identity() else {
            return;
        };
        if let Some(detail) = &mut self.detail {
            detail.granting = true;
        }
        let request = SetProjectSecretGrant {
            reference,
            project: identity,
            granted,
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .set_project_secret_grant(request)
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            move |page, result, cx| {
                let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) else {
                    return;
                };
                detail.granting = false;
                match result {
                    Ok(()) => {
                        let read = page.read_belongings(project, cx);
                        if let Some(detail) = &mut page.detail {
                            detail._read = read;
                        }
                    }
                    Err(_) => crate::toast::show(
                        if granted {
                            "Couldn't give the secret."
                        } else {
                            "Couldn't take the secret back."
                        },
                        cx,
                    ),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Gives a namespace to the project whole, or takes it back.
    fn set_space(&mut self, space: String, granted: bool, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.granting {
            return cx.notify();
        }
        let Some(Ok(belongings)) = &detail.belongings else {
            return;
        };
        let mut spaces = belongings.given_spaces.clone();
        spaces.retain(|id| *id != space);
        if granted {
            spaces.push(space);
        }
        let id = detail.id;
        let Some(project) = self.project(id).cloned() else {
            return;
        };
        let Some(identity) = project.identity() else {
            return;
        };
        if let Some(detail) = &mut self.detail {
            detail.granting = true;
        }
        let request = ProjectSecretSpaces {
            project: identity,
            spaces,
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .set_project_secret_spaces(request)
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            move |page, result, cx| {
                let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) else {
                    return;
                };
                detail.granting = false;
                match result {
                    Ok(()) => {
                        let read = page.read_belongings(project, cx);
                        if let Some(detail) = &mut page.detail {
                            detail._read = read;
                        }
                    }
                    Err(_) => crate::toast::show(
                        if granted {
                            "Couldn't give the namespace."
                        } else {
                            "Couldn't take the namespace back."
                        },
                        cx,
                    ),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Saves a changed name once it is valid; a bad one stays in the field with the reason.
    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        let next = detail.name.read(cx).text().trim().to_owned();
        if detail.saving || next == detail.held {
            return;
        }
        let id = detail.id;
        let projects = self.projects.as_deref().unwrap_or_default();
        let problem = name_problem(&next, id, projects);
        let identity = self.project(id).and_then(Project::identity);
        let Some(detail) = &mut self.detail else {
            return;
        };
        if problem.is_some() {
            detail.problem = problem;
            cx.notify();
            return;
        }
        let Some(identity) = identity else {
            return;
        };
        detail.saving = true;
        let request = RenameProject {
            project: identity,
            expected_title: detail.held.clone(),
            title: next.clone(),
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let selection = connection
                    .rename_project(request)
                    .await
                    .map_err(|_| String::new())?;
                selection.record.ok_or_else(String::new)
            },
            move |page, result, cx| page.name_saved(id, next, result, cx),
        );
        cx.notify();
    }

    fn name_saved(
        &mut self,
        id: i64,
        sent: String,
        result: Result<StoredProject, String>,
        cx: &mut Context<Self>,
    ) {
        let showing = self.detail.as_ref().is_some_and(|detail| detail.id == id);
        if let Some(detail) = self.detail.as_mut().filter(|detail| detail.id == id) {
            detail.saving = false;
            match &result {
                Ok(record) => {
                    detail.held = record.title.clone();
                    // The stored name replaces the one sent, so it isn't saved again.
                    let name = detail.name.clone();
                    if name.read(cx).text().trim() == sent {
                        name.update(cx, |input, cx| input.set_text(&record.title, cx));
                    }
                }
                Err(_) => crate::toast::show("Couldn't save the name", cx),
            }
        }
        let Ok(record) = result else {
            cx.notify();
            return;
        };
        let title = record.title.clone();
        if let Some(projects) = &mut self.projects {
            if let Some(project) = projects.iter_mut().find(|project| project.record.id == id) {
                project.record = record;
            }
        }
        if showing {
            self.trail
                .update(cx, |trail, cx| trail.rename(Page::Projects, title, cx));
        }
        self.show_saved(cx);
        cx.emit(ProjectsEvent::Changed);
        // The field may have changed again while the name was on its way.
        self.save_name(cx);
        cx.notify();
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

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.removing {
            return;
        }
        let id = detail.id;
        let Some(identity) = self.project(id).and_then(Project::identity) else {
            return;
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.removing = true;
        let directory = identity.directory_id.clone();
        let machine = self.session.last_chat_key();
        let request = ForgetProject {
            project: identity,
            expected_visible: true,
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .forget_project(request)
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            move |page, result, cx| {
                if let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) {
                    detail.removing = false;
                    detail.confirm_remove = false;
                }
                if result.is_err() {
                    crate::toast::show("Couldn't remove the project", cx);
                }
                if result.is_ok() {
                    // Its remembered access goes with it.
                    crate::chat::access_memory::forget(&machine, &directory);
                    if let Some(projects) = &mut page.projects {
                        projects.retain(|project| project.record.id != id);
                    }
                    if page.detail.take().is_some() {
                        page.trail
                            .update(cx, |trail, cx| trail.close(Page::Projects, cx));
                    }
                    cx.emit(ProjectsEvent::Changed);
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Leaves the project's page; a typed name saves on the way out.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.save_name(cx);
        self.save_path(cx);
        if self.detail.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Projects, cx));
        }
        cx.notify();
    }

    /// Leaves the project's page for another part of the app.
    fn go(&mut self, event: ProjectsEvent, cx: &mut Context<Self>) {
        self.save_name(cx);
        self.save_path(cx);
        cx.emit(event);
    }

    fn cancel_remove(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = self.detail.as_mut().filter(|detail| !detail.removing) {
            detail.confirm_remove = false;
            cx.notify();
        }
    }

    /// Escape closes the open dialog or menu first.
    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(detail) = &mut self.detail else {
            return false;
        };
        if detail.knowing {
            self.close_knowing(cx);
        } else if let Some((dialog, _)) = &detail.new_secret {
            dialog.update(cx, |dialog, cx| dialog.dismiss(cx));
        } else if detail.picking.take().is_some() || detail.deleting.take().is_some() {
            cx.notify();
        } else if detail.confirm_remove {
            self.cancel_remove(cx);
        } else if detail.menu || detail.adding_bot {
            detail.menu = false;
            detail.adding_bot = false;
            cx.notify();
        } else {
            return false;
        }
        true
    }
}

/// The Add menus, New secret… and the bots' access on the project's page.
impl ProjectsPage {
    /// Reads what belongs to the project again.
    fn reread(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.detail.as_ref().map(|detail| detail.id) else {
            return;
        };
        let Some(project) = self.project(id).cloned() else {
            return;
        };
        let read = self.read_belongings(project, cx);
        if let Some(detail) = &mut self.detail {
            detail._read = read;
        }
    }

    fn toggle_bot_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = &mut self.detail {
            detail.adding_bot = !detail.adding_bot && !detail.bot_saving;
            detail.highlight = 0;
            cx.notify();
        }
    }

    /// Arrow keys move through Add bot's menu, Enter or Space picks the row they are on, Escape
    /// closes it; an arrow on the closed trigger opens it.
    fn bot_menu_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let rows = match self.detail.as_ref().and_then(|d| d.belongings.as_ref()) {
            Some(Ok(belongings)) => belongings.addable_bots.len(),
            _ => 0,
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        let open = detail.adding_bot;
        match event.keystroke.key.as_str() {
            "escape" if open => detail.adding_bot = false,
            "up" | "down" if rows > 0 => {
                detail.highlight = if !open {
                    0
                } else if event.keystroke.key == "down" {
                    (detail.highlight + 1) % rows
                } else {
                    (detail.highlight + rows - 1) % rows
                };
                detail.adding_bot = true;
            }
            "enter" | "space" if open => {
                let index = detail.highlight;
                cx.stop_propagation();
                return self.pick_bot(index, cx);
            }
            "enter" | "space" => {
                detail.adding_bot = true;
                detail.highlight = 0;
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn pick_bot(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(Ok(belongings)) = self.detail.as_ref().and_then(|d| d.belongings.as_ref()) else {
            return;
        };
        if let Some(bot) = belongings.addable_bots.get(index) {
            let id = bot.id.clone();
            self.change_bot(&id, true, cx);
        }
    }

    /// Add secret: the searchable list of what it can be given, with New secret first.
    fn open_secret_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(Ok(belongings)) = &detail.belongings else {
            return;
        };
        if detail.granting || detail.picking.is_some() {
            return;
        }
        let sections = secret_sections(belongings);
        let id = detail.id;
        let dialog = cx.new(|cx| {
            PickDialog::new(
                "Add secret",
                "Search secrets and namespaces",
                "No secrets to add",
                sections,
                window,
                cx,
            )
        });
        let events = cx.subscribe_in(
            &dialog,
            window,
            move |page: &mut Self, _, event: &PickEvent, window, cx| {
                let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) else {
                    return;
                };
                detail.picking = None;
                match event {
                    PickEvent::Picked(value) if value == NEW_SECRET => {
                        page.open_new_secret(window, cx)
                    }
                    PickEvent::Picked(space) => page.set_space(space.clone(), true, cx),
                    PickEvent::Closed => {}
                }
                cx.notify();
            },
        );
        detail.picking = Some((dialog, events));
        cx.notify();
    }

    /// Delete on one of its own secrets asks first.
    fn confirm_delete(&mut self, secret: SecretView, cx: &mut Context<Self>) {
        if let Some(detail) = self.detail.as_mut().filter(|detail| !detail.granting) {
            detail.deleting = Some(secret);
            cx.notify();
        }
    }

    fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = &mut self.detail {
            detail.deleting = None;
            cx.notify();
        }
    }

    fn delete_secret(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(secret) = detail.deleting.take() else {
            return;
        };
        if detail.granting {
            return;
        }
        detail.granting = true;
        let id = detail.id;
        let request = ChangeSecretRequest {
            reference: secret.reference,
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .delete_secret(request)
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            move |page, result, cx| {
                let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) else {
                    return;
                };
                detail.granting = false;
                if result.is_err() {
                    crate::toast::show("Couldn't delete the secret.", cx);
                }
                page.reread(cx);
                cx.notify();
            },
        );
        cx.notify();
    }

    /// New secret…: the dialog for a secret only this project can use.
    fn open_new_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.detail.as_ref().map(|detail| detail.id) else {
            return;
        };
        let Some(project) = self.project(id).cloned() else {
            return;
        };
        let Some(directory) = project.directory else {
            return;
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.new_secret.is_some() {
            return cx.notify();
        }
        let secrets = match &detail.belongings {
            Some(Ok(belongings)) => belongings.secrets.clone(),
            _ => Vec::new(),
        };
        let subtitle = format!("Only {} can use it", project.record.title);
        let session = self.session.clone();
        let owner = Owner::Project(directory.id);
        let dialog = cx.new(|cx| {
            NewSecretDialog::new(
                session,
                owner,
                Vec::new(),
                Some(subtitle),
                secrets,
                window,
                cx,
            )
        });
        let events = cx.subscribe(
            &dialog,
            move |page: &mut Self, _, event: &NewSecretEvent, cx| {
                let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) else {
                    return;
                };
                detail.new_secret = None;
                if matches!(event, NewSecretEvent::Added) {
                    page.reread(cx);
                }
                cx.notify();
            },
        );
        if let Some(detail) = &mut self.detail {
            detail.new_secret = Some((dialog, events));
        }
        cx.notify();
    }

    /// Adds the bot to the project, or takes it away, in that bot's grants at the revision the
    /// page read; a bot changed elsewhere meanwhile is read again.
    fn change_bot(&mut self, bot: &str, add: bool, cx: &mut Context<Self>) {
        let Some(id) = self.detail.as_ref().map(|detail| detail.id) else {
            return;
        };
        let Some(project) = self.project(id).cloned() else {
            return;
        };
        let Some(directory) = project.directory.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(Ok(belongings)) = &detail.belongings else {
            return;
        };
        if detail.bot_saving {
            return;
        }
        let found = belongings
            .bots
            .iter()
            .map(|(here, _)| here)
            .chain(&belongings.addable_bots)
            .find(|here| here.id == bot)
            .cloned();
        let Some(bot) = found else {
            return;
        };
        if bot.revision == 0 {
            return;
        }
        let projects = changed_grants(&bot.projects, &directory, add);
        detail.bot_saving = true;
        detail.adding_bot = false;
        let request = UpdateBot {
            id: bot.id.clone(),
            expected_revision: bot.revision,
            draft: NewBot {
                projects,
                ..super::bots::from_bot(&bot)
            },
        };
        let name = bot.name.clone();
        let made_by = project.record.made_by.clone();
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .update_bot(request)
                    .await
                    .map_err(|_| String::new())
            },
            move |page, result, cx| {
                let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) else {
                    return;
                };
                detail.bot_saving = false;
                match result {
                    Ok(saved) => {
                        if let Some(Ok(belongings)) = &mut detail.belongings {
                            let all = belongings
                                .bots
                                .drain(..)
                                .map(|(bot, _)| bot)
                                .chain(belongings.addable_bots.drain(..))
                                .map(|bot| {
                                    if bot.id == saved.id {
                                        saved.clone()
                                    } else {
                                        bot
                                    }
                                })
                                .collect();
                            (belongings.bots, belongings.addable_bots) =
                                place_bots(all, &directory, made_by.as_deref());
                        }
                        page.bots.insert(saved.id.clone(), saved);
                    }
                    Err(_) => {
                        crate::toast::show(format!("Couldn't change {name}'s access."), cx);
                        page.reread(cx);
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

/// The list and the project's own page.
impl ProjectsPage {
    fn list(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = card(theme);
        match &self.projects {
            None => {}
            Some(projects) if projects.is_empty() => {
                rows = rows.child(empty("No projects yet", theme).pl(px(40.)));
            }
            Some(projects) => {
                for project in projects {
                    let id = project.record.id;
                    let maker = project
                        .record
                        .made_by
                        .as_ref()
                        .and_then(|id| self.bots.get(id));
                    let meta = [
                        maker_line(&project.record, &self.bots),
                        Some(crate::composer::project::home_relative(&project.path())),
                    ]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                    rows = rows.child(
                        link_row(
                            ("project-row", id as usize),
                            badged_folder(16., maker, theme.panel, theme).into_any_element(),
                            project.record.title.clone(),
                            meta,
                            None,
                            false,
                            theme,
                        )
                        .on_click(cx.listener(
                            move |page, _: &ClickEvent, window, cx| {
                                page.open_detail(id, window, cx)
                            },
                        )),
                    );
                }
            }
        }
        let add = add_row("project-add", "Add project", theme).on_click(
            cx.listener(|page, _: &ClickEvent, _, cx| page.go(ProjectsEvent::NewProject, cx)),
        );
        rows = rows.child(add);
        let failed = (self.projects.is_none() && self.load_failed)
            .then(|| alert("Couldn't load projects.".into(), theme));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(rows)
            .children(failed);
        div()
            .id("projects-settings")
            .child(compact_section("Projects", div(), body, theme))
            .into_any_element()
    }

    fn detail_page(
        &self,
        detail: &ProjectDetail,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let project = self.project(detail.id);
        let removable = project.and_then(Project::identity).is_some();
        let maker = project
            .and_then(|project| project.record.made_by.as_ref())
            .and_then(|id| self.bots.get(id));
        let subtitle = project
            .and_then(|project| maker.and(maker_line(&project.record, &self.bots)))
            .unwrap_or_else(|| "Project".to_owned());
        let focused = detail.name.read(cx).focus_handle(cx).is_focused(window);
        let lead = div()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised)
            .child(badged_folder(20., maker, theme.raised, theme));
        let name = div()
            .flex()
            .flex_col()
            .child(detail::hero_name(detail.name.clone(), focused, theme))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(subtitle),
            );
        let mut end = Vec::new();
        if self.saved.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        if removable {
            end.push(self.menu(detail, theme, cx));
        }
        let path = div()
            .font_family(theme.mono)
            .child(input_box(detail.path.clone(), theme));
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(detail::hero(Some(lead.into_any_element()), name, end))
            .child(layout::group("Folder", field("Path", path, None, theme)));
        match &detail.belongings {
            None => {}
            Some(Err(())) => {
                body = body.child(alert("Couldn't load this project.".into(), theme));
            }
            Some(Ok(belongings)) => {
                body = body
                    .child(self.chats(detail, belongings, theme, cx))
                    .child(self.bots(detail, belongings, theme, cx))
                    .child(self.secrets(detail, belongings, theme, cx));
            }
        }
        body = body.child(self.memory(detail, theme, cx));
        let counts = match &detail.belongings {
            Some(Ok(belongings)) => belongings.counts.as_ref(),
            _ => None,
        };
        body = body
            .child(self.also(counts, theme, cx))
            .children(detail.problem.map(|problem| alert(problem.into(), theme)));
        let page = detail::view(body, None, theme).id("project-detail");
        let dialog = detail
            .confirm_remove
            .then(|| self.remove_dialog(detail, theme, window, cx));
        let new_secret = detail.new_secret.as_ref().map(|(dialog, _)| dialog.clone());
        let picking = detail.picking.as_ref().map(|(dialog, _)| dialog.clone());
        let deleting = detail
            .deleting
            .as_ref()
            .map(|secret| self.delete_dialog(secret, theme, window, cx));
        let knowing = detail.knowing.then(|| {
            modal::body_only(
                &format!("What {} knows", detail.held),
                detail.knows.clone(),
                theme,
                window,
                cx,
                Self::close_knowing,
            )
        });
        div()
            .size_full()
            .child(page)
            .children(dialog)
            .children(picking)
            .children(new_secret)
            .children(deleting)
            .children(knowing)
            .into_any_element()
    }

    /// Memory: what the memory agent learned in this project.
    fn memory(&self, detail: &ProjectDetail, theme: Theme, cx: &mut Context<Self>) -> Div {
        let row = link_row(
            "project-memory-knows",
            row_icon(icons::KIT_SEARCH, theme).into_any_element(),
            "What it knows",
            memories(detail.knows.read(cx).count),
            None,
            true,
            theme,
        )
        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
            if let Some(detail) = &mut page.detail {
                detail.knowing = true;
                cx.notify();
            }
        }));
        compact_section("Memory", div(), card(theme).child(row), theme)
    }

    /// Escape closes the How to search menu first, then the dialog.
    fn close_knowing(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.knows.update(cx, |known, cx| known.close_menu(cx)) {
            return;
        }
        detail.knowing = false;
        cx.notify();
    }

    /// The ⋯ menu: Remove project.
    fn menu(&self, detail: &ProjectDetail, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let more = layout::icon_button("project-menu", icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.menu = !detail.menu;
                    cx.notify();
                }
            }));
        let menu = detail.menu.then(|| {
            let remove = menu_action(
                "project-remove".to_owned(),
                icons::KIT_TRASH,
                "Remove project",
                true,
                theme,
            )
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.menu = false;
                    detail.confirm_remove = true;
                    cx.notify();
                }
            }));
            crate::dropdown::surface(theme)
                .min_w(px(180.))
                .child(remove)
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
    }

    fn remove_dialog(
        &self,
        detail: &ProjectDetail,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let footer = layout::footer()
            .child(
                layout::ghost_button("project-remove-cancel", "Cancel", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.cancel_remove(cx))),
            )
            .child(
                layout::danger_button("project-remove-confirm", "Remove", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.remove(cx))),
            );
        let body = layout::note("Its chats and files stay. It leaves this list.", theme)
            .text_size(px(TEXT_BASE));
        let title = format!("Remove {}?", detail.held);
        modal::render(&title, body, footer, theme, window, cx, Self::cancel_remove)
    }

    fn delete_dialog(
        &self,
        secret: &SecretView,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let footer = layout::footer()
            .child(
                layout::ghost_button("project-secret-delete-cancel", "Cancel", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.cancel_delete(cx))),
            )
            .child(
                layout::danger_button("project-secret-delete-confirm", "Delete", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.delete_secret(cx))),
            );
        let body = layout::note("Chats and bots here stop using it right away.", theme)
            .text_size(px(TEXT_BASE));
        let title = format!("Delete {}?", secret.definition.name);
        modal::render(&title, body, footer, theme, window, cx, Self::cancel_delete)
    }

    fn chats(
        &self,
        detail: &ProjectDetail,
        belongings: &Belongings,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let chats = &belongings.chats;
        let shown = if detail.all_chats {
            chats.len()
        } else {
            chats.len().min(CHATS)
        };
        let now = chrono::Utc::now().timestamp();
        let mut rows = card(theme);
        if chats.is_empty() {
            rows = rows.child(empty("No chats yet", theme).pl(px(40.)));
        }
        for (index, chat) in chats.iter().take(shown).enumerate() {
            let id = chat.id;
            let last = index + 1 == shown && chats.len() <= CHATS;
            rows = rows.child(
                link_row(
                    ("project-chat", index),
                    row_icon(icons::KIT_CHAT, theme).into_any_element(),
                    chat.title.clone(),
                    relative_time(parse_timestamp(&chat.updated_at), now),
                    None,
                    last,
                    theme,
                )
                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                    page.go(ProjectsEvent::OpenChat(id), cx)
                })),
            );
        }
        if chats.len() > CHATS {
            let label = if detail.all_chats {
                "Show less".to_owned()
            } else {
                format!("Show all {}", chats.len())
            };
            let more =
                more_row(label, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    if let Some(detail) = &mut page.detail {
                        detail.all_chats = !detail.all_chats;
                        cx.notify();
                    }
                }));
            rows = rows.child(more);
        }
        let count = (!chats.is_empty()).then(|| layout::note(chats.len().to_string(), theme));
        compact_section("Chats", div().children(count), rows, theme)
    }

    /// Bots: the bot page's Projects rows seen from the project. A row opens the bot; a bot given
    /// this project has a × that takes it back. A bot always works in its own copy.
    fn bots(
        &self,
        detail: &ProjectDetail,
        belongings: &Belongings,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut rows = card(theme);
        if belongings.bots.is_empty() {
            rows = rows.child(empty("No bots yet", theme).pl(px(40.)));
        }
        for (index, (bot, reach)) in belongings.bots.iter().enumerate() {
            let id = bot.id.clone();
            let face = crate::avatar::avatar(
                SharedString::from(format!("project-bot-face-{}", bot.id)),
                crate::avatar::Look::of(bot),
                20.,
                theme,
            );
            let removable = *reach == Reach::Own && bot.revision != 0;
            let doomed = bot.id.clone();
            let remove = removable.then(|| {
                layout::remove_button(("project-bot-remove", index), theme)
                    .when(detail.bot_saving, |button| button.opacity(0.5))
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        page.change_bot(&doomed, false, cx)
                    }))
            });
            rows = rows.child(
                row(theme, false)
                    .id(("project-bot-row", index))
                    .cursor_pointer()
                    .hover(move |row| row.bg(theme.hover))
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        page.go(ProjectsEvent::OpenBot(id.clone()), cx)
                    }))
                    .child(div().size(px(20.)).flex_none().child(face))
                    .child(row_text(bot.name.clone(), reach_line(*reach, bot), theme))
                    .children(remove),
            );
        }
        rows = rows.child(self.add_bot(detail, belongings, theme, cx));
        compact_section("Bots", div(), rows, theme)
    }

    /// Add bot: the bots that can't work here yet. A new one works in a copy and can't resume your
    /// chats.
    fn add_bot(
        &self,
        detail: &ProjectDetail,
        belongings: &Belongings,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menu = detail.adding_bot.then(|| {
            let mut menu = crate::dropdown::surface(theme)
                .id("project-bot-menu")
                .min_w(px(220.))
                .max_h(px(280.))
                .overflow_y_scroll();
            if belongings.addable_bots.is_empty() {
                menu = menu.child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_color(theme.muted)
                        .child("Every bot is already here"),
                );
            }
            for (index, bot) in belongings.addable_bots.iter().enumerate() {
                let id = bot.id.clone();
                let face = crate::avatar::avatar(
                    SharedString::from(format!("project-bot-pick-face-{}", bot.id)),
                    crate::avatar::Look::of(bot),
                    16.,
                    theme,
                );
                let row = crate::dropdown::row(("project-bot-pick", index), theme)
                    .child(face)
                    .child(crate::dropdown::label(bot.name.clone(), None, theme))
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        page.change_bot(&id, true, cx)
                    }));
                menu = menu.child(self.menu_row(index, row, detail, theme, cx));
            }
            menu.into_any_element()
        });
        let trigger = self.add_trigger("project-bot-add", "Add bot", detail.bot_saving, theme, cx);
        crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: false },
            px(4.),
            cx.listener(|page, _, _, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.adding_bot = false;
                    cx.notify();
                }
            }),
        )
    }

    /// An Add row that opens its menu on a click or an arrow key.
    fn add_trigger(
        &self,
        id: &'static str,
        label: &'static str,
        busy: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> crate::motion::Feedback {
        let plus = div()
            .size(px(16.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(icons::icon(icons::KIT_PLUS, px(15.), theme.muted));
        let add = row(theme, true)
            .id(id)
            .text_size(px(TEXT_BASE))
            .text_color(theme.secondary);
        crate::motion::feedback(
            add,
            gpui::transparent_black(),
            theme.hover,
            theme.hover,
            theme.motion,
        )
        .focus_outline(theme.secondary)
        .focus_outline_style(1., 2., 6.)
        .when(busy, |add| add.opacity(0.5).cursor_default())
        .child(plus)
        .child(label)
        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.toggle_bot_menu(cx)))
        .on_key_down(cx.listener(|page, event: &KeyDownEvent, _, cx| page.bot_menu_key(event, cx)))
    }

    /// A row of Add bot's menu: lit while the arrow keys or the pointer are on it.
    fn menu_row(
        &self,
        index: usize,
        row: crate::motion::Feedback,
        detail: &ProjectDetail,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> crate::motion::Feedback {
        row.when(index == detail.highlight, |row| {
            crate::motion::Feedback::bg(row, theme.hover)
        })
        .focus_outline(theme.secondary)
        .focus_outline_style(1., 2., 4.)
        .on_hover(cx.listener(move |page, hovered, _, cx| {
            if *hovered {
                if let Some(detail) = &mut page.detail {
                    detail.highlight = index;
                }
                cx.notify();
            }
        }))
        .on_key_down(cx.listener(|page, event: &KeyDownEvent, _, cx| page.bot_menu_key(event, cx)))
    }

    /// Secrets: its own, the namespaces given to it whole, then this machine's given to it.
    fn secrets(
        &self,
        detail: &ProjectDetail,
        belongings: &Belongings,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut rows = card(theme);
        if belongings.secrets.is_empty()
            && belongings.given.is_empty()
            && belongings.given_spaces.is_empty()
        {
            rows = rows.child(empty("No secrets yet", theme).pl(px(40.)));
        }
        for (index, secret) in belongings.secrets.iter().enumerate() {
            let definition = &secret.definition;
            let kind = Kind::of(definition.metadata.as_ref());
            let doomed = secret.clone();
            let delete = layout::remove_button(("project-secret-delete", index), theme).on_click(
                cx.listener(move |page, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    page.confirm_delete(doomed.clone(), cx)
                }),
            );
            rows = rows.child(
                link_row(
                    ("project-secret", index),
                    row_icon(kind.icon(), theme).into_any_element(),
                    definition.name.clone(),
                    secret_line(definition),
                    Some(delete.into_any_element()),
                    false,
                    theme,
                )
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.go(ProjectsEvent::Show(Page::Secrets), cx)
                })),
            );
        }
        for (index, id) in belongings.given_spaces.iter().enumerate() {
            let held = belongings.spaces.iter().find(|(space, _)| space.id == *id);
            let name = held.map_or_else(
                || "A removed namespace".into(),
                |(space, _)| space.name.clone(),
            );
            let count = held.map_or(0, |(_, count)| *count);
            let space = id.clone();
            rows = rows.child(
                row(theme, false)
                    .child(row_icon(icons::KIT_LAYERS, theme))
                    .child(layout::row_text(name, secret_count(count), theme))
                    .child(
                        layout::remove_button(("project-space-given", index), theme).on_click(
                            cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.set_space(space.clone(), false, cx)
                            }),
                        ),
                    ),
            );
        }
        for (index, secret) in belongings.given.iter().enumerate() {
            let definition = &secret.definition;
            let kind = Kind::of(definition.metadata.as_ref());
            let reference = secret.reference.clone();
            rows = rows.child(
                row(theme, false)
                    .child(row_icon(kind.icon(), theme))
                    .child(layout::row_text(
                        definition.name.clone(),
                        "This machine",
                        theme,
                    ))
                    .child(
                        layout::remove_button(("project-secret-given", index), theme).on_click(
                            cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.set_grant(reference.clone(), false, cx)
                            }),
                        ),
                    ),
            );
        }
        // Only a registered project can hold secrets.
        let registered = self
            .project(detail.id)
            .is_some_and(|project| project.directory.is_some());
        if registered {
            rows = rows.child(
                add_row("project-secret-add", "Add secret", theme)
                    .when(detail.granting, |add| add.opacity(0.5).cursor_default())
                    .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                        page.open_secret_picker(window, cx)
                    })),
            );
        }
        compact_section("Secrets", div(), rows, theme)
    }

    fn also(
        &self,
        counts: Option<&ProjectToolCounts>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let hooks = counts.map_or_else(String::new, |counts| {
            tool_count(counts.hooks, false, "hook")
        });
        let skills = counts.map_or_else(String::new, |counts| {
            tool_count(u64::from(counts.skills), counts.skills_truncated, "skill")
        });
        let links = [
            (
                "project-hooks",
                icons::KIT_BOLT,
                "Hooks",
                hooks,
                Some(Page::Hooks),
            ),
            (
                "project-skills",
                icons::KIT_BOOK,
                "Skills",
                skills,
                Some(Page::Skills),
            ),
            (
                "project-schedules",
                icons::SB_CALENDAR,
                "Schedules",
                String::new(),
                None,
            ),
        ];
        let mut rows = card(theme);
        for (index, (id, icon, title, meta, page)) in links.into_iter().enumerate() {
            rows = rows.child(
                link_row(
                    id,
                    row_icon(icon, theme).into_any_element(),
                    title,
                    meta,
                    None,
                    index == 2,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let event = match page {
                        Some(page) => ProjectsEvent::Show(page),
                        None => ProjectsEvent::Schedules,
                    };
                    this.go(event, cx)
                })),
            );
        }
        layout::group("Also for this project", rows)
    }
}

/// "Show all N": a card's last row when it shows only its first rows.
fn more_row(label: String, theme: Theme) -> Stateful<Div> {
    row(theme, true)
        .id("project-chats-more")
        .cursor_pointer()
        .hover(move |row| row.bg(theme.hover))
        .pl(px(40.))
        .text_size(px(TEXT_BASE))
        .text_color(theme.muted)
        .child(label)
}

impl Render for ProjectsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        self.open_pending(window, cx);
        match &self.detail {
            Some(detail) => self.detail_page(detail, theme, window, cx),
            None => self.list(theme, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: i64, project_id: Option<i64>, at: &str) -> StoredChatSummary {
        StoredChatSummary {
            started_by: None,
            running_since: None,
            queued: false,
            unread: 0,
            order: None,
            id,
            title: format!("Chat {id}"),
            updated_at: at.into(),
            seen_through: None,
            last_message_id: None,
            project_id,
            bot_ids: Vec::new(),
            limited: false,
            resets_at: None,
            stop: None,
        }
    }

    fn project(id: i64, title: &str) -> Project {
        Project {
            record: StoredProject {
                made_by: None,
                id,
                title: title.into(),
                location: None,
            },
            directory: Some(ProjectDirectory {
                id: format!("dir-{id}"),
                label: title.into(),
                path: format!("/home/me/{title}"),
                record_id: Some(id),
            }),
        }
    }

    fn secret(id: &str, name: &str, project: Option<&str>) -> SecretView {
        let owner = match project {
            Some(project) => serde_json::json!({"kind": "project", "id": project}),
            None => serde_json::json!({"kind": "you"}),
        };
        serde_json::from_value(serde_json::json!({
            "reference": {"id": id, "revision": 1},
            "definition": {"name": name, "owner": owner, "consumers": [], "expires_at": null},
            "state": "configured",
            "updated_at": 0
        }))
        .unwrap()
    }

    #[test]
    fn add_secret_leads_with_a_new_one_then_each_namespace_greyed_once_given() {
        let space = |id: &str, name: &str| SecretSpace {
            id: id.into(),
            name: name.into(),
        };
        let belongings = Belongings {
            chats: Vec::new(),
            bots: Vec::new(),
            addable_bots: Vec::new(),
            secrets: vec![secret("own", "DEPLOY", Some("dir-1"))],
            given: vec![secret("a", "GITHUB", None)],
            spaces: vec![(space("acme", "Acme"), 2), (space("home", "Home"), 1)],
            given_spaces: vec!["acme".into()],
            counts: None,
        };
        let rows: Vec<_> = secret_sections(&belongings)
            .into_iter()
            .map(|section| {
                let item = &section.items[0];
                (
                    section.title,
                    item.label.clone(),
                    item.meta.clone(),
                    item.disabled,
                )
            })
            .collect();
        let row = |title: &str, label: &str, meta: &str, disabled| {
            (
                title.to_owned(),
                label.to_owned(),
                meta.to_owned(),
                disabled,
            )
        };
        assert_eq!(
            rows,
            [
                row(
                    "This project",
                    "New secret",
                    "Only this project can use it",
                    false
                ),
                row("Acme", "All of Acme", "Added", true),
                row("Home", "All of Home", "1 secret", false),
            ]
        );
        // One plain line under each row, never a chain.
        assert!(rows.iter().all(|(_, _, meta, _)| !meta.contains(" · ")));
        assert!(personal(&secret("a", "GITHUB", None)));
        assert!(!personal(&secret("own", "DEPLOY", Some("dir-1"))));
    }

    #[test]
    fn hooks_and_skills_say_how_many_and_a_cut_short_scan_says_at_least() {
        assert_eq!(tool_count(0, false, "hook"), "");
        assert_eq!(tool_count(1, false, "hook"), "1 hook");
        assert_eq!(tool_count(3, false, "skill"), "3 skills");
        assert_eq!(tool_count(12, true, "skill"), "12+ skills");
    }

    #[test]
    fn a_bot_made_project_names_its_maker() {
        let mut record = project(1, "site").record;
        let bots = HashMap::new();
        assert_eq!(maker_line(&record, &bots), None);
        record.made_by = Some("scout".into());
        assert_eq!(maker_line(&record, &bots).as_deref(), Some("Made by a bot"));
    }

    #[test]
    fn a_project_needs_a_name_no_other_project_has() {
        let projects = [project(1, "kanto"), project(2, "notes")];
        assert_eq!(
            name_problem(" ", 1, &projects),
            Some("Give the project a name.")
        );
        assert_eq!(
            name_problem("Notes", 1, &projects),
            Some("That name is taken.")
        );
        assert_eq!(name_problem("kanto", 1, &projects), None);
        assert_eq!(name_problem("site", 1, &projects), None);
    }

    #[test]
    fn projects_join_their_folder_and_chats_come_newest_first() {
        let records = vec![project(1, "kanto").record, project(2, "notes").record];
        let directories = [project(2, "notes").directory.unwrap()];
        let projects = joined(records, &directories);
        assert!(projects[0].identity().is_none());
        assert_eq!(projects[1].path(), "/home/me/notes");
        let identity = projects[1].identity().unwrap();
        assert_eq!(
            (identity.project_id, identity.directory_id.as_str()),
            (2, "dir-2")
        );
        let chats = vec![
            chat(1, Some(2), "100"),
            chat(2, Some(1), "300"),
            chat(3, Some(2), "200"),
        ];
        let ids: Vec<_> = project_chats(chats, 2).iter().map(|chat| chat.id).collect();
        assert_eq!(ids, [3, 1]);
    }

    fn bot(id: &str, name: &str, projects: BotProjects) -> Bot {
        let mut bot: Bot = serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "icon": "", "instructions": "", "agent_id": "build",
            "provider": "", "model": "", "thinking_variant": "medium", "created_at": 0
        }))
        .unwrap();
        bot.projects = projects;
        bot.revision = 3;
        bot
    }

    #[test]
    fn the_maker_comes_first_then_own_rows_then_any_project() {
        let copy = ProjectGrant::new("dir-1".into());
        let mut any = BotProjects::chosen(Vec::new());
        any.any_project = true;
        let bots = vec![
            bot("c", "Cleo", any.clone()),
            bot("a", "Ada", BotProjects::chosen(vec![copy])),
            bot("m", "Max", BotProjects::chosen(Vec::new())),
            bot("z", "Zed", BotProjects::chosen(Vec::new())),
            bot("b", "bea", BotProjects::chosen(Vec::new())),
        ];
        let (here, rest) = place_bots(bots, "dir-1", Some("m"));
        let order: Vec<_> = here
            .iter()
            .map(|(bot, reach)| (bot.id.as_str(), *reach))
            .collect();
        assert_eq!(
            order,
            [("m", Reach::Made), ("a", Reach::Own), ("c", Reach::Any)]
        );
        let names: Vec<_> = rest.iter().map(|bot| bot.name.as_str()).collect();
        assert_eq!(names, ["bea", "Zed"]);
        assert_eq!(reach_line(Reach::Made, &here[0].0), "Made this project");
        assert_eq!(reach_line(Reach::Any, &here[2].0), "Through Any project");
        assert_eq!(reach(&any, "dir-2", false), Some(Reach::Any));
    }

    #[test]
    fn adding_from_the_project_gives_a_copy_and_removing_keeps_the_rest() {
        let mut projects = BotProjects::chosen(vec![ProjectGrant::new("dir-9".into())]);
        projects.any_project = true;
        let added = changed_grants(&projects, "dir-1", true);
        assert_eq!(
            added.rows,
            [
                ProjectGrant::new("dir-9".into()),
                ProjectGrant::new("dir-1".into()),
            ]
        );
        assert_eq!(reach(&added, "dir-1", false), Some(Reach::Own));
        let removed = changed_grants(&added, "dir-1", false);
        assert_eq!(removed.rows, projects.rows);
        assert!(removed.any_project);
    }

    #[gpui::test]
    fn a_project_opens_its_page_and_the_trail_closes_it(cx: &mut gpui::TestAppContext) {
        crate::settings::tests::runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            let mut page = ProjectsPage::new(crate::settings::tests::session(), trail, cx);
            page.projects = Some(vec![project(1, "kanto"), project(2, "notes")]);
            page
        });
        page.update(cx, |page, window, cx| {
            let _ = page.render(window, cx);
            page.open_detail(1, window, cx);
            assert!(page.detail_open());
            assert_eq!(page.trail.read(cx).on(Page::Projects).count(), 1);
            let _ = page.render(window, cx);
            let name = page.detail.as_ref().unwrap().name.clone();
            name.update(cx, |input, cx| input.set_text("notes", cx));
            page.save_name(cx);
            let problem = page.detail.as_ref().and_then(|detail| detail.problem);
            assert_eq!(problem, Some("That name is taken."));
            page.trail
                .update(cx, |trail, cx| trail.back_to(Page::Projects, 0, cx));
        })
        .unwrap();
        cx.run_until_parked();
        page.update(cx, |page, _, cx| {
            assert!(!page.detail_open());
            assert_eq!(page.trail.read(cx).on(Page::Projects).count(), 0);
        })
        .unwrap();
    }
}
