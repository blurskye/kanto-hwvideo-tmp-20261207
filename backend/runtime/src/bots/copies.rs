//! A bot's copy of a project: a git worktree on the bot's own branch, or a plain
//! copy of every file that `.gitignore` leaves in. The owner's checkout changes
//! only by the worktree entry that `git worktree add` records.
#[cfg(unix)]
use super::grants::copy_path;
#[cfg(unix)]
use crate::projects::files::{protection::CopyProtection, CopyEntry, Directory};
use anyhow::{ensure, Context, Result};
use kanto_contracts::bots::Bot;
use kanto_contracts::projects::ProjectDirectory;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::path::Component;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex, Weak};
#[cfg(unix)]
use tokio::io::AsyncWriteExt;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

#[derive(Eq, Hash, PartialEq)]
enum LockKey {
    Copy(String, String),
    #[cfg(unix)]
    Checkout(u64, u64),
}

type CopyLocks = HashMap<LockKey, Weak<AsyncMutex<()>>>;
static COPY_LOCKS: LazyLock<Mutex<CopyLocks>> = LazyLock::new(Mutex::default);

fn lock_for(key: LockKey) -> Arc<AsyncMutex<()>> {
    let mut locks = COPY_LOCKS.lock().unwrap_or_else(|error| error.into_inner());
    locks.retain(|_, lock| lock.strong_count() != 0);
    let weak = locks.entry(key).or_default();
    weak.upgrade().unwrap_or_else(|| {
        let lock = Arc::new(AsyncMutex::new(()));
        *weak = Arc::downgrade(&lock);
        lock
    })
}

/// Serialize opens and mutations of one copy.
pub(super) async fn lock_copy(project_id: &str, bot_id: &str) -> OwnedMutexGuard<()> {
    lock_for(LockKey::Copy(project_id.to_owned(), bot_id.to_owned()))
        .lock_owned()
        .await
}

/// A roster scan can defer one busy copy without blocking the rest.
pub(super) fn try_lock_copy(project_id: &str, bot_id: &str) -> Option<OwnedMutexGuard<()>> {
    lock_for(LockKey::Copy(project_id.to_owned(), bot_id.to_owned()))
        .try_lock_owned()
        .ok()
}

/// Registrations of the same checkout share one guard, including path aliases.
#[cfg(unix)]
pub(super) async fn lock_checkout(device: u64, inode: u64) -> OwnedMutexGuard<()> {
    lock_for(LockKey::Checkout(device, inode))
        .lock_owned()
        .await
}

/// Make the bot's copy of a project. The folder must not exist yet; the caller
/// records the copy's identity once this returns.
#[cfg(unix)]
pub async fn create(
    data_dir: &Path,
    bot: &Bot,
    project: &ProjectDirectory,
    directory: Directory,
) -> Result<PathBuf> {
    let path = copy_path(data_dir, &bot.id, &project.id);
    create_at(data_dir, bot, project, directory, &path, Worktree::Allowed).await?;
    Ok(path)
}

/// Sender grants allow file tools, not Git checkout filters or other commands.
#[cfg(unix)]
pub(super) async fn create_for_connector(
    data_dir: &Path,
    bot: &Bot,
    project: &ProjectDirectory,
    directory: Directory,
    authorize: &crate::projects::effect::LiveAuthority,
) -> Result<PathBuf> {
    let path = copy_path(data_dir, &bot.id, &project.id);
    create_at(
        data_dir,
        bot,
        project,
        directory,
        &path,
        Worktree::OwnerOnly(authorize),
    )
    .await?;
    Ok(path)
}

#[cfg(unix)]
enum Worktree<'a> {
    Allowed,
    OwnerOnly(&'a crate::projects::effect::LiveAuthority),
}

#[cfg(unix)]
async fn create_at(
    data_dir: &Path,
    bot: &Bot,
    project: &ProjectDirectory,
    directory: Directory,
    path: &Path,
    worktree: Worktree<'_>,
) -> Result<()> {
    ensure!(
        !path.exists(),
        "A folder is already in the way of this bot's copy. Remove it and start again."
    );
    let source = Path::new(&project.path);
    let use_worktree = is_git_root(source).await;
    ensure!(
        !use_worktree || matches!(worktree, Worktree::Allowed),
        "Start this bot in the project to prepare its Git copy before using connector file tools."
    );
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if use_worktree {
        Box::pin(add_worktree(source, path, bot, project)).await?;
    } else {
        let authorize = match worktree {
            Worktree::Allowed => None,
            Worktree::OwnerOnly(authorize) => Some(authorize),
        };
        Box::pin(plain_copy_checked(
            source, directory, path, data_dir, authorize,
        ))
        .await?;
    }
    Ok(())
}

