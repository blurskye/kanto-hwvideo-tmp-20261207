//! Agent-owned memory folders and exact-match edits of their primary note.
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Serializes every edit of a memory file in this runtime. Each edit reads the
/// file, checks the exact text and writes the result; without the lock, two chats
/// editing at once could each write a result built from the same old text, and the
/// later rename would silently drop the earlier edit. The final caller check
/// also runs under this lock, after the replacement has been staged.
static EDIT_LOCK: Mutex<()> = Mutex::new(());

fn edit_lock() -> std::sync::MutexGuard<'static, ()> {
    EDIT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

const FILE_NAME: &str = "MEMORY.md";
/// Longest single line a memory edit adds or names, in bytes.
const MAX_LINE_BYTES: usize = 2_000;
/// Largest file memory edits may grow to.
use kanto_contracts::memory::MAX_FILE_BYTES;

#[derive(Debug)]
pub struct FileTooLarge;
impl std::fmt::Display for FileTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Memory file exceeds {MAX_FILE_BYTES} bytes. Shorten the memory note before opening it."
        )
    }
}
impl std::error::Error for FileTooLarge {}

/// Added to a prompt whose file does not fit the budget.
const OVER_BUDGET_NOTICE: &str = "Note: this memory file is over its budget and was cut short. Tighten it by updating or forgetting lines.\n";

/// The global file remains in its original per-principal folder on upgrade.
pub fn path(data_dir: &Path, user_id: &str) -> anyhow::Result<PathBuf> {
    validate_component(user_id)?;
    Ok(data_dir.join("memory").join(user_id).join(FILE_NAME))
}

fn validate_component(id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "Invalid memory folder identity."
    );
    Ok(())
}

pub(super) fn bot_path(data_dir: &Path, id: &str) -> anyhow::Result<PathBuf> {
    validate_component(id)?;
    Ok(data_dir
        .join("bots")
        .join(id)
        .join("memory")
        .join("memory.md"))
}

pub(super) fn project_path(data_dir: &Path, project: i64) -> PathBuf {
    data_dir
        .join("projects")
        .join(project.to_string())
        .join("memory")
        .join("memory.md")
}

/// Prompt inputs in global, bot, project order; folders are not settings resources.
pub(super) fn paths(
    data_dir: &Path,
    owner: &str,
    bot: Option<&str>,
    project: Option<i64>,
) -> anyhow::Result<Vec<PathBuf>> {
    let mut paths = vec![path(data_dir, owner)?];
    if let Some(bot) = bot {
        paths.push(bot_path(data_dir, bot)?);
    }
    if let Some(project) = project {
        paths.push(project_path(data_dir, project));
    }
    Ok(paths)
}

pub(super) fn prompt(paths: &[PathBuf]) -> String {
    // Budget the whole projection, including folder labels, and reserve room
    // for the later folder labels before spending bytes on any file body.
    const MAX_PROMPT_FILE_BYTES: usize = 8_000;
    let mut remaining = MAX_PROMPT_FILE_BYTES;
    let headings: Vec<_> = paths
        .iter()
        .filter_map(|path| {
            let heading = format!(
                "Memory folder: {}\n",
                path.parent().unwrap_or(path).display()
            );
            remaining = remaining.checked_sub(heading.len())?;
            Some((path, heading))
        })
        .collect();
    let mut result = String::new();
    for (path, heading) in headings {
        result.push_str(&heading);
        // An over-budget body needs room for its notice and line separator.
        if remaining <= OVER_BUDGET_NOTICE.len() + 1 {
            continue;
        }
        let room = remaining - 1;
        match read_for_prompt(path, room) {
            Ok(text) => {
                if let Some(body) = prompt_body(&text, room) {
                    remaining -= body.len() + 1;
                    result.push_str(&body);
                    result.push('\n');
                }
            }
            Err(error) => tracing::warn!(%error, "Memory folder note skipped"),
        }
    }
    result
}

/// Read the exact stored text in file tests.
#[cfg(test)]
pub(super) fn read(path: &Path) -> anyhow::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error.into()),
    }
}

