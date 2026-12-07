//! Installing, updating, moving, copying and removing skill folders. Nothing
//! here runs a skill: files are only copied, and a git source is only cloned.
use super::files::{Entry, Root};
use super::{valid_name, Locations, INSTALLED_FILE, SOURCE_FILE};
use anyhow::{bail, ensure, Context};
use kanto_contracts::skills::{SkillFilePreview, SkillPreview, SkillScope};
use rustix::fs::{renameat_with, FileType, RenameFlags};
use std::path::PathBuf;
use std::time::Duration;
use std::{collections::HashSet, ffi::CStr, io::Read};

const MAX_FILES: usize = 2000;
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
const PREVIEW_FILES: usize = 200;
const PREVIEW_TEXT: usize = 8 * 1024;
const PREVIEW_SKILLS: usize = 100;
const PREVIEW_SOURCE_ENTRIES: usize = 2000;
const PREVIEW_SOURCE_BYTES: u64 = 5 * MAX_TOTAL_BYTES;
// Leave headroom below the client's 4 MiB response limit.
const PREVIEW_RESPONSE_BYTES: usize = 3 * 1024 * 1024;
const SOURCE_FOLDERS: [&str; 4] = ["skills", ".agents/skills", ".claude/skills", "."];
const CLONE_TIMEOUT: Duration = Duration::from_secs(120);
// Serialize filesystem mutations, never network fetches.
static MUTATIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A skill source made ready to read: a local folder, or a fresh shallow clone
/// that is deleted when this value is dropped.
struct Fetched {
    dir: PathBuf,
    name: String,
    scratch: Option<PathBuf>,
    git_commit: Option<String>,
}

impl Drop for Fetched {
    fn drop(&mut self) {
        if let Some(scratch) = &self.scratch {
            let _ = std::fs::remove_dir_all(scratch);
        }
    }
}

/// The process group of a git clone. Dropping it stops git's ssh and credential
/// helper children too, so a timeout or a cancelled request leaves nothing running.
#[cfg(unix)]
pub(crate) struct ProcessGroup(pub(crate) Option<rustix::process::Pid>);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(group) = self.0.take() {
            // ESRCH means the group already ended; there is nothing left to kill.
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

async fn fetch(locations: &Locations, source: &str) -> anyhow::Result<Fetched> {
    let source = source.trim();
    if source.starts_with('/') {
        let dir = PathBuf::from(source);
        ensure!(dir.is_dir(), "That folder does not exist on this machine.");
        let name = dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        return Ok(Fetched {
            dir,
            name,
            scratch: None,
            git_commit: None,
        });
    }
    ensure!(
        (source.starts_with("https://")
            || source.starts_with("ssh://")
            || source.starts_with("git@"))
            && !source.chars().any(|c| c.is_whitespace() || c.is_control()),
        "Use an https or ssh git URL, or the absolute path of a folder on this machine."
    );
    ensure!(
        !super::embeds_credentials(source),
        "The URL contains a password or token. Use an ssh URL or a git credential helper instead."
    );
    let name = source
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit(['/', ':'])
        .next()
        .unwrap_or_default()
        .to_owned();
    let scratch = locations
        .data_dir
        .join("tmp")
        .join(format!("skill-{}", uuid::Uuid::new_v4()));
    let dir = scratch.join("clone");
    let mut fetched = Fetched {
        dir: dir.clone(),
        name,
        scratch: Some(scratch.clone()),
        git_commit: None,
    };
    std::fs::create_dir_all(&scratch)?;
    let mut clone = tokio::process::Command::new("git");
    clone
        .args([
            "clone",
            "--quiet",
            "--depth",
            "1",
            "--no-tags",
            "--",
            source,
        ])
        .arg(&dir)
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
    let mut group = ProcessGroup(
        child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32)),
    );
    let output = tokio::time::timeout(CLONE_TIMEOUT, child.wait_with_output())
        .await
        .context("Fetching the repository took too long.")?;
    // Git finished on its own, so its group is left alone.
    #[cfg(unix)]
    {
        group.0 = None;
    }
    let output = output.context("git could not be started on this machine.")?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        bail!(
            "git could not fetch that repository: {}",
            reason.lines().last().unwrap_or("unknown error").trim()
        );
    }
    let mut revision = tokio::process::Command::new("git");
    revision
        .arg("--git-dir")
        .arg(dir.join(".git"))
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), revision.output())
        .await
        .context("Reading the Git revision took too long.")??;
    let commit = std::str::from_utf8(&output.stdout)?.trim();
    ensure!(
        output.status.success()
            && matches!(commit.len(), 40 | 64)
            && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "Could not read the Git revision."
    );
    fetched.git_commit = Some(commit.to_owned());
    Ok(fetched)
}

