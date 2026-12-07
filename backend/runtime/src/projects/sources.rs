//! Where a new project comes from: a folder under home, a fresh folder with
//! git, a git clone, or a repository of the signed-in GitHub account. Nothing
//! here registers a project; the app opens the chosen, new or cloned folder
//! with `open_project` afterwards.
use super::selection::InvalidProjectInput;
use crate::identity::caller::AuthenticatedCaller;
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::{
    BrowsedFolder, CloneProject, DirectoryListing, GithubRepoPage, NewProjectFolder,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Folders one listing returns, and entries it reads to find them.
const MAX_FOLDERS: usize = 500;
const MAX_ENTRIES: usize = 5000;
const CLONE_TIMEOUT: Duration = Duration::from_secs(600);
const INIT_TIMEOUT: Duration = Duration::from_secs(60);
const GITHUB: &str = "github_copilot";

fn invalid(message: &str) -> anyhow::Error {
    InvalidProjectInput(message.into()).into()
}

fn home() -> Result<PathBuf> {
    let home = dirs::home_dir().context("This machine's home directory is unavailable.")?;
    Ok(std::fs::canonicalize(home)?)
}

/// The real folder `path` names (absolute or `~/`; none means home), refused
/// unless it is home or inside it after following links.
fn inside_home(home: &Path, path: Option<&str>) -> Result<PathBuf> {
    let Some(path) = path.map(str::trim).filter(|path| !path.is_empty()) else {
        return Ok(home.to_owned());
    };
    let resolved = super::selection::resolve_directory(path)?;
    let path = Path::new(&resolved);
    if !path.is_absolute() {
        return Err(invalid("Choose a folder in your home folder."));
    }
    let real = std::fs::canonicalize(path)
        .map_err(|_| invalid("That folder does not exist on this machine."))?;
    if !real.starts_with(home) {
        return Err(invalid("Choose a folder in your home folder."));
    }
    if !real.is_dir() {
        return Err(invalid("That is not a folder."));
    }
    Ok(real)
}

fn utf8(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("Folder names must be UTF-8."))
}

/// Folders directly inside `path`, by name. Hidden folders and links are left
/// out, so a listing never leads outside home; files are never read.
pub(crate) fn list_folders(home: &Path, path: Option<&str>) -> Result<DirectoryListing> {
    let dir = inside_home(home, path)?;
    let mut folders = Vec::new();
    let mut truncated = false;
    for (read, entry) in std::fs::read_dir(&dir)?.enumerate() {
        if read == MAX_ENTRIES || folders.len() == MAX_FOLDERS {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let path = entry.path();
        let Some(display) = path.to_str().filter(|path| path.len() <= 4096) else {
            continue;
        };
        folders.push(BrowsedFolder {
            git: std::fs::symlink_metadata(path.join(".git")).is_ok(),
            path: display.to_owned(),
            name,
        });
    }
    folders.sort_unstable_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    let parent = if dir == home {
        None
    } else {
        dir.parent().map(utf8).transpose()?
    };
    Ok(DirectoryListing {
        path: utf8(&dir)?,
        parent,
        folders,
        truncated,
    })
}

pub async fn browse(
    caller: &AuthenticatedCaller,
    path: Option<String>,
) -> Result<DirectoryListing> {
    caller.verify().await?;
    ensure!(
        caller.principal().is_admin(),
        "Administrator access is required."
    );
    let listing =
        tokio::task::spawn_blocking(move || list_folders(&home()?, path.as_deref())).await??;
    caller.verify().await?;
    Ok(listing)
}

/// The URL's repository name: the last path part without `.git`.
fn repository_name(url: &str) -> &str {
    url.trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit(['/', ':'])
        .next()
        .unwrap_or_default()
}

/// The checked URL and the new folder it clones into. The folder must not exist yet.
pub(crate) fn clone_target(home: &Path, request: &CloneProject) -> Result<(String, PathBuf)> {
    let url = request.url.trim();
    if !(url.starts_with("https://") || url.starts_with("ssh://") || url.starts_with("git@"))
        || url.len() > 2048
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid("Use an https or ssh git URL."));
    }
    if crate::skills::embeds_credentials(url) {
        return Err(invalid(
            "The URL contains a password or token. Use an ssh URL or a git credential helper instead.",
        ));
    }
    let name = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| repository_name(url));
    Ok((url.to_owned(), new_target(home, &request.parent, name)?))
}

/// The folder `name` inside `parent` (under home), which must not exist yet.
fn new_target(home: &Path, parent: &str, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || name.len() > 255
        || name.starts_with(['.', '-'])
        || name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control())
    {
        return Err(invalid(
            "Choose a folder name without slashes that does not start with a dot.",
        ));
    }
    let target = inside_home(home, Some(parent))?.join(name);
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err(already_there());
    }
    Ok(target)
}

fn already_there() -> anyhow::Error {
    invalid("A folder with that name is already there. Choose another name.")
}

/// Make the new empty folder. Creating it is the check: a folder or file that
/// appeared since `new_target` is never written into.
pub(crate) fn make_new_folder(home: &Path, request: &NewProjectFolder) -> Result<PathBuf> {
    let target = new_target(home, &request.parent, request.name.trim())?;
    match std::fs::create_dir(&target) {
        Ok(()) => Ok(target),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(already_there()),
        Err(error) => Err(error).context("The folder could not be made."),
    }
}

