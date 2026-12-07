//! Add project: the mock's palette (ProjectDialog) with its four sources, each a page in the same
//! dialog. Adding never moves a chat: the chosen project opens in this chat when it is still
//! empty, otherwise in a new one.
use super::*;
use crate::composer::input::{InputEvent, TextInput};
use crate::theme::TEXT_BASE;
use gpui::{
    anchored, deferred, rgba, AnchoredPositionMode, KeyDownEvent, MouseButton, ScrollHandle,
    ScrollWheelEvent,
};
use kanto_client::projects::ProjectConnection;
use kanto_contracts::projects::{
    CloneProject, DirectoryListing, GithubRepo, NewProjectFolder, ProjectTarget,
};
use std::collections::HashSet;

/// Where new and cloned projects go, as the mock's PROJECTS_HOME.
const PROJECTS_HOME: &str = "~/projects";
/// The palette's place and size, as Search chats.
const TOP: f32 = 72.;
const WIDTH: f32 = 560.;
const LIST_MAX: f32 = 480.;
/// Read the next page of repositories this close to the list's end.
const MORE_AHEAD: f32 = 160.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Page {
    Sources,
    New,
    Local,
    Url,
    Github,
}

impl Page {
    fn index(self) -> usize {
        self as usize
    }

    fn placeholder(self) -> &'static str {
        match self {
            Page::Sources => "Search sources and projects…",
            Page::New => "Project name",
            Page::Local => "Filter folders, or type a path",
            Page::Url => "https://github.com/owner/repo.git",
            Page::Github => "owner/repo",
        }
    }
}

const SOURCES: [(Page, &str, &str, &str); 4] = [
    (
        Page::New,
        crate::icons::KIT_FOLDER_PLUS,
        "New project",
        "Start a fresh folder with Git",
    ),
    (
        Page::Local,
        crate::icons::KIT_FOLDER_OPEN,
        "Local folder",
        "Pick a folder on this machine",
    ),
    (
        Page::Url,
        crate::icons::KIT_LINK,
        "Git URL",
        "Clone from any Git link",
    ),
    (
        Page::Github,
        crate::icons::GITHUB,
        "GitHub repository",
        "Clone owner/repo from GitHub",
    ),
];

/// Whether the folder browser picks a project or where a new one goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Picking {
    Project,
    Parent,
}

#[derive(Clone, PartialEq, Debug)]
enum Act {
    Go(Page),
    Browse(Picking, String),
    Enter(String),
    Pick(String),
    Here(String),
    Open(i64),
    /// A new folder `folder` in `parent`, made a Git repository; `name` as typed.
    Create {
        name: String,
        parent: String,
        folder: String,
    },
    Clone {
        url: String,
        name: String,
    },
    Nothing,
}

/// One row: the mock's Row.
#[derive(Clone, PartialEq, Debug)]
struct Line {
    key: String,
    icon: &'static str,
    title: String,
    detail: String,
    inline: bool,
    checked: bool,
    next: bool,
    disabled: bool,
    act: Act,
}