fn preview_source(fetched: &Fetched) -> anyhow::Result<Vec<SkillPreview>> {
    let root = Root::new(&fetched.dir).ok_or_else(|| nothing_found(0))?;
    let mut previews = Vec::new();
    let mut response_bytes = 2;
    let mut remaining_bytes = PREVIEW_SOURCE_BYTES;
    let mut add = |name, dir: &Root| -> anyhow::Result<()> {
        ensure!(previews.len() < PREVIEW_SKILLS, preview_too_large());
        let (mut preview, file_bytes) = describe(name, dir)?;
        preview.git_commit = fetched.git_commit.clone();
        remaining_bytes = remaining_bytes
            .checked_sub(file_bytes)
            .ok_or_else(preview_too_large)?;
        response_bytes += serde_json::to_vec(&preview)?.len() + 1;
        ensure!(
            response_bytes <= PREVIEW_RESPONSE_BYTES,
            preview_too_large()
        );
        previews.push(preview);
        Ok(())
    };
    if super::description(&root).is_some() {
        ensure!(valid_name(&fetched.name), nothing_found(0));
        add(fetched.name.clone(), &root)?;
        return Ok(previews);
    }
    let mut names = HashSet::new();
    let mut remaining = PREVIEW_SOURCE_ENTRIES;
    let mut skipped = 0;
    for sub in SOURCE_FOLDERS {
        let Some(container) = root.child(sub) else {
            continue;
        };
        let mut listing = container.dir_entries(remaining)?;
        ensure!(!listing.truncated, preview_too_large());
        remaining -= listing.scanned;
        listing.entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in listing.entries {
            if kind == FileType::Symlink {
                skipped += 1;
            } else if kind == FileType::Directory && valid_name(&name) && !names.contains(&name) {
                if let Some(dir) = container.child(&name) {
                    if super::description(&dir).is_some() {
                        names.insert(name.clone());
                        add(name, &dir)?;
                    }
                }
            }
        }
    }
    ensure!(!previews.is_empty(), nothing_found(skipped));
    Ok(previews)
}

fn preview_too_large() -> anyhow::Error {
    anyhow::anyhow!("This source is too large to preview. Choose a smaller folder.")
}

/// Look up only the selected name; the root skill and earlier folders still win.
fn selected_skill(fetched: &Fetched, name: &str) -> anyhow::Result<Root> {
    let root = Root::new(&fetched.dir).ok_or_else(|| nothing_found(0))?;
    if super::description(&root).is_some() {
        ensure!(
            fetched.name == name,
            "The source has no skill named {name}."
        );
        return Ok(root);
    }
    let mut skipped = 0;
    for sub in SOURCE_FOLDERS {
        let Some(container) = root.child(sub) else {
            continue;
        };
        if container.state(name) == super::files::Entry::Link {
            skipped += 1;
        } else if let Some(dir) = container.child(name) {
            if super::description(&dir).is_some() {
                return Ok(dir);
            }
        }
    }
    if skipped > 0 {
        Err(nothing_found(skipped))
    } else {
        bail!("The source has no skill named {name}.")
    }
}

fn nothing_found(skipped: usize) -> anyhow::Error {
    let note = match skipped {
        0 => String::new(),
        1 => " (skipped a linked file)".to_owned(),
        count => format!(" (skipped {count} linked files)"),
    };
    anyhow::anyhow!("No skill (a folder with a SKILL.md) was found there.{note}")
}

