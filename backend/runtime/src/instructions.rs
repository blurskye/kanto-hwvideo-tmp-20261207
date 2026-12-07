//! Project instruction files. The personal instructions file comes first, then
//! each folder from the project root down to the folder the agent works in
//! contributes its `AGENTS.md`, or its `CLAUDE.md` when it has no `AGENTS.md`.
//! Run admission captures these instructions and the skills list once. Kanto
//! supplies that shared context to provider adapters and passes it to workers.
use crate::credentials::scrub::Scrubber;
use crate::skills::files::{self, Entry, Root};
use crate::skills::{Locations, SkillFolder};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Name of the chat row that shows which files were loaded.
pub const TOOL_NAME: &str = "instruction_files";
const FILE_LIMIT: usize = 32 * 1024;
const TOTAL_LIMIT: usize = 96 * 1024;

/// What admission told the agent about the project, kept with the run so
/// workers receive the same and reads inside skill folders can be allowed.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProjectContext {
    /// Prompt text: instruction files, then the skills list.
    pub text: String,
    /// One line per instruction file, shown in the chat.
    pub files: Vec<String>,
    /// Directory identities of the skills in the prompt. Older snapshots lack this field.
    pub(crate) skill_folders: Option<Vec<SkillFolder>>,
}

impl ProjectContext {
    /// Only omit the default context; a completed scan with no skills must round-trip.
    pub(crate) fn is_uncaptured_empty(&self) -> bool {
        self.text.is_empty() && self.files.is_empty() && self.skill_folders.is_none()
    }

    pub(crate) fn skill_folders(&self) -> &[SkillFolder] {
        self.skill_folders.as_deref().unwrap_or_default()
    }

    /// A nonempty pre-capture context cannot prove which skill folders the agent saw.
    pub(crate) fn missing_skill_capture(&self) -> bool {
        !self.text.is_empty() && self.skill_folders.is_none()
    }