/// Find exact matches anywhere in the file without returning an unbounded result.
pub fn search(path: &Path, query: &str) -> anyhow::Result<String> {
    const MAX_RESULT_BYTES: usize = 4_000;
    const NOTICE: &str = "More text matched; use a more specific query.";
    const ELLIPSIS: &str = "…";

    let query = exact_line(query.trim(), "query")?;
    let text = read_bounded(path, MAX_FILE_BYTES * 4)?;
    let mut result = String::new();
    for (line, hit) in text
        .lines()
        .filter_map(|line| line.find(query).map(|hit| (line, hit)))
    {
        let room = MAX_RESULT_BYTES - NOTICE.len() - result.len();
        if line.len() < room {
            result.push_str(line);
        } else {
            let Some(context) = room.checked_sub(query.len() + 2 * ELLIPSIS.len() + 1) else {
                result.push_str(NOTICE);
                break;
            };
            // Keep room for other matching lines instead of filling the reply with one.
            let context = (context / 2).min(160);
            let start = line.ceil_char_boundary(hit.saturating_sub(context));
            let end = line.floor_char_boundary((hit + query.len() + context).min(line.len()));
            if start > 0 {
                result.push_str(ELLIPSIS);
            }
            result.push_str(&line[start..end]);
            if end < line.len() {
                result.push_str(ELLIPSIS);
            }
        }
        result.push('\n');
    }
    if result.is_empty() {
        return Ok("No memory line matches that text.".into());
    }
    Ok(result)
}

#[cfg(unix)]
pub(super) fn read_settings(root: &Path, path: &Path) -> anyhow::Result<String> {
    use rustix::fs::{self, Mode, OFlags};
    use std::path::Component;

    // Walk through held directory descriptors. A symlink must not turn a
    // Settings scope into a read of another scope or a host file.
    let components = path.strip_prefix(root)?;
    let mut dir = fs::open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let mut components = components.components().peekable();
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW;
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            anyhow::bail!("Invalid memory file path.");
        };
        let directory = components.peek().is_some();
        let file = match fs::openat(
            &dir,
            name,
            if directory {
                flags | OFlags::DIRECTORY
            } else {
                flags
            },
            Mode::empty(),
        ) {
            Ok(file) => file,
            Err(rustix::io::Errno::NOENT) => return Ok(String::new()),
            Err(error) => return Err(error.into()),
        };
        if directory {
            dir = file;
        } else {
            return read_regular_bounded(file.into(), MAX_FILE_BYTES);
        }
    }
    anyhow::bail!("Invalid memory file path.")
}

#[cfg(not(unix))]
pub(super) fn read_settings(root: &Path, path: &Path) -> anyhow::Result<String> {
    let expected = root.canonicalize()?.join(path.strip_prefix(root)?);
    let resolved = match path.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        resolved == expected,
        "Memory file isn't in its saved folder."
    );
    read_bounded(&resolved, MAX_FILE_BYTES)
}

fn read_bounded(path: &Path, limit: usize) -> anyhow::Result<String> {
    use std::fs::OpenOptions;

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.into()),
    };
    read_regular_bounded(file, limit)
}

fn read_regular_bounded(file: std::fs::File, limit: usize) -> anyhow::Result<String> {
    use std::io::Read;

    let metadata = file.metadata()?;
    anyhow::ensure!(metadata.is_file(), "Memory file is not a regular file.");
    anyhow::ensure!(metadata.len() <= limit as u64, FileTooLarge);
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= limit, FileTooLarge);
    Ok(String::from_utf8(bytes)?)
}

/// Read at most the prompt budget plus one character to detect truncation.
pub fn read_for_prompt(path: &Path, room: usize) -> anyhow::Result<String> {
    use std::{fs::OpenOptions, io::Read};
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    anyhow::ensure!(
        file.metadata()?.is_file(),
        "Memory note is not a regular file."
    );
    file.take(room.saturating_add(4) as u64)
        .read_to_end(&mut bytes)?;
    // The final read may end inside a UTF-8 character.
    let end = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        Err(error) => return Err(error.into()),
    };
    bytes.truncate(end);
    Ok(String::from_utf8(bytes)?)
}

/// The text a prompt receives within `room` bytes. A file that fits goes in
/// whole; a longer one keeps its whole lines that fit and gains a notice that it
/// must be tightened. An empty file gives nothing.
pub fn prompt_body(text: &str, room: usize) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    if text.len() <= room {
        return Some(text.to_owned());
    }
    let mut end = room
        .saturating_sub(OVER_BUDGET_NOTICE.len())
        .min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    // Without a whole line in reach, the start of the line still goes in.
    let kept = match text[..end].rfind('\n') {
        Some(newline) => &text[..=newline],
        None => &text[..end],
    };
    Some(format!("{kept}{OVER_BUDGET_NOTICE}"))
}