/// What each skill in a source contains, shown before anything is installed.
pub async fn preview(locations: &Locations, source: &str) -> anyhow::Result<Vec<SkillPreview>> {
    let fetched = fetch(locations, source).await?;
    tokio::task::spawn_blocking(move || preview_source(&fetched)).await?
}

fn describe(name: String, dir: &Root) -> anyhow::Result<(SkillPreview, u64)> {
    let mut files = Vec::new();
    let mut budget = (0, 0);
    let mut total_files = 0;
    let mut has_scripts = false;
    list_files(
        dir,
        "",
        &mut files,
        &mut budget,
        &mut total_files,
        &mut has_scripts,
    )?;
    let (text, _) = dir
        .read_limited("SKILL.md", PREVIEW_TEXT)
        .context("SKILL.md could not be read.")?;
    Ok((
        SkillPreview {
            git_commit: None,
            description: super::description(dir).unwrap_or_default(),
            name,
            instructions: String::from_utf8_lossy(&text).into_owned(),
            files,
            total_files,
            has_scripts,
        },
        budget.1,
    ))
}

fn is_plain_text(path: &str) -> bool {
    matches!(
        path.rsplit('.').next().filter(|_| path.contains('.')),
        Some("md" | "txt" | "json" | "yaml" | "yml" | "toml" | "csv")
    )
}

fn list_files(
    dir: &Root,
    prefix: &str,
    files: &mut Vec<SkillFilePreview>,
    budget: &mut (usize, u64),
    total_files: &mut usize,
    has_scripts: &mut bool,
) -> anyhow::Result<()> {
    let listing = dir.list_limited(MAX_FILES + 1)?;
    ensure!(
        !listing.truncated,
        "Too many entries to preview this skill."
    );
    for name in &listing.files {
        count_entry(budget)?;
        let meta = dir.open(name)?.metadata()?;
        let bytes = meta.len();
        budget.1 += bytes;
        ensure!(
            bytes <= MAX_FILE_BYTES && budget.1 <= MAX_TOTAL_BYTES,
            too_large()
        );
        let path = format!("{prefix}{name}");
        *total_files += 1;
        *has_scripts |= !is_plain_text(&path);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            *has_scripts |= meta.permissions().mode() & 0o111 != 0;
        }
        if files.len() < PREVIEW_FILES {
            files.push(SkillFilePreview { path, bytes });
        }
    }
    for name in listing.dirs.iter().filter(|name| *name != ".git") {
        count_entry(budget)?;
        let child = dir
            .child(name)
            .with_context(|| format!("{name} could not be read."))?;
        list_files(
            &child,
            &format!("{prefix}{name}/"),
            files,
            budget,
            total_files,
            has_scripts,
        )?;
    }
    Ok(())
}

/// Installs a new skill. An existing skill of that name is left alone: use
/// Update to replace it, or remove it first.
pub async fn install(
    locations: &Locations,
    source: &str,
    name: &str,
    scope: SkillScope,
    git_commit: Option<&str>,
    authorize: impl Fn() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    install_into(locations, source, name, scope, None, git_commit, authorize).await
}

fn check_preview_commit(previewed: Option<&str>, fetched: Option<&str>) -> anyhow::Result<()> {
    ensure!(
        previewed == fetched,
        "The source has changed. Preview it again."
    );
    Ok(())
}