/// A git worktree marks itself with a `.git` file. Plain copies have none.
pub fn is_worktree(path: &Path) -> bool {
    path.join(".git").is_file()
}

/// The common ancestor of the project and copy heads. Missing history is not
/// the same as an unchanged copy.
pub(super) async fn comparison_base(project: &Path, copy: &Path) -> Result<String> {
    let head = git(
        project,
        &[
            "-c",
            "core.fsmonitor=false",
            "rev-parse",
            "--verify",
            "HEAD",
        ],
    )
    .await
    .context("The project and copy have no available comparison base.")?;
    let base = git(
        copy,
        &[
            "-c",
            "core.fsmonitor=false",
            "merge-base",
            "HEAD",
            head.trim(),
        ],
    )
    .await
    .context("The project and copy have no available comparison base.")?;
    Ok(base.trim().to_owned())
}

/// Changes since the copy branched from the project, followed by untracked files.
pub(super) async fn diff(project: &Path, path: &Path, limit: usize) -> Result<(String, bool)> {
    let base = comparison_base(project, path).await?;
    let (output, truncated) = run_git(
        path,
        &[
            "-c",
            "core.fsmonitor=false",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            &base,
            "--",
        ],
        Some(limit),
    )
    .await?;
    check_git_status(&output)?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if truncated {
        // The byte limit may have cut a character in half.
        if let Err(error) = std::str::from_utf8(&output.stdout) {
            if error.error_len().is_none() {
                text.truncate(error.valid_up_to());
            }
        }
        return Ok((text, true));
    }
    const HEADER: &str = "\nNew files:\n";
    let remaining = limit.saturating_sub(text.len().saturating_add(HEADER.len()));
    let (added, truncated) = run_git(
        path,
        &[
            "-c",
            "core.fsmonitor=false",
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
        ],
        Some(remaining),
    )
    .await?;
    check_git_status(&added)?;
    let complete = added
        .stdout
        .iter()
        .rposition(|byte| *byte == 0)
        .map_or(&[][..], |end| &added.stdout[..=end]);
    let mut first = true;
    for name in nul_records(complete) {
        let name = String::from_utf8_lossy(name);
        let header_len = if first { HEADER.len() } else { 0 };
        if text.len() + header_len + name.len() + 1 > limit {
            return Ok((text, true));
        }
        if first {
            text.push_str(HEADER);
            first = false;
        }
        text.push_str(&name);
        text.push('\n');
    }
    let truncated = truncated || text.len() > limit;
    Ok((text, truncated))
}

/// A git branch segment from a bot name: lowercase letters and digits, joined by dashes.
pub fn branch_segment(name: &str) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_ascii_lowercase())
        .collect();
    if words.is_empty() {
        "bot".into()
    } else {
        words.join("-")
    }
}

/// The branch for one bot's copy of one project. The name keeps the bot's
/// readable name, and short ids keep two bots with one name, or two worktrees
/// of one repository, from sharing a branch that git refuses to check out twice.
pub fn branch_name(bot: &Bot, project: &ProjectDirectory) -> String {
    let bot_tag: String = bot.id.trim_start_matches("bot_").chars().take(8).collect();
    let project_tag: String = project.id.chars().take(8).collect();
    format!("bot/{}-{bot_tag}-{project_tag}", branch_segment(&bot.name))
}

/// True only for the top of a git checkout, not a folder inside one.
pub(super) async fn is_git_root(source: &Path) -> bool {
    git(source, &["rev-parse", "--show-prefix"])
        .await
        .is_ok_and(|prefix| prefix.trim().is_empty())
}

