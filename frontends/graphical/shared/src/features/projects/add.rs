//! Add project: a palette with four sources (New project, Local folder, Git
//! URL, GitHub repository), each opening its own page in the same dialog.
use super::{catalog, key, select_value, selected_value, submit, Intent};
use crate::features::{run_view, settings::kit::SkIcon};
use crate::models::AppState;
use dioxus::prelude::*;
use kanto_client::projects::ProjectConnection;
use kanto_contracts::projects::{
    CloneProject, DirectoryListing, GithubRepoPage, NewProjectFolder, ProjectTarget,
};

/// Pages of the connected GitHub account's repositories read at most.
const GITHUB_PAGES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Sources,
    New,
    Local,
    Url,
    Github,
}

impl Page {
    fn placeholder(self) -> &'static str {
        match self {
            Page::Sources => "Search sources and projects…",
            Page::New => "Project name",
            Page::Local => "Filter folders, or type a path",
            Page::Url => "https://github.com/owner/repo.git",
            Page::Github => "owner/repo",
        }
    }
    fn index(self) -> usize {
        self as usize
    }
}

/// The folder browser picks a project, or where a new one goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Picking {
    Project,
    Parent,
}

#[derive(Clone, PartialEq)]
enum Act {
    Go(Page),
    Browse(Picking, Option<String>),
    /// A new folder `folder` in `parent`, made a Git repository, then opened.
    Create {
        title: String,
        parent: String,
        folder: String,
    },
    Enter(String),
    PickFolder(String),
    PickParent(String),
    Clone {
        url: String,
        name: String,
    },
    Select(String),
    Nothing,
}

#[derive(Clone, PartialEq)]
struct Row {
    key: String,
    icon: &'static str,
    title: String,
    detail: Option<String>,
    inline: bool,
    checked: bool,
    next: bool,
    disabled: bool,
    act: Act,
}

impl Row {
    fn new(key: impl Into<String>, icon: &'static str, title: impl Into<String>, act: Act) -> Self {
        Self {
            key: key.into(),
            icon,
            title: title.into(),
            detail: None,
            inline: false,
            checked: false,
            next: false,
            disabled: false,
            act,
        }
    }
    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into()).filter(|d: &String| !d.is_empty());
        self
    }
}

struct Group {
    heading: Option<&'static str>,
    crumbs: bool,
    rows: Vec<Row>,
}

/// A folder name from a project name: lower case, safe characters, 64 at most.
pub(crate) fn folder_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(64).collect()
}

fn clean_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.len() > 1 {
        trimmed.trim_end_matches('/').to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// A path someone typed: from / or home, with no parent hops or control characters.
pub(crate) fn typed_path(text: &str) -> Option<String> {
    let path = clean_path(text);
    ((path == "~" || path.starts_with('/') || path.starts_with("~/"))
        && !path.split('/').any(|part| part == "..")
        && !path.chars().any(char::is_control))
    .then_some(path)
}

fn join_path(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", parent.trim_end_matches('/'))
    }
}

fn base_name(path: &str) -> String {
    path.split('/')
        .filter(|part| !part.is_empty())
        .next_back()
        .unwrap_or(path)
        .to_owned()
}

/// `owner/repo` as typed, or none.
pub(crate) fn owner_repo(text: &str) -> Option<String> {
    let text = text.trim();
    let (owner, repo) = text.split_once('/')?;
    let owner_ok =
        !owner.is_empty() && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let repo_ok = !repo.is_empty()
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    (owner_ok && repo_ok).then(|| text.to_owned())
}