async fn install_into(
    locations: &Locations,
    source: &str,
    name: &str,
    scope: SkillScope,
    expected: Option<(Root, Root)>,
    git_commit: Option<&str>,
    authorize: impl Fn() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    ensure!(valid_name(name), "That is not a valid skill name.");
    if expected.is_none() && scope == SkillScope::Project {
        locations.check_project_install_root()?;
    }
    let fetched = fetch(locations, source).await?;
    if expected.is_none() {
        check_preview_commit(git_commit, fetched.git_commit.as_deref())?;
    }
    let source = source.trim().to_owned();
    let name = name.to_owned();
    let locations = locations.clone();
    let lock = MUTATIONS.lock().await;
    tokio::task::spawn_blocking(move || {
        let _lock = lock;
        let (root, expected) = match expected {
            Some((root, skill)) => (root, Some(skill)),
            None => {
                authorize()?;
                // Creation checks the destination again after the fetch and caller check.
                (locations.install_root(scope)?, None)
            }
        };
        let replace = expected.is_some();
        let authorize = || {
            authorize()?;
            if let Some(expected) = &expected {
                let current = root
                    .child(&name)
                    .context("The skill was removed while updating. Reload before retrying.")?;
                let old = rustix::fs::fstat(expected.directory()?)?;
                let current = rustix::fs::fstat(current.directory()?)?;
                ensure!(
                    old.st_dev == current.st_dev && old.st_ino == current.st_ino,
                    "The skill changed while updating. Reload before retrying."
                );
            }
            Ok(())
        };
        let from = selected_skill(&fetched, &name)?;
        place(&from, &root, &name, Some(&source), replace, None, authorize)
    })
    .await?
}

/// Copies `from` into `root/name` through a staging folder, so a failed copy
/// never leaves half a skill behind.
fn place(
    from: &Root,
    root: &Root,
    name: &str,
    source: Option<&str>,
    replace: bool,
    move_from: Option<&Root>,
    authorize: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    ensure!(valid_name(name), "That is not a valid skill name.");
    ensure!(
        replace || root.state(name) == Entry::Missing,
        "{name} is already in that place. Update or remove it first."
    );
    // A copy made inside its own destination would never stop copying itself.
    ensure!(
        !root.path().starts_with(from.path()),
        "The skill folder contains the place it would be installed to. Copy it elsewhere first."
    );
    let stage = format!(".{name}-{}", uuid::Uuid::new_v4());
    rustix::fs::mkdirat(
        &root.directory()?,
        &stage,
        rustix::fs::Mode::from_raw_mode(0o700),
    )?;
    let copied = (|| -> anyhow::Result<()> {
        let staged = root
            .child(&stage)
            .context("The staging folder is not available.")?;
        let mut budget = (0usize, 0u64);
        copy_tree(from, &staged, &mut budget, move_from.is_some())?;
        if let Some(source) = source {
            use std::io::Write;
            create_file(&staged, SOURCE_FILE)?.write_all(source.as_bytes())?;
        } else if staged.state(INSTALLED_FILE) == Entry::Missing {
            create_file(&staged, INSTALLED_FILE)?;
        }
        authorize()?;
        if let Some(original) = move_from {
            let dir = original.directory()?;
            let aside = detach(&dir, name)?;
            if let Err(error) = publish(root, &stage, name, replace) {
                rustix::fs::renameat_with(
                    &dir,
                    &aside,
                    &dir,
                    name,
                    rustix::fs::RenameFlags::NOREPLACE,
                )
                .with_context(|| {
                    format!("{error:#}. The original could not be restored and is in {aside}.")
                })?;
                return Err(error);
            }
            clean_up(original, &aside);
            Ok(())
        } else {
            publish(root, &stage, name, replace)
        }
    })();
    clean_up(root, &stage);
    copied
}

/// Moves the staged copy into place. An update swaps it with the installed copy, so
/// the name always holds a complete skill, and the displaced copy is removed.
fn publish(root: &Root, stage: &str, name: &str, replace: bool) -> anyhow::Result<()> {
    if replace {
        return swap_in(root, stage, name);
    }
    let dir = root.directory()?;
    renameat_with(&dir, stage, &dir, name, RenameFlags::NOREPLACE)
        .with_context(|| format!("{name} is already in that place."))
}

/// One atomic rename exchanges the two folders. The displaced copy then sits at the
/// staging path, and a failed exchange leaves the installed copy untouched.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn swap_in(root: &Root, stage: &str, name: &str) -> anyhow::Result<()> {
    let dir = root.directory()?;
    renameat_with(&dir, stage, &dir, name, RenameFlags::EXCHANGE)
        .with_context(|| format!("{name} could not be updated."))
}