/// Make a new folder under home, run `git init` in it and return its path. A
/// failed init leaves no folder behind.
pub async fn new_folder(caller: &AuthenticatedCaller, request: NewProjectFolder) -> Result<String> {
    caller.verify().await?;
    ensure!(
        caller.principal().is_admin(),
        "Administrator access is required."
    );
    let target = tokio::task::spawn_blocking(move || make_new_folder(&home()?, &request)).await??;
    let initialized = run_init(&target).await;
    if initialized.is_err() {
        // This call made the folder a moment ago, so it is its own to remove.
        let removed = target.clone();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(removed)).await;
    }
    initialized?;
    caller.verify().await?;
    utf8(&target)
}

async fn run_init(target: &Path) -> Result<()> {
    let output = tokio::time::timeout(
        INIT_TIMEOUT,
        tokio::process::Command::new("git")
            .args(["init", "--quiet", "--"])
            .arg(target)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("git init took too long.")?
    .context("git could not be started on this machine.")?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!(
            "git could not set up the folder: {}",
            reason.lines().last().unwrap_or("unknown error").trim()
        );
    }
    Ok(())
}

/// Clone into a new folder under home and return its path. A failed or timed
/// out clone leaves no folder behind.
pub async fn clone(caller: &AuthenticatedCaller, request: CloneProject) -> Result<String> {
    caller.verify().await?;
    ensure!(
        caller.principal().is_admin(),
        "Administrator access is required."
    );
    let (url, target) =
        tokio::task::spawn_blocking(move || clone_target(&home()?, &request)).await??;
    let cloned = run_clone(&url, &target).await;
    if cloned.is_err() && std::fs::symlink_metadata(&target).is_ok() {
        // The folder did not exist before this clone, so it is the clone's own.
        let removed = target.clone();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(removed)).await;
    }
    cloned?;
    caller.verify().await?;
    utf8(&target)
}

async fn run_clone(url: &str, target: &Path) -> Result<()> {
    let mut clone = tokio::process::Command::new("git");
    clone
        .args(["clone", "--quiet", "--", url])
        .arg(target)
        // Prompts would hang the daemon, and other transports such as ext:: run commands.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https:ssh")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    clone.process_group(0);
    let child = clone
        .spawn()
        .context("git could not be started on this machine.")?;
    #[cfg(unix)]
    let mut group = crate::skills::store::ProcessGroup(
        child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32)),
    );
    let output = tokio::time::timeout(CLONE_TIMEOUT, child.wait_with_output())
        .await
        .context("Cloning the repository took too long.")?;
    // Git finished on its own, so its group is left alone.
    #[cfg(unix)]
    {
        group.0 = None;
    }
    let output = output.context("git could not be started on this machine.")?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!(
            "git could not clone that repository: {}",
            reason.lines().last().unwrap_or("unknown error").trim()
        );
    }
    Ok(())
}

/// One page (from 1) of the connected GitHub account's repositories. With no
/// GitHub account connected the page is empty and `account` is none.
pub async fn github_repos(caller: &AuthenticatedCaller, page: u32) -> Result<GithubRepoPage> {
    caller.verify().await?;
    ensure!((1..=100).contains(&page), "Invalid repository page.");
    let resources = caller.resources();
    let database = &resources.store.database;
    let principal = caller.principal().user_id();
    let Some(account) =
        crate::providers::accounts::scoped::owned_accounts(database, principal, GITHUB)
            .await?
            .into_iter()
            .find(|account| account.enabled && account.credential_present)
    else {
        return Ok(GithubRepoPage {
            account: None,
            repos: Vec::new(),
            next_page: None,
        });
    };
    let custody = &resources.credentials;
    let raw = {
        let _operations = custody.operations().lock().await;
        crate::credentials::service::credential(database, custody.store(), &account.id).await?
    }
    .ok_or_else(|| anyhow::anyhow!("Sign in to GitHub again to list its repositories."))?;
    let token = crate::providers::adapters::github_copilot::github_token(&raw)?;
    let adapter =
        crate::providers::adapters::account_adapter(database, GITHUB, Some(&account.id)).await?;
    let capture =
        crate::configuration::network::NetworkSettings::new(database.clone(), custody.clone())
            .http_client(
                principal,
                None,
                &crate::configuration::network::NetworkTarget {
                    provider_id: Some(GITHUB.into()),
                    account_id: Some(account.id.clone()),
                    consumer: None,
                },
                crate::storage::unix_timestamp()? as i64,
            )
            .await
            .map_err(|_| {
                anyhow::anyhow!("GitHub's network settings could not be applied; nothing was sent.")
            })?;
    let client =
        crate::providers::data::AdapterClient::from_captured(capture, database.clone(), adapter);
    let (repos, more) =
        crate::providers::adapters::github_copilot::repositories(&client, &token, page).await?;
    caller.verify().await?;
    Ok(GithubRepoPage {
        account: Some(account.label),
        repos,
        next_page: (more && page < 100).then_some(page + 1),
    })
}

#[cfg(test)]
mod tests;