/// The repository name a Git link points at, or none when Git can't clone it.
pub(crate) fn repository_from_url(url: &str) -> Option<String> {
    let text = url.trim();
    let rest = ["https://", "http://", "ssh://"]
        .iter()
        .find_map(|scheme| text.strip_prefix(scheme))
        .and_then(|rest| rest.split_once('/').map(|(_, path)| path))
        .or_else(|| {
            text.strip_prefix("git@")
                .and_then(|rest| rest.split_once(':').map(|(_, path)| path))
        })?;
    if rest.chars().any(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    (parts.len() >= 2
        && parts.iter().all(|part| {
            part.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        }))
    .then(|| parts[parts.len() - 1].to_owned())
}

/// Home-relative paths in absolute form, for comparing with saved projects.
fn absolute(home: Option<&str>, path: &str) -> String {
    match (home, path.strip_prefix('~')) {
        (Some(home), Some(rest)) => clean_path(&format!("{home}{rest}")),
        _ => clean_path(path),
    }
}

async fn browse(
    source: run_view::Source,
    path: Option<String>,
) -> Option<Result<DirectoryListing, ()>> {
    source.revalidate_runtime().await.ok()?;
    let listing = source.owner_endpoint().ok()?.browse_folders(path).await;
    source.runtime_current().then(|| listing.map_err(|_| ()))
}

/// Rendered by the root modal layer. `start` is the page it opens on.
#[component]
pub(crate) fn AddProjectDialog(
    app: Signal<AppState>,
    start: Page,
    mobile: bool,
    on_close: EventHandler<()>,
) -> Element {
    let mut page = use_signal(|| start);
    let mut texts = use_signal(|| [const { String::new() }; 5]);
    let mut dir = use_signal(|| None::<String>);
    let mut browse_start = use_signal(|| None::<String>);
    let mut picking = use_signal(|| Picking::Project);
    let mut parent = use_signal(|| None::<String>);
    let mut highlighted = use_signal(|| 0_usize);
    let mut busy = use_signal(|| None::<String>);
    // The new folder is being made; its open has not been asked yet.
    let mut making = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut closed = use_signal(|| false);
    // Opening reads the project lists again, so what another device added
    // shows as added here. The rows wait while it reads.
    use_hook(move || submit(app, Intent::Refresh, || {}));

    // Home, and where new and cloned projects go: ~/projects when it exists.
    let home = use_resource(move || {
        let source = run_view::capture(app);
        async move { browse(source, None).await.and_then(Result::ok) }
    });
    let (home_path, projects_home) = match &*home.read() {
        Some(Some(listing)) => (
            Some(listing.path.clone()),
            if listing.folders.iter().any(|f| f.name == "projects") {
                "~/projects".to_owned()
            } else {
                "~".to_owned()
            },
        ),
        _ => (None, "~/projects".to_owned()),
    };
    let parent_dir = parent().unwrap_or_else(|| projects_home.clone());
    let listing = use_resource(move || {
        let on = page() == Page::Local;
        let path = dir();
        let source = run_view::capture(app);
        async move {
            if !on {
                return None;
            }
            browse(source, path).await
        }
    });
    let github = use_resource(move || {
        let on = page() == Page::Github;
        let source = run_view::capture(app);
        async move {
            if !on {
                return None;
            }
            source.revalidate_runtime().await.ok()?;
            let endpoint = source.owner_endpoint().ok()?.clone();
            let mut all = GithubRepoPage {
                account: None,
                repos: Vec::new(),
                next_page: Some(1),
            };
            while let Some(number) = all.next_page.filter(|n| *n <= GITHUB_PAGES) {
                let Ok(next) = endpoint.github_repos(number).await else {
                    break;
                };
                all.account = next.account;
                all.repos.extend(next.repos);
                all.next_page = next.next_page;
            }
            source.runtime_current().then_some(all)
        }
    });

    let state = app.read();
    let pending = state.projects.pending.is_some();
    let projects = catalog(&state);
    let current = selected_value(&state);
    drop(state);
    let working = pending || busy().is_some();
    let home_ref = home_path.as_deref();
    let project_at = |path: &str| {
        let wanted = absolute(home_ref, path);
        projects.iter().find(|p| {
            p.location
                .as_deref()
                .is_some_and(|location| absolute(home_ref, location) == wanted)
        })
    };
    let text = texts.read()[page().index()].clone();
    let needle = text.trim().to_lowercase();
    let busy_key = busy();
    let clone_row = |key: String, name: String, title: String, detail: String, url: String| {
        let target = join_path(&projects_home, &name);
        if let Some(existing) = project_at(&target) {
            return Row::new(
                key,
                "folder",
                format!("Open {}", existing.title),
                Act::Select(super::key(existing)),
            )
            .detail(target);
        }
        let github = key.starts_with("gh:");
        let title = if busy_key.as_deref() == Some(key.as_str()) {
            format!("Cloning {name}…")
        } else {
            title
        };
        let mut row = Row::new(
            key,
            if github { "github" } else { "download" },
            title,
            Act::Clone { url, name },
        )
        .detail(detail);
        row.inline = github;
        row
    };

    let listed = listing.read().clone().flatten();
    let groups: Vec<Group> = match page() {
        Page::Sources => {
            let sources = [
                (
                    Page::New,
                    "folder-plus",
                    "New project",
                    "Start a fresh folder with Git",
                ),
                (
                    Page::Local,
                    "folder-open",
                    "Local folder",
                    "Pick a folder on this machine",
                ),
                (Page::Url, "link", "Git URL", "Clone from any Git link"),
                (
                    Page::Github,
                    "github",
                    "GitHub repository",
                    "Clone owner/repo from GitHub",
                ),
            ];
            let shown: Vec<Row> = sources
                .into_iter()
                .filter(|(_, _, title, detail)| {
                    format!("{title} {detail}").to_lowercase().contains(&needle)
                })
                .map(|(target, icon, title, detail)| {
                    let act = if target == Page::Local {
                        Act::Browse(Picking::Project, None)
                    } else {
                        Act::Go(target)
                    };
                    Row::new(format!("{target:?}"), icon, title, act).detail(detail)
                })
                .collect();
            let mut groups = Vec::new();
            if !shown.is_empty() {
                groups.push(Group {
                    heading: Some("Sources"),
                    crumbs: false,
                    rows: shown,
                });
            }
            if !needle.is_empty() {
                let rows: Vec<Row> = projects
                    .iter()
                    .filter(|p| {
                        format!("{} {}", p.title, p.location.as_deref().unwrap_or_default())
                            .to_lowercase()
                            .contains(&needle)
                    })
                    .map(|p| {
                        let mut row = Row::new(
                            format!("p:{}", key(p)),
                            "folder",
                            p.title.clone(),
                            Act::Select(key(p)),
                        )
                        .detail(p.location.clone().unwrap_or_default());
                        row.inline = true;
                        row.checked = key(p) == current;
                        row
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
            let target = join_path(&parent_dir, &slug);
            let name = text.trim().to_owned();
            let title = if busy_key.as_deref() == Some("create") {
                format!("Creating {name}…")
            } else if slug.is_empty() {
                "Create project".to_owned()
            } else {
                format!("Create {name}")
            };
            let mut create = Row::new(
                "create",
                "folder-plus",
                title,
                Act::Create {
                    title: name,
                    parent: parent_dir.clone(),
                    folder: slug.clone(),
                },
            )
            .detail(if slug.is_empty() {
                "Type a name".to_owned()
            } else {
                target.clone()
            });
            create.disabled = slug.is_empty() || project_at(&target).is_some();
            let mut location = Row::new(
                "where",
                "folder",
                "Location",
                Act::Browse(Picking::Parent, Some(parent_dir.clone())),
            )
            .detail(parent_dir.clone());
            location.next = true;
            vec![Group {
                heading: Some("New project"),
                crumbs: false,
                rows: vec![create, location],
            }]
        }
        Page::Local => {
            if let Some(typed) = typed_path(&text) {
                vec![Group {
                    heading: None,
                    crumbs: true,
                    rows: vec![Row::new(
                        "go",
                        "folder-open",
                        format!("Go to {typed}"),
                        Act::Enter(typed),
                    )],
                }]
            } else if let Some(Ok(listing)) = &listed {
                let mut rows = Vec::new();
                // Home and the root aren't projects; they're only places to browse from.
                let pickable = picking() == Picking::Parent
                    || (listing.parent.is_some() && listing.path != "/");
                if pickable {
                    rows.push(if picking() == Picking::Parent {
                        Row::new(
                            "pick",
                            "folder-plus",
                            "Create it here",
                            Act::PickParent(listing.path.clone()),
                        )
                        .detail(listing.path.clone())
                    } else {
                        let title = match project_at(&listing.path) {
                            Some(existing) => format!("Open {}", existing.title),
                            None => format!("Add {}", base_name(&listing.path)),
                        };
                        Row::new("pick", "plus", title, Act::PickFolder(listing.path.clone()))
                            .detail(listing.path.clone())
                    });
                }
                for folder in listing
                    .folders
                    .iter()
                    .filter(|f| f.name.to_lowercase().contains(&needle))
                {
                    let mut row = Row::new(
                        format!("d:{}", folder.path),
                        "folder",
                        folder.name.clone(),
                        Act::Enter(folder.path.clone()),
                    )
                    .detail(if project_at(&folder.path).is_some() {
                        "Added"
                    } else {
                        ""
                    });
                    row.inline = true;
                    row.next = true;
                    rows.push(row);
                }
                vec![Group {
                    heading: None,
                    crumbs: true,
                    rows,
                }]
            } else {
                vec![Group {
                    heading: None,
                    crumbs: true,
                    rows: Vec::new(),
                }]
            }
        }
        Page::Url => {
            let row = match repository_from_url(&text) {
                Some(name) => clone_row(
                    "url".into(),
                    name.clone(),
                    format!("Clone {name}"),
                    format!("Into {}", join_path(&projects_home, &name)),
                    text.trim().to_owned(),
                ),
                None => {
                    let mut row = Row::new("url", "download", "Clone", Act::Nothing)
                        .detail("Paste a Git link");
                    row.disabled = true;
                    row
                }
            };
            vec![Group {
                heading: Some("Git URL"),
                crumbs: false,
                rows: vec![row],
            }]
        }
        Page::Github => {
            let typed = owner_repo(&text);
            let repos = github.read().clone().flatten();
            let mut rows: Vec<Row> = repos
                .iter()
                .flat_map(|page| page.repos.iter())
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
                    clone_row(
                        format!("gh:{}", repo.full_name),
                        base_name(&repo.full_name),
                        repo.full_name.clone(),
                        repo.description.clone().unwrap_or_default(),
                        repo.clone_url.clone(),
                    )
                })
                .collect();
            if let Some(typed) = typed {
                let listed = repos
                    .iter()
                    .flat_map(|page| page.repos.iter())
                    .any(|repo| repo.full_name.eq_ignore_ascii_case(&typed));
                if !listed {
                    let name = base_name(&typed);
                    rows.insert(
                        0,
                        clone_row(
                            format!("gh:{typed}"),
                            name.clone(),
                            typed.clone(),
                            format!("Clone into {}", join_path(&projects_home, &name)),
                            format!("https://github.com/{typed}.git"),
                        ),
                    );
                }
            }
            vec![Group {
                heading: Some("GitHub repositories"),
                crumbs: false,
                rows,
            }]
        }
    };
    let rows: Vec<Row> = groups.iter().flat_map(|g| g.rows.iter().cloned()).collect();
    let selected = highlighted().min(rows.len().saturating_sub(1));
    let crumbs: Vec<(String, String)> = match &listed {
        Some(Ok(listing)) => {
            let (root, rest, base) = match home_ref.and_then(|home| listing.path.strip_prefix(home))
            {
                Some(rest) => (
                    "~".to_owned(),
                    rest.to_owned(),
                    home_ref.unwrap_or_default().to_owned(),
                ),
                None => ("/".to_owned(), listing.path.clone(), String::new()),
            };
            let mut out = vec![(
                root.clone(),
                if base.is_empty() {
                    "/".to_owned()
                } else {
                    base.clone()
                },
            )];
            let mut path = base;
            for part in rest.split('/').filter(|p| !p.is_empty()) {
                path = join_path(if path.is_empty() { "/" } else { &path }, part);
                out.push((part.to_owned(), path.clone()));
            }
            out
        }
        _ => Vec::new(),
    };
    let listing_path = match &listed {
        Some(Ok(listing)) => Some(listing.path.clone()),
        _ => None,
    };
    let listing_parent = match &listed {
        Some(Ok(listing)) => listing.parent.clone(),
        _ => None,
    };
    let local_failed = matches!(listed, Some(Err(())));
    let loaded = match page() {
        Page::Local => listed.is_some(),
        Page::Github => github.read().is_some(),
        _ => true,
    };
    let no_account = page() == Page::Github
        && github
            .read()
            .as_ref()
            .and_then(|r| r.as_ref())
            .is_some_and(|page| page.account.is_none());

    let mut go = move |next: Page| {
        page.set(next);
        highlighted.set(0);
        error.set(None);
    };
    let mut close = move || {
        if !closed() {
            closed.set(true);
            on_close.call(());
        }
    };
    let open_target = move |target: ProjectTarget| {
        submit(app, Intent::Open(target), move || {
            busy.set(None);
            close();
        });
    };
    let mut back = move || {
        if working {
            return;
        }
        if page() == Page::Local && picking() == Picking::Parent {
            picking.set(Picking::Project);
            go(Page::New);
        } else {
            go(Page::Sources);
        }
    };
    let activate = use_callback(move |row: Row| {
        if row.disabled || working {
            return;
        }
        match row.act {
            Act::Go(next) => go(next),
            Act::Browse(mode, start) => {
                picking.set(mode);
                dir.set(start.clone());
                browse_start.set(start);
                texts.write()[Page::Local.index()].clear();
                go(Page::Local);
            }
            Act::Create {
                title,
                parent,
                folder,
            } => {
                busy.set(Some("create".into()));
                making.set(true);
                error.set(None);
                let source = run_view::capture(app);
                spawn(async move {
                    let made = match source.owner_endpoint() {
                        Ok(endpoint) => endpoint
                            .new_project_folder(NewProjectFolder {
                                parent,
                                name: folder,
                            })
                            .await
                            .ok(),
                        Err(_) => None,
                    };
                    making.set(false);
                    if closed() {
                        return;
                    }
                    match made {
                        Some(path) => open_target(ProjectTarget::Directory(path)),
                        None => {
                            busy.set(None);
                            error.set(Some(format!("Couldn't create {title}.")));
                        }
                    }
                });
            }
            Act::Enter(path) => {
                dir.set(Some(path));
                texts.write()[Page::Local.index()].clear();
                highlighted.set(0);
            }
            Act::PickFolder(path) => {
                busy.set(Some(row.key));
                open_target(ProjectTarget::Directory(path));
            }
            Act::PickParent(path) => {
                parent.set(Some(path));
                picking.set(Picking::Project);
                go(Page::New);
            }
            Act::Clone { url, name } => {
                busy.set(Some(row.key));
                error.set(None);
                let source = run_view::capture(app);
                let parent = projects_home.clone();
                spawn(async move {
                    let cloned = match source.owner_endpoint() {
                        Ok(endpoint) => endpoint
                            .clone_project(CloneProject {
                                url,
                                parent,
                                name: Some(name.clone()),
                            })
                            .await
                            .ok(),
                        Err(_) => None,
                    };
                    if closed() {
                        return;
                    }
                    match cloned {
                        Some(path) => open_target(ProjectTarget::Directory(path)),
                        None => {
                            busy.set(None);
                            error.set(Some(format!("Couldn't clone {name}.")));
                        }
                    }
                });
            }
            Act::Select(value) => {
                select_value(app, value, move || close());
            }
            Act::Nothing => {}
        }
    });
    // An open or create the runtime refused leaves its one toast; the rows wake up.
    use_effect(move || {
        let pending = app.read().projects.pending.is_some();
        let key = busy.peek().clone();
        if !pending
            && !*making.peek()
            && key.as_deref().is_some_and(|k| k == "create" || k == "pick")
        {
            busy.set(None);
        }
    });
    let placeholder = page().placeholder();
    let key_rows = rows.clone();
    let key_text = text.clone();
    let label = placeholder.trim_end_matches('…');

    rsx! {
        document::Stylesheet { href: asset!("/assets/project-add.css") }
        div {
            class: "kanto-search project-add",
            role: "dialog",
            aria_modal: "true",
            aria_label: "Add project",
            aria_busy: "{working}",
            onclick: move |event| event.stop_propagation(),
            onkeydown: move |event: KeyboardEvent| {
                if event.is_composing() {
                    return;
                }
                match event.key() {
                    Key::Escape => {
                        event.prevent_default();
                        event.stop_propagation();
                        close();
                    }
                    Key::ArrowUp | Key::ArrowDown if !key_rows.is_empty() => {
                        event.prevent_default();
                        let down = event.key() == Key::ArrowDown;
                        let next = if down { (selected + 1).min(key_rows.len() - 1) } else { selected.saturating_sub(1) };
                        highlighted.set(next);
                    }
                    Key::Enter => {
                        event.prevent_default();
                        if let Some(row) = key_rows.get(selected).cloned() {
                            activate.call(row);
                        }
                    }
                    Key::Backspace if key_text.is_empty() && page() != Page::Sources => {
                        event.prevent_default();
                        let up = listing_parent.clone();
                        if page() == Page::Local && dir() != browse_start() && up.is_some() {
                            dir.set(up);
                            highlighted.set(0);
                        } else {
                            back();
                        }
                    }
                    _ => {}
                }
            },
            div { class: "kanto-search-input-row",
                if page() != Page::Sources {
                    button { class: "project-add-back", r#type: "button", aria_label: "Back", disabled: working,
                        onclick: move |_| back(),
                        SkIcon { name: "back", size: 16 }
                    }
                }
                input {
                    class: "kanto-search-input",
                    r#type: "text",
                    role: "combobox",
                    aria_label: "{label}",
                    aria_autocomplete: "list",
                    aria_expanded: "true",
                    aria_controls: "project-add-rows",
                    aria_activedescendant: (!rows.is_empty()).then(|| format!("project-add-row-{selected}")),
                    placeholder: "{placeholder}",
                    autofocus: true,
                    disabled: working,
                    value: "{text}",
                    oninput: move |event: FormEvent| {
                        texts.write()[page().index()] = event.value();
                        highlighted.set(0);
                        error.set(None);
                    },
                }
                if mobile {
                    button { class: "kanto-search-close", r#type: "button", aria_label: "Close add project",
                        onclick: move |_| close(),
                        "Close"
                    }
                }
            }
            div { class: "kanto-search-results", id: "project-add-rows", role: "listbox", aria_label: "Add project",
                for (group_index, group) in groups.into_iter().enumerate() {
                    div { key: "{group_index}", role: "presentation",
                        if group.crumbs {
                            div { class: "project-add-crumbs", role: "presentation",
                                for (index, (name, path)) in crumbs.iter().cloned().enumerate() {
                                    if index > 0 {
                                        span { class: "project-add-slash", aria_hidden: "true", "/" }
                                    }
                                    button { r#type: "button", tabindex: "-1",
                                        disabled: listing_path.as_deref() == Some(path.as_str()) || working,
                                        onclick: move |_| {
                                            dir.set(Some(path.clone()));
                                            texts.write()[Page::Local.index()].clear();
                                            highlighted.set(0);
                                        },
                                        "{name}"
                                    }
                                }
                            }
                        } else if let Some(heading) = group.heading {
                            h2 { class: "kanto-search-heading", role: "presentation", "{heading}" }
                        }
                        for row in group.rows {
                            {
                                let index = rows.iter().position(|r| r.key == row.key).unwrap_or(0);
                                let two = row.detail.is_some() && !row.inline;
                                let spinning = busy_key.as_deref() == Some(row.key.as_str());
                                let inactive = row.disabled || (working && !spinning);
                                let clicked = row.clone();
                                rsx! {
                                    button {
                                        key: "{row.key}",
                                        class: if two { "kanto-search-row project-add-row two" } else { "kanto-search-row project-add-row" },
                                        id: "project-add-row-{index}",
                                        r#type: "button",
                                        role: "option",
                                        aria_selected: "{index == selected}",
                                        aria_disabled: "{inactive}",
                                        tabindex: "-1",
                                        onpointerenter: move |event: PointerEvent| {
                                            if event.pointer_type() != "touch" {
                                                highlighted.set(index);
                                            }
                                        },
                                        onclick: move |_| activate.call(clicked.clone()),
                                        span { class: "project-add-icon",
                                            if spinning {
                                                span { class: "k-spinner", role: "status", aria_label: "Working" }
                                            } else if row.icon == "github" {
                                                svg { view_box: "0 0 24 24", width: "16", height: "16", "aria-hidden": "true", fill: "currentColor",
                                                    path { d: "M12 .5a11.5 11.5 0 0 0-3.64 22.41c.58.1.79-.25.79-.56v-2c-3.2.7-3.88-1.37-3.88-1.37-.53-1.33-1.28-1.69-1.28-1.69-1.05-.71.08-.7.08-.7 1.16.08 1.77 1.19 1.77 1.19 1.03 1.77 2.7 1.26 3.36.96.1-.75.4-1.26.73-1.55-2.55-.29-5.24-1.28-5.24-5.69 0-1.26.45-2.28 1.19-3.09-.12-.29-.52-1.46.11-3.05 0 0 .97-.31 3.17 1.18a10.9 10.9 0 0 1 5.77 0c2.2-1.49 3.17-1.18 3.17-1.18.63 1.59.23 2.76.11 3.05.74.81 1.19 1.83 1.19 3.09 0 4.42-2.69 5.39-5.26 5.68.41.36.78 1.06.78 2.14v3.17c0 .31.21.67.8.56A11.5 11.5 0 0 0 12 .5Z" }
                                                }
                                            } else {
                                                SkIcon { name: row.icon.to_string(), size: 16 }
                                            }
                                        }
                                        if two {
                                            span { class: "project-add-text",
                                                span { class: "kanto-search-title", "{row.title}" }
                                                span { class: "project-add-detail", {row.detail.clone().unwrap_or_default()} }
                                            }
                                        } else {
                                            span { class: "kanto-search-title", "{row.title}" }
                                            if let Some(detail) = row.detail.clone() {
                                                span { class: "project-add-inline", "{detail}" }
                                            }
                                        }
                                        if row.checked { SkIcon { name: "check", size: 14 } }
                                        if row.next { SkIcon { name: "right", size: 14 } }
                                    }
                                }
                            }
                        }
                    }
                }
                if loaded && rows.is_empty() {
                    p { class: "kanto-search-empty", role: "status",
                        if local_failed {
                            "Couldn't open this folder"
                        } else if no_account {
                            "No GitHub account connected"
                        } else if page() == Page::Local {
                            "No folders here"
                        } else {
                            "No matches"
                        }
                    }
                }
                if let Some(message) = error() {
                    p { class: "kanto-search-message error", role: "alert", "{message}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_names_paths_and_links_read_as_the_mock_reads_them() {
        assert_eq!(folder_name("  My New App! "), "my-new-app");
        assert_eq!(folder_name("***"), "");
        assert_eq!(typed_path("~/code/"), Some("~/code".into()));
        assert_eq!(typed_path("/srv"), Some("/srv".into()));
        assert_eq!(typed_path("code"), None);
        assert_eq!(typed_path("~/a/../b"), None);
        assert_eq!(
            owner_repo("rust-lang/cargo"),
            Some("rust-lang/cargo".into())
        );
        assert_eq!(owner_repo("cargo"), None);
        assert_eq!(
            repository_from_url("https://github.com/o/r.git"),
            Some("r".into())
        );
        assert_eq!(
            repository_from_url("git@github.com:o/repo-x"),
            Some("repo-x".into())
        );
        assert_eq!(repository_from_url("https://github.com/only"), None);
        assert_eq!(repository_from_url("not a link"), None);
        assert_eq!(join_path("/", "a"), "/a");
        assert_eq!(join_path("~/projects", "a"), "~/projects/a");
        assert_eq!(
            absolute(Some("/home/me"), "~/projects/a"),
            "/home/me/projects/a"
        );
    }

    #[test]
    fn the_dialog_opens_on_the_four_sources() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            rsx! { AddProjectDialog { app, start: Page::Sources, mobile: false, on_close: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("aria-label=\"Add project\""));
        for source in [
            "New project",
            "Local folder",
            "Git URL",
            "GitHub repository",
        ] {
            assert!(html.contains(source), "{source}");
        }
        assert!(html.contains("Search sources and projects…"));
        assert!(!html.contains("project-add-back"));
    }
}