/// Elsewhere the installed copy moves aside first and moves back if the new one
/// cannot be placed, so a failure keeps the working skill.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn swap_in(root: &Root, stage: &str, name: &str) -> anyhow::Result<()> {
    let aside = format!(".{name}-old-{}", uuid::Uuid::new_v4());
    let dir = root.directory()?;
    rustix::fs::renameat(&dir, name, &dir, &aside)?;
    match rustix::fs::renameat(&dir, stage, &dir, name) {
        Ok(()) => {
            clean_up(root, &aside);
            Ok(())
        }
        Err(error) => {
            let _ = rustix::fs::renameat(&dir, &aside, &dir, name);
            Err(error).with_context(|| format!("{name} could not be updated."))
        }
    }
}

/// Copies regular files only: links are never followed, and the entry and byte
/// counts are bounded. A move cannot discard a directory excluded from the copy.
fn copy_tree(
    from: &Root,
    to: &Root,
    budget: &mut (usize, u64),
    moving: bool,
) -> anyhow::Result<()> {
    let listing = if moving {
        let listing = from.list_for_move(MAX_FILES)?.ok_or_else(too_large)?;
        ensure!(
            !listing.dirs.iter().any(|name| name == ".git"),
            "This skill contains a .git folder. Copy it instead to keep the original."
        );
        listing
    } else {
        from.list()
    };
    for name in &listing.files {
        count_entry(budget)?;
        let mut file = from.open(name)?;
        let meta = file.metadata()?;
        let mut out = create_file(to, name)?;
        let copied = std::io::copy(&mut (&mut file).take(MAX_FILE_BYTES + 1), &mut out)?;
        budget.1 += copied;
        ensure!(
            copied <= MAX_FILE_BYTES && budget.1 <= MAX_TOTAL_BYTES,
            too_large()
        );
        copy_mode(&meta, &out)?;
    }
    for name in listing.dirs.iter().filter(|name| *name != ".git") {
        count_entry(budget)?;
        // A folder that cannot be opened must fail the install, not leave it incomplete.
        let child = from
            .child(name)
            .with_context(|| format!("{name} could not be read."))?;
        copy_tree(&child, &to.ensure_child(name)?, budget, moving)?;
    }
    Ok(())
}

fn count_entry(budget: &mut (usize, u64)) -> anyhow::Result<()> {
    budget.0 += 1;
    ensure!(budget.0 <= MAX_FILES, too_large());
    Ok(())
}

fn too_large() -> anyhow::Error {
    anyhow::anyhow!("The skill is too large to install (limit: {MAX_FILES} files, 20 MiB).")
}

/// Gives a copied file the source's permission bits, without setuid, setgid or
/// sticky bits, so an installed script stays runnable.
fn copy_mode(from: &std::fs::Metadata, to: &std::fs::File) -> anyhow::Result<()> {
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::Permissions::from_mode(from.permissions().mode() & 0o777)
    };
    #[cfg(not(unix))]
    let permissions = from.permissions();
    to.set_permissions(permissions)?;
    Ok(())
}