/// Add the bot's worktree from the project's HEAD, or reuse its branch when it exists.
#[cfg(unix)]
async fn add_worktree(
    source: &Path,
    path: &Path,
    bot: &Bot,
    project: &ProjectDirectory,
) -> Result<()> {
    let target = utf8(path)?;
    let branch = branch_name(bot, project);
    let branch_ref = format!("refs/heads/{branch}");
    let exists = git(source, &["rev-parse", "--verify", "--quiet", &branch_ref])
        .await
        .is_ok();
    if exists {
        git(source, &["worktree", "add", target, &branch]).await?;
    } else {
        ensure!(
            git_raw(
                source,
                &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]
            )
            .await?
            .status
            .success(),
            "Make a first commit in the project before starting a worktree copy."
        );
        git(source, &["worktree", "add", "-b", &branch, target, "HEAD"]).await?;
    }
    Ok(())
}

/// The previous folder during replacement of a plain copy.
pub(super) fn discarded_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.discarded", path.display()))
}

pub(super) fn replacement_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.replacement", path.display()))
}

pub(super) async fn remove_if_present(path: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Free the recovery slot once the live directory matches the recorded copy.
#[cfg(unix)]
pub(super) async fn move_discarded(aside: &Path) -> Result<()> {
    let retired = format!("{}-{}", utf8(aside)?, uuid::Uuid::new_v4().simple());
    match tokio::fs::rename(aside, retired).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Retry deletion off the live copy's lock; these names are never used for recovery.
#[cfg(unix)]
pub(super) fn retire_discarded(aside: &Path, lifecycle: &Arc<crate::resources::RuntimeLifecycle>) {
    let Some((parent, name)) = aside.parent().zip(aside.file_name()) else {
        return;
    };
    let parent = parent.to_owned();
    let prefix = format!("{}-", name.to_string_lossy());
    let _task = lifecycle.spawn_blocking_effect(None, move || {
        let Ok(entries) = std::fs::read_dir(parent) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name
                .to_str()
                .and_then(|name| name.strip_prefix(prefix.as_str()))
                .is_some_and(|suffix| suffix.len() == 32 && uuid::Uuid::parse_str(suffix).is_ok())
            {
                continue;
            }
            let path = entry.path();
            if let Err(error) = std::fs::remove_dir_all(&path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(%error, path = %path.display(), "Couldn't remove the discarded bot copy");
                }
            }
        }
    });
}

/// Copy into a staging folder, then rename it into place, so an interrupted
/// copy never looks finished.
#[cfg(unix)]
pub(super) async fn plain_copy(
    source: &Path,
    directory: Directory,
    path: &Path,
    data_dir: &Path,
) -> Result<()> {
    plain_copy_checked(source, directory, path, data_dir, None).await
}

#[cfg(unix)]
async fn plain_copy_checked(
    source: &Path,
    directory: Directory,
    path: &Path,
    data_dir: &Path,
    authorize: Option<&crate::projects::effect::LiveAuthority>,
) -> Result<()> {
    let private = tokio::fs::canonicalize(data_dir).await?;
    let staging = path.with_extension("partial");
    let rules = path.with_extension("rules");
    let _ = tokio::fs::remove_dir_all(&staging).await;
    let excluded = private.strip_prefix(source).ok().map(Path::to_owned);
    let directory = Arc::new(protected_source(source, directory, private).await?);
    let entries = listed_files(source, &rules, excluded.as_deref()).await?;
    tokio::fs::create_dir_all(&staging).await?;
    let result = async {
        copy_listed(source, directory, &staging, entries).await?;
        if let Some(authorize) = authorize {
            authorize().await?;
        }
        tokio::fs::rename(&staging, path).await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
    }
    result
}

#[cfg(unix)]
pub(super) async fn protected_source(
    source: &Path,
    directory: Directory,
    private: PathBuf,
) -> Result<(Directory, CopyProtection)> {
    ensure!(
        !source.starts_with(&private),
        "The project is inside protected runtime storage."
    );
    tokio::task::spawn_blocking(move || {
        let private = CopyProtection::capture(&private)?;
        ensure!(
            directory
                .copy_entry(Path::new(""), Some(&private))?
                .is_some(),
            "The project aliases protected runtime storage."
        );
        Ok((directory, private))
    })
    .await?
}

