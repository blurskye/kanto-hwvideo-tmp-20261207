//! Retained transcript presentation from authorized public messages/events.
//! No canonical writes, execution loop, selected-session lookup or lifecycle
//! transition engine. Shell owns grapheme wrapping/viewport virtualization.
mod activity;
mod markdown;
mod pieces;
pub(super) mod questions;
mod run;
mod syntax;
#[cfg(test)]
mod tests;
mod tool;

use super::events::RunTicket;
use super::projection::{CardTone, ReadingPosition, SourceAnchor, SourceLayout, SourceLine};
use super::theme;
use crate::connection::Session;
use crate::render::{display_text, ToolDisplay, ToolState};
use kanto_contracts::conversations::transcript::{ContentPage, ContentRequest, TranscriptEntry};
use kanto_contracts::device_preferences::{CodemodeCallView, ThinkingView, ToolCallView};
use kanto_contracts::runs::{AgentEvent, SequencedAgentEvent};
use kanto_contracts::tools::ToolPresentation;
use kanto_frontend_shared::conversations::run_projection::RunProjection;
use kanto_frontend_shared::presentation::tool_views;
use markdown::{style, Markdown, LINK, MUTED, RED, TEXT};
use ratatui::{
    style::Modifier,
    text::{Line, Span},
};
use std::collections::{HashMap, HashSet};
pub(crate) use syntax::{read_captured_syntax, SyntaxTicket};

pub(super) const TURN_FAILED: &str = "Couldn't finish.";
const LIMIT_MARKER: &str = "Usage limit reached.";

fn format_user_time(time: jiff::Zoned) -> String {
    time.strftime("%-I:%M %P").to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BlockId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApplyResult {
    Applied,
    Duplicate,
    Gap { expected: i64, received: i64 },
    WrongRun,
}
#[derive(Clone)]
pub(crate) struct ToolTarget {
    // Actual immutable client epoch, not reusable runtime/principal labels.
    origin: Session,
    pub block: BlockId,
    pub chat_id: i64,
    pub message_id: Option<i64>,
    pub run_id: Option<String>,
    /// Empty only when legacy history has no public correlation ID. Its actual
    /// message ID remains the inspection target; never invent a provider call ID.
    pub call_id: String,
    pub revision: u64,
}
impl PartialEq for ToolTarget {
    fn eq(&self, other: &Self) -> bool {
        self.block == other.block
            && self.chat_id == other.chat_id
            && self.message_id == other.message_id
            && self.run_id == other.run_id
            && self.call_id == other.call_id
            && self.revision == other.revision
            && self
                .origin
                .reply(Ok(()))
                .into_current(&other.origin)
                .is_ok()
    }
}
impl Eq for ToolTarget {}
impl std::fmt::Debug for ToolTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolTarget")
            .field("block", &self.block)
            .field("chat_id", &self.chat_id)
            .field("message_id", &self.message_id)
            .field("run_id", &self.run_id)
            .field("call_id", &self.call_id)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}
#[derive(Clone)]
pub(crate) struct BlockTarget {
    pub block: BlockId,
    pub revision: u64,
    origin: Session,
}
impl PartialEq for BlockTarget {
    fn eq(&self, other: &Self) -> bool {
        self.block == other.block
            && self.revision == other.revision
            && self
                .origin
                .reply(Ok(()))
                .into_current(&other.origin)
                .is_ok()
    }
}
impl Eq for BlockTarget {}
impl std::fmt::Debug for BlockTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlockTarget")
            .field("block", &self.block)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolSource {
    Output,
    Arguments,
    Before,
    After,
    FileBefore(usize),
    FileAfter(usize),
}
#[derive(Clone, Debug)]
pub(crate) enum TranscriptAction {
    InspectTool(ToolTarget),
    CopyTool {
        target: ToolTarget,
        source: ToolSource,
    },
    CopyBlock(BlockTarget),
}
pub(crate) enum ActionResult {
    Inspect(ToolInspection),
    Copy(String),
}
pub(crate) struct ToolInspection {
    pub target: ToolTarget,
    pub state: ToolState,
    pub title: String,
    pub presentation: ToolPresentation,
    pub arguments: String,
    pub arguments_complete: bool,
    pub output: String,
    pub next_content: Option<ContentRequest>,
    pub presentation_deferred: bool,
}
/// Where a tool block sits in a folded run of tool calls.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Fold {
    #[default]
    None,
    /// The run's first call, which shows the summary line.
    Head {
        count: usize,
        failed: usize,
        duration: Option<u64>,
        open: bool,
        pinned: bool,
    },
    Member {
        open: bool,
        pinned: bool,
        last: bool,
    },
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    User,
    Answer,
    Reasoning,
    Notice,
    Error,
    Tool,
}
struct Block {
    id: BlockId,
    revision: u64,
    chat_id: i64,
    message_id: Option<i64>,
    run_id: Option<String>,
    /// Durable event range that produced this live block.
    event_range: Option<(i64, i64)>,
    kind: Kind,
    markdown: Markdown,
    tool: Option<ToolDisplay>,
    child_label: Option<(String, String)>,
    completed: bool,
    streaming: bool,
    expanded: Option<bool>,
    fold: Fold,
    thought_started: Option<std::time::Instant>,
    thought_duration: Option<std::time::Duration>,
    sent_at: Option<String>,
    expected_chars: u64,
    received_chars: u64,
    snapshot: Option<TranscriptEntry>,
    presentation_loaded: bool,
    captured: kanto_contracts::conversations::captured_syntax::CapturedMetadata,
    syntax: Vec<kanto_contracts::conversations::captured_syntax::CapturedSyntaxView>,
    start: usize,
    len: usize,
}
impl Block {
    fn text(
        id: BlockId,
        chat_id: i64,
        kind: Kind,
        source: String,
        no_color: bool,
        settled: bool,
    ) -> Self {
        let chars = source.chars().count() as u64;
        let mut markdown = Markdown::default();
        markdown.replace(source, kind == Kind::Reasoning, no_color, settled);
        Self {
            id,
            revision: 1,
            chat_id,
            message_id: None,
            run_id: None,
            event_range: None,
            kind,
            markdown,
            tool: None,
            child_label: None,
            completed: false,
            streaming: !settled,
            expanded: None,
            fold: Fold::None,
            thought_started: None,
            thought_duration: None,
            sent_at: None,
            expected_chars: chars,
            received_chars: chars,
            snapshot: None,
            presentation_loaded: false,
            captured: Default::default(),
            syntax: Vec::new(),
            start: 0,
            len: 0,
        }
    }
    fn complete_source(&self) -> bool {
        self.received_chars == self.expected_chars
    }
    fn source(&self) -> &str {
        self.tool
            .as_ref()
            .map_or(self.markdown.source.as_str(), |t| t.output.as_str())
    }
}

type ScriptKey = (Option<String>, String);

#[derive(Default)]
struct ScriptRows {
    parents: HashSet<BlockId>,
    children: HashSet<BlockId>,
}

pub(crate) struct Transcript {
    origin: Option<Session>,
    no_color: bool,
    tool_calls: ToolCallView,
    thinking: ThinkingView,
    codemode_calls: CodemodeCallView,
    script_output_open: HashSet<BlockId>,
    scripts: HashMap<ScriptKey, ScriptRows>,
    script_links: HashMap<BlockId, (ScriptKey, bool)>,
    opened_runs: HashSet<BlockId>,
    open_activity: HashMap<BlockId, bool>,
    focused_activity: Option<BlockId>,
    pub(super) usage_limits: HashMap<BlockId, super::usage_limit::Notice>,
    #[cfg(test)]
    pub(super) capture_unix_time: Option<i64>,
    focused_tool: Option<BlockId>,
    focused_reasoning: Option<BlockId>,
    reading: ReadingPosition,
    next_id: u64,
    blocks: Vec<Block>,
    index: HashMap<BlockId, usize>,
    stored: HashMap<i64, BlockId>,
    calls: HashMap<(String, String), BlockId>,
    lines: Vec<SourceLine>,
    run: Option<RunTicket>,
    replay_sequence: i64,
    live_sequence: i64,
    live_started: bool,
    canonical_through: Option<i64>,
    saved_todos: Option<Vec<kanto_contracts::todos::Todo>>,
    todo_sequence: i64,
    projection: Option<RunProjection>,
    retry_activity: Option<String>,
    failed_turn: Option<(BlockId, super::retry::FailedTurn)>,
    question_input: Option<questions::QuestionInput>,
    bot_ask_target: Option<(BlockId, String)>,
    bot_ask_failure: Option<(BlockId, String)>,
    projected: HashMap<usize, BlockId>,
    /// Live blocks that just arrived or finished, for a brief highlight.
    /// Replayed history never lands here.
    arrived: Vec<(BlockId, std::time::Instant)>,
}
impl Transcript {
    pub(crate) fn new(no_color: bool) -> Self {
        Self {
            origin: None,
            no_color,
            tool_calls: ToolCallView::default(),
            thinking: ThinkingView::Full,
            codemode_calls: CodemodeCallView::Tools,
            script_output_open: HashSet::new(),
            scripts: HashMap::new(),
            script_links: HashMap::new(),
            opened_runs: HashSet::new(),
            open_activity: HashMap::new(),
            focused_activity: None,
            usage_limits: HashMap::new(),
            #[cfg(test)]
            capture_unix_time: None,
            focused_tool: None,
            focused_reasoning: None,
            reading: ReadingPosition::FollowLatest,
            next_id: 1,
            blocks: Vec::new(),
            index: HashMap::new(),
            stored: HashMap::new(),
            calls: HashMap::new(),
            lines: Vec::new(),
            run: None,
            replay_sequence: 0,
            live_sequence: 0,
            live_started: false,
            canonical_through: None,
            saved_todos: None,
            todo_sequence: 0,
            projection: None,
            retry_activity: None,
            failed_turn: None,
            question_input: None,
            bot_ask_target: None,
            bot_ask_failure: None,
            projected: HashMap::new(),
            arrived: Vec::new(),
        }
    }
    fn remember_failed_turn(&mut self, block: &Block, live_event: Option<&AgentEvent>) {
        let run_id = match (block.snapshot.as_ref(), live_event) {
            (Some(entry), _) => entry
                .failed_run
                .as_ref()
                .filter(|notice| notice.retry_allowed)
                .filter(|_| {
                    !self.blocks.iter().any(|later| {
                        later.kind == Kind::User
                            && later.message_id.is_none_or(|id| id > entry.message.id)
                    })
                })
                .map(|notice| notice.run_id.as_str()),
            (
                None,
                Some(AgentEvent::RunFailed {
                    stop: None,
                    user_started: true,
                    ..
                }),
            ) => block.run_id.as_deref(),
            _ => None,
        };
        if self
            .failed_turn
            .as_ref()
            .is_some_and(|(id, _)| *id == block.id)
        {
            if run_id.is_none() {
                self.clear_failed_turn();
            }
        } else if let Some(run_id) = run_id {
            self.clear_failed_turn();
            self.failed_turn = Some((block.id, super::retry::FailedTurn::new(run_id.to_owned())));
        }
    }