    /// Recover only verifiable descriptors, without changing the saved snapshot.
    pub(crate) async fn reopen_skills(&mut self) -> anyhow::Result<()> {
        if let Some(folders) = self
            .skill_folders
            .as_mut()
            .filter(|folders| !folders.is_empty())
        {
            let mut reopened = folders.clone();
            *folders = tokio::task::spawn_blocking(move || {
                for folder in &mut reopened {
                    folder.reopen();
                }
                reopened
            })
            .await?;
        }
        Ok(())
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    /// Text for the system prompt; empty when nothing was found.
    pub text: String,
    /// One line per file for the chat, noting any cut.
    pub files: Vec<String>,
}

/// Instruction files and the skills list for one run. `limit` bounds the text.
#[cfg(test)]
fn project_context(
    locations: &Locations,
    work: Option<&Path>,
    disabled: &HashSet<String>,
    limit: usize,
) -> ProjectContext {
    project_context_scrubbed(locations, work, disabled, limit, &Scrubber::default())
}

pub(crate) fn project_context_scrubbed(
    locations: &Locations,
    work: Option<&Path>,
    disabled: &HashSet<String>,
    limit: usize,
    scrub: &Scrubber,
) -> ProjectContext {
    // Below this there is no room for even the notes; the prompt stays as it is.
    if limit < 1024 {
        return ProjectContext {
            files: vec![
                "Instruction files and skills were left out: no room in the prompt.".into(),
            ],
            skill_folders: Some(Vec::new()),
            ..ProjectContext::default()
        };
    }
    // The skills list takes at most half the room, so instruction files keep the rest.
    let (skill_text, skill_folders) = capture_skills(locations, disabled, limit / 2);
    let skill_text = scrub.redact_output(&skill_text);
    let loaded = load_scrubbed(
        locations,
        work,
        limit.saturating_sub(skill_text.len() + 2),
        scrub,
    );
    let mut text = join_prompt(&loaded.text, &skill_text);
    // Omission notes are not charged to the budget above, so the cut is final.
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    ProjectContext {
        text,
        files: loaded.files,
        skill_folders: Some(skill_folders),
    }
}

fn join_prompt(first: &str, second: &str) -> String {
    match (first.is_empty(), second.is_empty()) {
        (true, _) => second.to_owned(),
        (_, true) => first.to_owned(),
        (false, false) => format!("{first}\n\n{second}"),
    }
}

fn capture_skills(
    locations: &Locations,
    disabled: &HashSet<String>,
    limit: usize,
) -> (String, Vec<SkillFolder>) {
    let (skills, total) = crate::skills::active(locations, disabled);
    let (mut skills, mut folders): (Vec<_>, Vec<_>) = skills.into_iter().unzip();
    let mut text = crate::skills::prompt(&skills);
    while text.len() > limit && !skills.is_empty() {
        skills.pop();
        folders.pop();
        text = crate::skills::prompt(&skills);
    }
    if skills.len() < total {
        let note = format!(
            "\n({} more skills are not listed; they are in Settings.)",
            total - skills.len()
        );
        if text.len() + note.len() <= limit {
            text.push_str(&note);
        }
    }
    (text, folders)
}

/// `work` is the folder the agent works in; it must lie inside the project.
#[cfg(test)]
fn load(locations: &Locations, work: Option<&Path>, limit: usize) -> Loaded {
    load_scrubbed(locations, work, limit, &Scrubber::default())
}

fn load_scrubbed(
    locations: &Locations,
    work: Option<&Path>,
    limit: usize,
    scrub: &Scrubber,
) -> Loaded {
    let limit = limit.min(TOTAL_LIMIT);
    let mut sources = vec![Source::Personal(locations.data_dir.join("AGENTS.md"))];
    let mut skipped = Vec::new();
    if let Some(root) = locations.project_root() {
        for dir in folders_down(&root, locations.project.as_deref(), work) {
            let mut chosen = None;
            for name in ["AGENTS.md", "CLAUDE.md"] {
                match dir.state(name) {
                    Entry::File => {
                        chosen = Some(name);
                        break;
                    }
                    Entry::Link => skipped.push(format!(
                        "{} ({})",
                        dir.path().join(name).display(),
                        files::LINK_NOTE
                    )),
                    _ => {}
                }
            }
            sources.extend(chosen.map(|name| Source::Project(dir.clone(), name)));
        }
    }
    let mut loaded = Loaded::default();
    const HEADING: &str =
        "Instruction files from this machine and project follow, most general first. Follow them.";
    for source in sources {
        let path = scrub.redact_output(&source.path().display().to_string());
        let heading = if loaded.text.is_empty() { HEADING } else { "" };
        let remaining = limit.saturating_sub(loaded.text.len());
        // Reserve the heading, path and longest possible cut note before reading.
        let reserve = heading.len() + path.len() + source.recovery_note().len() + 128;
        let available = FILE_LIMIT.min(remaining.saturating_sub(reserve));
        let Some((text, shown, total)) = source.read(available, scrub) else {
            continue;
        };
        if text.trim().is_empty() && shown >= total {
            continue;
        }
        if available == 0 {
            loaded
                .files
                .push(format!("{path} (Cut: no room left in the prompt)"));
            let note = format!(
                "\n\n[Not loaded, no room left: {path}. {}]",
                source.recovery_note()
            );
            if heading.len() + note.len() <= remaining {
                loaded.text.push_str(heading);
                loaded.text.push_str(&note);
            }
            continue;
        }
        loaded.text.push_str(heading);
        loaded.text.push_str(&format!("\n\n# {path}\n{text}"));
        if shown < total {
            let note = format!(
                "Cut: only the first {} KiB of {} KiB were loaded. {}",
                shown.div_ceil(1024),
                total.div_ceil(1024),
                source.recovery_note()
            );
            loaded.text.push_str(&format!("\n[{note}]"));
            loaded.files.push(format!("{path} ({note})"));
        } else {
            loaded.files.push(path);
        }
    }
    loaded
        .files
        .extend(skipped.iter().map(|path| scrub.redact_output(path)));
    loaded
}

/// An instruction file: the personal one as configured, or a regular file in a
/// project folder.
enum Source {
    Personal(PathBuf),
    Project(Root, &'static str),
}

impl Source {
    fn recovery_note(&self) -> &'static str {
        match self {
            Self::Personal(_) => "Restricted file access cannot recover omitted personal instructions outside the project. Shorten this file or increase the instruction budget before starting the run.",
            Self::Project(..) => "Read the project file for the rest.",
        }
    }