#[cfg(unix)]
async fn copy_listed(
    source: &Path,
    directory: Arc<(Directory, CopyProtection)>,
    staging: &Path,
    mut entries: Vec<PathBuf>,
) -> Result<()> {
    entries.sort_unstable();
    entries.dedup();
    let mut links = Vec::new();
    for relative in entries {
        let opened = {
            let directory = directory.clone();
            let relative = relative.clone();
            tokio::task::spawn_blocking(move || {
                directory.0.copy_entry(&relative, Some(&directory.1))
            })
            .await??
        };
        let Some(entry) = opened else {
            continue;
        };
        match entry {
            CopyEntry::File(file) => {
                let to = staging.join(relative);
                if let Some(parent) = to.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let mut file = tokio::fs::File::from_std(file);
                let mut destination = tokio::fs::File::create(&to).await?;
                tokio::io::copy(&mut file, &mut destination).await?;
                destination.flush().await?;
                tokio::fs::set_permissions(&to, file.metadata().await?.permissions()).await?;
            }
            CopyEntry::Symlink(target) => links.push((relative, target)),
            CopyEntry::Directory => {}
        }
    }

    // Only point to files or directories that were actually copied. Check
    // targets before creating any links so none can redirect staging writes.
    let mut copied_links = Vec::new();
    for (path, target) in links {
        let parent = path.parent().context("Choose a relative link path.")?;
        let resolved = {
            let directory = directory.clone();
            let source = source.to_owned();
            let parent = parent.to_owned();
            tokio::task::spawn_blocking(move || copied_target(&source, &directory, parent, target))
                .await??
        };
        let Some(target) = resolved else {
            continue;
        };
        if !tokio::fs::try_exists(staging.join(&target)).await? {
            continue;
        }
        let mut relative_target = PathBuf::new();
        for _ in parent.components() {
            relative_target.push("..");
        }
        relative_target.push(target);
        if relative_target.as_os_str().is_empty() {
            relative_target.push(".");
        }
        copied_links.push((path, relative_target));
    }
    // Create all parents first, so no write walks through a just-created link.
    for (path, _) in &copied_links {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(staging.join(parent)).await?;
        }
    }
    for (path, target) in copied_links {
        let to = staging.join(path);
        if !tokio::fs::try_exists(&to).await? {
            tokio::fs::symlink(target, to).await?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copied_target(
    source: &Path,
    (directory, private): &(Directory, CopyProtection),
    mut path: PathBuf,
    target: PathBuf,
) -> Result<Option<PathBuf>> {
    use std::collections::VecDeque;

    fn prepend(
        source: &Path,
        path: &mut PathBuf,
        target: &Path,
        pending: &mut VecDeque<std::ffi::OsString>,
    ) -> Option<()> {
        let canonical;
        let tail = if target.is_absolute() {
            path.clear();
            if let Ok(relative) = target.strip_prefix(source) {
                relative
            } else {
                // An absolute link can spell the project through an alias.
                // Canonicalize for a path hint only; the descriptor walk below
                // still checks every entry and only links to a copied target.
                canonical = std::fs::canonicalize(target).ok()?;
                canonical.strip_prefix(source).ok()?
            }
        } else {
            target
        };
        for part in tail.components().rev() {
            match part {
                Component::Normal(name) => pending.push_front(name.to_owned()),
                Component::ParentDir => pending.push_front("..".into()),
                Component::CurDir => {}
                _ => return None,
            }
        }
        Some(())
    }

    let mut pending = VecDeque::new();
    if prepend(source, &mut path, &target, &mut pending).is_none() {
        return Ok(None);
    }
    const MAX_SYMLINKS: usize = 40;
    let mut followed = 0;
    while let Some(name) = pending.pop_front() {
        if name == ".." {
            if !path.pop() {
                return Ok(None);
            }
            continue;
        }
        path.push(name);
        match directory.copy_entry(&path, Some(private))? {
            Some(CopyEntry::Directory) => {}
            Some(CopyEntry::File(_)) if pending.is_empty() => return Ok(Some(path)),
            Some(CopyEntry::Symlink(next)) => {
                followed += 1;
                path.pop();
                if followed > MAX_SYMLINKS
                    || prepend(source, &mut path, &next, &mut pending).is_none()
                {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        }
    }
    Ok(matches!(
        directory.copy_entry(&path, Some(private))?,
        Some(CopyEntry::Directory)
    )
    .then_some(path))
}

#[cfg(unix)]
pub(super) fn normalize_link(root: &Path, parent: &Path, target: &Path) -> Option<PathBuf> {
    let (mut path, tail) = if target.is_absolute() {
        (PathBuf::new(), target.strip_prefix(root).ok()?)
    } else {
        (parent.to_owned(), target)
    };
    for component in tail.components() {
        match component {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            _ => return None,
        }
    }
    Some(path)
}

/// Relative paths git keeps for this folder: tracked files (including the files
/// of initialized submodules) plus untracked files that no ignore rule excludes.
/// Nothing in the folder is changed.
pub(super) async fn listed_files(
    source: &Path,
    rules: &Path,
    excluded: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let prefix = git_bytes(
        source,
        &["rev-parse", "--is-inside-work-tree", "--show-prefix"],
    )
    .await
    .ok()
    .and_then(|bytes| bytes.strip_prefix(b"true\n").map(<[u8]>::to_vec));
    let mut others: Vec<OsString> = ["ls-files", "-z", "--others", "--exclude-standard"]
        .into_iter()
        .map(OsString::from)
        .collect();
    let excluded_in_repo = excluded
        .map(|path| -> Result<_> {
            let prefix = match &prefix {
                Some(prefix) => git_path(prefix.strip_suffix(b"\n").unwrap_or(prefix.as_slice()))?,
                None => PathBuf::new(),
            };
            Ok(prefix.join(path))
        })
        .transpose()?;
    if let Some(path) = &excluded_in_repo {
        others.push(exclude_pattern(path));
    }
    let listing = if prefix.is_some() {
        let mut tracked: Vec<OsString> = ["ls-files", "-z", "--cached", "--recurse-submodules"]
            .into_iter()
            .map(OsString::from)
            .collect();
        if let Some(path) = &excluded_in_repo {
            let mut pathspec = OsString::from(":(top,literal,exclude)");
            pathspec.push(path);
            tracked.extend([OsString::from("--"), pathspec]);
        }
        let mut tracked = git_bytes(source, &tracked).await?;
        tracked.extend(git_bytes(source, &others).await?);
        tracked
    } else {
        // A folder outside git still gets git's ignore rules: an empty bare
        // repository reads the folder's own .gitignore files through --work-tree.
        let _ = tokio::fs::remove_dir_all(rules).await;
        let rules_dir = utf8(rules)?;
        git(source, &["init", "--bare", "-q", rules_dir]).await?;
        let mut args: Vec<OsString> = ["--git-dir", rules_dir, "--work-tree", utf8(source)?]
            .into_iter()
            .map(OsString::from)
            .collect();
        args.extend(others);
        let listing = git_bytes(source, &args).await;
        let _ = tokio::fs::remove_dir_all(rules).await;
        listing?
    };
    nul_records(&listing)
        .map(git_path)
        .filter(|entry| {
            !entry
                .as_ref()
                .is_ok_and(|path| excluded.is_some_and(|excluded| path.starts_with(excluded)))
        })
        .collect()
}

fn exclude_pattern(path: &Path) -> OsString {
    let mut pattern = OsString::from("--exclude=/");
    for (index, part) in path.iter().enumerate() {
        if index > 0 {
            pattern.push("/");
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let mut escaped = Vec::new();
            for &byte in part.as_encoded_bytes() {
                if matches!(byte, b'\\' | b'*' | b'?' | b'[' | b']') {
                    escaped.push(b'\\');
                }
                escaped.push(byte);
            }
            pattern.push(OsString::from_vec(escaped));
        }
        #[cfg(not(unix))]
        {
            let mut escaped = String::new();
            for ch in part.to_string_lossy().chars() {
                if matches!(ch, '\\' | '*' | '?' | '[' | ']') {
                    escaped.push('\\');
                }
                escaped.push(ch);
            }
            pattern.push(escaped);
        }
    }
    pattern.push("/");
    pattern
}

pub(super) fn utf8(path: &Path) -> Result<&str> {
    path.to_str().context("Bot copy paths must be UTF-8.")
}

pub(super) fn nul_records(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
}

pub(super) fn git_path(bytes: &[u8]) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(PathBuf::from(OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        Ok(PathBuf::from(std::str::from_utf8(bytes)?))
    }
}

/// Run Git for a text result. Path inventories must use the byte result.
pub(super) async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(dir, args).await?).into_owned())
}

pub(super) async fn git_bytes(dir: &Path, args: &[impl AsRef<OsStr>]) -> Result<Vec<u8>> {
    let output = git_raw(dir, args).await?;
    check_git_status(&output)?;
    Ok(output.stdout)
}

#[cfg(unix)]
pub(super) fn git_stdout(output: std::process::Output) -> Result<String> {
    check_git_status(&output)?;
    Ok(String::from_utf8(output.stdout)?)
}

fn check_git_status(output: &std::process::Output) -> Result<()> {
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

fn null_device() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

/// Clear inherited Git selectors/config for copy operations and their fixtures.
pub(super) fn git_command(dir: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_device())
        .arg("-C")
        .arg(dir)
        .arg("-c")
        .arg(format!("core.hooksPath={}", null_device()))
        .args(["-c", "core.fsmonitor=false"]);
    command
}

/// Read one setting with normal Git precedence. Only this config query sees
/// the user's config; subprocesses that perform work get the selected value.
pub(super) async fn git_setting(
    dir: &Path,
    git_dir: Option<&OsStr>,
    key: &str,
    path: bool,
) -> Option<Vec<u8>> {
    let mut command = git_command(dir);
    command.env_remove("GIT_CONFIG_GLOBAL");
    for name in [
        "HOME",
        "XDG_CONFIG_HOME",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    if let Some(git_dir) = git_dir {
        command.arg("--git-dir").arg(git_dir);
    }
    command.args([
        "-c",
        "core.fsmonitor=false",
        "config",
        "--includes",
        "--null",
    ]);
    if path {
        command.arg("--path");
    }
    command.args(["--get", key]);
    let (output, _) = capture_git(command, None).await.ok()?;
    if !output.status.success() {
        return None;
    }
    Some(output.stdout.strip_suffix(&[0])?.to_vec())
}

async fn user_ignore_file(dir: &Path, args: &[impl AsRef<OsStr>]) -> Option<PathBuf> {
    let git_dir = args
        .windows(2)
        .find(|pair| pair[0].as_ref() == OsStr::new("--git-dir"))
        .map(|pair| pair[1].as_ref());
    if let Some(value) = git_setting(dir, git_dir, "core.excludesFile", true).await {
        return git_path(&value).ok();
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| {
                    cfg!(windows)
                        .then(|| std::env::var_os("USERPROFILE"))
                        .flatten()
                })
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(config.join("git").join("ignore"))
}

/// Return exact Git output or fail if either stream exceeds its budget.
pub(super) async fn git_raw(
    dir: &Path,
    args: &[impl AsRef<OsStr>],
) -> Result<std::process::Output> {
    Ok(run_git(dir, args, None).await?.0)
}

async fn run_git(
    dir: &Path,
    args: &[impl AsRef<OsStr>],
    preview: Option<usize>,
) -> Result<(std::process::Output, bool)> {
    let mut command = git_command(dir);
    if args.iter().any(|arg| {
        matches!(
            arg.as_ref().to_str(),
            Some("--exclude-standard" | "status" | "add" | "clean")
        )
    }) {
        if let Some(ignore) = user_ignore_file(dir, args).await {
            let mut setting = std::ffi::OsString::from("core.excludesFile=");
            setting.push(ignore.into_os_string());
            command.arg("-c").arg(setting);
        }
    }
    command.args(args);
    capture_git(command, preview).await
}

async fn capture_git(
    command: std::process::Command,
    preview: Option<usize>,
) -> Result<(std::process::Output, bool)> {
    const STDOUT_LIMIT: usize = 8 * 1024 * 1024;
    const STDERR_LIMIT: usize = 256 * 1024;

    let mut command = tokio::process::Command::from(command);
    #[cfg(unix)]
    command.as_std_mut().process_group(0);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Git is not available on this machine.")?;
    #[cfg(unix)]
    let group = child
        .id()
        .and_then(|id| rustix::process::Pid::from_raw(id as i32));
    let stdout = child.stdout.take().context("Missing Git stdout.")?;
    let stderr = child.stderr.take().context("Missing Git stderr.")?;
    let result = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let ((stdout, truncated), stderr) = tokio::try_join!(
            async {
                match preview {
                    Some(limit) => prefix(stdout, limit).await,
                    None => Ok((bounded(stdout, STDOUT_LIMIT).await?, false)),
                }
            },
            bounded(stderr, STDERR_LIMIT)
        )?;
        Ok((
            std::process::Output {
                status: child.wait().await?,
                stdout,
                stderr,
            },
            truncated,
        ))
    })
    .await
    .context("Git took too long.")
    .and_then(|output| output);
    if result.is_err() {
        #[cfg(unix)]
        if let Some(group) = group {
            // Give Git's signal handler a chance to remove its lock files
            // before forcing it down. The merge owner still holds its lock.
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::TERM);
            let _ = tokio::time::timeout(std::time::Duration::from_millis(250), child.wait()).await;
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        child.kill().await.context("Could not stop Git.")?;
    }
    result
}