    pub(super) fn retry_target(&self) -> Option<&super::retry::FailedTurn> {
        self.failed_turn.as_ref().map(|(_, turn)| turn)
    }
    pub(super) fn retry_pending(&self) -> bool {
        self.retry_target().is_some_and(|turn| turn.pending)
    }
    pub(super) fn update_failed_turn(
        &mut self,
        change: impl FnOnce(&mut super::retry::FailedTurn),
    ) {
        if let Some((id, turn)) = &mut self.failed_turn {
            change(turn);
            if let Some(&index) = self.index.get(id) {
                self.refresh(index);
            }
        }
    }
    pub(super) fn clear_failed_turn(&mut self) {
        if let Some((id, _)) = self.failed_turn.take() {
            if let Some(&index) = self.index.get(&id) {
                self.refresh(index);
            }
        }
    }

    pub(crate) fn bind_origin(&mut self, session: &Session) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.origin
                .as_ref()
                .is_none_or(|old| old.reply(Ok(())).into_current(session).is_ok()),
            "This chat is from an earlier connection. Reopen it."
        );
        if self.origin.is_none() {
            self.origin = Some(session.clone());
        }
        Ok(())
    }
    pub(crate) fn bind_run(&mut self, ticket: RunTicket) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.origin.is_some(),
            "Couldn't load the chat. Reconnect to try again."
        );
        anyhow::ensure!(
            !ticket.run_id.is_empty() && ticket.chat_id > 0 && ticket.accepted_sequence >= 0,
            "Couldn't load the run."
        );
        if self.run.as_ref() == Some(&ticket) {
            return Ok(());
        }
        anyhow::ensure!(
            self.run
                .as_ref()
                .is_none_or(|old| old.run_id != ticket.run_id),
            "The chat changed. Reload it."
        );
        anyhow::ensure!(
            self.blocks.iter().all(|b| b.chat_id == ticket.chat_id),
            "Transcript belongs to another chat."
        );
        self.live_sequence = ticket.accepted_sequence;
        self.todo_sequence = 0;
        self.replay_sequence = 0;
        self.live_started = false;
        self.clear_failed_turn();
        self.start_projection(&ticket);
        self.question_input = None;
        self.run = Some(ticket);
        self.refresh_bot_ask_target();
        Ok(())
    }
    /// Snapshot adoption is explicit and preflighted, not bind_run's blind
    /// cursor reset. Retained live bytes/disclosures/anchors are never replaced
    /// with guessed text-matched canonical rows.
    pub(crate) fn install_observation(
        &mut self,
        snapshot: &super::observation::RunSnapshot,
    ) -> anyhow::Result<(
        super::observation::RunResume,
        Option<(i64, super::usage_limit::Notice)>,
    )> {
        anyhow::ensure!(self.origin.is_some(), "Couldn't read the run's updates.");
        anyhow::ensure!(
            self.blocks
                .iter()
                .all(|block| block.chat_id == snapshot.ticket.chat_id),
            "Wrong canonical chat."
        );
        let run_id = snapshot.ticket.run_id.as_str();
        let same_run = self.run.as_ref().is_some_and(|run| run.run_id == run_id);
        // The backend's replay cursor marks the prefix already saved to chat
        // history, even if the completion arrived while disconnected. Retire
        // only blocks entirely inside it; retain the later live tail.
        let committed_prefix = same_run;
        let superseded = |block: &Block| {
            superseded_live(block, run_id)
                || (committed_prefix
                    && is_unbound_live(block)
                    && block
                        .event_range
                        .is_some_and(|(_, end)| end <= snapshot.run.replay_after))
        };
        let reconciled = |block: &Block| {
            superseded(block)
                || (committed_prefix
                    && block.run_id.as_deref() == Some(run_id)
                    && block.event_range.is_some_and(|(start, end)| {
                        start > snapshot.run.replay_after
                            || (end > snapshot.run.replay_after
                                && block.tool.as_ref().is_some_and(|tool| {
                                    tool.state == ToolState::Running && !tool.call_id.is_empty()
                                }))
                    }))
        };
        self.validate_page_retiring(
            &snapshot.history,
            snapshot.run.transcript_message_id,
            &reconciled,
        )?;
        let unbound_live = self.has_unbound_live(&reconciled);
        anyhow::ensure!(
            !unbound_live || (same_run && snapshot.run.replay_after <= snapshot.applied_cursor()),
            "Could not match the live answer to saved history; your text was kept."
        );
        if same_run {
            anyhow::ensure!(
                self.run.as_ref() == Some(&snapshot.ticket),
                "This view is for a different run."
            );
            anyhow::ensure!(
                self.canonical_through
                    .is_none_or(|through| through <= snapshot.run.transcript_message_id),
                "Saved history went backwards; your text was not changed."
            );
        }
        // Move the full notice before retiring its live row so any in-flight
        // stopped-run read can still find it by run ID.
        let limit = self
            .live_usage_limit(&superseded)
            .and_then(|id| self.take_usage_limit_notice(&snapshot.history, id));
        self.retire_superseded(&superseded);
        let ticket = RunTicket {
            run_id: snapshot.ticket.run_id.clone(),
            chat_id: snapshot.ticket.chat_id,
            accepted_sequence: snapshot.run.snapshot_sequence,
        };
        if same_run {
            // Previously applied live frames become duplicate replay, preserving
            // the same unfinished block. The new floor is installed with the
            // canonical page before any sparse shared replay is admitted.
            self.replay_sequence = self.replay_sequence.max(if self.live_started {
                self.live_sequence
            } else {
                0
            });
            self.live_sequence = ticket.accepted_sequence;
            self.live_started = false;
            self.run = Some(ticket.clone());
        } else {
            self.bind_run(ticket.clone())?;
        }
        self.canonical_through = Some(snapshot.run.transcript_message_id);
        Ok((
            super::observation::RunResume {
                ticket,
                after_sequence: snapshot.run.replay_after,
                replay_through: snapshot.run.snapshot_sequence,
            },
            limit,
        ))
    }
    pub(crate) fn run_projection(&self) -> Option<&RunProjection> {
        self.projection.as_ref()
    }
    pub(crate) fn lines(&self) -> &[SourceLine] {
        &self.lines
    }
    pub(super) fn prompts(&self) -> impl DoubleEndedIterator<Item = (BlockId, &str)> {
        self.blocks.iter().filter_map(|block| {
            let source = block.source();
            (block.kind == Kind::User && block.complete_source() && !source.trim().is_empty())
                .then_some((block.id, source))
        })
    }

    pub(crate) fn display_rows(
        &self,
        spinner: &str,
        copy: bool,
        running: bool,
        limit_actions: bool,
    ) -> Vec<SourceLine> {
        let mut add_speaker = true;
        let mut rows = Vec::with_capacity(self.lines.len());
        let mut folds = self.activity_folds(running).peekable();
        let mut retry_in_fold = false;
        let current_limit = self.current_limit_block();
        for (index, b) in self.blocks.iter().enumerate() {
            while folds.peek().is_some_and(|fold| fold.end() <= index) {
                folds.next();
            }
            let fold = folds.peek().filter(|fold| fold.covers(index));
            let fold_header = fold.filter(|fold| fold.start() == index);
            let visible = fold.is_none_or(|fold| fold.visible(self, b));
            let block_rows = &self.lines[b.start..b.start + b.len];
            if fold_header.is_none() && (!visible || block_rows.is_empty()) {
                continue;
            }
            let anchor = SourceAnchor {
                block: b.id.0,
                line: usize::MAX,
                byte: 0,
            };
            if let Some(notice) = self.usage_limits.get(&b.id) {
                let now = kanto_platform::clock::unix_timestamp();
                #[cfg(test)]
                let now = self.capture_unix_time.unwrap_or(now);
                rows.extend(notice.display(
                    anchor,
                    self.no_color,
                    limit_actions && current_limit == Some(b.id),
                    now,
                ));
                continue;
            }
            match b.kind {
                Kind::User => add_speaker = true,
                Kind::Tool
                    if b.tool
                        .as_ref()
                        .is_some_and(|tool| tool.presentation().question.is_some()) => {}
                Kind::Reasoning | Kind::Answer | Kind::Tool if add_speaker => {
                    add_speaker = false;
                    // Saved transcript entries don't record the producing agent/model.
                    rows.push(SourceLine {
                        anchor: SourceAnchor {
                            line: usize::MAX - 4,
                            ..anchor
                        },
                        line: Line::from(Span::styled(
                            "Assistant",
                            style(theme::PURPLE, self.no_color).add_modifier(Modifier::BOLD),
                        )),
                        layout: SourceLayout::Plain,
                    });
                }
                _ => {}
            }
            if let Some(fold) = fold_header {
                rows.push(fold.row(self, spinner));
                retry_in_fold |= fold.live();
            }
            if !visible {
                continue;
            }
            for source in block_rows {
                let mut row = source.clone();
                if let SourceLayout::CardTop {
                    trailing,
                    tone: CardTone::Code,
                } = &mut row.layout
                {
                    if !copy || self.fenced_source(row.anchor).is_none() {
                        *trailing = Line::default();
                    }
                }
                if let Some(span) = row.line.spans.first_mut() {
                    // Only typed transcript chrome can carry the animated marker.
                    if matches!(row.layout, SourceLayout::ToolHeader { .. }) && span.content == "⠋ "
                    {
                        span.content = format!("{spinner} ").into();
                    } else if row.anchor.line == usize::MAX
                        && b.kind == Kind::Reasoning
                        && b.streaming
                    {
                        span.content = format!("✻ Thinking… {spinner}").into();
                    }
                }
                rows.push(row);
            }
        }
        if let (Some(label), Some(block)) = (
            self.retry_activity.as_ref().filter(|_| !retry_in_fold),
            self.blocks.last(),
        ) {
            rows.push(SourceLine {
                anchor: SourceAnchor {
                    block: block.id.0,
                    line: usize::MAX - 5,
                    byte: 0,
                },
                line: Line::styled(format!("↻ {label}"), style(theme::MUTED, self.no_color)),
                layout: SourceLayout::Plain,
            });
        }
        rows
    }
    pub(super) fn current_limit_block(&self) -> Option<BlockId> {
        self.blocks
            .iter()
            .rev()
            .find(|b| b.kind != Kind::Notice && !(b.kind == Kind::Answer && b.source().is_empty()))
            .filter(|b| b.kind == Kind::Error && b.source() == LIMIT_MARKER)
            .map(|b| b.id)
    }

    pub(super) fn limit_pending(&self) -> bool {
        self.current_limit_block()
            .and_then(|id| self.usage_limits.get(&id))
            .is_some_and(|notice| notice.is_pending())
    }

    pub(crate) fn reading(&self) -> ReadingPosition {
        self.reading
    }
    pub(crate) fn set_reading(&mut self, reading: ReadingPosition) {
        self.reading = reading;
    }
    pub(crate) fn revision(&self, block: BlockId) -> Option<u64> {
        self.block(block).map(|b| b.revision)
    }
    pub(crate) fn reasoning_target(&self, id: BlockId) -> Option<BlockTarget> {
        let block = self.block(id)?;
        (block.kind == Kind::Reasoning && block.expected_chars > 0)
            .then(|| self.block_target(id))
            .flatten()
    }
    pub(crate) fn toggle_thought(&mut self, target: &BlockTarget) {
        if self.reasoning_target(target.block).as_ref() == Some(target) {
            let expanded = self.reasoning_shown(self.block(target.block).unwrap());
            self.set_block_expanded(target.block, Some(!expanded));
        }
    }
    pub(crate) fn fenced_source(&self, anchor: SourceAnchor) -> Option<&str> {
        let block = self.block(BlockId(anchor.block))?;
        if block.kind != Kind::Answer || !block.complete_source() {
            return None;
        }
        block.markdown.fenced_source(anchor.line)
    }
    pub(crate) fn focus_reasoning(&mut self, target: Option<&BlockTarget>) {
        let next = target
            .filter(|target| self.reasoning_target(target.block).as_ref() == Some(target))
            .map(|target| target.block);
        let previous = self.focused_reasoning;
        if previous != next {
            self.focused_reasoning = next;
            for id in [previous, next].into_iter().flatten() {
                if let Some(&i) = self.index.get(&id) {
                    self.refresh(i);
                }
            }
        }
    }
    pub(crate) fn last_response(&self) -> Option<BlockTarget> {
        self.blocks
            .iter()
            .rev()
            .find(|block| {
                block.kind == Kind::Answer
                    && block.completed
                    && !block.streaming
                    && block.expected_chars > 0
            })
            .and_then(|block| self.block_target(block.id))
    }
    pub(crate) fn block_target(&self, block: BlockId) -> Option<BlockTarget> {
        Some(BlockTarget {
            block,
            revision: self.block(block)?.revision,
            origin: self.origin.as_ref()?.clone(),
        })
    }
    pub(crate) fn load_todos(&mut self, todos: Vec<kanto_contracts::todos::Todo>) {
        self.saved_todos = Some(todos);
    }
    pub(super) fn load_run_todos(
        &mut self,
        through: i64,
        todos: Vec<kanto_contracts::todos::Todo>,
    ) {
        if self.todo_sequence <= through {
            self.load_todos(todos);
            self.todo_sequence = through;
        }
    }
    /// Saved chat state is independent of which transcript pages are loaded.
    pub(crate) fn todos(&self) -> Vec<kanto_contracts::todos::Todo> {
        if let Some(todos) = &self.saved_todos {
            return todos.clone();
        }
        kanto_frontend_shared::todos::from_tool_calls(
            self.blocks
                .iter()
                .filter_map(|b| b.tool.as_ref())
                .filter(|tool| tool.state == ToolState::Succeeded)
                .map(|tool| (tool.presentation().kind, tool.arguments())),
        )
    }
    /// Full shows thinking, Compact shows it while it streams, Compressed leaves a one-line marker.
    pub(crate) fn set_thinking(&mut self, view: ThinkingView) {
        if self.thinking == view {
            return;
        }
        self.thinking = view;
        for i in 0..self.blocks.len() {
            if self.blocks[i].kind == Kind::Reasoning {
                self.refresh(i);
            }
        }
    }
    /// Whether a thought is open: the person's Ctrl+T choice, else what the view says.
    fn reasoning_shown(&self, block: &Block) -> bool {
        block.expanded.unwrap_or(match self.thinking {
            ThinkingView::Full => true,
            ThinkingView::Compact => block.streaming,
            ThinkingView::Compressed => false,
        })
    }
    pub(crate) fn set_codemode_calls(&mut self, view: CodemodeCallView) {
        self.codemode_calls = view;
        self.refold();
        for i in 0..self.blocks.len() {
            self.rerender(i);
        }
    }
    fn script_link(b: &Block) -> Option<(ScriptKey, bool)> {
        let tool = b.tool.as_ref()?;
        if tool.name == "exec" && !tool.call_id.is_empty() {
            Some(((b.run_id.clone(), tool.call_id.clone()), true))
        } else {
            let parent = tool.presentation().parent_call_id.as_ref()?;
            Some(((b.run_id.clone(), parent.clone()), false))
        }
    }

    fn update_script_link(
        &mut self,
        id: BlockId,
        link: Option<(ScriptKey, bool)>,
    ) -> HashSet<BlockId> {
        let unchanged = self.script_links.get(&id) == link.as_ref();
        let mut affected = HashSet::new();
        if !unchanged {
            if let Some((key, parent)) = self.script_links.remove(&id) {
                let rows = self.scripts.get_mut(&key).unwrap();
                if parent {
                    rows.parents.remove(&id);
                    affected.extend(rows.children.iter().copied());
                } else {
                    rows.children.remove(&id);
                }
                affected.extend(rows.parents.iter().copied());
                if rows.parents.is_empty() && rows.children.is_empty() {
                    self.scripts.remove(&key);
                }
            }
        }
        if let Some((key, parent)) = link {
            let rows = self.scripts.entry(key.clone()).or_default();
            if !unchanged {
                if parent {
                    rows.parents.insert(id);
                    affected.extend(rows.children.iter().copied());
                } else {
                    rows.children.insert(id);
                }
                self.script_links.insert(id, (key, parent));
            }
            if !parent || !unchanged {
                affected.extend(rows.parents.iter().copied());
            }
        }
        affected.remove(&id);
        affected
    }

    fn is_script(&self, b: &Block) -> bool {
        self.codemode_calls == CodemodeCallView::Script
            && b.tool.as_ref().is_some_and(|tool| tool.name == "exec")
    }

    fn script(&self, b: &Block) -> Option<tool_views::Script> {
        if !self.is_script(b) {
            return None;
        }
        let tool = b.tool.as_ref()?;
        let mut calls = self
            .script_links
            .get(&b.id)
            .and_then(|(key, _)| self.scripts.get(key))
            .filter(|rows| rows.parents.len() == 1)
            .into_iter()
            .flat_map(|rows| &rows.children)
            .map(|id| self.index[id])
            .collect::<Vec<_>>();
        calls.sort_unstable();
        let calls = calls
            .into_iter()
            .filter_map(|i| self.blocks[i].tool.as_ref())
            .map(ToolDisplay::projection)
            .collect::<Vec<_>>();
        let mut script = tool_views::script(&tool.projection(), &calls);
        if calls.is_empty() {
            script.calls.clear();
        }
        Some(script)
    }

    fn script_child(&self, b: &Block) -> bool {
        self.codemode_calls == CodemodeCallView::Script
            && b.tool.as_ref().is_some_and(|tool| {
                tool.presentation()
                    .bot_asks
                    .iter()
                    .all(|ask| ask.answer.is_some())
            })
            && self.script_links.get(&b.id).is_some_and(|(key, parent)| {
                !*parent
                    && self
                        .scripts
                        .get(key)
                        .is_some_and(|rows| rows.parents.len() == 1)
            })
    }
    pub(crate) fn toggle_script_output(&mut self, target: &ToolTarget) -> bool {
        if !self.current_tool(target) || self.script(self.block(target.block).unwrap()).is_none() {
            return false;
        }
        if !self.script_output_open.remove(&target.block) {
            self.script_output_open.insert(target.block);
        }
        self.rerender(self.index[&target.block]);
        true
    }
    pub(crate) fn tool_calls(&self) -> ToolCallView {
        self.tool_calls
    }
    /// Change the global view, dropping per-call overrides but retaining sources and anchors.
    pub(crate) fn set_tool_calls(&mut self, view: ToolCallView) {
        self.tool_calls = view;
        self.script_output_open.clear();
        self.opened_runs.clear();
        self.open_activity.clear();
        for block in self.blocks.iter_mut().filter(|b| b.kind == Kind::Tool) {
            block.expanded = None;
        }
        for i in 0..self.blocks.len() {
            if self.blocks[i].kind == Kind::Tool {
                self.rerender(i);
            }
        }
        self.refold();
    }
    /// Give every tool block its place in a folded run and redraw the blocks whose place changed.
    fn refold(&mut self) {
        let mut folds = vec![Fold::None; self.blocks.len()];
        {
            // A saved assistant row with no text (it only carries tool calls) is not
            // shown, so it must not split a run the way live output does not.
            let order: Vec<usize> = (0..self.blocks.len())
                .filter(|&i| {
                    let b = &self.blocks[i];
                    !(b.kind == Kind::Answer && !b.streaming && b.received_chars == 0)
                        && !self.is_script(b)
                        && !self.script_child(b)
                })
                .collect();
            let calls = order.iter().map(|&i| {
                let b = &self.blocks[i];
                b.tool
                    .as_ref()
                    .filter(|_| b.kind == Kind::Tool)
                    .map(|tool| {
                        let presentation = tool.presentation();
                        kanto_frontend_shared::tool_fold::Call {
                            kind: presentation.kind,
                            title: presentation.title.as_str(),
                            target: presentation.target.as_deref(),
                            file_count: kanto_frontend_shared::tool_fold::file_count(presentation),
                            failed: tool::failed(tool) || tool.state == ToolState::Unknown,
                            visible: !tool.presentation_known()
                                || kanto_frontend_shared::tool_fold::visible(presentation),
                        }
                    })
            });
            for run in kanto_frontend_shared::tool_fold::runs(calls) {
                let (first, last) = (order[run.start], order[run.end - 1]);
                let open = self.tool_calls != ToolCallView::Compressed
                    || self.opened_runs.contains(&self.blocks[first].id);
                let duration = order[run.start..run.end]
                    .iter()
                    .try_fold(0u64, |total, &i| {
                        self.blocks[i]
                            .tool
                            .as_ref()?
                            .duration_ms()
                            .map(|ms| total.saturating_add(ms))
                    });
                let pinned = order[run.start..run.end].iter().any(|&i| {
                    self.blocks[i]
                        .tool
                        .as_ref()
                        .is_some_and(|tool| activity::pinned_tool(tool, true))
                });
                for (index, fold) in folds.iter_mut().enumerate().take(last + 1).skip(first) {
                    *fold = if index == first {
                        Fold::Head {
                            count: run.end - run.start,
                            failed: run.failed,
                            duration,
                            open,
                            pinned,
                        }
                    } else if self.blocks[index].kind == Kind::Tool {
                        Fold::Member {
                            open,
                            pinned,
                            last: index == last,
                        }
                    } else {
                        Fold::None
                    };
                }
            }
        }
        for (i, fold) in folds.into_iter().enumerate() {
            if self.blocks[i].fold != fold {
                self.blocks[i].fold = fold;
                self.rerender(i);
            }
        }
    }
    pub(crate) fn set_block_expanded(&mut self, block: BlockId, expanded: Option<bool>) -> bool {
        let Some(&i) = self.index.get(&block) else {
            return false;
        };
        self.blocks[i].expanded = expanded;
        self.refresh(i);
        true
    }
    /// Explicit presentation control. Never applies generic expansion to answers
    /// or tools, and never infers the role from user/provider text labels.
    pub(crate) fn toggle_reasoning(&mut self) -> Option<bool> {
        let indices = self
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, block)| block.kind == Kind::Reasoning)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if indices.is_empty() {
            return None;
        }
        let expand = !indices
            .iter()
            .any(|index| self.reasoning_shown(&self.blocks[*index]));
        for index in indices {
            self.blocks[index].expanded = Some(expand);
            self.refresh(index);
        }
        Some(expand)
    }
    pub(crate) fn toggle_tool_expanded(&mut self, target: &ToolTarget) -> bool {
        if !self.current_tool(target) {
            return false;
        }
        let block = self.block(target.block).unwrap();
        if matches!(block.fold, Fold::Head { open: false, .. }) {
            // A closed summary line opens its run; Ctrl+O folds everything again.
            self.opened_runs.insert(target.block);
            self.refold();
            return true;
        }
        let expanded = block.expanded.unwrap_or_else(|| {
            !matches!(block.fold, Fold::Member { open: false, .. })
                && block.tool.as_ref().is_some_and(|t| {
                    (!tool::failed(t)
                        || self.tool_calls != ToolCallView::Minimal
                        || block.fold != Fold::None)
                        && tool::expanded_default(t, self.tool_calls)
                })
        });
        self.set_tool_expanded(target, Some(!expanded))
    }
    pub(crate) fn set_tool_expanded(
        &mut self,
        target: &ToolTarget,
        expanded: Option<bool>,
    ) -> bool {
        if !self.current_tool(target) {
            return false;
        }
        self.set_block_expanded(target.block, expanded)
    }
    pub(crate) fn focus_tool(&mut self, target: Option<&ToolTarget>) -> bool {
        if target.is_some_and(|t| !self.current_tool(t)) {
            return false;
        }
        let previous = self.focused_tool;
        if previous == target.map(|t| t.block) {
            return true;
        }
        self.focused_tool = target.map(|t| t.block);
        for id in [previous, self.focused_tool].into_iter().flatten() {
            if let Some(&i) = self.index.get(&id) {
                self.refresh(i);
            }
        }
        true
    }

    fn has_unbound_live(&self, superseded: &dyn Fn(&Block) -> bool) -> bool {
        self.blocks
            .iter()
            .any(|block| is_unbound_live(block) && !superseded(block))
    }
    /// Removes superseded live blocks, their source lines and every table that
    /// names them. Called only after all checks for the page have passed.
    fn retire_superseded(&mut self, superseded: &dyn Fn(&Block) -> bool) {
        let retired: HashSet<BlockId> = self
            .blocks
            .iter()
            .filter(|block| superseded(block))
            .map(|block| block.id)
            .collect();
        if retired.is_empty() {
            return;
        }
        let mut source = std::mem::take(&mut self.lines).into_iter();
        let mut blocks = Vec::with_capacity(self.blocks.len());
        let mut lines = Vec::new();
        for mut block in std::mem::take(&mut self.blocks) {
            let block_lines: Vec<SourceLine> = source.by_ref().take(block.len).collect();
            if retired.contains(&block.id) {
                continue;
            }
            block.start = lines.len();
            lines.extend(block_lines);
            blocks.push(block);
        }
        self.index = blocks
            .iter()
            .enumerate()
            .map(|(i, block)| (block.id, i))
            .collect();
        self.blocks = blocks;
        self.lines = lines;
        let mut affected = HashSet::new();
        for &id in &retired {
            affected.extend(self.update_script_link(id, None));
        }
        self.rerender_script_rows(affected);
        self.calls.retain(|_, id| !retired.contains(id));
        if let Some(projection) = &mut self.projection {
            for (&index, id) in &self.projected {
                if retired.contains(id) {
                    projection.retire_text(index);
                }
            }
        }
        self.projected.retain(|_, id| !retired.contains(id));
        self.opened_runs.retain(|id| !retired.contains(id));
        self.open_activity.retain(|id, _| !retired.contains(id));
        self.usage_limits.retain(|id, _| !retired.contains(id));
        if self.focused_tool.is_some_and(|id| retired.contains(&id)) {
            self.focused_tool = None;
        }
        if self
            .focused_reasoning
            .is_some_and(|id| retired.contains(&id))
        {
            self.focused_reasoning = None;
        }
        if let ReadingPosition::Anchored { source: anchor, .. } = self.reading {
            if retired.contains(&BlockId(anchor.block)) {
                self.reading = ReadingPosition::FollowLatest;
            }
        }
        self.refresh_bot_ask_target();
        self.refold();
    }
    /// Also used by ordinary chat opening/history reads: those paths cannot
    /// bypass exact binding requirements after an accepted run has settled.
    pub(crate) fn validate_canonical_page(
        &self,
        page: &kanto_contracts::conversations::transcript::TranscriptPage,
        through: i64,
    ) -> anyhow::Result<()> {
        self.validate_page_retiring(page, through, &|_: &Block| false)
    }
    /// A durable ending precedes this newer canonical chat read. Replace only
    /// that exact run's live copies; local user drafts and other runs stay put.
    pub(crate) fn validate_settled_chat_page(
        &self,
        page: &kanto_contracts::conversations::transcript::TranscriptPage,
        through: i64,
        settled: Option<&str>,
    ) -> anyhow::Result<()> {
        self.validate_page_retiring(page, through, &|block| {
            is_unbound_live(block) && block.run_id.as_deref() == settled
        })
    }
    pub(super) fn retire_settled_run(
        &mut self,
        settled: Option<&str>,
        page: &kanto_contracts::conversations::transcript::TranscriptPage,
    ) -> Option<(i64, super::usage_limit::Notice)> {
        let belongs = |block: &Block| is_unbound_live(block) && block.run_id.as_deref() == settled;
        let live = self.live_usage_limit(&belongs);
        let limit = live.and_then(|id| self.take_usage_limit_notice(page, id));
        let interruption = self.projection.as_ref().and_then(|run| run.ending)
            == Some(kanto_frontend_shared::conversations::ending::RunEnding::Interrupted);
        self.retire_superseded(&|block| {
            belongs(block) && (block.kind != Kind::Error || interruption || Some(block.id) == live)
        });
        limit
    }

    fn live_usage_limit(&self, retiring: &dyn Fn(&Block) -> bool) -> Option<BlockId> {
        self.blocks
            .iter()
            .find(|block| {
                retiring(block)
                    && block.source() == LIMIT_MARKER
                    && self.usage_limits.contains_key(&block.id)
            })
            .map(|block| block.id)
    }

    fn take_usage_limit_notice(
        &mut self,
        page: &kanto_contracts::conversations::transcript::TranscriptPage,
        live: BlockId,
    ) -> Option<(i64, super::usage_limit::Notice)> {
        let run = self.block(live)?.run_id.as_deref()?;
        let canonical = page
            .entries
            .iter()
            .find(|entry| {
                entry
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.run_id == run)
            })
            .or_else(|| {
                let mut markers = page.entries.iter().filter(|entry| {
                    entry.usage_limit.is_none()
                        && entry.message.role == "error"
                        && entry.message.content == LIMIT_MARKER
                        && !self.stored.contains_key(&entry.message.id)
                });
                let marker = markers.next()?;
                markers.next().is_none().then_some(marker)
            })?;
        let mut notice = self.usage_limits.remove(&live)?;
        if let Some(saved) = &canonical.usage_limit {
            notice.record_saved_resume(&saved.state);
        }
        Some((canonical.message.id, notice))
    }
    fn validate_page_retiring(
        &self,
        page: &kanto_contracts::conversations::transcript::TranscriptPage,
        through: i64,
        superseded: &dyn Fn(&Block) -> bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.stored.keys().all(|id| *id <= through),
            "The saved history is older than the messages on screen; nothing was discarded."
        );
        for entry in &page.entries {
            self.validate_retained_entry(entry)?;
        }
        let new_output = page.entries.iter().any(|entry| {
            entry.message.role != "user" && !self.stored.contains_key(&entry.message.id)
        });
        anyhow::ensure!(
            !self.has_unbound_live(superseded) || !new_output,
            "Could not match the live answer to saved history; your text was kept."
        );
        Ok(())
    }

    pub(crate) fn sent_message(&mut self, chat_id: i64, message_id: Option<i64>, text: String) {
        let id = self.allocate();
        let mut block = Block::text(id, chat_id, Kind::User, text, self.no_color, true);
        block.message_id = message_id;
        block.sent_at = jiff::tz::TimeZone::try_system()
            .ok()
            .map(|zone| format_user_time(jiff::Timestamp::now().to_zoned(zone)));
        if let Some(message_id) = message_id {
            self.stored.insert(message_id, id);
        }
        self.insert(self.blocks.len(), block);
    }

    fn same_saved_source(old: &TranscriptEntry, new: &TranscriptEntry) -> bool {
        old.message.role == new.message.role
            && old.message.content == new.message.content
            && old.content_chars == new.content_chars
            && old.tool_call_id == new.tool_call_id
    }

    fn validate_retained_entry(&self, entry: &TranscriptEntry) -> anyhow::Result<()> {
        if let Some(retained) = self
            .stored
            .get(&entry.message.id)
            .and_then(|id| self.block(*id))
        {
            anyhow::ensure!(
                retained.kind != Kind::User || entry.message.role == "user",
                "A saved user message changed role."
            );
            anyhow::ensure!(
                (retained.kind == Kind::User && retained.snapshot.is_none())
                    || retained
                        .snapshot
                        .as_ref()
                        .is_some_and(|old| Self::same_saved_source(old, entry))
                    || retained.received_chars <= entry.message.content.chars().count() as u64,
                "Saved text changed. What you see was kept."
            );
        }
        Ok(())
    }

    /// Canonical IDs, never prefix-match text to graft live and persisted rows.
    /// History pagination may prepend without renumbering existing block IDs.
    pub(crate) fn upsert_entry(&mut self, entry: TranscriptEntry) -> anyhow::Result<BlockId> {
        anyhow::ensure!(
            self.origin.is_some(),
            "Couldn't load the chat. Reconnect to try again."
        );
        let message = &entry.message;
        anyhow::ensure!(
            message.chat_id > 0 && message.id > 0 && message.role != "provider_context",
            "Couldn't read a message in this chat."
        );
        anyhow::ensure!(
            self.blocks.iter().all(|b| b.chat_id == message.chat_id),
            "Transcript belongs to another chat."
        );
        let received_chars = message.content.chars().count() as u64;
        anyhow::ensure!(
            received_chars <= entry.content_chars,
            "A message is larger than expected. Reload the chat."
        );
        let existing = self.stored.get(&message.id).copied();
        self.validate_retained_entry(&entry)?;
        if let Some(id) = existing {
            if self.block(id).and_then(|b| b.snapshot.as_ref()) == Some(&entry) {
                return Ok(id);
            }
        }
        let id = existing.unwrap_or_else(|| self.allocate());
        let kind = match message.role.as_str() {
            "user" => Kind::User,
            "thinking" => Kind::Reasoning,
            "tool" => Kind::Tool,
            "system" | kanto_client::conversations::UNSUPPORTED_TRANSCRIPT_ROLE => Kind::Notice,
            "error" => Kind::Error,
            _ => Kind::Answer,
        };
        let mut block = Block::text(
            id,
            message.chat_id,
            kind,
            message.content.clone(),
            self.no_color,
            received_chars == entry.content_chars,
        );
        block.message_id = Some(message.id);
        block.completed = true;
        block.streaming = false;
        block.expected_chars = entry.content_chars;
        block.received_chars = received_chars;
        if kind == Kind::Tool {
            block.captured = syntax::captured_metadata(message.tool_presentation_json.as_deref());
            block.tool = Some(ToolDisplay::restored_observed(
                entry.tool_call_id.clone().unwrap_or_default(),
                message.tool_name.clone().unwrap_or_else(|| "tool".into()),
                message.tool_target.clone(),
                message.tool_presentation_json.clone(),
                message.content.clone(),
                message.tool_success,
            ));
            block.markdown = Markdown::default();
        }
        block.snapshot = Some(entry);
        if kind == Kind::Error {
            self.remember_failed_turn(&block, None);
        }
        if let Some(&i) = self.index.get(&id) {
            let old = &mut self.blocks[i];
            let new_entry = block.snapshot.as_ref().unwrap();
            let same_source = old
                .snapshot
                .as_ref()
                .is_some_and(|entry| Self::same_saved_source(entry, new_entry));
            let same_presentation = old.snapshot.as_ref().is_some_and(|entry| {
                entry.presentation_deferred == new_entry.presentation_deferred
                    && entry.message.tool_presentation_json
                        == new_entry.message.tool_presentation_json
                    && entry.message.tool_target == new_entry.message.tool_target
                    && entry.message.tool_name == new_entry.message.tool_name
                    && entry.message.tool_success == new_entry.message.tool_success
            });
            if same_source {
                block.received_chars = old.received_chars;
                block.markdown = std::mem::take(&mut old.markdown);
                if same_presentation && old.presentation_loaded {
                    block.tool = old.tool.take();
                    block.presentation_loaded = true;
                } else if let (Some(new_tool), Some(old_tool)) = (&mut block.tool, &mut old.tool) {
                    new_tool.output = std::mem::take(&mut old_tool.output);
                }
                if same_presentation {
                    block.captured = std::mem::take(&mut old.captured);
                    block.syntax = std::mem::take(&mut old.syntax);
                }
            }
            block.revision = old.revision + u64::from(!same_source || !same_presentation);
            block.expanded = old.expanded;
            block.child_label = old.child_label.take();
            block.start = old.start;
            block.len = old.len;
            block.run_id = old.run_id.clone();
            block.sent_at = old.sent_at.clone();
            block.thought_duration = old.thought_duration;
            self.blocks[i] = block;
            self.refresh(i);
        } else {
            let i = self
                .blocks
                .iter()
                .position(|b| {
                    b.message_id
                        .is_none_or(|old| old > block.message_id.unwrap())
                })
                .unwrap_or(self.blocks.len());
            self.insert(i, block);
        }
        self.stored
            .insert(self.block(id).unwrap().message_id.unwrap(), id);
        Ok(id)
    }

    /// Transport pages append into one continuously readable source, not a
    /// character pager. An incomplete copy fails instead of copying a prefix.
    pub(crate) fn next_content_request(&self, block: BlockId) -> Option<ContentRequest> {
        let b = self.block(block)?;
        if b.complete_source() {
            return None;
        }
        let request = ContentRequest {
            chat_id: b.chat_id,
            message_id: b.message_id?,
            offset: u32::try_from(b.received_chars).ok()?,
        };
        request.valid().then_some(request)
    }
    pub(crate) fn append_content(
        &mut self,
        request: &ContentRequest,
        page: ContentPage,
    ) -> anyhow::Result<()> {
        let id = *self
            .stored
            .get(&request.message_id)
            .ok_or_else(|| anyhow::anyhow!("This message isn't available."))?;
        anyhow::ensure!(
            self.next_content_request(id).as_ref() == Some(request) && page.valid_for(request),
            "This part of the message is out of date. Reload the chat."
        );
        let i = self.index[&id];
        let b = &mut self.blocks[i];
        anyhow::ensure!(
            b.expected_chars == page.total_chars,
            "The file changed. Reload the chat."
        );
        let from = b.markdown.lines.len().saturating_sub(1);
        b.received_chars += page.text.chars().count() as u64;
        let tool = b.tool.is_some();
        if let Some(tool) = &mut b.tool {
            tool.output.push_str(&page.text);
        } else {
            b.markdown
                .append(&page.text, b.kind == Kind::Reasoning, self.no_color);
            if b.complete_source() {
                b.markdown.finish(b.kind == Kind::Reasoning, self.no_color);
            }
        }
        b.revision += 1;
        // Partial history has a changing incomplete marker, so rebuild that one
        // block; live text below can splice just its changed tail.
        if tool || b.snapshot.is_some() {
            self.refresh(i);
        } else {
            self.refresh_text_tail(i, from);
        }
        Ok(())
    }

    /// Sparse shared replay is accepted once at/below the snapshot floor.
    /// Contiguous live envelopes are applied only after it. No reading mutation.
    pub(crate) fn apply(
        &mut self,
        ticket: &RunTicket,
        envelope: &SequencedAgentEvent,
    ) -> ApplyResult {
        if self.run.as_ref() != Some(ticket) || envelope.sequence <= 0 {
            return ApplyResult::WrongRun;
        }
        let replay = envelope.sequence <= ticket.accepted_sequence;
        if replay {
            if self.live_started || envelope.sequence <= self.replay_sequence {
                return ApplyResult::Duplicate;
            }
        } else {
            if envelope.sequence <= self.live_sequence {
                return ApplyResult::Duplicate;
            }
            if self.live_sequence.checked_add(1) != Some(envelope.sequence) {
                return ApplyResult::Gap {
                    expected: self.live_sequence.saturating_add(1),
                    received: envelope.sequence,
                };
            }
        }
        self.project_event(ticket, envelope, replay);
        if replay {
            self.replay_sequence = envelope.sequence;
        } else {
            self.live_started = true;
            self.live_sequence = envelope.sequence;
        }
        ApplyResult::Applied
    }
    fn ensure_tool(&mut self, ticket: &RunTicket, call: &str, replay: bool) -> BlockId {
        let key = (ticket.run_id.clone(), call.to_owned());
        if let Some(id) = self.calls.get(&key) {
            return *id;
        }
        // Only replay may correlate canonical tool history by an actual public
        // call ID; ambiguous/missing IDs never guess or match by arguments/text.
        let candidates = if replay && !call.is_empty() {
            self.blocks
                .iter()
                .filter(|b| {
                    b.message_id.is_some()
                        && b.tool.as_ref().is_some_and(|t| t.call_id == call)
                        && b.run_id.as_ref().is_none_or(|run| run == &ticket.run_id)
                })
                .map(|b| b.id)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let id = if candidates.len() == 1 {
            let id = candidates[0];
            let i = self.index[&id];
            self.blocks[i].run_id = Some(ticket.run_id.clone());
            self.refresh(i);
            id
        } else {
            let id = self.allocate();
            let mut b = Block::text(
                id,
                ticket.chat_id,
                Kind::Tool,
                String::new(),
                self.no_color,
                false,
            );
            b.run_id = Some(ticket.run_id.clone());
            let mut tool = ToolDisplay::started(call.to_owned(), "tool".into(), None, None);
            tool.state = ToolState::Unknown;
            b.tool = Some(tool);
            self.insert(self.blocks.len(), b);
            id
        };
        self.calls.insert(key, id);
        id
    }
    fn mark_arrived(&mut self, id: BlockId, replay: bool) {
        if replay {
            return;
        }
        let now = std::time::Instant::now();
        self.arrived
            .retain(|(block, at)| *block != id && now.duration_since(*at).as_secs() < 2);
        self.arrived.push((id, now));
    }
    /// Shown blocks that arrived within `window`, with their age. A folded
    /// tool points at its group's line, the row that is actually painted.
    pub(crate) fn arrivals(&self, window: std::time::Duration) -> Vec<(u64, std::time::Duration)> {
        self.arrived
            .iter()
            .filter_map(|(id, at)| {
                let age = at.elapsed();
                let mut i = *self.index.get(id)?;
                while matches!(self.blocks[i].fold, Fold::Member { open: false, .. }) && i > 0 {
                    i -= 1;
                }
                (age < window).then_some((self.blocks[i].id.0, age))
            })
            .collect()
    }
    fn complete(&mut self, id: BlockId) {
        let i = self.index[&id];
        let b = &mut self.blocks[i];
        b.completed = true;
        b.streaming = false;
        if let Some(start) = b.thought_started.take() {
            b.thought_duration = Some(start.elapsed());
        }
        b.markdown.finish(b.kind == Kind::Reasoning, self.no_color);
        self.refresh(i);
    }
    fn allocate(&mut self) -> BlockId {
        let id = BlockId(self.next_id);
        self.next_id += 1;
        id
    }
    fn block(&self, id: BlockId) -> Option<&Block> {
        self.index.get(&id).map(|i| &self.blocks[*i])
    }
    fn insert(&mut self, i: usize, block: Block) {
        self.blocks.insert(i, block);
        for (index, b) in self.blocks.iter().enumerate().skip(i) {
            self.index.insert(b.id, index);
        }
        self.refresh(i);
    }
    fn refresh(&mut self, i: usize) {
        let b = &self.blocks[i];
        let affected = self.update_script_link(b.id, Self::script_link(b));
        self.rerender(i);
        if self.blocks[i].kind == Kind::Tool
            || self
                .bot_ask_target
                .as_ref()
                .is_some_and(|(id, _)| *id == self.blocks[i].id)
        {
            self.refresh_bot_ask_target();
        }
        // A block next to a tool call can start or end a run.
        let touches_tool = [i.checked_sub(1), Some(i), i.checked_add(1)]
            .into_iter()
            .flatten()
            .any(|n| self.blocks.get(n).is_some_and(|b| b.kind == Kind::Tool));
        if touches_tool {
            self.refold();
        }
        self.rerender_script_rows(affected);
    }
    fn rerender_script_rows(&mut self, affected: HashSet<BlockId>) {
        if self.codemode_calls == CodemodeCallView::Script {
            for id in affected {
                if let Some(&i) = self.index.get(&id) {
                    self.rerender(i);
                }
            }
        }
    }
    fn rerender(&mut self, i: usize) {
        let start = if i == 0 {
            0
        } else {
            self.blocks[i - 1].start + self.blocks[i - 1].len
        };
        let old_len = self.blocks[i].len;
        let projected = self.render_block(&self.blocks[i]);
        let len = projected.len();
        self.lines.splice(start..start + old_len, projected);
        self.blocks[i].start = start;
        self.blocks[i].len = len;
        let mut end = start + len;
        for b in self.blocks.iter_mut().skip(i + 1) {
            b.start = end;
            end += b.len;
        }
    }
    fn refresh_text_tail(&mut self, i: usize, from: usize) {
        let b = &self.blocks[i];
        // A block with no rows has no spacer to splice against, so it is rebuilt whole.
        if b.kind == Kind::Reasoning || b.expanded == Some(false) || b.len == 0 {
            self.refresh(i);
            return;
        }
        if b.markdown.has_fence()
            || self.lines[b.start..b.start + b.len]
                .iter()
                .any(|line| matches!(line.layout, SourceLayout::CardTop { .. }))
        {
            self.refresh(i);
            return;
        }
        let headers = usize::from(matches!(b.kind, Kind::Error | Kind::Notice));
        let start = b.start + headers + from;
        let end = b.start + b.len - 1; // preserve its stable spacer
        let changed = b
            .markdown
            .lines
            .iter()
            .enumerate()
            .skip(from)
            .map(|(line, text)| self.text_line(b, line, text))
            .collect::<Vec<_>>();
        let added = changed.len();
        let removed = end - start;
        self.lines.splice(start..end, changed);
        self.blocks[i].len = self.blocks[i].len + added - removed;
        let mut end = self.blocks[i].start + self.blocks[i].len;
        for b in self.blocks.iter_mut().skip(i + 1) {
            b.start = end;
            end += b.len;
        }
    }
    fn text_line(&self, b: &Block, line: usize, text: &Line<'static>) -> SourceLine {
        SourceLine {
            anchor: SourceAnchor {
                block: b.id.0,
                line,
                byte: 0,
            },
            line: if b.kind == Kind::Answer
                && matches!(b.markdown.fence_line(line), markdown::FenceLine::Open)
            {
                Line::styled(
                    display_text(b.markdown.fence_label(line).unwrap_or("Code")),
                    style(MUTED, self.no_color),
                )
            } else {
                text.clone()
            },
            layout: if b.kind == Kind::User {
                SourceLayout::UserText {
                    first: false,
                    last: line + 1 == b.markdown.lines.len(),
                }
            } else if b.kind == Kind::Answer {
                match b.markdown.fence_line(line) {
                    markdown::FenceLine::Open => SourceLayout::CardTop {
                        trailing: if b.markdown.fenced_source(line).is_some() {
                            Line::styled("copy", style(MUTED, self.no_color))
                        } else {
                            Line::default()
                        },
                        tone: CardTone::Code,
                    },
                    markdown::FenceLine::Body(number) => {
                        SourceLayout::CodeRow { number, digits: 2 }
                    }
                    markdown::FenceLine::Close => SourceLayout::CardBottom,
                    markdown::FenceLine::Plain => SourceLayout::Plain,
                }
            } else {
                SourceLayout::Plain
            },
        }
    }
    fn render_block(&self, b: &Block) -> Vec<SourceLine> {
        if let Some(p) = b.tool.as_ref().map(|tool| tool.presentation()) {
            if let Some(question) = &p.question {
                let title = p.piece.as_ref().and_then(|piece| piece.heading());
                return vec![questions::render(self, b, question, title)];
            }
        }
        if self.script_child(b) || matches!(b.fold, Fold::Member { open: false, .. }) {
            return Vec::new();
        }
        // A stored answer or thought with no text is no row and no spacer, as on the web.
        if matches!(b.kind, Kind::Answer | Kind::Reasoning)
            && b.complete_source()
            && b.markdown.source.trim().is_empty()
        {
            return Vec::new();
        }
        let mut lines = Vec::new();
        let header = |label: String, color| SourceLine {
            anchor: SourceAnchor {
                block: b.id.0,
                line: usize::MAX,
                byte: 0,
            },
            line: Line::styled(
                display_text(&label),
                style(color, self.no_color).add_modifier(if b.kind == Kind::Error {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
            ),
            layout: SourceLayout::Plain,
        };
        let expanded = b.expanded.unwrap_or(match b.kind {
            Kind::Tool => b
                .tool
                .as_ref()
                .is_some_and(|t| tool::expanded_default(t, self.tool_calls)),
            Kind::Reasoning => self.reasoning_shown(b),
            _ => true,
        });
        if let Some(tool) = &b.tool {
            use kanto_contracts::bots::BotAskAnswer;
            let asks = &tool.presentation().bot_asks;
            for (index, ask) in asks.iter().enumerate() {
                let mut row = header(
                    format!(
                        "{} {}",
                        match ask.answer {
                            None => "◌",
                            Some(BotAskAnswer::Allowed) => "✓",
                            _ => "×",
                        },
                        ask.lead(),
                    ),
                    theme::MUTED,
                );
                if let Some(detail) = ask
                    .command
                    .as_deref()
                    .or_else(|| (!ask.action.is_empty()).then_some(ask.action.as_str()))
                {
                    row.line.spans.push(Span::styled(
                        format!(" {}", display_text(detail)),
                        style(theme::SECONDARY, self.no_color),
                    ));
                }
                row.anchor.line = usize::MAX - 10 - index;
                row.layout = SourceLayout::ToolHeader {
                    trailing: if self
                        .bot_ask_target
                        .as_ref()
                        .is_some_and(|(block, id)| *block == b.id && id == &ask.id)
                    {
                        let retry = self
                            .bot_ask_failure
                            .as_ref()
                            .is_some_and(|(block, id)| *block == b.id && id == &ask.id);
                        Line::styled(
                            if retry {
                                "Couldn't answer the request."
                            } else {
                                "Alt+A Allow · Alt+D Deny"
                            },
                            style(theme::MUTED, self.no_color),
                        )
                    } else {
                        Line::default()
                    },
                    gap: 2,
                    inset: false,
                };
                lines.push(row);
            }
            if asks.iter().any(|ask| ask.answer.is_none()) {
                return lines;
            }
            if asks
                .iter()
                .any(|ask| ask.call_id.is_some() && ask.answer == Some(BotAskAnswer::DeniedByYou))
            {
                lines.push(header("Denied by you".into(), theme::MUTED));
                return lines;
            }
            if tool.name == "bot_ask" {
                return lines;
            }
            if let Some(reason) = tool
                .presentation()
                .project_details
                .as_ref()
                .and_then(kanto_contracts::tools::project::ProjectToolDetails::reviewer_block)
            {
                let command = tool::target(tool);
                return vec![header(
                    format!("Reviewer blocked `{command}` — {reason}"),
                    theme::MUTED,
                )];
            }
            let focused = self.focused_tool == Some(b.id);
            let mut at = header(String::new(), theme::MUTED);
            let grouped = b.fold != Fold::None;
            let closed = matches!(
                b.fold,
                Fold::Head { open: false, .. } | Fold::Member { open: false, .. }
            );
            let failure = !grouped && tool::failed(tool);
            let expanded = if failure && self.tool_calls == ToolCallView::Minimal {
                b.expanded == Some(true)
            } else {
                expanded
            };
            let trailing = tool::trailing(tool, expanded, focused, self.no_color, self.tool_calls);
            if let Fold::Head {
                count,
                failed,
                duration,
                ..
            } = b.fold
            {
                let label = format!("{count} tools");
                let mut details = Vec::new();
                if let Some(ms) = duration {
                    details.push(tool::duration(ms));
                }
                if failed > 0 {
                    details.push(format!("✗ {failed}"));
                }
                if closed && focused {
                    details.push("Enter open".into());
                }
                at.line = Line::styled(
                    label,
                    style(theme::MUTED, self.no_color).add_modifier(Modifier::BOLD),
                );
                at.layout = SourceLayout::CardTop {
                    trailing: Line::styled(details.join(" · "), style(theme::MUTED, self.no_color)),
                    tone: CardTone::Tools,
                };
                at.anchor.line = if closed { usize::MAX } else { usize::MAX - 5 };
                lines.push(at.clone());
                at.anchor.line = usize::MAX;
            }
            if !closed {
                at.line = if let Some(script) = self.script(b) {
                    Line::styled(
                        format!(
                            "{} · {} {}",
                            if tool.state == ToolState::Running {
                                "Running a script"
                            } else {
                                "Ran a script"
                            },
                            script.calls.len(),
                            if script.calls.len() == 1 {
                                "tool"
                            } else {
                                "tools"
                            }
                        ),
                        style(theme::MUTED, self.no_color),
                    )
                } else {
                    tool::heading_line(
                        tool,
                        b.child_label.as_ref(),
                        focused,
                        self.no_color,
                        self.tool_calls,
                    )
                };
                at.layout = if failure {
                    // Give the border a real foreground even when the heading is span-styled.
                    at.line.style = style(theme::RED, self.no_color);
                    SourceLayout::CardTop {
                        trailing,
                        tone: CardTone::Failure,
                    }
                } else {
                    SourceLayout::ToolHeader {
                        trailing,
                        gap: 2,
                        inset: !grouped && tool::inset(tool, expanded),
                    }
                };
                lines.push(at);
                if failure && !expanded {
                    let mut excerpt = tool::failure_excerpt(tool);
                    if excerpt.is_empty() && !focused {
                        excerpt.push(String::new());
                    }
                    let last = excerpt.len().saturating_sub(1);
                    for (index, text) in excerpt.into_iter().enumerate() {
                        let mut row = header(text, theme::SECONDARY);
                        row.anchor.line = index;
                        row.layout = SourceLayout::ToolHeader {
                            trailing: if index == last && !focused {
                                Line::styled("Enter open", style(theme::MUTED, self.no_color))
                            } else {
                                Line::default()
                            },
                            gap: 2,
                            inset: false,
                        };
                        lines.push(row);
                    }
                } else {
                    lines.extend(tool::render_body(self, b, tool, expanded));
                }
            }
            if failure || closed || matches!(b.fold, Fold::Member { last: true, .. }) {
                let mut bottom = header(String::new(), theme::MUTED);
                bottom.layout = SourceLayout::CardBottom;
                lines.push(bottom);
            }
        } else {
            match b.kind {
                Kind::User => {
                    let mut label = header("You".into(), theme::ACCENT);
                    label.line.style = label.line.style.add_modifier(Modifier::BOLD);
                    label.layout = SourceLayout::UserHeader {
                        trailing: Line::styled(
                            b.sent_at.clone().unwrap_or_default(),
                            style(theme::MUTED, self.no_color),
                        ),
                    };
                    lines.push(label);
                }
                Kind::Error => {
                    let label = if b.source() == LIMIT_MARKER {
                        LIMIT_MARKER
                    } else {
                        TURN_FAILED
                    };
                    let mut row = header(format!("✗ {label}"), theme::RED);
                    if let Some((_, turn)) = self.failed_turn.as_ref().filter(|(id, _)| *id == b.id)
                    {
                        row.line.spans.push(Span::styled(
                            turn.hint(),
                            style(theme::MUTED, self.no_color),
                        ));
                    }
                    lines.push(row);
                }
                Kind::Notice => lines.push(header("Kanto".into(), theme::MUTED)),
                Kind::Reasoning => {
                    let label = if b.streaming {
                        "✻ Thinking… ⠋".into()
                    } else if let Some(duration) = b.thought_duration {
                        format!(
                            "✻ Thought for {}",
                            tool::duration(duration.as_millis() as u64)
                        )
                    } else {
                        "✻ Thought".into()
                    };
                    let mut line = header(label, theme::SYNTAX_COMMENT);
                    if self.focused_reasoning == Some(b.id) {
                        line.line.style = line.line.style.add_modifier(Modifier::UNDERLINED);
                    }
                    lines.push(line);
                }
                _ => {}
            }
            if expanded && b.kind != Kind::Error {
                lines.extend(
                    b.markdown
                        .lines
                        .iter()
                        .enumerate()
                        .map(|(line, text)| self.text_line(b, line, text)),
                );
                if b.kind == Kind::Answer && b.markdown.open_fence() {
                    let mut bottom = header(String::new(), theme::MUTED);
                    bottom.layout = SourceLayout::CardBottom;
                    lines.push(bottom);
                }
            }
        }
        if self.focused_reasoning == Some(b.id) && b.kind == Kind::Reasoning {
            lines.push(SourceLine {
                anchor: SourceAnchor {
                    block: b.id.0,
                    line: usize::MAX - 3,
                    byte: 0,
                },
                line: Line::styled(
                    "Copy reasoning",
                    style(theme::ACCENT, self.no_color).add_modifier(Modifier::UNDERLINED),
                ),
                layout: SourceLayout::Plain,
            });
        }
        // Keep one quiet row between turns or panels, not between grouped calls.
        if matches!(
            b.fold,
            Fold::None | Fold::Head { open: false, .. } | Fold::Member { last: true, .. }
        ) {
            lines.push(SourceLine {
                anchor: SourceAnchor {
                    block: b.id.0,
                    line: usize::MAX - 1,
                    byte: 0,
                },
                line: Line::default(),
                layout: SourceLayout::Plain,
            });
        }
        lines
    }
    fn waiting_bot_asks(&self) -> impl Iterator<Item = (BlockId, &kanto_contracts::bots::BotAsk)> {
        self.blocks.iter().flat_map(move |block| {
            block.tool.iter().flat_map(move |tool| {
                tool.presentation().bot_asks.iter().filter_map(move |ask| {
                    let run = self.run.as_ref()?;
                    (ask.answer.is_none()
                        && tool.presentation().question.is_none()
                        && ask.chat_id == run.chat_id
                        && ask.run_id == run.run_id
                        && !ask.id.is_empty()
                        && ask.call_id.as_deref().unwrap_or(&ask.id) == tool.call_id)
                        .then_some((block.id, ask))
                })
            })
        })
    }

    fn refresh_bot_ask_target(&mut self) {
        let next = self
            .waiting_bot_asks()
            .min_by_key(|(_, ask)| (ask.created_at, ask.id.as_str()))
            .map(|(block, ask)| (block, ask.id.clone()));
        if self.bot_ask_target != next {
            let old = std::mem::replace(&mut self.bot_ask_target, next);
            let new = self.bot_ask_target.as_ref().map(|(block, _)| *block);
            for block in old.map(|(block, _)| block).into_iter().chain(new) {
                if let Some(&index) = self.index.get(&block) {
                    self.rerender(index);
                }
            }
        }
    }

    pub(super) fn pending_bot_ask(&self) -> Option<&str> {
        self.bot_ask_target.as_ref().map(|(_, id)| id.as_str())
    }

    pub(super) fn bot_ask_answer_failed(&mut self, id: String) {
        let block = self
            .waiting_bot_asks()
            .find(|(_, ask)| ask.id == id)
            .map(|(block, _)| block);
        if let Some(block) = block {
            self.bot_ask_failure = Some((block, id));
            self.refresh(self.index[&block]);
        }
    }

    pub(super) fn bot_ask_answer_painted(&mut self, rows: &[Option<SourceAnchor>]) {
        if let Some((block, _)) = &self.bot_ask_failure {
            if rows.iter().flatten().any(|row| row.block == block.0) {
                let block = *block;
                self.bot_ask_failure = None;
                if let Some(&i) = self.index.get(&block) {
                    self.refresh(i);
                }
            }
        }
    }

    pub(crate) fn tool_target(&self, block: BlockId) -> Option<ToolTarget> {
        let b = self.block(block)?;
        let tool = b.tool.as_ref()?;
        Some(ToolTarget {
            origin: self.origin.as_ref()?.clone(),
            block,
            chat_id: b.chat_id,
            message_id: b.message_id,
            run_id: b.run_id.clone(),
            call_id: tool.call_id.clone(),
            revision: b.revision,
        })
    }
    fn current_tool(&self, target: &ToolTarget) -> bool {
        self.tool_target(target.block).as_ref() == Some(target)
    }
    pub(crate) fn action(&self, action: TranscriptAction) -> anyhow::Result<ActionResult> {
        match action {
            TranscriptAction::InspectTool(target) => {
                anyhow::ensure!(
                    self.current_tool(&target),
                    "This tool call changed. Reload the chat."
                );
                let b = self.block(target.block).unwrap();
                let tool = b.tool.as_ref().unwrap();
                Ok(ActionResult::Inspect(ToolInspection {
                    target: target.clone(),
                    state: tool.state,
                    title: tool::inspection_heading(tool, b.child_label.as_ref()),
                    presentation: tool.presentation().clone(),
                    arguments: tool.arguments().into(),
                    arguments_complete: tool.arguments_known(),
                    output: tool.output.clone(),
                    next_content: self.next_content_request(target.block),
                    presentation_deferred: !b.presentation_loaded
                        && b.snapshot.as_ref().is_some_and(|e| e.presentation_deferred),
                }))
            }
            TranscriptAction::CopyTool { target, source } => {
                anyhow::ensure!(
                    self.current_tool(&target),
                    "This tool call changed. Reload the chat."
                );
                let b = self.block(target.block).unwrap();
                anyhow::ensure!(
                    source != ToolSource::Output || b.complete_source(),
                    "Text is incomplete; load the rest before copying."
                );
                Ok(ActionResult::Copy(
                    self.tool_source(&target, source)?.to_owned(),
                ))
            }
            TranscriptAction::CopyBlock(target) => {
                anyhow::ensure!(
                    self.block_target(target.block).as_ref() == Some(&target),
                    "The file changed. Reload the chat."
                );
                let b = self.block(target.block).unwrap();
                anyhow::ensure!(b.complete_source(), "The file hasn't fully loaded.");
                Ok(ActionResult::Copy(if b.kind == Kind::Error {
                    TURN_FAILED.into()
                } else {
                    b.source().to_owned()
                }))
            }
        }
    }
    pub(super) fn block_copy_min_bytes(&self, target: &BlockTarget) -> Option<u64> {
        if self.block_target(target.block).as_ref() != Some(target) {
            return None;
        }
        let block = self.block(target.block)?;
        if block.kind == Kind::Error {
            return Some(TURN_FAILED.len() as u64);
        }
        let remaining = block.expected_chars.saturating_sub(block.received_chars);
        Some((block.source().len() as u64).saturating_add(remaining))
    }

    /// Apply the authorized tool_presentation read only to its original message
    /// and source revision. Root validates RequestOwner/session before this call.
    pub(crate) fn apply_presentation(
        &mut self,
        target: &ToolTarget,
        raw: String,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.current_tool(target) && target.message_id.is_some(),
            "This tool call changed. Reload the chat."
        );
        let i = self.index[&target.block];
        let b = &mut self.blocks[i];
        b.tool.as_mut().unwrap().apply_presentation(&raw)?;
        b.captured = syntax::captured_metadata(Some(&raw));
        b.presentation_loaded = true;
        b.revision += 1;
        b.syntax.clear();
        self.refresh(i);
        Ok(())
    }
    fn tool_source(&self, target: &ToolTarget, source: ToolSource) -> anyhow::Result<&str> {
        anyhow::ensure!(
            self.current_tool(target),
            "This tool call changed. Reload the chat."
        );
        let b = self.block(target.block).unwrap();
        anyhow::ensure!(
            source == ToolSource::Output
                || b.presentation_loaded
                || !b.snapshot.as_ref().is_some_and(|e| e.presentation_deferred),
            "Load the details before viewing or copying."
        );
        let tool = b.tool.as_ref().unwrap();
        anyhow::ensure!(
            source != ToolSource::Arguments || tool.arguments_known(),
            "The tool's arguments aren't available."
        );
        let p = tool.presentation();
        let value = match source {
            ToolSource::Output => Some(tool.output.as_str()),
            ToolSource::Arguments => Some(tool.arguments()),
            ToolSource::Before => p.before.as_deref(),
            ToolSource::After => p.after.as_deref(),
            ToolSource::FileBefore(index) | ToolSource::FileAfter(index) => {
                match &p.project_details {
                    Some(kanto_contracts::tools::project::ProjectToolDetails::FileEdits {
                        files,
                        ..
                    }) => files.get(index).map(|file| {
                        if matches!(source, ToolSource::FileBefore(_)) {
                            file.before.as_str()
                        } else {
                            file.after.as_str()
                        }
                    }),
                    _ => None,
                }
            }
        };
        value.ok_or_else(|| anyhow::anyhow!("The file contents aren't available."))
    }
}

/// A live answer, reasoning or tool block that has no canonical message ID yet.
fn is_unbound_live(block: &Block) -> bool {
    block.run_id.is_some()
        && block.message_id.is_none()
        && matches!(
            block.kind,
            Kind::Answer | Kind::Reasoning | Kind::Tool | Kind::Error
        )
}

/// Live blocks of an earlier run cannot be matched to canonical rows by identity,
/// but the chat only reaches a new run after the earlier one has ended. Their
/// canonical rows arrive with the page, so the live copies give way to them.
/// The observed run's own live blocks keep the exact binding requirement.
fn superseded_live(block: &Block, run_id: &str) -> bool {
    is_unbound_live(block) && block.run_id.as_deref() != Some(run_id)
}