impl Line {
    fn new(key: impl Into<String>, icon: &'static str, title: impl Into<String>, act: Act) -> Self {
        Self {
            key: key.into(),
            icon,
            title: title.into(),
            detail: String::new(),
            inline: false,
            checked: false,
            next: false,
            disabled: false,
            act,
        }
    }

    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

#[derive(PartialEq, Debug)]
struct Group {
    heading: Option<&'static str>,
    crumbs: bool,
    rows: Vec<Line>,
}

pub(super) struct ProjectAdd {
    input: Entity<TextInput>,
    page: Page,
    texts: [String; 5],
    /// The folder shown, with home as ~, and where browsing started.
    dir: String,
    start: String,
    picking: Picking,
    /// An explicitly chosen new-project parent; otherwise use the clone default.
    parent: Option<String>,
    /// This machine's home, learned from the first listing.
    home: Option<String>,
    listings: HashMap<String, DirectoryListing>,
    missing: HashSet<String>,
    reading: HashSet<String>,
    repos: Vec<GithubRepo>,
    /// None until the first page is read.
    github: Option<Option<String>>,
    repo_page: Option<u32>,
    repos_reading: bool,
    highlighted: usize,
    busy: Option<String>,
    focus_pending: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _changes: Subscription,
}

/// The mock's folderName: a project name as a folder.
pub(super) fn folder_name(name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').chars().take(64).collect()
}

fn clean_path(path: &str) -> String {
    let path = path.trim();
    if path.len() > 1 {
        path.trim_end_matches('/').to_owned()
    } else {
        path.to_owned()
    }
}

fn join_path(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

pub(super) fn parent_path(path: &str) -> Option<String> {
    if path == "~" || path == "/" {
        return None;
    }
    match path.rfind('/') {
        Some(cut) if cut > 0 => Some(path[..cut].to_owned()),
        _ => Some("/".to_owned()),
    }
}

fn base_name(path: &str) -> String {
    path.split('/')
        .filter(|part| !part.is_empty())
        .last()
        .unwrap_or(path)
        .to_owned()
}

/// A path someone typed: from / or home, with no parent hops or control characters.
pub(super) fn typed_path(text: &str) -> Option<String> {
    let path = clean_path(text);
    ((path == "~" || path.starts_with('/') || path.starts_with("~/"))
        && !path.split('/').any(|part| part == "..")
        && !path.chars().any(char::is_control))
    .then_some(path)
}

/// The repository a Git link names, as the folder it clones into.
pub(super) fn repository_from_url(url: &str) -> Option<String> {
    let text = url.trim();
    let rest = ["https://", "http://", "ssh://"]
        .into_iter()
        .find_map(|scheme| text.strip_prefix(scheme))
        .and_then(|rest| rest.split_once('/').map(|(host, path)| (host, path)))
        .filter(|(host, _)| !host.is_empty())
        .map(|(_, path)| path)
        .or_else(|| {
            text.strip_prefix("git@")
                .and_then(|rest| rest.split_once(':'))
                .filter(|(host, _)| !host.is_empty())
                .map(|(_, path)| path)
        })?;
    if rest.chars().any(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let parts: Vec<_> = rest.split('/').filter(|part| !part.is_empty()).collect();
    (parts.len() >= 2
        && parts.iter().all(|part| {
            part.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        }))
    .then(|| parts[parts.len() - 1].to_owned())
}

/// owner/repo as typed on the GitHub page.
pub(super) fn owner_repo(text: &str) -> Option<String> {
    let text = text.trim();
    let (owner, repo) = text.split_once('/')?;
    (!owner.is_empty()
        && !repo.is_empty()
        && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
    .then(|| text.to_owned())
}

/// A path with this machine's home written as ~.
pub(super) fn tilde(home: Option<&str>, path: &str) -> String {
    let path = clean_path(path);
    match home {
        Some(home) if path == home => "~".to_owned(),
        Some(home) => match path
            .strip_prefix(home)
            .and_then(|rest| rest.strip_prefix('/'))
        {
            Some(rest) => format!("~/{rest}"),
            None => path,
        },
        None => path,
    }
}

/// Home, from a listing of a ~ path and the absolute path the daemon answered with.
fn home_from(asked: &str, path: &str) -> Option<String> {
    let path = clean_path(path);
    if asked == "~" {
        return Some(path);
    }
    let rest = asked.strip_prefix("~/")?;
    path.strip_suffix(rest)
        .and_then(|home| home.strip_suffix('/'))
        .map(str::to_owned)
}

impl ProjectAdd {
    fn text(&self) -> &str {
        &self.texts[self.page.index()]
    }

    fn names_in(&self, dir: &str) -> Option<Vec<&str>> {
        self.listings.get(dir).map(|listing| {
            listing
                .folders
                .iter()
                .map(|folder| folder.name.as_str())
                .collect()
        })
    }

    fn project_at<'a>(
        &self,
        projects: &'a [StoredProject],
        path: &str,
    ) -> Option<&'a StoredProject> {
        projects.iter().find(|project| {
            project
                .location
                .as_deref()
                .is_some_and(|location| tilde(self.home.as_deref(), location) == path)
        })
    }

    /// Clones go into ~/projects, or home when this machine has no such folder.
    fn clone_home(&self) -> &'static str {
        if self.missing.contains(PROJECTS_HOME) {
            "~"
        } else {
            PROJECTS_HOME
        }
    }

    fn new_parent(&self) -> &str {
        self.parent.as_deref().unwrap_or_else(|| self.clone_home())
    }

    fn clone_row(
        &self,
        projects: &[StoredProject],
        key: String,
        name: String,
        title: String,
        detail: String,
        url: String,
    ) -> Line {
        let target = join_path(self.clone_home(), &name);
        if let Some(project) = self.project_at(projects, &target) {
            return Line::new(
                key,
                crate::icons::KIT_FOLDER,
                format!("Open {}", project.title),
                Act::Open(project.id),
            )
            .detail(target);
        }
        let taken = self
            .names_in(self.clone_home())
            .is_some_and(|names| names.contains(&name.as_str()));
        let icon = if key.starts_with("gh") {
            crate::icons::GITHUB
        } else {
            crate::icons::KIT_DOWNLOAD
        };
        let inline = key.starts_with("gh:");
        let title = if self.busy.as_deref() == Some(key.as_str()) {
            format!("Cloning {name}…")
        } else {
            title
        };
        let detail = if taken {
            format!("{target} already exists")
        } else {
            detail
        };
        Line {
            inline,
            disabled: taken,
            ..Line::new(key, icon, title, Act::Clone { url, name }).detail(detail)
        }
    }

    fn groups(&self, projects: &[StoredProject], current: Option<i64>) -> Vec<Group> {
        let text = self.text().to_owned();
        let needle = text.trim().to_lowercase();
        match self.page {
            Page::Sources => {
                let mut groups = Vec::new();
                let shown: Vec<_> = SOURCES
                    .iter()
                    .filter(|(_, _, title, detail)| {
                        format!("{title} {detail}").to_lowercase().contains(&needle)
                    })
                    .map(|(page, icon, title, detail)| {
                        let act = if *page == Page::Local {
                            Act::Browse(Picking::Project, "~".into())
                        } else {
                            Act::Go(*page)
                        };
                        Line::new(format!("{page:?}"), *icon, *title, act).detail(*detail)
                    })
                    .collect();
                if !shown.is_empty() {
                    groups.push(Group {
                        heading: Some("Sources"),
                        crumbs: false,
                        rows: shown,
                    });
                }
                if !needle.is_empty() {
                    let rows: Vec<_> = projects
                        .iter()
                        .filter(|project| {
                            format!(
                                "{} {}",
                                project.title,
                                project.location.as_deref().unwrap_or_default()
                            )
                            .to_lowercase()
                            .contains(&needle)
                        })
                        .map(|project| Line {
                            inline: true,
                            checked: current == Some(project.id),
                            ..Line::new(
                                format!("p:{}", project.id),
                                crate::icons::KIT_FOLDER,
                                project.title.clone(),
                                Act::Open(project.id),
                            )
                            .detail(
                                project
                                    .location
                                    .as_deref()
                                    .map(|location| tilde(self.home.as_deref(), location))
                                    .unwrap_or_default(),
                            )
                        })
                        .collect();
                    if !rows.is_empty() {
                        groups.push(Group {
                            heading: Some("Projects"),
                            crumbs: false,
                            rows,
                        });
                    }
                }
                groups
            }
            Page::New => {
                let slug = folder_name(&text);
                let parent = self.new_parent();
                let target = join_path(parent, &slug);
                let checking_default =
                    self.parent.is_none() && self.reading.contains(PROJECTS_HOME);
                let taken = !slug.is_empty()
                    && (self
                        .names_in(parent)
                        .is_some_and(|names| names.contains(&slug.as_str()))
                        || self.project_at(projects, &target).is_some());
                let name = text.trim().to_owned();
                let title = if self.busy.as_deref() == Some("create") {
                    format!("Creating {name}…")
                } else if slug.is_empty() {
                    "Create project".to_owned()
                } else {
                    format!("Create {name}")
                };
                vec![Group {
                    heading: Some("New project"),
                    crumbs: false,
                    rows: vec![
                        Line {
                            disabled: slug.is_empty() || taken || checking_default,
                            ..Line::new(
                                "create",
                                crate::icons::KIT_FOLDER_PLUS,
                                title,
                                Act::Create {
                                    name,
                                    parent: parent.to_owned(),
                                    folder: slug.clone(),
                                },
                            )
                            .detail(if slug.is_empty() {
                                "Type a name".to_owned()
                            } else {
                                target
                            })
                        },
                        Line {
                            next: true,
                            ..Line::new(
                                "where",
                                crate::icons::KIT_FOLDER,
                                "Location",
                                Act::Browse(Picking::Parent, parent.to_owned()),
                            )
                            .detail(parent.to_owned())
                        },
                    ],
                }]
            }
            Page::Local => {
                if let Some(typed) = typed_path(&text) {
                    let row = if self.missing.contains(&typed) {
                        Line {
                            disabled: true,
                            ..Line::new(
                                "missing",
                                crate::icons::FOLDER_X,
                                format!("No folder at {typed}"),
                                Act::Nothing,
                            )
                        }
                    } else {
                        Line {
                            disabled: !self.listings.contains_key(&typed),
                            ..Line::new(
                                "go",
                                crate::icons::KIT_FOLDER_OPEN,
                                format!("Go to {typed}"),
                                Act::Enter(typed.clone()),
                            )
                        }
                    };
                    return vec![Group {
                        heading: None,
                        crumbs: true,
                        rows: vec![row],
                    }];
                }
                let dir = self.dir.clone();
                let pick = match self.picking {
                    Picking::Parent => Line::new(
                        "pick",
                        crate::icons::KIT_FOLDER_PLUS,
                        "Create it here",
                        Act::Here(dir.clone()),
                    ),
                    Picking::Project => Line::new(
                        "pick",
                        crate::icons::KIT_PLUS,
                        match self.project_at(projects, &dir) {
                            Some(project) => format!("Open {}", project.title),
                            None => format!("Add {}", base_name(&dir)),
                        },
                        Act::Pick(dir.clone()),
                    ),
                }
                .detail(dir.clone());
                let children = self
                    .listings
                    .get(&dir)
                    .map(|listing| listing.folders.as_slice())
                    .unwrap_or_default()
                    .iter()
                    .filter(|folder| folder.name.to_lowercase().contains(&needle))
                    .map(|folder| {
                        let path = tilde(self.home.as_deref(), &folder.path);
                        let added = if self.project_at(projects, &path).is_some() {
                            "Added"
                        } else {
                            ""
                        };
                        Line {
                            inline: true,
                            next: true,
                            ..Line::new(
                                format!("d:{path}"),
                                crate::icons::KIT_FOLDER,
                                folder.name.clone(),
                                Act::Enter(path),
                            )
                            .detail(added)
                        }
                    });
                // Home and the root folder aren't projects; they're only places to browse from.
                let pickable = self.picking == Picking::Parent || (dir != "~" && dir != "/");
                vec![Group {
                    heading: None,
                    crumbs: true,
                    rows: pickable
                        .then_some(pick)
                        .into_iter()
                        .chain(children)
                        .collect(),
                }]
            }
            Page::Url => {
                let row = match repository_from_url(&text) {
                    Some(name) => self.clone_row(
                        projects,
                        "url".into(),
                        name.clone(),
                        format!("Clone {name}"),
                        format!("Into {}", join_path(self.clone_home(), &name)),
                        text.trim().to_owned(),
                    ),
                    None => Line {
                        disabled: true,
                        ..Line::new("url", crate::icons::KIT_DOWNLOAD, "Clone", Act::Nothing)
                            .detail("Paste a Git link")
                    },
                };
                vec![Group {
                    heading: Some("Git URL"),
                    crumbs: false,
                    rows: vec![row],
                }]
            }
            Page::Github => {
                let typed = owner_repo(&text);
                let mut rows: Vec<_> = self
                    .repos
                    .iter()
                    .filter(|repo| {
                        format!(
                            "{} {}",
                            repo.full_name,
                            repo.description.as_deref().unwrap_or_default()
                        )
                        .to_lowercase()
                        .contains(&needle)
                    })
                    .map(|repo| {
                        self.clone_row(
                            projects,
                            format!("gh:{}", repo.full_name),
                            base_name(&repo.full_name),
                            repo.full_name.clone(),
                            repo.description.clone().unwrap_or_default(),
                            repo.clone_url.clone(),
                        )
                    })
                    .collect();
                if let Some(typed) = typed.filter(|typed| {
                    !self
                        .repos
                        .iter()
                        .any(|repo| repo.full_name.eq_ignore_ascii_case(typed))
                }) {
                    let name = base_name(&typed);
                    rows.insert(
                        0,
                        self.clone_row(
                            projects,
                            format!("gh:{typed}"),
                            name.clone(),
                            typed.clone(),
                            format!("Clone into {}", join_path(self.clone_home(), &name)),
                            format!("https://github.com/{typed}.git"),
                        ),
                    );
                }
                vec![Group {
                    heading: Some("GitHub repositories"),
                    crumbs: false,
                    rows,
                }]
            }
        }
    }

    fn crumbs(&self) -> Vec<(String, String)> {
        let root = if self.dir.starts_with('~') { "~" } else { "/" };
        let parts: Vec<_> = self.dir[root.len().min(self.dir.len())..]
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let mut crumbs = vec![(root.to_owned(), root.to_owned())];
        for index in 0..parts.len() {
            let joined = parts[..=index].join("/");
            let path = if root == "/" {
                format!("/{joined}")
            } else {
                format!("~/{joined}")
            };
            crumbs.push((parts[index].to_owned(), path));
        }
        crumbs
    }

    fn near_end(&self) -> bool {
        self.scroll.max_offset().height + self.scroll.offset().y < px(MORE_AHEAD)
    }
}

impl Sidebar {
    pub(crate) fn new_project(&mut self, cx: &mut Context<Self>) {
        if self.adding.is_some() {
            return;
        }
        let input =
            cx.new(|cx| TextInput::new(cx, Page::Sources.placeholder(), false, false).tab_stop());
        let changes = cx.subscribe(&input, |sidebar, _, event: &InputEvent, cx| {
            match event {
                InputEvent::Changed => sidebar.on_add_text(cx),
                InputEvent::Submit => {
                    if let Some(add) = &sidebar.adding {
                        let index = add.highlighted;
                        sidebar.activate_add(index, cx);
                    }
                }
                InputEvent::Up => sidebar.move_add(-1, cx),
                InputEvent::Down => sidebar.move_add(1, cx),
            }
            cx.notify();
        });
        self.adding = Some(ProjectAdd {
            input,
            page: Page::Sources,
            texts: Default::default(),
            dir: "~".into(),
            start: "~".into(),
            picking: Picking::Project,
            parent: None,
            home: None,
            listings: HashMap::new(),
            missing: HashSet::new(),
            reading: HashSet::new(),
            repos: Vec::new(),
            github: None,
            repo_page: Some(1),
            repos_reading: false,
            highlighted: 0,
            busy: None,
            focus_pending: true,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _changes: changes,
        });
        // Default parent and taken names for clone and new project.
        self.read_folder(PROJECTS_HOME.into(), cx);
        cx.notify();
    }