fn create_file(root: &Root, name: &str) -> anyhow::Result<std::fs::File> {
    use rustix::fs::{openat, Mode, OFlags};
    Ok(std::fs::File::from(openat(
        &root.directory()?,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?))
}

fn detach(dir: &std::fs::File, name: &str) -> anyhow::Result<String> {
    let aside = format!(".{name}-{}", uuid::Uuid::new_v4());
    rustix::fs::renameat_with(dir, name, dir, &aside, rustix::fs::RenameFlags::NOREPLACE)?;
    Ok(aside)
}

fn clean_up(root: &Root, name: &str) {
    if let Err(error) = root.directory().and_then(|dir| {
        let name = std::ffi::CString::new(name)?;
        remove_entry(&dir, &name)
    }) {
        tracing::warn!(%error, path = %root.path().join(name).display(), "Skill cleanup left files behind");
    }
}

fn remove_entry(dir: &std::fs::File, name: &CStr) -> anyhow::Result<()> {
    use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};

    let stat = match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let flags = if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
        let child = std::fs::File::from(fs::openat(
            dir,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        for entry in fs::Dir::read_from(&child)? {
            let entry = entry?;
            if !matches!(entry.file_name().to_bytes(), b"." | b"..") {
                remove_entry(&child, entry.file_name())?;
            }
        }
        AtFlags::REMOVEDIR
    } else {
        AtFlags::empty()
    };
    fs::unlinkat(dir, name, flags)?;
    Ok(())
}

fn find(
    locations: &Locations,
    name: &str,
    scope: SkillScope,
    include_broken: bool,
) -> anyhow::Result<(Root, Root)> {
    ensure!(valid_name(name), "That is not a valid skill name.");
    let mut broken = None;
    for (root, installed) in locations.skill_roots(scope) {
        if let Some(skill) = root.child(name) {
            if super::description(&skill).is_some() {
                return Ok((root, skill));
            }
            if include_broken && super::broken_install(&skill, installed) {
                broken = Some((root, skill));
            }
        }
    }
    broken.with_context(|| format!("{name} is not available in that place."))
}

pub async fn remove(
    locations: &Locations,
    name: &str,
    scope: SkillScope,
    authorize: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    let locations = locations.clone();
    let name = name.to_owned();
    let lock = MUTATIONS.lock().await;
    tokio::task::spawn_blocking(move || {
        let _lock = lock;
        let (root, _skill) = find(&locations, &name, scope, true)?;
        authorize()?;
        let aside = detach(&root.directory()?, &name)?;
        clean_up(&root, &aside);
        Ok(())
    })
    .await?
}

/// Copies a skill to the other place, and removes the original when moving.
pub async fn transfer(
    locations: &Locations,
    name: &str,
    from: SkillScope,
    to: SkillScope,
    remove_original: bool,
    authorize: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    ensure!(from != to, "Choose the other place.");
    let locations = locations.clone();
    let name = name.to_owned();
    let lock = MUTATIONS.lock().await;
    tokio::task::spawn_blocking(move || {
        let _lock = lock;
        // Resolve the source under the same lock as publication and removal, so
        // a concurrent update cannot be deleted after an older copy was read.
        let (source, from) = find(&locations, &name, from, false)?;
        let root = locations.install_root(to)?;
        place(
            &from,
            &root,
            &name,
            None,
            false,
            remove_original.then_some(&source),
            authorize,
        )
    })
    .await?
}

/// Fetches the recorded source again and replaces the installed copy where it is.
pub async fn update(
    locations: &Locations,
    name: &str,
    scope: SkillScope,
    authorize: impl Fn() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    let (root, skill) = find(locations, name, scope, true)?;
    let source = skill
        .read_limited(SOURCE_FILE, 4096)
        .and_then(|(bytes, _)| String::from_utf8(bytes).ok())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "{name} was not installed from a source, so there is nothing to update from."
            )
        })?;
    install_into(
        locations,
        &source,
        name,
        scope,
        Some((root, skill)),
        None,
        authorize,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_removal_use_the_opened_root_after_an_ancestor_is_replaced() {
        let temp = std::env::temp_dir().join(format!("kanto-skill-write-{}", uuid::Uuid::new_v4()));
        let project = temp.join("project");
        let outside = temp.join("outside");
        std::fs::create_dir_all(project.join(".agents/skills/alpha")).unwrap();
        std::fs::create_dir_all(outside.join("skills/alpha")).unwrap();
        std::fs::write(outside.join("skills/alpha/keep"), "outside").unwrap();
        std::fs::create_dir_all(temp.join("source")).unwrap();
        std::fs::write(temp.join("source/SKILL.md"), "new skill").unwrap();
        let root = Root::new(&project.join(".agents/skills")).unwrap();
        let source = Root::new(&temp.join("source")).unwrap();
        std::fs::rename(project.join(".agents"), project.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, project.join(".agents")).unwrap();
        place(&source, &root, "alpha", None, true, None, || Ok(())).unwrap();
        place(&source, &root, "beta", None, false, None, || Ok(())).unwrap();
        assert_eq!(
            std::fs::read_to_string(project.join("moved/skills/alpha/SKILL.md")).unwrap(),
            "new skill"
        );
        assert!(project.join("moved/skills/beta/SKILL.md").exists());
        let aside = detach(&root.directory().unwrap(), "alpha").unwrap();
        clean_up(&root, &aside);
        assert!(!project.join("moved/skills/alpha").exists());
        assert_eq!(
            std::fs::read_to_string(outside.join("skills/alpha/keep")).unwrap(),
            "outside"
        );
        assert!(!outside.join("skills/beta").exists());
        std::fs::remove_dir_all(temp).unwrap();
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;
    #[tokio::test]
    async fn move_reads_the_source_only_after_pending_mutations_finish() {
        let dir = std::env::temp_dir().join(format!("kanto-move-skill-{}", uuid::Uuid::new_v4()));
        let personal = dir.join("data/skills");
        let project = dir.join("project");
        let updated = dir.join("updated");
        std::fs::create_dir_all(personal.join("demo")).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&updated).unwrap();
        for (path, version) in [(personal.join("demo"), "old"), (updated.clone(), "new")] {
            std::fs::write(
                path.join("SKILL.md"),
                format!("---\ndescription: Demo\n---\n{version}"),
            )
            .unwrap();
        }
        let locations = Locations {
            data_dir: dir.join("data"),
            home: None,
            project: Some(project.clone()),
            opened_project: None,
        };
        let lock = MUTATIONS.lock().await;
        let moving = transfer(
            &locations,
            "demo",
            SkillScope::Personal,
            SkillScope::Project,
            true,
            || Ok(()),
        );
        tokio::pin!(moving);
        assert!(futures_util::poll!(&mut moving).is_pending());
        // An update which already owns the mutation lock publishes before the move.
        place(
            &Root::new(&updated).unwrap(),
            &Root::new(&personal).unwrap(),
            "demo",
            None,
            true,
            None,
            || Ok(()),
        )
        .unwrap();
        drop(lock);
        moving.await.unwrap();
        assert!(
            std::fs::read_to_string(project.join(".agents/skills/demo/SKILL.md"))
                .unwrap()
                .ends_with("new")
        );
        assert!(!personal.join("demo").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn git_install_requires_the_previewed_commit() {
        let previewed = "a".repeat(40);
        let changed = "b".repeat(40);
        assert!(check_preview_commit(Some(&previewed), Some(&previewed)).is_ok());
        assert!(check_preview_commit(Some(&previewed), Some(&changed)).is_err());
        assert!(check_preview_commit(None, Some(&changed)).is_err());
        assert!(check_preview_commit(None, None).is_ok());
    }

    #[tokio::test]
    async fn removed_or_replaced_skill_cannot_be_published_by_a_stale_update() {
        for reinstall in [false, true] {
            let dir =
                std::env::temp_dir().join(format!("kanto-stale-skill-{}", uuid::Uuid::new_v4()));
            let source = dir.join("source");
            let installed = dir.join("installed");
            std::fs::create_dir_all(source.join("demo")).unwrap();
            std::fs::write(
                source.join("demo/SKILL.md"),
                "---\nname: demo\ndescription: Demo skill\n---\nold",
            )
            .unwrap();
            std::fs::create_dir_all(installed.join("demo")).unwrap();
            let expected = Root::new(&installed.join("demo")).unwrap();
            std::fs::remove_dir(installed.join("demo")).unwrap();
            if reinstall {
                std::fs::create_dir(installed.join("demo")).unwrap();
                std::fs::write(installed.join("demo/keep"), "replacement").unwrap();
            }
            let locations = Locations {
                data_dir: dir.clone(),
                home: None,
                project: None,
                opened_project: None,
            };
            assert!(install_into(
                &locations,
                source.to_str().unwrap(),
                "demo",
                SkillScope::Personal,
                Some((Root::new(&installed).unwrap(), expected)),
                None,
                || Ok(()),
            )
            .await
            .is_err());
            if reinstall {
                assert_eq!(
                    std::fs::read_to_string(installed.join("demo/keep")).unwrap(),
                    "replacement"
                );
            } else {
                assert!(!installed.join("demo").exists());
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
