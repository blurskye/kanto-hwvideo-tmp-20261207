//! Ephemeral runtime-owned host terminals. Scope/acknowledgement are intent,
//! never authentication or a promise of Project-only confinement.
use serde::{Deserialize, Serialize};

pub const MAX_ROWS: u16 = 80;
pub const MAX_COLS: u16 = 200;
pub const MAX_INPUT_BYTES: usize = 16 * 1024;
pub const MAX_CELL_BYTES: usize = 64;
pub const SCROLLBACK_ROWS: usize = 2000;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalScope {
    pub runtime_id: String,
    pub project_directory_id: String,
    pub chat_id: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostAccessAcknowledgement {
    FullHostAccess,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalSize {
    pub rows: u16,
    pub cols: u16,
}
impl Default for TerminalSize {
    fn default() -> Self {
        Self { rows: 24, cols: 80 }
    }
}
impl TerminalSize {
    pub fn valid(self) -> bool {
        (2..=MAX_ROWS).contains(&self.rows) && (2..=MAX_COLS).contains(&self.cols)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartTerminal {
    pub scope: TerminalScope,
    /// A changed intent must use a new operation ID. Reconnect may retry this ID.
    pub operation_id: String,
    pub acknowledgement: Option<HostAccessAcknowledgement>,
    pub size: TerminalSize,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadTerminal {
    pub scope: TerminalScope,
    pub session_id: String,
    /// Only live output can be omitted at a matching revision.
    pub after_revision: Option<u64>,
    /// Bounded history viewport, zero is live. No global parser scroll position.
    pub scrollback: usize,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalCommand {
    pub scope: TerminalScope,
    pub session_id: String,
    /// Starts at 1; retry the SAME sequence AND action after uncertain transport.
    pub sequence: u64,
    pub action: TerminalAction,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TerminalAction {
    Input { text: String, paste: bool },
    Resize { size: TerminalSize },
    Close,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalPhase {
    Starting,
    Running,
    Eof,
    Exited,
    Closing,
    Closed,
    Revoked,
    TimedOut,
    OutputLimit,
    Failed,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalStatus {
    pub phase: TerminalPhase,
    pub exit_code: Option<u32>,
    pub signal: Option<String>,
    /// True only when no child was created, or cgroup empty + supervisor reaped.
    pub cleanup_confirmed: bool,
    pub output_bytes: u64,
    pub detail: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminalColor {
    Default,
    Indexed { index: u8 },
    Rgb { r: u8, g: u8, b: u8 },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalCell {
    pub text: String,
    pub wide: bool,
    pub continuation: bool,
    pub foreground: TerminalColor,
    pub background: TerminalColor,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRow {
    pub cells: Vec<TerminalCell>,
    pub wrapped: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalModes {
    pub application_cursor: bool,
    pub application_keypad: bool,
    pub bracketed_paste: bool,
    pub alternate_screen: bool,
    /// Informational: pointer reporting is not yet exposed by this client.
    pub mouse_reporting: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalScreen {
    pub size: TerminalSize,
    pub rows: Vec<TerminalRow>,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    pub scrollback: usize,
    pub scrollback_available: usize,
    pub modes: TerminalModes,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSnapshot {
    pub scope: TerminalScope,
    pub session_id: String,
    pub revision: u64,
    /// Sequence after the last settled command. A failed or partial write can
    /// consume a sequence too; this number does not acknowledge delivery.
    pub next_sequence: u64,
    pub status: TerminalStatus,
    /// Input and resize replies acknowledge the command without projecting a grid.
    pub screen: Option<TerminalScreen>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalError {
    Unauthorized,
    StaleScope,
    AcknowledgementRequired,
    InvalidRequest,
    NotFound,
    Busy,
    SequenceConflict,
    NotRunning,
    Unavailable,
}
pub type TerminalResult<T> = Result<T, TerminalError>;
impl std::fmt::Display for TerminalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unauthorized => "Current administrator and project authority is required.",
            Self::StaleScope => "The runtime, project or chat changed.",
            Self::AcknowledgementRequired => "A terminal has full host OS access. Explicit acknowledgement is required.",
            Self::InvalidRequest => "Invalid or oversized terminal request.",
            Self::NotFound => "Terminal is unavailable (sessions do not survive daemon restart).",
            Self::Busy => "Terminal capacity or input queue is busy. No new input was admitted.",
            Self::SequenceConflict => "Terminal input sequence changed. Reconcile before sending more input.",
            Self::NotRunning => "The terminal is not accepting input.",
            Self::Unavailable => "Terminal admission or acknowledgement is unavailable. No input will be replayed as a new operation.",
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_intent_cannot_contain_verified_authority_or_infer_consent() {
        let mut value = serde_json::json!({"scope":{"runtime_id":"machine","project_directory_id":"directory","chat_id":1},
            "operation_id":"one","size":{"rows":24,"cols":80}});
        let request: StartTerminal = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(request.acknowledgement, None);
        value["principal"] = serde_json::json!({"user_id":"owner","role":"admin"});
        assert!(serde_json::from_value::<StartTerminal>(value).is_err());
    }
}