    pub(super) fn close_project(&mut self, cx: &mut Context<Self>) {
        self.adding = None;
        cx.notify();
    }

    fn add_rows(&self) -> Vec<Line> {
        let Some(add) = &self.adding else {
            return Vec::new();
        };
        add.groups(&self.projects, self.current_project())
            .into_iter()
            .flat_map(|group| group.rows)
            .collect()
    }

    fn current_project(&self) -> Option<i64> {
        self.selected
            .and_then(|chat| self.chat_summary(chat))
            .and_then(|chat| chat.project_id)
    }

    fn on_add_text(&mut self, cx: &mut Context<Self>) {
        let Some(add) = &mut self.adding else {
            return;
        };
        if add.busy.is_some() {
            return;
        }
        let text = add.input.read(cx).text().to_owned();
        add.texts[add.page.index()] = text.clone();
        add.highlighted = 0;
        if add.page == Page::Local {
            if let Some(typed) = typed_path(&text) {
                self.read_folder(typed, cx);
            }
        }
    }

    fn move_add(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.add_rows().len();
        let Some(add) = &mut self.adding else {
            return;
        };
        if len == 0 {
            return;
        }
        add.highlighted =
            (add.highlighted.min(len - 1) as isize + delta).clamp(0, len as isize - 1) as usize;
        let groups = add.groups(&self.projects, None);
        // Each group's heading or crumbs is a child before its rows.
        let mut item = 0;
        let mut seen = 0;
        for group in &groups {
            item += usize::from(group.heading.is_some() || group.crumbs);
            if add.highlighted < seen + group.rows.len() {
                item += add.highlighted - seen;
                break;
            }
            seen += group.rows.len();
            item += group.rows.len();
        }
        add.scroll.scroll_to_item(item);
        if add.page == Page::Github && add.highlighted + 5 >= len {
            self.more_repos(cx);
        }
        cx.notify();
    }