async fn prefix(mut stream: impl AsyncRead + Unpin, limit: usize) -> Result<(Vec<u8>, bool)> {
    let mut bytes = read_prefix(&mut stream, limit).await?;
    let truncated = bytes.len() > limit;
    if truncated {
        bytes.truncate(limit);
        tokio::io::copy(&mut stream, &mut tokio::io::sink()).await?;
    }
    Ok((bytes, truncated))
}

async fn bounded(stream: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let bytes = read_prefix(stream, limit).await?;
    ensure!(bytes.len() <= limit, "Git output exceeded its limit.");
    Ok(bytes)
}

async fn read_prefix(stream: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{bounded, prefix};

    #[tokio::test]
    async fn capture_rejects_overflow_without_returning_partial_records() {
        let bytes = b"a\0b\0";
        assert_eq!(bounded(&bytes[..], 4).await.unwrap().as_slice(), &bytes[..]);
        assert!(bounded(&bytes[..], 3).await.is_err());
        assert_eq!(
            prefix(&bytes[..], 3).await.unwrap(),
            (b"a\0b".to_vec(), true)
        );
    }
}

#[cfg(unix)]
#[derive(Debug)]
pub(super) struct GitStopUnconfirmed;

#[cfg(unix)]
impl std::fmt::Display for GitStopUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Git could not be stopped. Check the checkout.")
    }
}

