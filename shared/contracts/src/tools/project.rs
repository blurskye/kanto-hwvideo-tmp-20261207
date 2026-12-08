//! Project tool arguments and factual, backend-produced result details.
use crate::attachments::StoredAttachment;
use serde::{Deserialize, Serialize};

pub const MAX_READ_OFFSET: u64 = 8 * 1024 * 1024;
pub const MAX_READ_LINES: u32 = 2_000;

/// Line offsets are one-based; a page never changes source text or line endings.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadFile {
    pub path: String,
    #[serde(default = "first_line")]
    pub offset: u64,
    #[serde(default = "read_lines")]
    pub limit: u32,
}
impl ReadFile {
    pub const MAX_OFFSET: u64 = 8 * 1024 * 1024;
    pub const MAX_LINES: u32 = 2000;
}

fn first_line() -> u64 {
    1
}
fn read_lines() -> u32 {
    ReadFile::MAX_LINES
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchFiles {
    pub pattern: String,
    #[serde(default = "default_cwd")]
    pub path: String,
    pub include: Option<String>,
    #[serde(default = "default_search_results")]
    pub max_results: u32,
    #[serde(default)]
    pub case_insensitive: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindFiles {
    pub pattern: String,
    #[serde(default = "default_cwd")]
    pub path: String,
    #[serde(default = "default_find_results")]
    pub max_results: u32,
    /// How many directory levels to enter; 1 lists only what is directly under `path`.
    #[serde(default)]
    pub max_depth: Option<u32>,
}

fn default_search_results() -> u32 {
    200
}
fn default_find_results() -> u32 {
    500
}

/// `file_patch` takes one patch in Codex's apply_patch format.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditFiles {
    pub patch: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Created,
    #[default]
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditCheckout {
    pub project_directory_id: String,
    pub worktree: Option<String>,
}

/// Only confirmed published changes belong in this list, not planned edits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    #[serde(default)]
    pub kind: FileChangeKind,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunCommand {
    pub command: String,
    #[serde(default = "default_cwd")]
    pub cwd: String,
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub notify: Option<JobNotify>,
}
impl RunCommand {
    pub fn timeout_seconds(&self) -> u64 {
        self.timeout_seconds
            .unwrap_or(if self.background { 3600 } else { 120 })
    }
}
fn default_cwd() -> String {
    ".".into()
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobNotify {
    #[default]
    Exit,
    Lines,
}

/// The maximum number of finished commands in one listing page.
pub const BACKGROUND_JOB_HISTORY_PAGE_SIZE: usize = 24;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackgroundJob {
    pub id: String,
    pub chat_id: i64,
    pub started_by_run_id: String,
    pub command: String,
    pub cwd: String,
    pub notify: JobNotify,
    pub status: String,
    pub exit_code: Option<i32>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
}

/// An owner-only stream from the retained tail or the last observed byte offset.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobOutputRequest {
    pub chat_id: i64,
    pub job_id: String,
    pub after_offset: Option<i64>,
}

impl JobOutputRequest {
    pub fn is_valid(&self) -> bool {
        self.chat_id > 0
            && self.job_id.strip_prefix("job-").is_some_and(|suffix| {
                suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            && self.after_offset.is_none_or(|offset| offset >= 0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobOutput {
    /// Pass this offset to the next read; reads never consume shared output.
    pub next_offset: i64,
    pub job_id: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub output: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Exited,
    TimedOut,
    Cancelled,
    OutputLimit,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandOutcome {
    /// Backend-generated supervisor identity; never a model-selected unit/PID.
    pub scope: String,
    pub status: CommandStatus,
    /// Supervisor-reported shell status; ordinary exit codes pass through.
    /// Bubblewrap can encode a signalled command as 128 + signal.
    pub exit_code: Option<i32>,
    /// Known signal terminating the supervised launcher itself; not inferred
    /// from a 128+n exit code, which could also be an explicit shell exit.
    pub signal: Option<i32>,
    /// Byte lengths of the retained streams as rendered in the output.
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub output_lossy: bool,
    pub output_truncated: bool,
    /// False means process-tree settlement could not be confirmed.
    pub cleanup_confirmed: bool,
}

impl CommandOutcome {
    /// Render the same command transcript on all targets.
    #[must_use]
    pub fn render_streams(&self, note: &str, stdout: &str, stderr: &str) -> String {
        let header =
            serde_json::to_string(self).expect("Command outcome contains primitive values");
        format!("{header}\n{note}\nstdout:\n{stdout}\nstderr:\n{stderr}")
    }

    /// Split the supervisor's rendered output only when its header and both
    /// displayed byte lengths match, including for lossily decoded streams.
    #[must_use]
    pub fn rendered_streams<'a>(&self, raw: &'a str) -> Option<(&'a str, &'a str, &'a str)> {
        let (header, rest) = raw.split_once('\n')?;
        if serde_json::from_str::<Self>(header).ok().as_ref() != Some(self) {
            return None;
        }
        let (note, streams) = rest.split_once("\nstdout:\n")?;
        let split = usize::try_from(self.stdout_bytes).ok()?;
        let stdout = streams.get(..split)?;
        let stderr = streams.get(split..)?.strip_prefix("\nstderr:\n")?;
        (stderr.len() as u64 == self.stderr_bytes).then_some((note, stdout, stderr))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolRefusal {
    Reviewer {
        reason: String,
    },
    BwrapMissing,
    #[serde(rename = "SANDBOX_UNAVAILABLE")]
    SandboxUnavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProjectToolDetails {
    Refused {
        refusal: ToolRefusal,
    },
    /// A saved tool rule refused the call before any effect.
    BlockedByRule,
    /// The request may have acted, but its external effect is not confirmed.
    UnknownOutcome,
    FileEdits {
        files: Vec<FileChange>,
        omitted_files: usize,
    },
    Command(CommandOutcome),
    /// The worker started by a delegation call, including calls that awaited its report.
    StartedWorker {
        run_id: String,
    },
    /// Files a tool stored as attachments of the project, such as generated media.
    Attachments {
        files: Vec<StoredAttachment>,
    },
}

impl ProjectToolDetails {
    pub fn reviewer_block(&self) -> Option<&str> {
        match self {
            Self::Refused {
                refusal: ToolRefusal::Reviewer { reason },
            } => Some(reason),
            _ => None,
        }
    }
}