    fn go_add(&mut self, page: Page, cx: &mut Context<Self>) {
        let Some(add) = &mut self.adding else {
            return;
        };
        add.page = page;
        add.highlighted = 0;
        add.focus_pending = true;
        let text = add.texts[page.index()].clone();
        add.input.update(cx, |input, cx| {
            input.set_text(&text, cx);
            input.set_placeholder(page.placeholder(), cx);
        });
        match page {
            Page::Github => self.more_repos(cx),
            Page::New => {
                let parent = add.new_parent().to_owned();
                self.read_folder(parent, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn browse_to(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(add) = &mut self.adding else {
            return;
        };
        add.dir = path.clone();
        add.texts[Page::Local.index()].clear();
        add.highlighted = 0;
        add.input.update(cx, |input, cx| input.set_text("", cx));
        self.read_folder(path, cx);
        cx.notify();
    }

    fn back_add(&mut self, cx: &mut Context<Self>) {
        let Some(add) = &mut self.adding else {
            return;
        };
        if add.busy.is_some() {
            return;
        }
        if add.page == Page::Local && add.picking == Picking::Parent {
            add.picking = Picking::Project;
            self.go_add(Page::New, cx);
        } else {
            self.go_add(Page::Sources, cx);
        }
    }

    /// Backspace in an empty field: up a folder while browsing, otherwise back a page.
    fn backspace_add(&mut self, cx: &mut Context<Self>) {
        let Some(add) = &self.adding else {
            return;
        };
        if add.busy.is_some() || add.page == Page::Sources {
            return;
        }
        let up = parent_path(&add.dir);
        match up {
            Some(up) if add.page == Page::Local && add.dir != add.start => self.browse_to(up, cx),
            _ => self.back_add(cx),
        }
    }

    fn read_folder(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(add) = &mut self.adding else {
            return;
        };
        if add.listings.contains_key(&path)
            || add.missing.contains(&path)
            || !add.reading.insert(path.clone())
        {
            return;
        }
        let identity = add.input.entity_id();
        let connection = self.session.connection.clone();
        let asked = path.clone();
        net::run_owned(
            cx,
            async move { connection.browse_folders(Some(path)).await },
            move |sidebar, result, cx| {
                let Some(add) = sidebar
                    .adding
                    .as_mut()
                    .filter(|add| add.input.entity_id() == identity)
                else {
                    return;
                };
                add.reading.remove(&asked);
                match result {
                    Ok(listing) => {
                        if add.home.is_none() {
                            add.home = home_from(&asked, &listing.path);
                        }
                        add.listings.insert(asked, listing);
                    }
                    Err(_) => {
                        // Typed paths that aren't folders say so in their row.
                        let shown = add.page == Page::Local && add.dir == asked;
                        add.missing.insert(asked.clone());
                        if shown {
                            crate::toast::show(format!("Couldn't open {asked}."), cx);
                        }
                        if asked == PROJECTS_HOME && add.page == Page::New && add.parent.is_none() {
                            sidebar.read_folder("~".into(), cx);
                        }
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn more_repos(&mut self, cx: &mut Context<Self>) {
        let Some(add) = &mut self.adding else {
            return;
        };
        let Some(page) = add.repo_page.filter(|_| !add.repos_reading) else {
            return;
        };
        add.repos_reading = true;
        let identity = add.input.entity_id();
        let connection = self.session.connection.clone();
        net::run_owned(
            cx,
            async move { connection.github_repos(page).await },
            move |sidebar, result, cx| {
                let Some(add) = sidebar
                    .adding
                    .as_mut()
                    .filter(|add| add.input.entity_id() == identity)
                else {
                    return;
                };
                add.repos_reading = false;
                match result {
                    Ok(listed) => {
                        add.github = Some(listed.account);
                        add.repos.extend(listed.repos);
                        add.repo_page = listed.next_page;
                    }
                    Err(_) => {
                        // A failed first page leaves the typed owner/repo row working.
                        if add.github.is_none() {
                            add.github = Some(None);
                            add.repo_page = None;
                            crate::toast::show("Couldn't list GitHub repositories.", cx);
                        }
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn activate_add(&mut self, index: usize, cx: &mut Context<Self>) {
        let rows = self.add_rows();
        let Some(add) = &mut self.adding else {
            return;
        };
        let Some(row) = rows.get(index.min(rows.len().saturating_sub(1))) else {
            return;
        };
        if row.disabled || add.busy.is_some() {
            return;
        }
        match row.act.clone() {
            Act::Go(page) => self.go_add(page, cx),
            Act::Browse(picking, start) => {
                add.picking = picking;
                add.start = start.clone();
                self.go_add(Page::Local, cx);
                self.browse_to(start, cx);
            }
            Act::Enter(path) => self.browse_to(path, cx),
            Act::Pick(path) => {
                let target = match add.project_at(&self.projects, &path) {
                    Some(project) => ProjectTarget::Saved(project.id),
                    None => ProjectTarget::Directory(path),
                };
                self.finish_add(target, cx);
            }
            Act::Here(dir) => {
                add.parent = Some(dir);
                add.picking = Picking::Project;
                self.go_add(Page::New, cx);
            }
            Act::Open(id) => self.finish_add(ProjectTarget::Saved(id), cx),
            Act::Create {
                name,
                parent,
                folder,
            } => self.create_project(name, parent, folder, cx),
            Act::Clone { url, name } => self.clone_project(row.key.clone(), url, name, cx),
            Act::Nothing => {}
        }
    }

    /// The project is on the list: open it and close.
    fn finish_add(&mut self, target: ProjectTarget, cx: &mut Context<Self>) {
        self.adding = None;
        cx.emit(SidebarEvent::OpenProject(target));
        cx.notify();
    }

    /// New project: a fresh folder in the chosen place, made a Git repository, opened by its path.
    fn create_project(
        &mut self,
        name: String,
        parent: String,
        folder: String,
        cx: &mut Context<Self>,
    ) {
        let Some(add) = &mut self.adding else {
            return;
        };
        add.busy = Some("create".into());
        let identity = add.input.entity_id();
        let connection = self.session.connection.clone();
        let request = NewProjectFolder {
            parent,
            name: folder,
        };
        net::run_owned(
            cx,
            async move { connection.new_project_folder(request).await },
            move |sidebar, result, cx| {
                let Some(add) = sidebar
                    .adding
                    .as_mut()
                    .filter(|add| add.input.entity_id() == identity)
                else {
                    return;
                };
                add.busy = None;
                match result {
                    Ok(path) => {
                        sidebar.reload(cx);
                        sidebar.finish_add(ProjectTarget::Directory(path), cx);
                    }
                    // The runtime's own sentence, such as a folder already there by that name.
                    Err(ClientError::Refused { message, .. }) if !message.trim().is_empty() => {
                        crate::toast::show(message, cx)
                    }
                    Err(_) => crate::toast::show(format!("Couldn't create {name}."), cx),
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    fn clone_project(&mut self, key: String, url: String, name: String, cx: &mut Context<Self>) {
        let Some(add) = &mut self.adding else {
            return;
        };
        add.busy = Some(key);
        let identity = add.input.entity_id();
        let request = CloneProject {
            url,
            parent: add.clone_home().to_owned(),
            name: None,
        };
        let connection = self.session.connection.clone();
        net::run_owned(
            cx,
            async move { connection.clone_project(request).await },
            move |sidebar, result, cx| {
                let Some(add) = sidebar
                    .adding
                    .as_mut()
                    .filter(|add| add.input.entity_id() == identity)
                else {
                    return;
                };
                add.busy = None;
                match result {
                    Ok(path) => {
                        sidebar.reload(cx);
                        sidebar.finish_add(ProjectTarget::Directory(path), cx);
                    }
                    Err(_) => crate::toast::show(format!("Couldn't clone {name}."), cx),
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    pub(super) fn project_dialog(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.adding.is_none() {
            if let Some(focus) = self.project_return_focus.take() {
                window.focus(&focus);
            }
            return None;
        }
        let current = self.current_project();
        let add = self.adding.as_mut().unwrap();
        if std::mem::take(&mut add.focus_pending) {
            if self.project_return_focus.is_none() {
                self.project_return_focus = window.focused(cx);
            }
            window.focus(&add.input.read(cx).focus_handle(cx));
        }
        let add = self.adding.as_ref().unwrap();
        let groups = add.groups(&self.projects, current);
        let count: usize = groups.iter().map(|group| group.rows.len()).sum();
        let selected = add.highlighted.min(count.saturating_sub(1));
        let busy = add.busy.clone();
        let mut results = div()
            .id("project-add-results")
            .track_scroll(&add.scroll)
            .overflow_y_scroll()
            .min_h(px(80.))
            .max_h(px(LIST_MAX))
            .flex()
            .flex_col()
            .px(px(4.))
            .pb(px(10.))
            .on_scroll_wheel(cx.listener(|sidebar, _: &ScrollWheelEvent, _, cx| {
                if sidebar
                    .adding
                    .as_ref()
                    .is_some_and(|add| add.page == Page::Github && add.near_end())
                {
                    sidebar.more_repos(cx);
                }
            }));
        let mut index = 0;
        for (group_index, group) in groups.iter().enumerate() {
            if group.crumbs {
                let mut crumbs = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(2.))
                    .mx(px(4.))
                    .mb(px(4.))
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(theme.muted);
                for (crumb_index, (name, path)) in add.crumbs().into_iter().enumerate() {
                    if crumb_index > 0 {
                        crumbs = crumbs.child(div().child("/"));
                    }
                    let here = path == add.dir || busy.is_some();
                    crumbs = crumbs.child(
                        div()
                            .id(("project-add-crumb", crumb_index))
                            .px(px(4.))
                            .rounded(px(5.))
                            .text_color(if path == add.dir {
                                theme.text
                            } else {
                                theme.secondary
                            })
                            .when(!here, |crumb| {
                                crumb
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.hover).text_color(theme.text))
                                    .on_click(cx.listener(move |sidebar, _: &ClickEvent, _, cx| {
                                        sidebar.browse_to(path.clone(), cx);
                                        if let Some(add) = &mut sidebar.adding {
                                            add.focus_pending = true;
                                        }
                                    }))
                            })
                            .child(name),
                    );
                }
                results = results.child(crumbs);
            } else if let Some(heading) = group.heading {
                results = results.child(
                    div()
                        .flex_none()
                        .mx(px(8.))
                        .mt(px(if group_index == 0 { 0. } else { 10. }))
                        .mb(px(4.))
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .text_color(theme.muted)
                        .child(heading),
                );
            }
            for row in &group.rows {
                results = results.child(add_row(
                    index,
                    row,
                    index == selected,
                    busy.as_deref(),
                    theme,
                    cx,
                ));
                index += 1;
            }
        }
        let loading = match add.page {
            Page::Local => typed_path(add.text()).is_none() && add.reading.contains(&add.dir),
            Page::Github => add.github.is_none(),
            _ => false,
        };
        if loading {
            results = results.child(crate::motion::loading("Loading", theme));
        } else if count == 0 {
            let empty = match add.page {
                Page::Local => "No folders here",
                Page::Github if add.github == Some(None) && add.text().trim().is_empty() => {
                    "No GitHub account connected"
                }
                _ => "No matches",
            };
            results = results.child(
                div()
                    .px(px(12.))
                    .py(px(24.))
                    .text_size(px(13.))
                    .text_color(theme.muted)
                    .child(empty),
            );
        }
        let field_focused = add.input.read(cx).focus_handle(cx).is_focused(window);
        let lead = if add.page == Page::Sources {
            crate::icons::icon(crate::icons::SEARCH, px(14.), theme.muted).into_any_element()
        } else {
            div()
                .id("project-add-back")
                .size(px(24.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .when(busy.is_none(), |back| {
                    back.cursor_pointer()
                        .hover(move |s| s.bg(theme.hover))
                        .on_click(
                            cx.listener(|sidebar, _: &ClickEvent, _, cx| sidebar.back_add(cx)),
                        )
                })
                .child(crate::icons::icon(
                    crate::icons::KIT_BACK,
                    px(16.),
                    theme.muted,
                ))
                .into_any_element()
        };
        // While a create or clone runs the field shows its text and takes no typing.
        let typed = if busy.is_some() {
            div()
                .single_line()
                .text_color(theme.text)
                .child(add.text().to_owned())
                .into_any_element()
        } else {
            add.input.clone().into_any_element()
        };
        let field = div()
            .flex_none()
            .border_b_1()
            .border_color(theme.line)
            .child(
                div()
                    .h(px(32.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(if add.page == Page::Sources { 12. } else { 4. }))
                    .pr(px(8.))
                    .mb(px(4.))
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(if field_focused {
                        theme.secondary
                    } else {
                        theme.line_strong
                    })
                    .child(lead)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TEXT_BASE))
                            .line_height(px(20.))
                            .text_color(theme.text)
                            .child(typed),
                    ),
            );
        let viewport = window.viewport_size();
        let card = div()
            .w(px(WIDTH))
            .max_w(viewport.width - px(24.))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.raised)
            .overflow_hidden()
            .shadow(vec![
                BoxShadow {
                    color: hsla(0., 0., 0., 0.12),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(2.),
                    spread_radius: px(0.),
                },
                BoxShadow {
                    color: hsla(0., 0., 0., 0.18),
                    offset: point(px(0.), px(8.)),
                    blur_radius: px(24.),
                    spread_radius: px(0.),
                },
            ])
            // A press inside the card is not a press on the scrim behind it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field)
            .child(results);
        let card = crate::motion::pop("project-add-enter", crate::motion::POP_RISE, card);
        let input_focus = add.input.read(cx).focus_handle(cx);
        let scrim = div()
            .id("project-add-scrim")
            .track_focus(&add.focus)
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .flex_col()
            .items_center()
            .pt(px(TOP))
            .bg(rgba(0x00000066))
            .occlude()
            .on_key_down(
                cx.listener(move |sidebar, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => sidebar.close_project(cx),
                        // The field is the palette's one stop.
                        "tab" => window.focus(&input_focus),
                        "backspace"
                            if sidebar
                                .adding
                                .as_ref()
                                .is_some_and(|add| add.text().is_empty()) =>
                        {
                            sidebar.backspace_add(cx)
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(|sidebar, event: &ClickEvent, _, cx| {
                if !matches!(event, ClickEvent::Keyboard(_)) {
                    sidebar.close_project(cx);
                }
            }))
            .child(card);
        Some(
            deferred(
                anchored()
                    .position_mode(AnchoredPositionMode::Window)
                    .position(point(px(0.), px(0.)))
                    .child(scrim),
            )
            .priority(5)
            .into_any_element(),
        )
    }
}

/// One palette row: the mock's kanto-search-row, two lines when its detail sits under the title.
fn add_row(
    index: usize,
    row: &Line,
    selected: bool,
    busy: Option<&str>,
    theme: Theme,
    cx: &mut Context<Sidebar>,
) -> AnyElement {
    let working = busy == Some(row.key.as_str());
    let off = row.disabled || (busy.is_some() && !working);
    let two = !row.detail.is_empty() && !row.inline;
    let icon = if working {
        crate::motion::spinner(
            ("project-add-working", index),
            theme.secondary,
            theme.motion,
        )
    } else {
        crate::icons::icon(row.icon, px(16.), theme.secondary).into_any_element()
    };
    let title = div()
        .min_w_0()
        .single_line()
        .when(off, |title| title.opacity(0.55))
        .child(row.title.clone());
    let text = if two {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(title)
            .child(
                div()
                    .min_w_0()
                    .single_line()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(theme.muted)
                    .child(row.detail.clone()),
            )
    } else {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(title.flex_1())
            .when(!row.detail.is_empty(), |text| {
                text.child(
                    div()
                        .flex_none()
                        .max_w(gpui::relative(0.6))
                        .single_line()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(row.detail.clone()),
                )
            })
    };
    div()
        .id(("project-add-row", index))
        .w_full()
        .min_h(px(31.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(8.))
        .py(px(if two { 7. } else { 5. }))
        .rounded(px(10.))
        .text_size(px(14.))
        .line_height(px(21.))
        .text_color(if selected {
            theme.text
        } else {
            theme.secondary
        })
        .when(selected, |row| row.bg(theme.selected))
        .when(!off, |row| row.cursor_pointer())
        .on_mouse_move(
            cx.listener(move |sidebar, _: &gpui::MouseMoveEvent, _, cx| {
                if let Some(add) = sidebar
                    .adding
                    .as_mut()
                    .filter(|add| add.highlighted != index)
                {
                    add.highlighted = index;
                    cx.notify();
                }
            }),
        )
        .on_click(
            cx.listener(move |sidebar, _: &ClickEvent, _, cx| sidebar.activate_add(index, cx)),
        )
        .child(
            div()
                .size(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                // Two-line rows keep the icon on the title: as tall as both lines, icon at the top.
                .when(two, |icon| icon.h(px(40.)).items_start().pt(px(2.)))
                .when(off, |icon| icon.opacity(0.55))
                .child(icon),
        )
        .child(text)
        .when(row.checked, |el| {
            el.child(crate::icons::icon(
                crate::icons::KIT_CHECK,
                px(14.),
                theme.muted,
            ))
        })
        .when(row.next, |el| {
            el.child(crate::icons::icon(
                crate::icons::KIT_RIGHT,
                px(14.),
                theme.muted,
            ))
        })
        .into_any_element()
}