#[cfg(unix)]
impl std::error::Error for GitStopUnconfirmed {}

/// A dispatched merge command must stop and be reaped before recovery starts.
#[cfg(unix)]
pub(super) async fn git_until(
    dir: &Path,
    options: &[&str],
    args: &[&str],
    deadline: tokio::time::Instant,
) -> Result<std::process::Output> {
    use rustix::process::{self, Pid, Signal};
    use std::{os::unix::process::CommandExt, process::Stdio, time::Duration};
    use tokio::time;

    ensure!(time::Instant::now() < deadline, "Git timed out.");
    let mut command = tokio::process::Command::from(git_command(dir));
    if args
        .iter()
        .any(|arg| matches!(*arg, "add" | "status" | "clean"))
    {
        if let Some(ignore) = time::timeout_at(deadline, user_ignore_file(dir, options)).await? {
            let mut setting = OsString::from("core.excludesFile=");
            setting.push(ignore.into_os_string());
            command.arg("-c").arg(setting);
        }
    }
    command
        .kill_on_drop(true)
        .args(options)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.as_std_mut().process_group(0);
    let mut child = command
        .spawn()
        .context("Git is not available on this machine.")?;
    let group = child.id().and_then(|id| Pid::from_raw(id as i32));
    let stdout_pipe = child.stdout.take().expect("Git stdout is piped");
    let stderr_pipe = child.stderr.take().expect("Git stderr is piped");
    let output = time::timeout_at(deadline, async {
        let (stdout, stderr) = tokio::try_join!(
            bounded(stdout_pipe, 8 * 1024 * 1024),
            bounded(stderr_pipe, 256 * 1024)
        )?;
        // Drain both pipes first so the group ID can't be recycled while a
        // descendant still holds a pipe open and we're waiting on it.
        let status = child.wait().await?;
        Ok::<_, anyhow::Error>(std::process::Output {
            status,
            stdout,
            stderr,
        })
    })
    .await;

    let failure = match output {
        Ok(Ok(output)) => return Ok(output),
        Ok(Err(error)) => error.context("Couldn't read Git's result."),
        Err(_) => anyhow::anyhow!("Git timed out."),
    };
    let group_signaled = group.is_some_and(|group| {
        matches!(
            process::kill_process_group(group, Signal::KILL),
            Ok(()) | Err(rustix::io::Errno::SRCH)
        )
    });
    if !group_signaled {
        let _ = child.start_kill();
    }
    let reaped = time::timeout(Duration::from_secs(2), child.wait()).await;
    if !group_signaled || !matches!(reaped, Ok(Ok(_))) {
        return Err(failure.context(GitStopUnconfirmed));
    }
    Err(failure)
}