/// Appends one `- ` bullet line, creating the file on first save.
pub fn save(path: &Path, text: &str, check: impl Fn() -> anyhow::Result<()>) -> anyhow::Result<()> {
    let trimmed = text.trim();
    let line = exact_line(trimmed.strip_prefix("- ").unwrap_or(trimmed), "text")?;
    let _edit = edit_lock();
    check()?;
    let mut content = read_for_edit(path)?;
    let previous_size = content.len();
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str("- ");
    content.push_str(line);
    content.push('\n');
    check_growth(previous_size, content.len())?;
    write_atomically(path, &content, check)
}

/// Replaces the one occurrence of `old_text` with `new_text`.
pub fn update(
    path: &Path,
    old_text: &str,
    new_text: &str,
    check: impl Fn() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let old = exact_line(old_text, "old_text")?;
    let new = exact_line(new_text, "new_text")?;
    let _edit = edit_lock();
    check()?;
    let content = read_for_edit(path)?;
    match content.matches(old).count() {
        0 => anyhow::bail!("No memory line contains that exact text; nothing was changed."),
        1 => {
            let updated = content.replacen(old, new, 1);
            check_growth(content.len(), updated.len())?;
            write_atomically(path, &updated, check)
        }
        count => anyhow::bail!(
            "That text appears {count} times in the memory file; quote more of one line so it matches once."
        ),
    }
}

/// Removes the one line that contains `text`.
pub fn forget(
    path: &Path,
    text: &str,
    check: impl Fn() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let needle = exact_line(text, "text")?;
    let _edit = edit_lock();
    check()?;
    let content = read_for_edit(path)?;
    match content.matches(needle).count() {
        0 => anyhow::bail!("No memory line contains that exact text; nothing was changed."),
        1 => {}
        count => anyhow::bail!(
            "That text appears {count} times in the memory file; quote more of one line so it matches once."
        ),
    }
    let remaining = content
        .split_inclusive('\n')
        .filter(|line| !line.contains(needle))
        .collect::<String>();
    write_atomically(path, &remaining, check)
}

fn check_growth(previous: usize, next: usize) -> anyhow::Result<()> {
    anyhow::ensure!(
        next <= MAX_FILE_BYTES || next <= previous,
        "Memory file exceeds {MAX_FILE_BYTES} bytes; shorten or forget existing lines first."
    );
    Ok(())
}

/// One line that an edit names or adds: non-empty, a single line, and bounded.
fn exact_line<'a>(text: &'a str, label: &str) -> anyhow::Result<&'a str> {
    anyhow::ensure!(
        !text.is_empty() && text.len() <= MAX_LINE_BYTES && !text.contains(['\n', '\r', '\0']),
        "Memory {label} must be one non-empty line of at most {MAX_LINE_BYTES} bytes."
    );
    Ok(text)
}

fn require_supported_line_endings(text: &str) -> anyhow::Result<()> {
    let bytes = text.as_bytes();
    anyhow::ensure!(
        !bytes
            .iter()
            .enumerate()
            .any(|(index, byte)| *byte == b'\r' && bytes.get(index + 1) != Some(&b'\n')),
        "Use LF or CRLF line endings in the memory file."
    );
    Ok(())
}

fn read_for_edit(path: &Path) -> anyhow::Result<String> {
    let text = read_bounded(path, MAX_FILE_BYTES * 4)?;
    require_supported_line_endings(&text)?;
    Ok(text)
}

fn write_atomically(
    path: &Path,
    text: &str,
    check: impl Fn() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let folder = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Memory file has no folder."))?;
    create_folder(folder)?;
    kanto_platform::private_file::write_private_checked(path, text.as_bytes(), check)
}

fn create_folder(folder: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind;

    if folder.is_dir() {
        return Ok(());
    }
    let parent = folder
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    create_folder(parent)?;
    match std::fs::create_dir(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists && folder.is_dir() => {}
        Err(error) => return Err(error),
    }
    // A first save must also persist the names of any newly created folders.
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests;