    fn path(&self) -> PathBuf {
        match self {
            Source::Personal(file) => file.clone(),
            Source::Project(dir, name) => dir.path().join(name),
        }
    }

    /// Bounded lossy text, the source bytes it covers, and the full source size.
    fn read(&self, limit: usize, scrub: &Scrubber) -> Option<(String, u64, u64)> {
        // A credential can start before the display bound and finish beyond it.
        let read_limit = limit.saturating_add(scrub.lookahead()).saturating_add(3);
        let (bytes, total) = match self {
            Source::Personal(file) => files::read_configured(file, read_limit)?,
            Source::Project(dir, name) => dir.read_limited(name, read_limit)?,
        };
        let total = total.max(bytes.len() as u64);
        if !scrub.is_empty() {
            let mut stream = scrub.stream();
            let clean = stream.push_bytes(&bytes, total <= bytes.len() as u64);
            let clean = String::from_utf8_lossy(&clean);
            let end = clean.floor_char_boundary(limit.min(clean.len()));
            let shown = if end < clean.len() || total > bytes.len() as u64 {
                (limit as u64).min(total.saturating_sub(1))
            } else {
                total
            };
            return Some((clean[..end].to_owned(), shown, total));
        }
        let mut text = String::with_capacity(bytes.len());
        let mut shown = 0;
        for chunk in bytes.utf8_chunks() {
            let valid = chunk.valid();
            let len = valid.floor_char_boundary((limit - text.len()).min(valid.len()));
            text.push_str(&valid[..len]);
            shown += len;
            if len < valid.len() {
                break;
            }
            let invalid = chunk.invalid();
            if !invalid.is_empty() {
                if limit - text.len() < char::REPLACEMENT_CHARACTER.len_utf8() {
                    break;
                }
                text.push(char::REPLACEMENT_CHARACTER);
                shown += invalid.len();
            }
        }
        Some((text, shown as u64, total))
    }
}

/// The project root, then each real folder down to `work`.
fn folders_down(root: &Root, project: Option<&Path>, work: Option<&Path>) -> Vec<Root> {
    let mut folders = vec![root.clone()];
    let inside = work
        .zip(project)
        .and_then(|(work, project)| work.strip_prefix(project).ok());
    if let Some(inside) = inside {
        let mut current = root.clone();
        for part in inside.components() {
            let Some(next) = current.child(part.as_os_str()) else {
                break;
            };
            folders.push(next.clone());
            current = next;
        }
    }
    folders
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locations(root: &Path) -> Locations {
        Locations {
            data_dir: root.join("data"),
            home: Some(root.join("home")),
            project: Some(root.join("project")),
            opened_project: None,
        }
    }

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn other_tools_personal_files_are_not_read() {
        let root = std::env::temp_dir().join(format!("kanto-instr-{}", uuid::Uuid::new_v4()));
        write(root.join("home/.claude/AGENTS.md"), "claude agents");
        write(root.join("home/.claude/CLAUDE.md"), "claude personal");
        write(root.join("project/AGENTS.md"), "project rules");
        let loaded = load(&locations(&root), Some(&root.join("project")), TOTAL_LIMIT);
        assert!(loaded.text.contains("project rules"));
        assert!(!loaded.text.contains("claude agents"));
        assert!(!loaded.text.contains("claude personal"));
        assert_eq!(loaded.files.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn personal_file_then_each_folder_with_claude_md_as_fallback() {
        let root = std::env::temp_dir().join(format!("kanto-instr-{}", uuid::Uuid::new_v4()));
        write(root.join("data/AGENTS.md"), "personal rules");
        write(
            root.join("home/.claude/CLAUDE.md"),
            "ignored: not a Kanto file",
        );
        write(root.join("project/AGENTS.md"), "root agents");
        write(root.join("project/CLAUDE.md"), "root claude is ignored");
        write(root.join("project/app/CLAUDE.md"), "app claude");
        write(
            root.join("project/app/api/notes.md"),
            "not an instruction file",
        );
        let work = root.join("project/app/api");
        let loaded = load(&locations(&root), Some(&work), TOTAL_LIMIT);
        let headers: Vec<_> = loaded
            .text
            .lines()
            .filter(|line| line.starts_with("# "))
            .collect();
        assert_eq!(headers.len(), 3);
        assert!(headers[0].ends_with("data/AGENTS.md"));
        assert!(headers[1].ends_with("project/AGENTS.md"));
        assert!(headers[2].ends_with("project/app/CLAUDE.md"));
        assert!(loaded.text.contains("personal rules"));
        assert!(!loaded.text.contains("root claude is ignored"));
        assert!(!loaded.text.contains("ignored: not a Kanto file"));
        assert_eq!(loaded.files.len(), 3);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn huge_files_are_cut_with_a_plain_note() {
        let root = std::env::temp_dir().join(format!("kanto-instr-{}", uuid::Uuid::new_v4()));
        write(root.join("project/AGENTS.md"), &"é".repeat(100 * 1024));
        let loaded = load(&locations(&root), None, TOTAL_LIMIT);
        assert!(loaded.text.len() < TOTAL_LIMIT);
        assert!(loaded
            .text
            .contains("Cut: only the first 32 KiB of 200 KiB were loaded"));
        assert!(loaded.files[0].contains("Cut:"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_project_is_not_read() {
        let root = std::env::temp_dir().join(format!("kanto-instr-{}", uuid::Uuid::new_v4()));
        write(root.join("outside/secret.md"), "secret");
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::os::unix::fs::symlink(
            root.join("outside/secret.md"),
            root.join("project/AGENTS.md"),
        )
        .unwrap();
        let loaded = load(&locations(&root), None, TOTAL_LIMIT);
        assert!(loaded.text.is_empty());
        assert_eq!(loaded.files.len(), 1);
        assert!(loaded.files[0].ends_with("(skipped a linked file)"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_full_prompt_gets_no_instruction_text() {
        let root = std::env::temp_dir().join(format!("kanto-instr-{}", uuid::Uuid::new_v4()));
        write(root.join("project/AGENTS.md"), "rules");
        write(
            root.join("data/skills/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: Alpha.\n---\n",
        );
        let none = HashSet::new();
        let full = project_context(&locations(&root), None, &none, 10);
        assert!(full.text.is_empty() && full.skill_folders().is_empty());
        assert_eq!(full.files.len(), 1);
        let room = project_context(&locations(&root), None, &none, 4096);
        assert!(room.text.contains("rules") && room.text.len() <= 4096);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn reopening_skill_descriptors_preserves_the_saved_capture() {
        let root = std::env::temp_dir().join(format!("kanto-instr-{}", uuid::Uuid::new_v4()));
        write(
            root.join("data/skills/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: Alpha.\n---\n",
        );
        let captured = project_context(&locations(&root), None, &HashSet::new(), 4096);
        let saved = serde_json::to_string(&captured).unwrap();
        let mut restored: ProjectContext = serde_json::from_str(&saved).unwrap();
        assert!(!restored.missing_skill_capture());
        restored.reopen_skills().await.unwrap();
        assert_eq!(restored, captured);
        assert_eq!(serde_json::to_string(&restored).unwrap(), saved);

        let old: ProjectContext = serde_json::from_value(serde_json::json!({
            "text": captured.text,
            "files": [],
        }))
        .unwrap();
        assert!(old.missing_skill_capture());
        assert!(old.skill_folders().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_skill_file_is_not_a_skill() {
        let root = std::env::temp_dir().join(format!("kanto-instr-{}", uuid::Uuid::new_v4()));
        write(
            root.join("outside/note.md"),
            "---\nname: x\ndescription: Not mine.\n---\n",
        );
        let folder = root.join("project/.claude/skills/linked");
        std::fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(root.join("outside/note.md"), folder.join("SKILL.md")).unwrap();
        let context = project_context(&locations(&root), None, &HashSet::new(), 64 * 1024);
        assert!(context.skill_folders().is_empty());
        assert!(!context.text.contains("linked"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
