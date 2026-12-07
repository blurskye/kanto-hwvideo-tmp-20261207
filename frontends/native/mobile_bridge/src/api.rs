//! Functions the Flutter app calls. Each one runs its work on the bridge runtime
//! and delegates to the module that owns the behavior; the types here are the
//! values Dart receives.

use crate::frb_generated::StreamSink;
use crate::{
    accounts, agents, attachments, attention, chats, composer, context_memory, devices,
    diagnostics, events, general, machines, model_rules, model_serving, pools, preferences,
    prompts, quota, resets, runtime, tool_policy,
};

/// A paired runtime. `id` identifies the pairing in later calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineSummary {
    pub id: String,
    pub label: String,
    pub is_default: bool,
}

/// Facts reported by the selected runtime, not by this phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineDetails {
    pub machine_id: String,
    pub runtime_id: String,
    pub machine_name: Option<String>,
    pub platform: Option<String>,
    pub paired_device_count: u32,
}

/// Current values for confirming a chat edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatEditSnapshot {
    pub title: String,
    pub project_id: Option<i64>,
    pub project_title: Option<String>,
    pub last_message_id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSummary {
    pub id: i64,
    pub title: String,
    /// The run the runtime reports as active in this chat, if any.
    pub running_run_id: Option<String>,
    /// The bots in this chat, lead first. Empty for a plain chat.
    pub bot_ids: Vec<String>,
    /// Unix seconds it last moved, when the machine says.
    pub updated_at: Option<i64>,
    pub status: Option<PhoneRowStatus>,
    pub bot_status: Option<PhoneRowStatus>,
    pub seen_through: Option<i64>,
    pub last_message_id: Option<i64>,
    /// Replies newer than your read mark.
    pub unread: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneRowStatus {
    Ask,
    Question,
    Limited,
    Working,
    Failed,
    Done,
    Idle,
}

pub async fn mark_chat_seen(machine_id: String, chat_id: i64, through: i64) -> Result<(), String> {
    runtime::run(chats::mark_seen(machine_id, chat_id, through)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectGroup {
    /// None groups the chats that belong to no project.
    pub project_id: Option<i64>,
    pub title: String,
    pub chats: Vec<ChatSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSidebar {
    pub revision: i64,
    pub groups: Vec<ProjectGroup>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolState {
    Running,
    Succeeded,
    Failed,
    Interrupted,
    Cancelled,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Error,
    Compaction,
    Stopped,
    Unsupported,
    /// The stack's reminder prompt was sent to the model here.
    Reminder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Choice,
    Text,
    Number,
    Checkbox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneQuestionStatus {
    Pending,
    Answered,
    Dismissed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionPrompt {
    pub text: String,
    pub header: Option<String>,
    pub kind: PromptKind,
    pub options: Vec<String>,
    pub multi_select: bool,
    pub allow_other: bool,
    pub option_descriptions: Vec<String>,
    pub answer_limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    pub lines: Vec<DiffLine>,
    pub newline_note: Option<String>,
    /// Captured text with original line endings, separate from display lines.
    pub after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentChunk {
    pub bytes: Vec<u8>,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub old_line: Option<i64>,
    pub new_line: Option<i64>,
    /// "context", "remove", or "add".
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneToolSource {
    pub title: String,
    pub url: String,
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneToolPresentation {
    pub kind: String,
    pub sources: Vec<PhoneToolSource>,
    pub agent: Option<String>,
    pub task: Option<String>,
    pub background: Option<bool>,
    pub worker_run_id: Option<String>,
    pub failure: Option<String>,
    pub reviewer_reason: Option<String>,
    pub ask_id: Option<String>,
    pub ask_answer: Option<String>,
    pub ask_command: Option<String>,
    pub ask_has_call: bool,
    pub document: Option<String>,
    /// A command started in the background: its job, whose output opens in the panel.
    pub job_id: Option<String>,
}

/// One row of a chat, identified by `id`. Rows keep their id for the life of the
/// chat, so updates can name the row they change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatRow {
    User {
        id: String,
        text: String,
        attachments: Vec<AttachmentInfo>,
        steered: bool,
        /// The bot that sent it where you would, as in a project chat it started.
        bot_id: Option<String>,
    },
    Assistant {
        id: String,
        text: String,
        streaming: bool,
        final_answer: bool,
    },
    Thinking {
        id: String,
        text: String,
        streaming: bool,
    },
    /// The Compressed view's one line for a stretch of tool calls up to the next
    /// text; thinking does not end a stretch. Its members follow it with `in_group`
    /// set. The other views hide this row and show the members.
    ToolGroup {
        id: String,
        /// "Read 2 files, ran 1 shell command"; a script counts as the calls it made.
        summary: String,
        failed: i64,
        count: i64,
        /// A call of the stretch is still working.
        running: bool,
    },
    Tool {
        id: String,
        title: String,
        target: Option<String>,
        state: ToolState,
        details: String,
        /// Exact result received for this call, separate from the expanded details.
        output: Option<String>,
        files: Vec<DiffFile>,
        /// How long the call ran, from the runtime; None while it has no time yet.
        duration_ms: Option<u64>,
        in_group: bool,
        /// A call that remains inspectable even when the turn's work is folded.
        activity_pinned: Option<bool>,
        /// A call a loaded script made. The Script view shows it in the script's card.
        script_call: bool,
        /// For a codemode `exec` call: its script, the calls it made and its output.
        script: Option<ToolScript>,
        presentation: Option<PhoneToolPresentation>,
        /// A proposed plan's text. The row shows as an Implementation plan card.
        plan: Option<String>,
        /// A bot asking a project's agent. The row shows as the Asked card.
        asked: Option<AskedProjectCall>,
    },
    Notice {
        id: String,
        text: String,
        kind: NoticeKind,
        failed_run: Option<FailedRunNotice>,
        /// A sent reminder's prompt names, in stack order; empty otherwise.
        names: Vec<String>,
    },
    UsageLimit {
        id: String,
        limit: PhoneUsageLimit,
    },
    Retry {
        id: String,
        delay_ms: u32,
        attempt: u32,
        max: u32,
    },
    Question {
        id: String,
        question_id: String,
        run_id: String,
        prompts: Vec<QuestionPrompt>,
        status: PhoneQuestionStatus,
        answers: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneUsageLimit {
    pub run_id: String,
    pub provider: String,
    pub resets_at: Option<i64>,
    pub resume_at_reset: bool,
    pub resumed_at_reset: bool,
    pub resumed_account: Option<String>,
    pub successor_run_id: Option<String>,
    pub can_resume: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneUsageAccount {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedRunNotice {
    pub run_id: String,
    pub retry_allowed: bool,
}

/// A codemode script as the Script view shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolScript {
    pub code: String,
    /// Exact recorded source; absent if only a size marker was supplied.
    pub source: Option<String>,
    /// What the script returned, or its error.
    pub output: String,
    /// Exact script result, including its trailing whitespace.
    pub result: Option<String>,
    pub calls: Vec<ScriptCall>,
    /// The calls are rows of this chat. The Tools view then shows them in place of
    /// the script; a script whose calls are not loaded keeps its own row.
    pub recorded: bool,
}

/// One tool call a script made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptCall {
    /// The script's own name for it, such as `shell.execute`.
    pub name: String,
    pub target: String,
    pub failed: bool,
    pub pending: bool,
    pub duration_ms: Option<u64>,
    /// The first line of a failed call's output.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveRun {
    pub run_id: String,
    /// Events after this sequence are not in `rows`; watch the run from here.
    pub replay_after: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatHistory {
    pub rows: Vec<ChatRow>,
    /// Pass to `earlier_rows` to load the page above `rows`.
    pub next_before: Option<i64>,
    pub active_run: Option<ActiveRun>,
    /// Newest stored message represented in this page, before tools are folded.
    pub last_message_id: Option<i64>,
    /// The bot that started this chat by messaging the project's agent.
    pub started_by: Option<String>,
    /// When each stored row of `rows` was written, where the machine knows.
    pub times: Vec<RowTime>,
    /// The bot that wrote each stored reply of `rows`, where one did.
    pub writers: Vec<RowWriter>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierRows {
    pub rows: Vec<ChatRow>,
    pub next_before: Option<i64>,
    pub times: Vec<RowTime>,
    pub writers: Vec<RowWriter>,
}

/// A stored row's time: UTC Unix seconds from the machine's transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowTime {
    pub id: String,
    pub at: i64,
}

/// The bot that wrote a stored reply, thinking or tool row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowWriter {
    pub id: String,
    pub bot_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowAppend {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Completed,
    Cancelled,
    Interrupted,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunStatus {
    Running,
    /// The connection dropped. The bridge retries from the last event it applied.
    Reconnecting {
        reason: String,
    },
    /// Retries stopped. The run may still be going; reopen the chat to see it.
    Lost {
        reason: String,
    },
    /// The run settled durably.
    Ended {
        outcome: RunOutcome,
    },
}

/// A batch of changes to one run's rows. `order` covers the run's rows only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunUpdate {
    pub run_id: String,
    pub last_sequence: i64,
    pub order: Option<Vec<String>>,
    pub rows: Vec<ChatRow>,
    pub appends: Vec<RowAppend>,
    pub status: RunStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftState {
    pub text: String,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendOutcome {
    pub run_id: String,
    /// The stored user message, also the exclusive cursor for the preceding turns.
    pub user_message_id: i64,
    /// The draft revision the runtime now holds for this chat.
    pub draft_revision: i64,
    /// True when the sent text was taken out of the saved draft.
    pub draft_consumed: bool,
    /// True when the runtime already had this submission from an earlier attempt.
    /// The run exists, so the caller reloads the chat instead of watching a new run.
    pub reconciled: bool,
}

/// Why a chat send or lookup did not return a receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatSendFailure {
    Rejected,
    DraftChanged,
    Unconfirmed,
    NotObserved,
}

/// Records the app's private files directory, read from the Android Activity.
/// Pairings and saved machines live under it.
pub fn init_app_files(path: String) -> Result<(), String> {
    machines::init_app_files(path)
}

pub fn paired_machines() -> Result<Vec<MachineSummary>, String> {
    machines::paired()
}

pub async fn machine_details(machine_id: String) -> Result<MachineDetails, String> {
    runtime::run(async move {
        let details = machines::machine_details(machine_id).await?;
        Ok(MachineDetails {
            machine_id: details.machine_id,
            runtime_id: details.runtime_id,
            machine_name: details.machine_name,
            platform: details.platform,
            paired_device_count: details.paired_device_count,
        })
    })
    .await
}

/// Checks the invitation format locally without connecting to the machine.
#[flutter_rust_bridge::frb(sync)]
pub fn is_pairing_ticket(ticket: String) -> bool {
    machines::is_pairing_ticket(&ticket)
}

/// Pairs the phone, or returns no machine if the ticket is for first-owner setup.
pub async fn pair_machine(ticket: String) -> Result<Option<MachineSummary>, String> {
    runtime::run(machines::pair(ticket)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotInfo {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub avatar_seed: String,
    pub instructions: String,
    pub agent_id: String,
    pub model_selection: Option<PhoneModelSelection>,
    pub provider: String,
    pub model: String,
    pub effort: String,
    /// A short word under its name, such as Support; empty for none.
    pub tag: String,
    /// It can use its own browser.
    pub browser: bool,
    /// Where its commands and file tools run.
    pub engine: BotEngine,
    pub ask_first: Vec<String>,
    pub notifications: Option<String>,
    /// IDs of machine secrets granted to this bot. Values never leave the machine.
    pub secrets: Vec<BotSecretGrant>,
    pub projects: BotProjects,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotPoolChoice {
    pub selection: PhoneModelSelection,
    pub label: String,
    pub available: bool,
}

pub async fn bot_pool_choices(machine_id: String) -> Result<Vec<BotPoolChoice>, String> {
    runtime::run(crate::bots::pool_choices(machine_id)).await
}

/// Where a bot's commands run, with only that engine's own fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotEngine {
    Host,
    Sandbox {
        network: bool,
    },
    Container {
        image: String,
        network: bool,
        /// A desktop starts when needed and stops when idle.
        desktop: bool,
    },
    VirtualMachine {
        image: BotVmImage,
        cpus: u8,
        memory_mb: u32,
    },
    Remote {
        host: String,
        port: u16,
        user: String,
        /// The saved secret holding the ssh key, by name.
        key_secret: String,
    },
}

/// The disk a bot's virtual machine starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotVmImage {
    Debian,
    Arch,
    File { path: String },
}

/// Projects granted to this bot, all used in its own system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotProjects {
    pub rows: Vec<BotGrant>,
    pub any_project: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotGrant {
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSecretGrant {
    pub id: String,
}

/// The projects a bot can be given: this machine's registered project directories.
pub async fn bot_projects(machine_id: String) -> Result<Vec<ProjectChoice>, String> {
    runtime::run(crate::bots::project_choices(machine_id)).await
}

pub async fn list_bots(machine_id: String) -> Result<Vec<BotInfo>, String> {
    runtime::run(crate::bots::list(machine_id)).await
}
pub async fn save_bot(machine_id: String, bot: BotInfo) -> Result<bool, String> {
    runtime::run(crate::bots::save(machine_id, bot)).await
}
pub async fn delete_bot(machine_id: String, id: String) -> Result<(), String> {
    runtime::run(crate::bots::delete(machine_id, id)).await
}

/// What is deleted with a bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotBelongingsView {
    pub schedules: u32,
    pub channels: u32,
    pub secrets: u32,
    /// The projects it made; deleting asks whether they stay.
    pub projects: u32,
}

/// Deletes a bot. With `delete_projects` the projects it made leave your
/// projects too (their folders and chats stay); otherwise they become yours.
pub async fn delete_bot_with_projects(
    machine_id: String,
    id: String,
    delete_projects: bool,
) -> Result<(), String> {
    runtime::run(crate::bots::delete_with_projects(
        machine_id,
        id,
        delete_projects,
    ))
    .await
}

/// A chat a bot started, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotStartedChatRow {
    pub chat_id: i64,
    pub title: String,
    pub project_id: Option<i64>,
    /// Unix seconds; None when the machine's time can't be read.
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotStartedChatsPage {
    pub chats: Vec<BotStartedChatRow>,
    /// Send as `before` to read the next page; None on the last one.
    pub next_before: Option<i64>,
}

/// The chats a bot started, up to 30 a page, newest first.
pub async fn bot_started_chats(
    machine_id: String,
    id: String,
    before: Option<i64>,
) -> Result<BotStartedChatsPage, String> {
    runtime::run(crate::bots::started_chats(machine_id, id, before)).await
}

pub async fn bot_belongings(machine_id: String, id: String) -> Result<BotBelongingsView, String> {
    runtime::run(crate::bots::belongings(machine_id, id)).await
}

/// How many saved hooks are scoped to this bot, disabled ones included.
pub async fn bot_hook_count(machine_id: String, id: String) -> Result<i64, String> {
    runtime::run(crate::bots::hook_count(machine_id, id)).await
}

/// The projects this bot made: it always reaches them Live, and they can't be
/// taken away. Directory ids, as `BotGrant.project_id` names them.
pub async fn bot_made_projects(machine_id: String, id: String) -> Result<Vec<String>, String> {
    runtime::run(crate::bots::bot_made_projects(machine_id, id)).await
}

/// The last thing said in a chat a bot row or group row opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestWords {
    pub chat_id: i64,
    /// The bot whose own newest chat this is; `None` for a group chat.
    pub bot_id: Option<String>,
    /// The newest message you or a bot wrote, on one line; empty when nothing was.
    pub preview: String,
}

/// Previews for each bot's own newest chat and the loaded group chats.
pub async fn latest_words(
    machine_id: String,
    group_chats: Vec<i64>,
) -> Result<Vec<LatestWords>, String> {
    runtime::run(crate::bots::latest(machine_id, group_chats)).await
}

/// What one bot changed in its own copy of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotChangeInfo {
    pub bot_id: String,
    pub project_id: String,
    /// The bot's copy folder.
    pub path: String,
    pub branch: Option<String>,
    pub files: u32,
    pub added: u32,
    pub removed: u32,
    /// The first six changed files.
    pub paths: Vec<String>,
    /// No counts or paths could be determined for this copy.
    pub comparison_unavailable: bool,
    pub chat_id: Option<i64>,
    /// Unix seconds of the newest change.
    pub updated_at: i64,
    pub scan_fault: Option<String>,
}

pub async fn list_bot_changes(machine_id: String) -> Result<Vec<BotChangeInfo>, String> {
    runtime::run(crate::bots::changes(machine_id)).await
}
pub async fn discard_bot_changes(
    machine_id: String,
    bot_id: String,
    project_id: String,
    expected_revision: String,
) -> Result<(), String> {
    runtime::run(crate::bots::discard_changes(
        machine_id,
        bot_id,
        project_id,
        expected_revision,
    ))
    .await
}
/// Merges the copy into the project and returns a sentence saying what landed.
pub async fn merge_bot_changes(
    machine_id: String,
    bot_id: String,
    project_id: String,
) -> Result<String, String> {
    runtime::run(crate::bots::merge_changes(machine_id, bot_id, project_id)).await
}

/// Put another bot in a chat. Returns the chat's bot ids, lead first.
pub async fn add_chat_bot(
    machine_id: String,
    chat_id: i64,
    bot_id: String,
) -> Result<Vec<String>, String> {
    runtime::run(crate::bots::add_to_chat(machine_id, chat_id, bot_id)).await
}
/// Take a bot out of a chat. Returns the chat's bot ids afterwards.
pub async fn remove_chat_bot(
    machine_id: String,
    chat_id: i64,
    bot_id: String,
) -> Result<Vec<String>, String> {
    runtime::run(crate::bots::remove_from_chat(machine_id, chat_id, bot_id)).await
}
pub async fn chat_edit_snapshot(
    machine_id: String,
    chat_id: i64,
) -> Result<ChatEditSnapshot, String> {
    runtime::run(chats::edit_snapshot(machine_id, chat_id)).await
}

/// Returns false when the runtime refused the change with a conflict.
pub async fn edit_chat(
    machine_id: String,
    chat_id: i64,
    expected_title: String,
    project_id: Option<i64>,
    title: Option<String>,
    last_message_id: i64,
) -> Result<bool, String> {
    runtime::run(chats::edit(
        machine_id,
        chat_id,
        expected_title,
        project_id,
        title,
        last_message_id,
    ))
    .await
}
pub async fn move_chat(
    machine_id: String,
    chat_id: i64,
    project_id: Option<i64>,
    expected_project_id: Option<i64>,
) -> Result<(), String> {
    runtime::run(chats::move_to(
        machine_id,
        chat_id,
        project_id,
        expected_project_id,
    ))
    .await
}
pub async fn place_chat(
    machine_id: String,
    chat_id: i64,
    anchor_id: i64,
    after: bool,
    revision: i64,
) -> Result<i64, String> {
    runtime::run(chats::place(
        machine_id, chat_id, anchor_id, after, revision,
    ))
    .await
}
pub async fn fork_chat(
    machine_id: String,
    chat_id: i64,
    message_id: i64,
) -> Result<ChatSummary, String> {
    runtime::run(chats::fork(machine_id, chat_id, message_id)).await
}
pub async fn attachment_directory(machine_id: String, id: String) -> Result<String, String> {
    runtime::run(attachments::directory(machine_id, id)).await
}

pub async fn attachment_preview(
    machine_id: String,
    id: String,
    expanded: bool,
) -> Result<Option<Vec<u8>>, String> {
    runtime::run(attachments::preview(machine_id, id, expanded)).await
}

pub async fn create_project(machine_id: String, title: String) -> Result<i64, String> {
    runtime::run(chats::create_project(machine_id, title)).await
}

pub async fn list_chats(machine_id: String) -> Result<Vec<ProjectGroup>, String> {
    runtime::run(chats::list(machine_id)).await
}

pub async fn chat_sidebar(
    machine_id: String,
    after: Option<String>,
) -> Result<ChatSidebar, String> {
    runtime::run(chats::sidebar(machine_id, after)).await
}

/// A known chat, independent of the sidebar cursor and its status reads.
pub async fn remembered_chat_summary(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<RememberedChatSummary>, String> {
    runtime::run(chats::remembered(machine_id, chat_id)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RememberedChatSummary {
    pub chat: ChatSummary,
    pub project_id: Option<i64>,
}

/// A bot's `message_project_agent` call: the project it asked and, once
/// started, the chat and run on the project's side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskedProjectCall {
    pub project_id: String,
    pub chat_id: Option<i64>,
    pub run_id: Option<String>,
}

/// How the project chat a bot started is doing, for the bot chat's card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskedChatView {
    /// The chat, to open it; none once it is gone.
    pub chat: Option<RememberedChatSummary>,
    pub status: PhoneRowStatus,
    /// What the project's agent said last, once the chat has settled.
    pub answer: Option<String>,
    /// Unix seconds of that answer.
    pub answered_at: Option<i64>,
}

/// The project chat a bot's Asked card follows.
pub async fn asked_project_chat(machine_id: String, chat_id: i64) -> Result<AskedChatView, String> {
    runtime::run(chats::asked(machine_id, chat_id)).await
}

pub async fn create_chat(machine_id: String, project_id: Option<i64>) -> Result<i64, String> {
    runtime::run(chats::create(machine_id, project_id)).await
}

/// A new chat with `bot_id` as its bot, made in one step so a failure never
/// leaves a chat without it.
pub async fn create_chat_with_bot(machine_id: String, bot_id: String) -> Result<i64, String> {
    runtime::run(chats::create_with_bot(machine_id, bot_id)).await
}

/// Recognizes the same goal syntax as the other apps.
#[flutter_rust_bridge::frb(sync)]
pub fn parse_goal_command(text: String) -> Option<GoalIntent> {
    chats::parse_goal(&text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalIntent {
    Show,
    Set { value: String },
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatGoal {
    pub chat_id: i64,
    pub revision: i64,
    pub value: Option<String>,
}

/// Chat zero is unsent. Only Set creates it, and returns its assigned chat id.
pub async fn apply_chat_goal(
    machine_id: String,
    chat_id: i64,
    intent: GoalIntent,
    expected_revision: Option<i64>,
) -> Result<ChatGoal, String> {
    runtime::run(chats::apply_goal(
        machine_id,
        chat_id,
        intent,
        expected_revision,
    ))
    .await
}

pub async fn open_chat(machine_id: String, chat_id: i64) -> Result<ChatHistory, String> {
    runtime::run(chats::open(machine_id, chat_id)).await
}

pub async fn read_chat_usage_limit(
    machine_id: String,
    chat_id: i64,
    run_id: String,
) -> Result<PhoneUsageLimit, String> {
    runtime::run(chats::read_usage_limit(machine_id, chat_id, run_id)).await
}

pub async fn set_chat_resume_at_reset(
    machine_id: String,
    chat_id: i64,
    run_id: String,
    on: bool,
) -> Result<PhoneUsageLimit, String> {
    runtime::run(chats::set_resume_at_reset(machine_id, chat_id, run_id, on)).await
}

pub async fn chat_usage_accounts(
    machine_id: String,
    chat_id: i64,
    run_id: String,
) -> Result<Vec<PhoneUsageAccount>, String> {
    runtime::run(chats::usage_accounts(machine_id, chat_id, run_id)).await
}

pub async fn resume_chat_on_account(
    machine_id: String,
    chat_id: i64,
    run_id: String,
    account_id: String,
) -> Result<PhoneUsageLimit, String> {
    runtime::run(chats::resume_on_account(
        machine_id, chat_id, run_id, account_id,
    ))
    .await
}

pub async fn earlier_rows(
    machine_id: String,
    chat_id: i64,
    before: i64,
) -> Result<EarlierRows, String> {
    runtime::run(chats::earlier(machine_id, chat_id, before)).await
}

pub async fn load_draft(machine_id: String, chat_id: i64) -> Result<DraftState, String> {
    runtime::run(chats::load_draft(machine_id, chat_id)).await
}

pub async fn save_draft(
    machine_id: String,
    chat_id: i64,
    expected_revision: i64,
    text: String,
) -> Result<DraftState, String> {
    runtime::run(chats::save_draft(
        machine_id,
        chat_id,
        expected_revision,
        text,
    ))
    .await
}

/// Saves the draft at `draft_revision`, then submits `text` as a new run.
/// With `read_only`, only checks whether the original send was accepted.
pub async fn send_message(
    machine_id: String,
    chat_id: i64,
    text: String,
    draft_revision: i64,
    attachment_ids: Vec<String>,
    speed: String,
    bot_id: Option<String>,
    read_only: bool,
) -> Result<SendOutcome, ChatSendFailure> {
    run_chat_send(chats::send(
        machine_id,
        chat_id,
        text,
        draft_revision,
        attachment_ids,
        speed,
        bot_id,
        None,
        read_only,
    ))
    .await
}

/// Submits a queued message without writing or consuming the composer's draft.
pub async fn send_queued_message(
    machine_id: String,
    chat_id: i64,
    text: String,
    attachment_ids: Vec<String>,
    speed: String,
    bot_id: Option<String>,
    client_id: String,
) -> Result<SendOutcome, ChatSendFailure> {
    run_chat_send(chats::send(
        machine_id,
        chat_id,
        text,
        0,
        attachment_ids,
        speed,
        bot_id,
        Some(client_id),
        false,
    ))
    .await
}

/// Retry a failed turn on the selected machine, or look up the same operation
/// without starting a run when `read_only` is true.
pub async fn retry_failed_turn(
    machine_id: String,
    request: String,
    read_only: bool,
) -> Result<String, String> {
    runtime::run(chats::retry_failed_turn(machine_id, request, read_only)).await
}

/// Sends to the displayed run, or returns a conflict without starting another run.
pub async fn steer_chat(
    machine_id: String,
    chat_id: i64,
    run_id: String,
    text: String,
    attachment_ids: Vec<String>,
    client_id: String,
) -> Result<(), String> {
    runtime::run(chats::steer(
        machine_id,
        chat_id,
        run_id,
        text,
        attachment_ids,
        client_id,
    ))
    .await
}

async fn run_chat_send<T: Send + 'static>(
    send: impl std::future::Future<Output = Result<T, ChatSendFailure>> + Send + 'static,
) -> Result<T, ChatSendFailure> {
    runtime::run(async move { Ok(send.await) })
        .await
        .unwrap_or(Err(ChatSendFailure::Unconfirmed))
}

/// Approves or declines a bot's request.
pub async fn answer_bot_ask(machine_id: String, ask_id: String, allow: bool) -> Result<(), String> {
    use kanto_client::bots::BotConnection;
    crate::machines::connection(&machine_id)?
        .answer_bot_ask(ask_id, allow)
        .await
        .map_err(|_| "Couldn't answer the request.".into())
}

/// `selected[i]` lists the chosen option indexes of question `i`; `other[i]` holds
/// its typed answer, checkbox value or "other" text. Both follow the question order.
pub async fn answer_question(
    machine_id: String,
    chat_id: i64,
    question_id: String,
    selected: Vec<Vec<u32>>,
    other: Vec<String>,
) -> Result<(), String> {
    runtime::run(chats::answer(
        machine_id,
        chat_id,
        question_id,
        selected,
        other,
    ))
    .await
}

pub async fn dismiss_question(
    machine_id: String,
    run_id: String,
    question_id: String,
) -> Result<bool, String> {
    runtime::run(chats::dismiss(machine_id, run_id, question_id)).await
}

pub async fn stop_run(machine_id: String, run_id: String) -> Result<(), String> {
    runtime::run(chats::stop(machine_id, run_id)).await
}

/// Cancellation of an observer only, never of the authoritative run.
#[flutter_rust_bridge::frb(opaque)]
pub struct RunWatch {
    cancelled: tokio::sync::watch::Sender<bool>,
}

#[flutter_rust_bridge::frb(sync)]
pub fn new_run_watch() -> RunWatch {
    RunWatch {
        cancelled: tokio::sync::watch::channel(false).0,
    }
}

#[flutter_rust_bridge::frb(sync)]
pub fn cancel_run_watch(watch: &RunWatch) {
    watch.cancelled.send_replace(true);
}

/// Streams a run's rows until it settles or this observer is cancelled.
pub async fn watch_run(
    machine_id: String,
    chat_id: i64,
    run_id: String,
    after_sequence: i64,
    watch: &RunWatch,
    sink: StreamSink<RunUpdate>,
) {
    let cancelled = watch.cancelled.subscribe();
    runtime::run_until_done(runtime::until_cancelled(
        cancelled,
        chats::watch_run(machine_id, chat_id, run_id, after_sequence, sink),
    ))
    .await
}

/// Stops listening to one machine's live changes. The machine is unaffected.
#[flutter_rust_bridge::frb(opaque)]
pub struct MachineWatch {
    cancelled: tokio::sync::watch::Sender<bool>,
}

#[flutter_rust_bridge::frb(sync)]
pub fn new_machine_watch() -> MachineWatch {
    MachineWatch {
        cancelled: tokio::sync::watch::channel(false).0,
    }
}

#[flutter_rust_bridge::frb(sync)]
pub fn cancel_machine_watch(watch: &MachineWatch) {
    watch.cancelled.send_replace(true);
}

/// An area to read again through the usual machine calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneChangeDomain {
    All,
    Accounts,
    Catalog,
    Configuration,
    Pools,
    Usage,
    Extensions,
    Hooks,
    Secrets,
    Machines,
    Sidebar,
    Notifications,
    SavedFiles,
    ToolPolicy,
}

/// A change a machine pushed, or the state of the link to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineUpdate {
    /// What needs the owner changed. `count` is how many things wait.
    AttentionChanged {
        count: u32,
    },
    /// A run moved. `status` is its lifecycle word, such as "running" or "failed".
    RunChanged {
        run_id: String,
        chat_id: i64,
        status: String,
        step: Option<String>,
    },
    RunSettled {
        run_id: String,
    },
    WorkersChanged {
        chat_id: i64,
    },
    /// Only the machine and the area that changed; no changed values travel here.
    DataChanged {
        machine_id: String,
        domain: PhoneChangeDomain,
    },
    /// The link dropped and is being retried. The baseline will follow on reconnect.
    Reconnecting {
        reason: String,
    },
    /// The machine refused this device or it is not paired. Nothing more will come.
    Ended {
        reason: String,
    },
}

/// Streams one machine's live changes until the machine refuses this device or this
/// observer is cancelled. Start one per machine the app shows.
pub async fn watch_machine(
    machine_id: String,
    watch: &MachineWatch,
    sink: StreamSink<MachineUpdate>,
) {
    let cancelled = watch.cancelled.subscribe();
    runtime::run_until_done(runtime::until_cancelled(
        cancelled,
        events::watch(machine_id, sink),
    ))
    .await
}

/// An agent the chat can run. `default_effort` is the agent's own effort key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentChoice {
    pub id: String,
    pub name: String,
    pub is_main_agent: bool,
    pub is_subagent: bool,
    pub default_effort: String,
    /// The label of the agent's default effort, as the effort list shows it.
    pub default_effort_label: String,
}

/// An effort a model accepts. `key` is what the runtime saves; `label` is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffortOption {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneModelProtocol {
    OpenAiCompatible,
    OpenAiResponses,
    AnthropicMessages,
    AlibabaChatCompletions,
    RadiusMessages,
    ClaudeAgentSdk,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneModelSelection {
    Direct {
        provider_id: String,
        account_id: String,
        model_id: String,
        protocol: PhoneModelProtocol,
    },
    PoolAlias {
        pool_id: String,
        alias_id: String,
        revision: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
    pub protocol: PhoneModelProtocol,
    pub input_modalities: Option<Vec<String>>,
    pub output_modalities: Option<Vec<String>>,
    pub context_window: Option<u64>,
    pub max_input_tokens: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub supports_forced_tool_choice: bool,
    /// Default first, then the model's reasoning efforts. Empty when the model
    /// has no reasoning control.
    pub efforts: Vec<EffortOption>,
    pub notice: Option<String>,
    /// The speed variants the model accepts. The Speed row shows when there is more than one.
    pub speed_variants: Vec<SpeedChoice>,
}

/// One speed variant a model accepts, as the phone's Speed menu lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeedChoice {
    /// "default", "normal" or "fast".
    pub key: String,
    pub label: String,
}

/// Model choices and providers whose account rosters could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelMenu {
    pub accounts: Vec<ProviderModels>,
    pub unavailable_providers: Vec<String>,
}

/// Conversation models and account facts from the selected machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderModels {
    pub provider_id: String,
    pub logo_svg: Option<String>,
    pub account_id: String,
    pub account_label: String,
    pub ready: bool,
    /// Missing for a ready account if its catalog could not be read.
    pub catalog_revision: Option<i64>,
    pub models: Vec<ModelChoice>,
}

/// What a chat may do on its next send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessChoice {
    ReadOnly,
    WorkspaceWrite,
    AutoReview,
    FullAccess,
}

/// An access level and its shared display text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessOption {
    pub choice: AccessChoice,
    pub value: String,
    pub title: String,
    pub hint: String,
    pub short: String,
}

#[flutter_rust_bridge::frb(sync)]
pub fn access_options() -> Vec<AccessOption> {
    use kanto_frontend_shared::presentation::access;

    access::ACCESS_ORDER
        .into_iter()
        .map(|scope| AccessOption {
            choice: composer::access_choice(scope),
            value: scope.as_str().into(),
            title: access::title(scope).into(),
            hint: access::hint(scope).into(),
            short: access::short(scope).into(),
        })
        .collect()
}

/// The agent, model, effort and access a chat runs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRuntime {
    pub agent_id: String,
    pub provider_id: String,
    pub model_id: String,
    pub model_selection: Option<PhoneModelSelection>,
    pub effort: String,
    pub access: AccessChoice,
    pub project: Option<ProjectChoice>,
}

/// A project a chat can open in. Its value is "p:" and a saved project's id, or
/// "d:" and a registered directory's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChoice {
    pub value: String,
    pub label: String,
    pub project_id: Option<i64>,
    pub directory_id: Option<String>,
    pub path: Option<String>,
    /// The bot that made this project; None when you did.
    pub made_by: Option<String>,
}

/// A file the runtime stored for a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentInfo {
    pub id: String,
    pub name: String,
    pub content_type: String,
    pub size: u64,
    pub size_label: String,
}

/// The agents the runtime has configured.
pub async fn agents(machine_id: String) -> Result<Vec<AgentChoice>, String> {
    runtime::run(composer::agents(machine_id)).await
}

/// The conversation models the model menu lists, provider by provider.
pub async fn model_menu(machine_id: String) -> Result<ModelMenu, String> {
    runtime::run(composer::model_menu(machine_id)).await
}

/// The runtime a chat has, or None before it has one.
pub async fn chat_runtime(machine_id: String, chat_id: i64) -> Result<Option<ChatRuntime>, String> {
    runtime::run(composer::chat_runtime(machine_id, chat_id)).await
}

/// Saves the agent, model and effort of a chat.
pub async fn save_chat_runtime(
    machine_id: String,
    chat_id: i64,
    agent_id: String,
    provider_id: String,
    model_id: String,
    effort: String,
    model_selection: Option<PhoneModelSelection>,
) -> Result<(), String> {
    runtime::run(composer::save_chat_runtime(
        machine_id,
        chat_id,
        agent_id,
        provider_id,
        model_id,
        effort,
        model_selection,
    ))
    .await
}

/// Sets the access of a chat for its next send.
pub async fn save_chat_access(
    machine_id: String,
    chat_id: i64,
    access: AccessChoice,
) -> Result<(), String> {
    runtime::run(composer::save_chat_access(machine_id, chat_id, access)).await
}

/// The projects a chat can open in.
pub async fn projects(machine_id: String) -> Result<Vec<ProjectChoice>, String> {
    runtime::run(composer::projects(machine_id)).await
}

/// Renames a saved project and returns it as the projects call lists it.
pub async fn rename_project(
    machine_id: String,
    project_id: i64,
    directory_id: String,
    expected_title: String,
    title: String,
) -> Result<ProjectChoice, String> {
    runtime::run(composer::rename_project(
        machine_id,
        project_id,
        directory_id,
        expected_title,
        title,
    ))
    .await
}

/// Points a saved project at the folder it was moved to; files never move.
pub async fn relocate_project(
    machine_id: String,
    project_id: i64,
    directory_id: String,
    expected_path: String,
    path: String,
) -> Result<ProjectChoice, String> {
    runtime::run(composer::relocate_project(
        machine_id,
        project_id,
        directory_id,
        expected_path,
        path,
    ))
    .await
}

/// A saved project's own hooks and skills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectToolCountsView {
    pub hooks: u32,
    pub skills: u32,
    /// The skill count is at least this many; the machine stopped looking.
    pub skills_truncated: bool,
}

pub async fn project_tool_counts(
    machine_id: String,
    project_id: i64,
    directory_id: String,
) -> Result<ProjectToolCountsView, String> {
    runtime::run(composer::project_tool_counts(
        machine_id,
        project_id,
        directory_id,
    ))
    .await
}

/// Takes a saved project off the list. Its chats and files stay.
pub async fn forget_project(
    machine_id: String,
    project_id: i64,
    directory_id: String,
) -> Result<(), String> {
    runtime::run(composer::forget_project(
        machine_id,
        project_id,
        directory_id,
    ))
    .await
}

/// Opens a project for a chat. An empty value is the default project.
pub async fn open_project(
    machine_id: String,
    chat_id: i64,
    value: String,
) -> Result<Option<ProjectChoice>, String> {
    runtime::run(composer::open_project(machine_id, chat_id, value)).await
}

/// The line under the greeting, or None when the chat can send.
pub async fn greeting_hint(machine_id: String, chat_id: i64) -> Result<Option<String>, String> {
    runtime::run(composer::greeting_hint(machine_id, chat_id)).await
}

/// Uploads a file picked in the "+" menu into a chat.
pub async fn upload_attachment(
    machine_id: String,
    chat_id: i64,
    name: String,
    content_type: String,
    bytes: Vec<u8>,
) -> Result<AttachmentInfo, String> {
    runtime::run(attachments::upload(
        machine_id,
        chat_id,
        name,
        content_type,
        bytes,
    ))
    .await
}

/// The chat's context window and what its turns have cost, for the sheet's footer.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextUsage {
    /// The input tokens of the chat's latest turn.
    pub used_tokens: u64,
    pub context_window: Option<u64>,
    /// The priced parts of the chat's turns, in dollars. None until one is priced.
    pub cost: Option<f64>,
}

/// The chat's context usage, or None before it has any.
pub async fn context_usage(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<ContextUsage>, String> {
    runtime::run(composer::context_usage(machine_id, chat_id)).await
}

/// The chat's registered project directory or existing private folder for Saved Files.
pub async fn saved_files_directory(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<String>, String> {
    runtime::run(crate::saved_files::directory(machine_id, chat_id)).await
}

/// Whether the chat has a project workspace, which the terminal and editor need.
pub async fn workspace_ready(machine_id: String, chat_id: i64) -> Result<bool, String> {
    runtime::run(crate::workspace::ready(machine_id, chat_id)).await
}

/// The saved project or the chat's private workspace, if one has been prepared.
pub async fn chat_project(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<ProjectChoice>, String> {
    runtime::run(composer::chat_project(machine_id, chat_id)).await
}

/// The account a machine reports for this phone's session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountStatus {
    pub username: Option<String>,
    pub has_password: bool,
}

/// This phone's name and picture, and how many machines have not received
/// the name yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceProfileInfo {
    pub name: String,
    pub pending: u32,
    /// This phone's picture, a PNG or JPEG data URL; never sent to machines.
    pub avatar: Option<String>,
}

/// This phone's own settings. Saved on this phone only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DevicePreferences {
    pub show_stats: bool,
    pub show_context_injection: bool,
    pub theme: PhoneTheme,
    pub scale: u16,
    pub code_size: u16,
    pub code_font: Option<PhoneCodeFont>,
    pub code_wrap: Option<bool>,
    pub motion: PhoneMotion,
    pub tool_calls: PhoneToolCallView,
    pub thinking: PhoneThinkingView,
    pub expand_reasoning: bool,
    pub confirm_delete: bool,
    pub chat_width: PhoneChatWidth,
    pub codemode_calls: PhoneCodemodeCallView,
    pub send_shortcut: PhoneSendShortcut,
    pub clipboard_copy: bool,
    pub paste_files: Option<bool>,
    pub theme_light: Option<u8>,
    pub theme_dark: Option<u8>,
    pub diff_colors: Option<u8>,
    pub compact: Option<bool>,
    pub background: Option<String>,
    pub background_opacity: Option<u8>,
    pub background_effect: Option<String>,
    pub audio_input: Option<String>,
    pub audio_output: Option<String>,
    pub notifications: Option<PhoneNotifications>,
    pub startup_destination: PhoneStartupDestination,
    pub last_chats: Option<Vec<RememberedChat>>,
    pub model_favorites: Option<Vec<PhoneModelSelection>>,
}

/// Only a bundled face or the operating system's monospace face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PhoneCodeFont {
    System,
    #[serde(rename = "JetBrains Mono")]
    JetBrainsMono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneStartupDestination {
    LastChat,
    NewChat,
    Dashboard,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RememberedChat {
    pub machine_id: String,
    pub chat_id: i64,
}

/// Notification choices saved on this phone, also used by the delivery reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PhoneNotifications {
    pub completion: bool,
    pub bot_ask: bool,
    pub question: bool,
    pub failure: bool,
    pub quota: bool,
    pub schedule: bool,
    pub reset_expiry: bool,
    pub sound: bool,
    pub quiet_start: Option<u16>,
    pub quiet_end: Option<u16>,
}

/// Reads committed notifications from the existing authenticated daemon feed.
/// A missing cursor establishes a baseline without replaying old notifications.
pub async fn notification_page(machine_id: String, after: Option<u64>) -> Result<String, String> {
    runtime::run(async move {
        use kanto_client::device_notifications::{
            DeviceNotificationConnection, NOTIFICATION_CURSOR_RESET,
        };
        let connection = machines::connection(&machine_id)?;
        let runtime_id = machines::runtime_id(&machine_id, &connection).await?;
        let page = match connection.notification_page(after).await {
            Err(NOTIFICATION_CURSOR_RESET) if after.is_some() => {
                // A fresh baseline has no events for the phone to replay.
                connection.notification_page(None).await
            }
            result => result,
        }
        .map_err(machines::describe)?;
        if page.runtime_id != runtime_id {
            return Err("The notification feed belongs to another machine.".into());
        }
        serde_json::to_string(&page).map_err(machines::describe)
    })
    .await
}

/// Which app theme the phone uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PhoneTheme {
    System,
    Light,
    Dark,
}

/// Whether the app's animations are reduced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PhoneMotion {
    System,
    /// Animations are shortened.
    Reduced,
    /// Animations play in full.
    Full,
}

/// How a run of tool calls is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneToolCallView {
    Full,
    Minimal,
    Compressed,
}

/// How received thinking is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneThinkingView {
    Compressed,
    Compact,
    Full,
}

/// How wide the phone's conversation column can grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneChatWidth {
    Reading,
    Wide,
}

/// How a codemode call is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneCodemodeCallView {
    Tools,
    Script,
}

/// The key that sends a message from the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneSendShortcut {
    Enter,
    ControlEnter,
}

/// The interface scales and code sizes this phone offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppearanceOptions {
    pub scales: Vec<u16>,
    pub code_size_min: u16,
    pub code_size_max: u16,
}

/// This phone's saved name, or None before one is saved.
pub fn device_profile() -> Result<Option<DeviceProfileInfo>, String> {
    general::device_profile()
}

/// Saves this phone's name and picture (None removes it) and returns the saved
/// profile.
pub fn save_device_profile(
    name: String,
    avatar: Option<String>,
) -> Result<DeviceProfileInfo, String> {
    general::save_device_profile(name, avatar)
}

/// The interface scales and code sizes this phone offers.
pub fn appearance_options() -> AppearanceOptions {
    preferences::appearance_options()
}

/// The account a machine reports for this phone's session, and whether the owner has a password.
pub async fn account_status(machine_id: String) -> Result<AccountStatus, String> {
    runtime::run(general::account_status(machine_id)).await
}

/// Sets the owner password on a machine. Replacing one needs the current password.
pub async fn save_owner_password(
    machine_id: String,
    current_password: Option<String>,
    password: String,
    repeat: String,
) -> Result<(), String> {
    runtime::run(general::save_owner_password(
        machine_id,
        current_password,
        password,
        repeat,
    ))
    .await
}

/// This device's shortcut rows and saved overrides, validated by the shared owner.
pub fn shortcut_settings() -> Result<String, String> {
    crate::shortcuts::load()
}

pub fn save_shortcut_settings(overrides: String, preview: bool) -> Result<String, String> {
    if preview {
        crate::shortcuts::preview(overrides)
    } else {
        crate::shortcuts::save(overrides)
    }
}

pub async fn hooks_list(machine_id: String) -> Result<String, String> {
    runtime::run(crate::hooks::list(machine_id)).await
}

pub async fn hook_identity(machine_id: String) -> Result<String, String> {
    runtime::run(crate::hooks::identity(machine_id)).await
}

pub async fn save_hook(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::hooks::save(machine_id, request)).await
}

pub async fn enable_hook(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::hooks::enable(machine_id, request)).await
}

pub async fn delete_hook(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::hooks::delete(machine_id, request)).await
}

pub async fn duplicate_hook(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::hooks::duplicate(machine_id, request)).await
}

/// Parses the hook definitions without submitting or modifying them.
pub async fn preview_hook_import(request: String) -> Result<String, String> {
    crate::hooks::preview_import(request)
}

pub async fn import_hooks(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::hooks::import(machine_id, request)).await
}

pub async fn hook_activity(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::hooks::activity(machine_id, request)).await
}

pub async fn preview_hook_test(
    machine_id: String,
    id: String,
    revision: i64,
) -> Result<String, String> {
    runtime::run(crate::hooks::preview(machine_id, id, revision)).await
}

pub async fn test_hook(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::hooks::test(machine_id, request)).await
}

pub fn device_preferences(reset: bool) -> Result<DevicePreferences, String> {
    if !reset {
        return preferences::load();
    }
    let defaults = DevicePreferences::default();
    preferences::save(&defaults)?;
    Ok(defaults)
}

/// Transforms an already sampled, straight-alpha RGBA frame. No image is uploaded.
pub fn background_frame(
    rgba: Vec<u8>,
    columns: u32,
    rows: u32,
    effect_json: String,
    ink: u32,
    gif: bool,
) -> Option<Vec<u8>> {
    use kanto_frontend_shared::background_pixels::{transform, Grid};
    let effect = crate::preferences::background_effect(&effect_json)?;
    transform(
        rgba,
        Grid {
            columns: columns as usize,
            rows: rows as usize,
            cell_device_pixels: 1,
        },
        effect,
        [(ink >> 16) as u8, (ink >> 8) as u8, ink as u8],
        gif,
        false,
    )
}

pub fn save_device_preferences(value: DevicePreferences) -> Result<(), String> {
    preferences::save(&value)
}

/// One provider account on the Providers & accounts page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountRow {
    pub provider_id: String,
    pub provider_label: String,
    pub account_id: String,
    pub label: String,
    /// The provider, then the account's state, as the web's row shows them.
    pub status_line: String,
    pub enabled: bool,
    /// The revision a change must name. None for an account with no revision yet.
    pub revision: Option<i64>,
    /// Whether pausing, resuming or removing it is allowed right now.
    pub can_change: bool,
    /// "Pause" or "Resume", as the web labels the action.
    pub pause_label: String,
    /// What a pending change to this account says, while it blocks changes.
    pub pending: Option<String>,
    pub mark: Option<ProviderMark>,
    pub method: Option<String>,
    pub region: Option<String>,
    pub signed_in_as: Option<String>,
    pub plan: Option<String>,
    pub can_replace_key: Option<bool>,
    pub sign_in: Option<ProviderSignInMethod>,
}

/// The accounts on one machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountsPage {
    pub accounts: Vec<ProviderAccountRow>,
}

/// A provider that takes an API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderChoice {
    pub id: String,
    pub label: String,
    pub mark: Option<ProviderMark>,
    pub method: String,
}

/// A backgroundless inventory mark. Both filled and outline marks take the
/// foreground from the theme via SVG currentColor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderMark {
    pub svg: String,
    pub outline: bool,
}

/// The exact saved row the phone read before making a change.
pub struct ProviderAccountTarget {
    pub provider_id: String,
    pub account_id: String,
    pub method: String,
    pub region: String,
    pub revision: i64,
}

pub struct ProviderRefresh {
    pub operation_id: String,
    pub revision: i64,
    /// The shared safe quota and pay-as-you-go view, serialized as JSON.
    pub usage: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderOperationKind {
    CredentialReplacement,
    MetadataUpdate,
    ObservationRefresh,
    OAuthSignIn,
    OAuthRedirect,
    Unknown,
}

pub struct ProviderOperation {
    pub id: String,
    pub provider_id: String,
    pub account_id: Option<String>,
    pub kind: ProviderOperationKind,
    pub status: String,
}

pub struct ProviderOperations {
    pub operations: Vec<ProviderOperation>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderSignInFlow {
    DeviceCode,
    /// Open the provider's HTTPS page, then submit the redirected address.
    PasteRedirect,
}

/// A method that can complete sign-in from another device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSignInMethod {
    pub provider_id: String,
    pub provider_label: String,
    pub method: String,
    pub label: String,
    pub flows: Vec<ProviderSignInFlow>,
    pub official: bool,
}

#[derive(Clone)]
pub struct ProviderSignInIntent {
    pub provider_id: String,
    pub method: String,
    pub attempt_id: String,
    pub flow: ProviderSignInFlow,
    pub target: Option<ProviderSignInTarget>,
}

#[derive(Clone)]
pub struct ProviderSignInTarget {
    pub account_id: String,
    pub revision: i64,
}

/// No credential, callback address or provider error is returned.
pub struct ProviderSignInAttempt {
    pub attempt_id: String,
    pub provider_id: String,
    pub account_id: Option<String>,
    pub status: String,
    pub verification_url: Option<String>,
    pub user_code: Option<String>,
}

/// Allocate and retain this with the machine and target before dispatch.
pub fn new_provider_operation_id() -> String {
    accounts::new_operation_id()
}

/// The saved account's cached quota and pay-as-you-go view, serialized as JSON.
pub async fn provider_account_usage(
    machine_id: String,
    provider_id: String,
    account_id: String,
) -> Result<String, String> {
    runtime::run(accounts::usage(machine_id, provider_id, account_id)).await
}

pub async fn rename_provider_account(
    machine_id: String,
    target: ProviderAccountTarget,
    operation_id: String,
    label: String,
    enabled: bool,
) -> Result<ProviderAccountRow, String> {
    runtime::run(accounts::rename(
        machine_id,
        target,
        operation_id,
        label,
        enabled,
    ))
    .await
}

pub async fn replace_provider_key(
    machine_id: String,
    target: ProviderAccountTarget,
    operation_id: String,
    label: String,
    credential: String,
) -> Result<ProviderAccountRow, String> {
    runtime::run(accounts::replace_key(
        machine_id,
        target,
        operation_id,
        label,
        credential,
    ))
    .await
}

pub async fn refresh_provider_account(
    machine_id: String,
    target: ProviderAccountTarget,
    operation_id: String,
) -> Result<ProviderRefresh, String> {
    runtime::run(accounts::refresh(machine_id, target, operation_id)).await
}

pub async fn pending_provider_operations(machine_id: String) -> Result<ProviderOperations, String> {
    runtime::run(accounts::pending_operations(machine_id)).await
}

pub async fn provider_operation_status(
    machine_id: String,
    provider_id: String,
    account_id: Option<String>,
    kind: ProviderOperationKind,
    operation_id: String,
) -> Result<ProviderOperation, String> {
    runtime::run(accounts::operation_status(
        machine_id,
        provider_id,
        account_id,
        kind,
        operation_id,
    ))
    .await
}

pub fn provider_sign_in_methods() -> Vec<ProviderSignInMethod> {
    accounts::sign_in_methods()
}

pub async fn start_provider_sign_in(
    machine_id: String,
    intent: ProviderSignInIntent,
) -> Result<ProviderSignInAttempt, String> {
    runtime::run(accounts::start_sign_in(machine_id, intent)).await
}

pub async fn provider_sign_in_status(
    machine_id: String,
    intent: ProviderSignInIntent,
) -> Result<ProviderSignInAttempt, String> {
    runtime::run(accounts::sign_in_status(machine_id, intent)).await
}

pub async fn submit_provider_sign_in_redirect(
    machine_id: String,
    intent: ProviderSignInIntent,
    redirect_url: String,
) -> Result<(), String> {
    runtime::run(accounts::submit_sign_in_redirect(
        machine_id,
        intent,
        redirect_url,
    ))
    .await
}

/// Every provider account on the machine, with the state and actions the shared rules give them.
pub async fn provider_accounts_page(machine_id: String) -> Result<AccountsPage, String> {
    runtime::run(accounts::page(machine_id)).await
}

/// The providers the phone can add an API-key connection for.
pub fn api_key_providers() -> Vec<ProviderChoice> {
    accounts::api_key_providers()
}

/// Pauses or resumes an account. `revision` is the one the page last read.
pub async fn set_provider_account_enabled(
    machine_id: String,
    provider_id: String,
    account_id: String,
    label: String,
    enabled: bool,
    revision: i64,
) -> Result<(), String> {
    runtime::run(accounts::set_enabled(
        machine_id,
        provider_id,
        account_id,
        label,
        enabled,
        revision,
    ))
    .await
}

/// Adds an API-key connection. False means it was refused; an error leaves
/// the outcome unconfirmed.
pub async fn connect_api_key_account(
    machine_id: String,
    provider_id: String,
    method: String,
    label: String,
    credential: String,
    operation_id: String,
    retry: bool,
) -> Result<bool, String> {
    runtime::run(accounts::connect_api_key(
        machine_id,
        provider_id,
        method,
        label,
        credential,
        operation_id,
        retry,
    ))
    .await
}

/// Removes an account.
pub async fn delete_provider_account(
    machine_id: String,
    provider_id: String,
    account_id: String,
) -> Result<(), String> {
    runtime::run(accounts::delete(machine_id, provider_id, account_id)).await
}

/// An alias that can be selected for a schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolAliasRow {
    pub id: String,
    pub label: String,
}

/// One bounded page of pools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolListPage {
    pub pools: Vec<PoolRow>,
    pub next_after: Option<String>,
}

/// One pool on the Pools & models page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolRow {
    pub id: String,
    pub label: String,
    /// The routing strategy's name, as the web shows it.
    pub routing: String,
    pub paused: bool,
    pub retired: bool,
    pub members: u32,
    pub revision: i64,
    pub aliases: Vec<PoolAliasRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTailFile {
    pub path: String,
    pub every_turns: u16,
}

/// One agent profile on the Agents page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    /// Where the agent is available: in chat, or for delegation.
    pub role: String,
    pub description: String,
    /// The provider and the model the agent uses.
    pub model_line: String,
    pub model_selection: Option<PhoneModelSelection>,
    pub tail: Option<AgentTailFile>,
    pub tools: Option<Vec<String>>,
    pub icon: String,
}

/// When a tool asks first. Ask (shown as Default, or On for an MCP or extension tool)
/// follows the chat's access level, Always allow never asks, and Off hides the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneApproval {
    Off,
    Ask,
    AlwaysAllow,
}

/// One row of the Tools & permissions page: a built-in tool (named by the first tool of its
/// group, such as command_run for Run commands) or a saved MCP or extension tool rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRuleRow {
    pub tool: String,
    pub approval: PhoneApproval,
    pub built_in: bool,
    /// Whether it differs from the tool's default.
    pub saved: bool,
    /// None is every project; otherwise the project directory ids.
    pub projects: Option<Vec<String>>,
    pub paths: Option<Vec<String>>,
    pub programs: Option<Vec<String>>,
    pub hosts: Option<Vec<String>>,
}

/// The rules from one policy revision, and every built-in tool the machine has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPolicySnapshot {
    pub revision: i64,
    pub tools: Vec<String>,
    pub rows: Vec<ToolRuleRow>,
}

/// A list a tool can be limited to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneToolLimit {
    Paths,
    Programs,
    Hosts,
}

/// One change to a tool's rule, as the page makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneToolRuleChange {
    /// The row's switch. Off remembers Always allow, so on brings it back.
    Turn { on: bool },
    /// "When it asks".
    Approval { approval: PhoneApproval },
    /// "Applies to": None is every project, else one project directory id.
    Project { project: Option<String> },
    /// A "Limit to" list: None is Any, else one entry per line.
    Limit {
        limit: PhoneToolLimit,
        text: Option<String>,
    },
    /// Back to the tool's default.
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneRuleSave {
    Saved {
        snapshot: ToolPolicySnapshot,
    },
    /// The policy changed since the page read it.
    Changed,
    /// A limit list the machine would not take, and why.
    Invalid {
        message: String,
    },
}

/// Lists pools on the machine, starting after the given cursor.
pub async fn pools_list(machine_id: String, after: Option<String>) -> Result<PoolListPage, String> {
    runtime::run(pools::list(machine_id, after)).await
}

/// The agent profiles the machine has.
pub async fn agents_list(machine_id: String) -> Result<Vec<AgentRow>, String> {
    runtime::run(agents::list(machine_id)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEditor {
    pub revision: i64,
    pub id: String,
    pub name: String,
    pub main: bool,
    pub subagent: bool,
    pub description: String,
    pub provider: String,
    pub model: String,
    pub thinking: String,
    pub instructions: String,
    pub icon: String,
    pub tools: Option<Vec<String>>,
    pub model_selection: Option<PhoneModelSelection>,
    pub tail: Option<AgentTailFile>,
}

pub async fn load_agent_editor(machine_id: String, id: String) -> Result<AgentEditor, String> {
    runtime::run(agents::editor(machine_id, id)).await
}

/// What a save left: the agent's id (a new agent's is made here; empty after
/// a delete) and the machine's settings revision to save against next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSaved {
    pub id: String,
    pub revision: i64,
}

pub async fn save_agent_editor(
    machine_id: String,
    request: AgentEditor,
    delete: bool,
) -> Result<AgentSaved, String> {
    runtime::run(agents::save(machine_id, request, delete)).await
}

/// Copies the whole profile, including tool and model routing settings.
pub async fn duplicate_agent(machine_id: String, id: String, revision: i64) -> Result<(), String> {
    runtime::run(agents::duplicate(machine_id, id, revision)).await
}

/// Reads the machine's tool policy.
pub async fn tool_rules(machine_id: String) -> Result<ToolPolicySnapshot, String> {
    runtime::run(tool_policy::rules(machine_id)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRuleChoice {
    pub tool: String,
    pub label: String,
}

/// Tools offered by the machine's installed extensions and MCP servers.
pub async fn tool_rule_choices(machine_id: String) -> Result<Vec<ToolRuleChoice>, String> {
    runtime::run(tool_policy::choices(machine_id)).await
}

/// Changes one tool's rule, or every tool of a built-in group. Nothing is saved if the
/// policy changed since `revision`.
pub async fn save_tool_rule(
    machine_id: String,
    tool: String,
    revision: i64,
    change: PhoneToolRuleChange,
) -> Result<PhoneRuleSave, String> {
    let save = tool_policy::save(machine_id, tool, revision, change);
    runtime::run(save).await
}

/// Off: tool calls one by one. On: tools plus scripts that call them. Only: one script that calls
/// the tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneCodemode {
    Off,
    On,
    Only,
}

/// Who compacts a chat: Kanto, with a summary model and prompt, or the provider on its server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneCompaction {
    Kanto,
    Provider,
}

/// The system prompt, sent once at the start, or the reminder prompt, sent every few turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhonePromptPart {
    System,
    Reminder,
}

/// The model that writes the summary when a chat compacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneSummaryModel {
    ThisModel,
    Model {
        provider_id: String,
        model_id: String,
    },
}

/// One row of a model's prompt stack: the agent's own part, or a library prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPromptRow {
    pub id: String,
    pub part: PhonePromptPart,
    pub on: bool,
    /// None for the agent's own system or reminder prompt.
    pub prompt_id: Option<String>,
}

/// What a rule sets. Each field left unset follows the wider rule. A stack replaces the wider
/// rule's stack, even when it is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneModelRule {
    pub codemode: Option<PhoneCodemode>,
    pub prompts: Option<Vec<ModelPromptRow>>,
    pub context_limit: Option<u64>,
    pub compact_at: Option<u8>,
    pub compaction: Option<PhoneCompaction>,
    pub summary_model: Option<PhoneSummaryModel>,
    /// A library prompt's id.
    pub summary_prompt: Option<String>,
}

/// A model the machine's ready accounts offer, and its own rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRuleModel {
    pub id: String,
    pub label: String,
    /// The biggest window among the accounts that offer it.
    pub context_window: Option<u64>,
    /// How many reasoning efforts it takes.
    pub efforts: u32,
    /// The ready accounts that offer it.
    pub accounts: Vec<String>,
    pub rule: PhoneModelRule,
}

/// A provider with ready accounts: its rule and its models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRuleProvider {
    pub id: String,
    pub label: String,
    pub logo_svg: Option<String>,
    /// Its server can compact a chat.
    pub compacts_on_server: bool,
    pub rule: PhoneModelRule,
    pub models: Vec<ModelRuleModel>,
}

/// One prompt in the machine's library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryPromptRow {
    pub id: String,
    pub name: String,
    pub part: PhonePromptPart,
    pub body: String,
    /// The parts every agent and bot gets it in.
    pub everyone: Vec<PhonePromptPart>,
}

/// The Models page: the rule for every model, each provider's and each model's, and the library
/// prompts a rule can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRulesPage {
    pub revision: i64,
    pub all: PhoneModelRule,
    pub providers: Vec<ModelRuleProvider>,
    pub prompts: Vec<LibraryPromptRow>,
}

/// Which rule a save replaces: every model's, a provider's, or one model's (across providers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRuleScope {
    All,
    Provider { id: String },
    Model { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneModelRuleSave {
    Saved {
        revision: i64,
    },
    /// The rules changed since the page read them.
    Changed,
}

/// Reads the machine's model rules with its models and prompt library.
pub async fn model_rules(machine_id: String) -> Result<ModelRulesPage, String> {
    runtime::run(model_rules::page(machine_id)).await
}

/// Replaces one rule. Nothing is saved if the rules changed since `revision`.
pub async fn save_model_rule(
    machine_id: String,
    revision: i64,
    scope: ModelRuleScope,
    rule: PhoneModelRule,
) -> Result<PhoneModelRuleSave, String> {
    let save = model_rules::save(machine_id, revision, scope, rule);
    runtime::run(save).await
}

/// Whose prompt stack: an agent's or a bot's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneStackOwner {
    Agent { id: String },
    Bot { id: String },
}

/// What one block of a prompt stack sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneBlockContent {
    /// The agent's or bot's own instructions.
    Own,
    /// Words written in this stack; `from` names the stack they were copied from.
    Text {
        name: String,
        body: String,
        from: Option<String>,
    },
    /// A library prompt: edits in the library show up here.
    Linked { prompt_id: String },
    /// A library prompt's words, edited here.
    Copy {
        prompt_id: String,
        body: String,
        from: Option<String>,
    },
    /// A library prompt every agent and bot gets in `assigned_part`.
    Inherited {
        prompt_id: String,
        assigned_part: PhonePromptPart,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhonePromptBlock {
    pub id: String,
    pub part: PhonePromptPart,
    pub on: bool,
    pub content: PhoneBlockContent,
}

/// An agent's or bot's prompt stack: each part's blocks in the order they are sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhonePromptStack {
    pub revision: i64,
    /// The owner's own instructions, saved on its own page.
    pub owner_text: String,
    pub blocks: Vec<PhonePromptBlock>,
    /// Turns between reminders, from 1.
    pub remind_every: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhonePromptUseMode {
    Linked,
    Copy,
    Inherited,
}

/// One stack's block that uses a library prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhonePromptUse {
    pub owner: PhoneStackOwner,
    pub owner_name: String,
    pub prompt_id: String,
    pub part: PhonePromptPart,
    pub on: bool,
    pub mode: PhonePromptUseMode,
}

/// The machine's prompt library and where each prompt is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhonePromptLibrary {
    pub revision: i64,
    pub prompts: Vec<LibraryPromptRow>,
    pub uses: Vec<PhonePromptUse>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneLibrarySave {
    Saved {
        library: PhonePromptLibrary,
    },
    /// The machine's settings changed since the page read them.
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneStackSave {
    Saved {
        stack: PhonePromptStack,
    },
    /// The machine's settings changed since the page read them.
    Changed,
}

/// What the model gets from a stack, put together by the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhonePromptPreview {
    pub system: String,
    pub reminder: String,
    pub remind_every: u16,
}

/// Reads the machine's prompt library.
pub async fn prompt_library(machine_id: String) -> Result<PhonePromptLibrary, String> {
    runtime::run(prompts::library(machine_id)).await
}

/// Adds a library prompt, or changes the one with its id. Nothing is saved if the machine's
/// settings changed since `revision`.
pub async fn save_library_prompt(
    machine_id: String,
    revision: i64,
    prompt: LibraryPromptRow,
) -> Result<PhoneLibrarySave, String> {
    runtime::run(prompts::save_prompt(machine_id, revision, prompt)).await
}

/// Deletes a library prompt. Stacks keep their copies of it as written text.
pub async fn delete_library_prompt(
    machine_id: String,
    revision: i64,
    id: String,
) -> Result<PhoneLibrarySave, String> {
    runtime::run(prompts::delete_prompt(machine_id, revision, id)).await
}

pub async fn prompt_stack(
    machine_id: String,
    owner: PhoneStackOwner,
) -> Result<PhonePromptStack, String> {
    runtime::run(prompts::stack(machine_id, owner)).await
}

/// Replaces an agent's or bot's stack. Nothing is saved if the machine's settings changed since
/// `revision`.
pub async fn save_prompt_stack(
    machine_id: String,
    revision: i64,
    owner: PhoneStackOwner,
    blocks: Vec<PhonePromptBlock>,
    remind_every: u16,
) -> Result<PhoneStackSave, String> {
    let save = prompts::save_stack(machine_id, revision, owner, blocks, remind_every);
    runtime::run(save).await
}

/// The system prompt and reminder prompt an agent or bot sends.
pub async fn preview_prompt_stack(
    machine_id: String,
    owner: PhoneStackOwner,
) -> Result<PhonePromptPreview, String> {
    runtime::run(prompts::preview(machine_id, owner)).await
}

/// The usage over a range of days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageSummary {
    pub from: i64,
    pub until: i64,
    pub granularity: UsageGranularity,
    pub requests: i64,
    pub succeeded: i64,
    pub failed: i64,
    /// None until the providers report input tokens for the range.
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub total_tokens_partial: bool,
    pub costs: Vec<UsageCost>,
    pub buckets: Vec<UsageBucket>,
    pub providers: Vec<UsageProviderTotal>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageCost {
    pub currency: String,
    pub basis: UsageCostBasis,
    pub millionths: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageBucket {
    pub starts_at: i64,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub total_tokens_partial: bool,
    pub costs: Vec<UsageCost>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageProviderTotal {
    pub id: String,
    pub label: String,
    pub requests: i64,
    pub tokens: Option<i64>,
    pub costs: Vec<UsageCost>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageGranularity {
    Hour,
    Day,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageOrigin {
    Chat,
    Worker,
    Schedule,
    Tool,
    Compaction,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageOutcome {
    Pending,
    Succeeded,
    Rejected,
    Failed,
    Cancelled,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageCostBasis {
    ProviderBilled,
    EstimatedApi,
    SubscriptionApiEquivalent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageBreakdownKind {
    Provider,
    Account,
    Pool,
    Alias,
    Model,
    Project,
    Agent,
    Operation,
    Origin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageCursor {
    pub started_at: i64,
    pub logical_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneUsageQuery {
    pub from: i64,
    pub until: i64,
    pub granularity: UsageGranularity,
    pub utc_offset_minutes: i32,
    pub provider_id: Option<String>,
    pub account_id: Option<String>,
    pub pool_id: Option<String>,
    pub alias_id: Option<String>,
    pub model_id: Option<String>,
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
    pub operation: Option<String>,
    pub origin: Option<UsageOrigin>,
    pub outcome: Option<UsageOutcome>,
    pub search: String,
    pub cursor: Option<UsageCursor>,
    pub page_size: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageMeasurement {
    pub value: Option<u64>,
    pub reported: u64,
    pub attempts: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageCostTotal {
    pub currency: String,
    pub basis: UsageCostBasis,
    pub millionths: u64,
    pub reported: u64,
    pub attempts: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageStatistics {
    pub logical_requests: u64,
    pub physical_attempts: u64,
    pub succeeded: u64,
    pub rejected: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub unknown: u64,
    pub pending: u64,
    pub failovers: u64,
    pub input: UsageMeasurement,
    pub output: UsageMeasurement,
    pub cached_input: UsageMeasurement,
    pub cache_write: UsageMeasurement,
    pub reasoning: UsageMeasurement,
    pub total_tokens: UsageMeasurement,
    pub costs: Vec<UsageCostTotal>,
    pub duration_p50_ms: Option<u64>,
    pub duration_p95_ms: Option<u64>,
    pub duration_reported: u64,
    pub first_token_p50_ms: Option<u64>,
    pub first_token_p95_ms: Option<u64>,
    pub first_token_reported: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageReportBucket {
    pub starts_at: i64,
    pub statistics: UsageStatistics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageBreakdown {
    pub kind: UsageBreakdownKind,
    pub id: String,
    pub statistics: UsageStatistics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneUsageReport {
    pub query: PhoneUsageQuery,
    pub summary: UsageStatistics,
    pub buckets: Vec<UsageReportBucket>,
    pub breakdowns: Vec<UsageBreakdown>,
    pub observed_at: i64,
    pub collection_started_at: Option<i64>,
    pub truncated: bool,
    pub scanned_attempts: u32,
    pub source: String,
}

/// A report for the exact captured query.
pub async fn usage_report(
    machine_id: String,
    query: PhoneUsageQuery,
) -> Result<PhoneUsageReport, String> {
    runtime::run(quota::report(machine_id, query)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneUsageRequestPage {
    pub requests: Vec<PhoneUsageRequest>,
    pub next: Option<UsageCursor>,
    pub observed_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneUsageRequest {
    pub key: UsageCursor,
    pub attempts: Vec<PhoneUsageAttempt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneUsageAttempt {
    pub attempt_id: String,
    pub revision: u64,
    pub started_at: i64,
    pub observed_at: i64,
    pub run_id: Option<String>,
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
    pub operation: String,
    pub origin: UsageOrigin,
    pub route: UsageRoute,
    pub outcome: UsageOutcome,
    pub duration_ms: Option<u64>,
    pub first_token_ms: Option<u64>,
    pub generation_ms: Option<u64>,
    pub tokens: UsageTokens,
    pub costs: Vec<UsageAttemptCost>,
    pub failover_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRoute {
    pub provider_id: String,
    pub account_id: String,
    pub account_label: String,
    pub model_id: String,
    pub protocol: String,
    pub pool_id: Option<String>,
    pub alias_id: Option<String>,
    pub pool_revision: Option<u64>,
    pub requested_tier: Option<String>,
    pub observed_tier: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageSubset {
    Included,
    Additional,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageTokens {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cached_input: Option<u64>,
    pub cache_write: Option<u64>,
    pub reasoning: Option<u64>,
    pub total: Option<u64>,
    pub cached_input_semantics: UsageSubset,
    pub cache_write_semantics: UsageSubset,
    pub reasoning_semantics: UsageSubset,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageAttemptCost {
    pub millionths: u64,
    pub currency: String,
    pub basis: UsageCostBasis,
    pub source: String,
    pub price_version: Option<String>,
    pub priced_at: Option<i64>,
}

pub async fn usage_requests(
    machine_id: String,
    query: PhoneUsageQuery,
) -> Result<PhoneUsageRequestPage, String> {
    runtime::run(quota::requests(machine_id, query)).await
}

/// Reread only the page the selection came from, never a neighboring request.
pub async fn usage_request(
    machine_id: String,
    query: PhoneUsageQuery,
    selected: UsageCursor,
) -> Result<PhoneUsageRequest, String> {
    runtime::run(quota::request(machine_id, query, selected)).await
}

pub enum UsageExportFormat {
    Json,
    Csv,
}

pub struct PhoneUsageExport {
    pub name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

pub async fn export_usage_report(
    machine_id: String,
    query: PhoneUsageQuery,
    format: UsageExportFormat,
) -> Result<PhoneUsageExport, String> {
    runtime::run(quota::export_report(machine_id, query, format)).await
}

/// One account's line on the Quota & usage page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageAccountRow {
    pub account_id: String,
    pub provider_id: String,
    pub provider_label: String,
    pub label: String,
    pub plan: Option<String>,
    pub enabled: bool,
    pub limits: Vec<String>,
    /// None when the account can't save resets.
    pub resets: Option<PhoneSavedResets>,
}

/// What a saved reset restores: the 5-hour and weekly limits, or the 5-hour limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneResetKind {
    Full,
    Session,
}

/// A saved reset an account can still use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSavedReset {
    pub id: String,
    /// None when the provider doesn't say which limits it restores.
    pub kind: Option<PhoneResetKind>,
    /// Unix seconds.
    pub expires_at: Option<i64>,
}

/// An account's saved resets, the soonest to expire first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSavedResets {
    pub saved: Vec<PhoneSavedReset>,
    /// The account is out of its limits and no reset is settling, so using one helps now. The
    /// machine uses the one that expires soonest.
    pub usable: bool,
}

/// A saved reset the account used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneUsedReset {
    pub id: String,
    pub kind: Option<PhoneResetKind>,
    /// Unix seconds.
    pub used_at: i64,
}

/// What came of using a saved reset: used, not used, or still settling with the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneResetOutcome {
    Used,
    NotUsed,
    Checking,
}

/// One range the usage page offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRangeChoice {
    pub days: u32,
    pub label: String,
}

/// The Dashboard's accounts: the ones that report something left.
#[derive(Debug, Clone, PartialEq)]
pub struct DashboardAccounts {
    /// Some provider account is connected, though none may report a limit.
    pub connected: bool,
    pub accounts: Vec<DashboardAccount>,
}

/// One provider account on the Dashboard.
#[derive(Debug, Clone, PartialEq)]
pub struct DashboardAccount {
    pub provider_id: String,
    pub account_id: String,
    /// The provider's name.
    pub name: String,
    /// The account's own name, such as "Work".
    pub label: String,
    pub logo_svg: Option<String>,
    /// The account and its plan, such as "Work · Pro".
    pub sub: String,
    /// Limits that reset, the one that runs out first first.
    pub limits: Vec<DashboardLimit>,
    pub spend: Option<DashboardSpend>,
    /// None when the account can't save resets.
    pub resets: Option<PhoneSavedResets>,
}

/// One limit that resets: what is left of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardLimit {
    pub id: String,
    pub label: String,
    /// Whole percent left.
    pub left: u8,
    /// Unix seconds; none while the window hasn't started.
    pub reset_at: Option<i64>,
}

/// What a pay-as-you-go account has to spend.
#[derive(Debug, Clone, PartialEq)]
pub enum DashboardSpend {
    /// A spending cap: what is left of it. `period` reads "this month" and the like.
    Budget {
        left: f64,
        limit: f64,
        currency: String,
        period: Option<String>,
    },
    Balance {
        left: f64,
        currency: String,
    },
}

/// One day of the Dashboard's Used card. Money is in millionths of a US dollar at API prices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedDay {
    /// Local midnight, unix seconds.
    pub starts_at: i64,
    pub cost: i64,
    /// What the day had cost by the time of day it is now.
    pub by_now: i64,
    /// Provider-reported tokens; none when no request reported any.
    pub tokens: Option<i64>,
    /// Cost per provider: the same providers in the same order every day, the biggest first.
    pub parts: Vec<UsedPart>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedPart {
    pub provider_id: String,
    pub name: String,
    pub cost: i64,
}

/// How agents remember, on the Memory page. Bots always have both layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySettingsView {
    pub revision: i64,
    /// The agent keeps its own memory folder; memory.md is sent every session.
    pub file: bool,
    /// The memory agent reads every chat and learns.
    pub agent: bool,
    /// The memory agent's model. None uses [`Self::default_model`].
    pub agent_model: Option<PhoneModelSelection>,
    /// The cheap model the memory agent uses when none is picked.
    pub default_model: String,
    /// The embedding model memories are searched with. None searches their words.
    pub embedding: Option<String>,
}

/// An embedding model the memory agent can search with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingModelRow {
    pub id: String,
    pub label: String,
    /// Who runs it, such as "OpenAI · provider request".
    pub source: String,
    /// Runs on this machine; it downloads once picked.
    pub local: bool,
    /// Downloaded, or a provider's, so it can embed now.
    pub ready: bool,
}

/// Getting what it knows ready to search by meaning with one model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingSetupView {
    pub operation_id: String,
    pub model_id: String,
    /// accepted, running, completed, failed or unknown.
    pub state: String,
    /// How much of a local model has downloaded, once its size is known.
    pub download_percent: Option<u32>,
}

/// One thing the memory agent knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryFact {
    pub id: String,
    pub version: i64,
    pub text: String,
    /// you, `bot:<id>`, project or chat.
    pub scope: String,
    /// Lowercase path such as personal/health; empty at the top.
    pub folder: String,
    pub updated_at: String,
}

/// What the memory agent said, and the notes it cited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryAgentAnswerView {
    pub answer: String,
    pub matches: Vec<MemoryAgentMatchRow>,
}

/// A note the memory agent cited: Forget sends this exact version, so a newer
/// edit is never forgotten by accident.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryAgentMatchRow {
    pub id: String,
    pub version: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySearchView {
    pub facts: Vec<MemoryFact>,
    /// False when meaning search fell back to words.
    pub by_meaning: bool,
}

/// The ranges the usage page offers.
pub fn usage_ranges() -> Vec<UsageRangeChoice> {
    quota::ranges()
}

/// The machine's usage over the last `days` days.
pub async fn usage_summary(
    machine_id: String,
    days: u32,
    provider_id: Option<String>,
    search: String,
) -> Result<UsageSummary, String> {
    runtime::run(quota::summary(machine_id, days, provider_id, search)).await
}

/// Each account's plan and state.
pub async fn usage_accounts(machine_id: String) -> Result<Vec<UsageAccountRow>, String> {
    runtime::run(quota::accounts(machine_id)).await
}

/// The saved resets an account used, the latest first (up to 100).
pub async fn reset_history(
    machine_id: String,
    provider_id: String,
    account_id: String,
) -> Result<Vec<PhoneUsedReset>, String> {
    runtime::run(resets::history(machine_id, provider_id, account_id)).await
}

/// Uses the account's saved reset that expires soonest. Retrying with the same `operation_id`
/// reads the first attempt back and never uses a second reset.
pub async fn use_saved_reset(
    machine_id: String,
    provider_id: String,
    account_id: String,
    operation_id: String,
) -> Result<PhoneResetOutcome, String> {
    let used = resets::use_saved(machine_id, provider_id, account_id, operation_id);
    runtime::run(used).await
}

/// The accounts the Dashboard's Usage section shows.
pub async fn dashboard_accounts(machine_id: String) -> Result<DashboardAccounts, String> {
    runtime::run(crate::dashboard_usage::accounts(machine_id)).await
}

/// The days starting at `starts` (local midnights, oldest first) up to `now`, for the
/// Dashboard's Used card.
pub async fn used_days(
    machine_id: String,
    starts: Vec<i64>,
    now: i64,
    utc_offset_minutes: i32,
) -> Result<Vec<UsedDay>, String> {
    runtime::run(crate::dashboard_usage::used_days(
        machine_id,
        starts,
        now,
        utc_offset_minutes,
    ))
    .await
}

/// How agents remember and the memory agent's model.
pub async fn memory_settings(machine_id: String) -> Result<MemorySettingsView, String> {
    runtime::run(context_memory::settings(machine_id)).await
}

pub async fn save_memory_settings(
    machine_id: String,
    request: MemorySettingsView,
) -> Result<(), String> {
    runtime::run(context_memory::save_settings(machine_id, request)).await
}

/// How many things the memory agent knows.
pub async fn memory_knowledge_count(machine_id: String) -> Result<i64, String> {
    runtime::run(context_memory::knowledge_count(machine_id)).await
}

/// The embedding models offered: this machine's, then each provider account's.
pub async fn embedding_models(machine_id: String) -> Result<Vec<EmbeddingModelRow>, String> {
    runtime::run(context_memory::embedding_models(machine_id)).await
}

/// Downloads a local model if needed and embeds what it knows with the saved model.
pub async fn start_embedding(
    machine_id: String,
    revision: i64,
    model_id: String,
) -> Result<EmbeddingSetupView, String> {
    runtime::run(context_memory::start_embedding(
        machine_id, revision, model_id,
    ))
    .await
}

pub async fn embedding_setup(
    machine_id: String,
    operation_id: String,
) -> Result<EmbeddingSetupView, String> {
    runtime::run(context_memory::embedding_setup(machine_id, operation_id)).await
}

/// Embeds what it knows again with the saved model, as seen from `chat_id`.
/// The number of notes queued; zero when there was nothing to embed.
pub async fn reembed_memory(
    machine_id: String,
    revision: i64,
    chat_id: i64,
) -> Result<i64, String> {
    runtime::run(context_memory::reembed(machine_id, revision, chat_id)).await
}

/// The share of notes embedded while a rebuild runs; none once nothing waits.
pub async fn memory_embedded_share(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<u32>, String> {
    runtime::run(context_memory::embedded_share(machine_id, chat_id)).await
}

/// What it knows that matches, as seen from `chat_id`: by its words, or by
/// meaning when embeddings are ready.
pub async fn search_memory(
    machine_id: String,
    chat_id: i64,
    query: String,
    meaning: bool,
) -> Result<MemorySearchView, String> {
    runtime::run(context_memory::search(machine_id, chat_id, query, meaning)).await
}

/// Asks the memory agent a question about what it knows, as seen from
/// `chat_id` (0 for what it knows about you); its model answers in words and
/// cites the notes it used.
pub async fn ask_memory_agent(
    machine_id: String,
    chat_id: i64,
    question: String,
) -> Result<MemoryAgentAnswerView, String> {
    runtime::run(context_memory::ask(machine_id, chat_id, question)).await
}

/// Forgets one thing it knows.
pub async fn forget_memory(
    machine_id: String,
    chat_id: i64,
    id: String,
    version: i64,
) -> Result<(), String> {
    runtime::run(context_memory::forget(machine_id, chat_id, id, version)).await
}

/// Forgets everything it knows that `chat_id` can see; returns how many.
pub async fn forget_all_memories(machine_id: String, chat_id: i64) -> Result<i64, String> {
    runtime::run(context_memory::forget_all(machine_id, chat_id)).await
}

/// One model the machine serves under a public name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedModelRow {
    pub name: String,
    pub selection: PhoneModelSelection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServingSettings {
    pub revision: i64,
    pub enabled: bool,
    /// Other devices on the network may call it, each with an API key.
    pub lan: bool,
    pub port: u16,
    pub models: Vec<ServedModelRow>,
}

/// An API key; the secret itself is shown once, when it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServingKeyRow {
    pub id: String,
    pub label: String,
    pub preview: String,
    /// Unix seconds; none for Never.
    pub expires_at: Option<i64>,
    /// Empty means every served model.
    pub models: Vec<String>,
    pub created_at: i64,
    pub last_used: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServingView {
    pub settings: ServingSettings,
    pub keys: Vec<ServingKeyRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedServingKeyRow {
    pub key: ServingKeyRow,
    pub bearer: String,
}

pub async fn model_serving(machine_id: String) -> Result<ServingView, String> {
    runtime::run(model_serving::load(machine_id)).await
}

/// Saves the switches, port and served models; the reply carries the next revision.
pub async fn save_model_serving(
    machine_id: String,
    settings: ServingSettings,
) -> Result<ServingSettings, String> {
    runtime::run(model_serving::save(machine_id, settings)).await
}

/// Makes an API key. Empty models lets it call every served model.
pub async fn create_serving_key(
    machine_id: String,
    label: String,
    expires_at: Option<i64>,
    models: Vec<String>,
) -> Result<CreatedServingKeyRow, String> {
    runtime::run(model_serving::create_key(
        machine_id, label, expires_at, models,
    ))
    .await
}

pub async fn revoke_serving_key(machine_id: String, id: String) -> Result<(), String> {
    runtime::run(model_serving::revoke_key(machine_id, id)).await
}

/// An explicit model route offered for one kind of media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaModelChoice {
    pub kind: u32,
    pub label: String,
    pub value: String,
    pub available: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaImageOptions {
    pub size: String,
    pub quality: String,
    pub format: String,
    pub background: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaVideoPeople {
    ProviderDefault,
    AdultsOnly,
    AdultsAndChildren,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaVideoOptions {
    pub size: String,
    pub seconds: Option<u8>,
    pub people: MediaVideoPeople,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTranscriptionOptions {
    pub language: Option<String>,
    pub timestamps: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaSpeechOptions {
    pub voice: String,
    pub format: String,
    pub speed_percent: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaRealtimeOptions {
    pub voice: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPreferences {
    pub revision: i64,
    pub selections: Vec<String>,
    pub choices: Vec<MediaModelChoice>,
    /// Option groups omitted from a save keep their saved values.
    pub image: Option<MediaImageOptions>,
    pub video: Option<MediaVideoOptions>,
    pub transcription: Option<MediaTranscriptionOptions>,
    pub speech: Option<MediaSpeechOptions>,
    pub realtime: Option<MediaRealtimeOptions>,
    pub partial: bool,
    pub allow_provider_upload: bool,
    pub allow_microphone: bool,
    pub capture_limit_seconds: u16,
    pub autoplay_speech: bool,
}

/// Transcribes a microphone recording through the machine's saved media settings.
pub async fn upload_recording(
    machine_id: String,
    chat_id: i64,
    operation_id: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    runtime::run(crate::media::upload_recording(
        machine_id,
        chat_id,
        operation_id,
        bytes,
    ))
    .await
}

/// Transcribes an uploaded recording through the machine's saved media settings.
pub async fn transcribe_recording(
    machine_id: String,
    chat_id: i64,
    operation_id: String,
    attachment: String,
    resume: bool,
) -> Result<String, String> {
    runtime::run(crate::media::transcribe(
        machine_id,
        chat_id,
        operation_id,
        attachment,
        resume,
    ))
    .await
}

pub async fn load_media_preferences(
    machine_id: String,
    include_choices: bool,
) -> Result<MediaPreferences, String> {
    runtime::run(crate::media::load(machine_id, include_choices)).await
}

pub async fn save_media_preferences(
    machine_id: String,
    request: MediaPreferences,
) -> Result<i64, String> {
    runtime::run(crate::media::save(machine_id, request)).await
}

/// A device paired with the connected machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

/// A pairing ticket another phone can use to pair with the connected machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOfferView {
    pub ticket: String,
    /// When the ticket stops working, in seconds since the Unix epoch.
    pub expires_at: i64,
}

/// Makes a paired machine the one the app opens first.
pub fn set_default_machine(machine_id: String) -> Result<(), String> {
    machines::set_default(&machine_id)
}

/// Stops choosing a machine first.
pub fn clear_default_machine() -> Result<(), String> {
    machines::clear_default()
}

/// Removes a paired machine from this phone.
pub fn forget_machine(machine_id: String) -> Result<(), String> {
    machines::forget(&machine_id)
}

/// The devices paired with the machine.
pub async fn paired_devices(machine_id: String) -> Result<Vec<DeviceRow>, String> {
    runtime::run(devices::paired_devices(machine_id)).await
}

/// Revokes a paired device. Returns whether the machine removed it.
pub async fn revoke_device(machine_id: String, device_id: String) -> Result<bool, String> {
    runtime::run(devices::revoke(machine_id, device_id)).await
}

/// A pairing ticket for another phone.
pub async fn create_pairing_offer(machine_id: String) -> Result<PairingOfferView, String> {
    runtime::run(devices::pairing_offer(machine_id)).await
}

/// What the connected machine reports about this phone's sign-in and connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticsView {
    pub signed_in_as: Option<String>,
    pub runtime_id: String,
    pub endpoint_id: String,
    pub address: String,
    pub protocol_version: u16,
}

/// The sign-in and connection facts for a machine, read again on each check.
pub async fn diagnostics(machine_id: String) -> Result<DiagnosticsView, String> {
    runtime::run(diagnostics::observe(machine_id)).await
}

/// One scheduled run on the Schedules page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRow {
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub paused: bool,
    /// The saved project associated with the schedule's registered directory.
    pub project_id: Option<i64>,
    /// When the next run is due, in seconds since the Unix epoch.
    pub next_at: Option<i64>,
    /// Why this machine cannot run the schedule, when it cannot.
    pub support_reason: Option<String>,
    /// The bot the schedule runs as, when it runs as one.
    pub bot_id: Option<String>,
    /// The saved definition as the contract's JSON. The schedule's Settings
    /// tab edits it and saves it back against `revision`.
    pub definition: String,
    /// The latest occurrence is waiting for your OK before it runs.
    pub needs_approval: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneSkillListingScope {
    Personal,
    Project { directory_id: String },
    AllProjects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneSkillScope {
    Personal,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSkillTarget {
    pub name: String,
    pub scope: PhoneSkillScope,
    pub project_directory_id: Option<String>,
}

/// One installed copy, with its exact target and its place in project precedence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSkillCopy {
    pub target: PhoneSkillTarget,
    pub project_id: Option<i64>,
    pub path: String,
    pub precedence: u8,
    pub description: String,
    pub enabled: bool,
    pub updatable: bool,
    pub scope_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSkillPage {
    pub entries: Vec<PhoneSkillCopy>,
    pub next_cursor: Option<String>,
}

/// What kind of run a row on the timeline stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunHistoryKind {
    Chat,
    Subagent,
    Bot,
    Workflow,
}

/// What started a run. A run a person started in a chat or on a device is a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunHistoryOrigin {
    Session,
    Schedule { occurrence_id: String },
    Connector { connection_id: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunHistoryState {
    Queued,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

/// One run in a time window, across all chats. Times are seconds since the Unix epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunHistoryRow {
    pub run_id: String,
    pub chat_id: i64,
    pub parent_run_id: Option<String>,
    pub kind: RunHistoryKind,
    pub title: String,
    pub agent_id: Option<String>,
    pub model: Option<String>,
    pub project_id: Option<String>,
    pub bot_id: Option<String>,
    pub origin: RunHistoryOrigin,
    pub created_at: i64,
    /// Set once the run ended.
    pub settled_at: Option<i64>,
    pub state: RunHistoryState,
    pub worker_count: u32,
    /// The latest tool call of a run that is still going.
    pub step: Option<String>,
    /// First line of what a finished run answered.
    pub report: Option<String>,
}

/// Newest first. `next_before` continues the same window while older runs remain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunHistoryPage {
    pub runs: Vec<RunHistoryRow>,
    pub next_before: Option<i64>,
}

/// A project's name under one of the ids rows refer to it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectName {
    /// A registered directory's id, or a saved project's id as text.
    pub id: String,
    pub name: String,
}

/// Every registered project directory's name, under its directory id and under its
/// saved project's id, so attention rows and run history can name their project.
pub async fn project_names(machine_id: String) -> Result<Vec<ProjectName>, String> {
    runtime::run(crate::runs::project_names(machine_id)).await
}

/// Runs that overlap `[from, to)` across every chat, newest first. Pass the previous
/// page's `next_before` as `before` for the next page; `limit` is 1 to 200.
pub async fn runs_list(
    machine_id: String,
    from: i64,
    to: i64,
    before: Option<i64>,
    limit: u16,
) -> Result<RunHistoryPage, String> {
    runtime::run(crate::runs::list(machine_id, from, to, before, limit)).await
}

/// Everything on the machine that needs the person, in display order.
#[derive(Debug, Clone, PartialEq)]
pub struct AttentionFeed {
    pub rows: Vec<AttentionRow>,
    /// How many rows need the person; what a badge shows.
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttentionRow {
    /// Stable across polls and devices. Pass it to `attention_dismiss`.
    pub event_id: String,
    pub kind: AttentionKind,
    pub bot_id: Option<String>,
    pub project_id: Option<String>,
    pub chat_id: Option<i64>,
    /// Unix seconds it has waited since; zero when the machine keeps no start time.
    pub since: i64,
    pub seen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretCondition {
    Configured,
    Expired,
    Revoked,
    Unavailable,
}

/// One kind of thing that needs the person. Credentials appear by name only.
#[derive(Debug, Clone, PartialEq)]
pub enum AttentionKind {
    BotAsk {
        ask_id: String,
        run_id: String,
        bot_name: String,
        action: String,
        command: Option<String>,
        scope: String,
        command_truncated: bool,
    },
    Question {
        question_id: String,
        prompts: Vec<QuestionPrompt>,
        handoff: Option<String>,
    },
    FailedRun {
        run_id: String,
        title: String,
        message: String,
        settled_at: i64,
    },
    Changes {
        bot_id: String,
        project_id: String,
        revision: String,
        files: u32,
        added: u32,
        removed: u32,
        branch: Option<String>,
        scan_fault: Option<String>,
    },
    ConnectorDown {
        connection_id: String,
        /// The connection's service, such as "Telegram"; empty when it cannot be read.
        service: String,
        /// Plain label such as "Reconnect required".
        status: String,
        explanation: String,
    },
    ScheduleBlocked {
        schedule_id: String,
        revision: i64,
        title: String,
        reason: String,
    },
    ScheduleConfirm {
        schedule_id: String,
        revision: i64,
        occurrence_id: String,
        title: String,
    },
    SecretExpiring {
        name: String,
        expires_at: Option<i64>,
        state: SecretCondition,
    },
    AccountSignIn {
        account: AttentionAccount,
    },
    QuotaLow {
        account: AttentionAccount,
        window: String,
        used_percent: f64,
        resets_at: Option<i64>,
    },
    ResetExpiring {
        account: AttentionAccount,
        benefit_id: String,
        expires_at: i64,
    },
    BrowserTakeover {
        profile: String,
        session: u64,
        tab: u32,
        url: Option<String>,
        reason: String,
    },
}

/// The provider account an upkeep row is about, named for the row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionAccount {
    pub account_id: String,
    /// The provider's name, such as "OpenAI"; the account id when it is unknown.
    pub provider: String,
    /// The account's own label; empty when it is unknown.
    pub label: String,
    /// The provider's mark, as the adapter ships it.
    pub logo_svg: Option<String>,
}

/// What needs the person now. The machine computes it; the machine's event stream
/// says when it changed.
pub async fn attention_list(machine_id: String) -> Result<AttentionFeed, String> {
    runtime::run(attention::list(machine_id)).await
}

/// Marks an event seen on every device. Finished items leave the list.
pub async fn attention_dismiss(machine_id: String, event_id: String) -> Result<(), String> {
    runtime::run(attention::dismiss(machine_id, event_id)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRunRow {
    pub id: String,
    pub due_at: i64,
    pub outcome: String,
    pub delivery: String,
    pub manual: bool,
    pub reason: Option<String>,
    pub chat_id: Option<i64>,
    /// The report's first line, for the run's row.
    pub summary: Option<String>,
    /// The report the run posted, or what stopped it.
    pub report: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleHistoryPage {
    pub runs: Vec<ScheduleRunRow>,
    pub next_before: Option<i64>,
}

pub async fn schedule_history(
    machine_id: String,
    id: String,
    before: Option<i64>,
) -> Result<ScheduleHistoryPage, String> {
    runtime::run(crate::schedules::history(machine_id, id, before)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleListPage {
    pub schedules: Vec<ScheduleRow>,
    pub next_after: Option<String>,
}

/// One page of schedules, excluding removed rows.
pub async fn schedules_list(
    machine_id: String,
    after: Option<String>,
) -> Result<ScheduleListPage, String> {
    runtime::run(crate::schedules::list(machine_id, after)).await
}

/// Pauses or resumes a schedule. `revision` is the one the page last read.
pub async fn set_schedule_paused(
    machine_id: String,
    id: String,
    revision: i64,
    paused: bool,
) -> Result<(), String> {
    runtime::run(crate::schedules::set_paused(
        machine_id, id, revision, paused,
    ))
    .await
}

/// Runs (`run`) or skips an occurrence of a schedule set to ask each time.
pub async fn decide_schedule_occurrence(
    machine_id: String,
    id: String,
    revision: i64,
    occurrence_id: String,
    run: bool,
) -> Result<(), String> {
    runtime::run(crate::schedules::decide(
        machine_id,
        id,
        revision,
        occurrence_id,
        run,
    ))
    .await
}

/// Runs a schedule now. A retry of an unconfirmed start passes the same
/// `operation_id`; a new id would start a second run.
pub async fn run_schedule_now(
    machine_id: String,
    id: String,
    revision: i64,
    operation_id: String,
) -> Result<(), String> {
    let run = crate::schedules::run_now(machine_id, id, revision, operation_id);
    runtime::run(run).await
}

/// Removes a schedule. `revision` is the one the page last read.
pub async fn remove_schedule(machine_id: String, id: String, revision: i64) -> Result<(), String> {
    runtime::run(crate::schedules::remove(machine_id, id, revision)).await
}

/// One bounded page of skill copies for the selected location.
pub async fn skills_list(
    machine_id: String,
    scope: PhoneSkillListingScope,
    limit: u16,
    cursor: Option<String>,
) -> Result<PhoneSkillPage, String> {
    runtime::run(crate::skills::list(machine_id, scope, limit, cursor)).await
}

pub async fn update_skill(machine_id: String, target: PhoneSkillTarget) -> Result<(), String> {
    runtime::run(crate::skills::update(machine_id, target)).await
}

pub async fn remove_skill(machine_id: String, target: PhoneSkillTarget) -> Result<(), String> {
    runtime::run(crate::skills::remove(machine_id, target)).await
}

pub async fn transfer_skill(
    machine_id: String,
    source: PhoneSkillTarget,
    destination: PhoneSkillTarget,
    remove_original: bool,
) -> Result<(), String> {
    runtime::run(crate::skills::transfer(
        machine_id,
        source,
        destination,
        remove_original,
    ))
    .await
}

/// Previews a git URL or folder before installation.
pub async fn preview_skills(machine_id: String, source: String) -> Result<String, String> {
    runtime::run(crate::skills::preview(machine_id, source)).await
}

pub async fn install_skill(machine_id: String, request: String) -> Result<(), String> {
    runtime::run(crate::skills::install(machine_id, request)).await
}

/// Turns a skill on or off.
pub async fn set_skill_enabled(
    machine_id: String,
    name: String,
    enabled: bool,
) -> Result<(), String> {
    runtime::run(crate::skills::set_enabled(machine_id, name, enabled)).await
}

pub async fn pool_form(machine_id: String) -> Result<String, String> {
    runtime::run(crate::pools::form(machine_id)).await
}

pub async fn save_pool(machine_id: String, request: String) -> Result<(), String> {
    runtime::run(crate::pools::save(machine_id, request)).await
}

pub async fn machine_defaults(machine_id: String) -> Result<String, String> {
    runtime::run(crate::pools::defaults(machine_id)).await
}

pub async fn save_machine_defaults(machine_id: String, request: String) -> Result<(), String> {
    runtime::run(crate::pools::save_defaults(machine_id, request)).await
}

pub async fn new_schedule_id(machine_id: String) -> Result<String, String> {
    runtime::run(crate::schedules::new_id(machine_id)).await
}

/// Saves a schedule and answers it as the machine saved it: the revision the
/// next save expects, its next run and its definition.
pub async fn save_schedule(machine_id: String, request: String) -> Result<ScheduleRow, String> {
    runtime::run(crate::schedules::save(machine_id, request)).await
}

pub async fn resolve_schedule_time(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::schedules::resolve_time(machine_id, request)).await
}

/// The time zones a schedule can use, by IANA name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleZones {
    /// This phone's own zone, when it is listed (or UTC).
    pub local: Option<String>,
    pub zones: Vec<String>,
}

/// The time zones the schedule time sheet lists.
#[flutter_rust_bridge::frb(sync)]
pub fn schedule_time_zones() -> ScheduleZones {
    crate::schedules::time_zones()
}

/// A saved workflow an After an event schedule can run, pinned by version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleWorkflowRow {
    pub id: String,
    pub revision: i64,
    pub title: String,
    pub description: String,
}

/// The machine's saved workflows, for an After an event schedule.
pub async fn schedule_workflows(machine_id: String) -> Result<Vec<ScheduleWorkflowRow>, String> {
    runtime::run(crate::schedules::workflows(machine_id)).await
}

pub async fn provider_tools(machine_id: String) -> Result<String, String> {
    runtime::run(crate::tool_policy::provider_tools(machine_id)).await
}

pub async fn update_provider_tool(machine_id: String, request: String) -> Result<(), String> {
    runtime::run(crate::tool_policy::update_provider_tool(
        machine_id, request,
    ))
    .await
}

pub async fn save_connector(
    machine_id: String,
    request: String,
) -> Result<PhoneConnectorDetail, String> {
    runtime::run(crate::connectors::save(machine_id, request)).await
}

pub async fn install_extension(machine_id: String, request: String) -> Result<(), String> {
    runtime::run(crate::extensions::install(machine_id, request)).await
}

pub async fn save_mcp_server(
    machine_id: String,
    request: String,
) -> Result<PhoneMcpServer, String> {
    runtime::run(crate::mcp::save(machine_id, request)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneExtensionRef {
    pub id: String,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneExtensionView {
    pub reference: PhoneExtensionRef,
    pub name: String,
    pub version: String,
    pub kind: String,
    pub enabled: bool,
    pub available_tools: Vec<String>,
    pub granted_tools: Vec<String>,
    pub instructions_granted: bool,
    pub digest: String,
    pub versions: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneExtensionPage {
    pub items: Vec<PhoneExtensionView>,
    pub next_after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneExtensionVersionPage {
    pub reference: PhoneExtensionRef,
    pub revisions: Vec<i64>,
    pub next_before: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneMcpRef {
    pub id: String,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneMcpTool {
    pub name: String,
    pub description: String,
    pub input_schema: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneMcpServer {
    pub reference: PhoneMcpRef,
    pub name: String,
    /// The stored definition as JSON. Credentials are only named references.
    pub definition: String,
    pub enabled: bool,
    pub tools: Vec<PhoneMcpTool>,
    pub granted_tools: Vec<String>,
    pub discovery: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneMcpPage {
    pub items: Vec<PhoneMcpServer>,
    pub next_after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneMcpDiscoveryState {
    Pending,
    Confirmed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneMcpDiscovery {
    pub reference: PhoneMcpRef,
    pub operation_id: String,
    pub state: PhoneMcpDiscoveryState,
}

/// One bounded page of installed extensions.
pub async fn extensions_list(
    machine_id: String,
    after: Option<String>,
) -> Result<PhoneExtensionPage, String> {
    runtime::run(crate::extensions::list(machine_id, after)).await
}

pub async fn configure_extension(
    machine_id: String,
    reference: PhoneExtensionRef,
    enabled: bool,
    granted_tools: Vec<String>,
    instructions_granted: bool,
) -> Result<PhoneExtensionView, String> {
    runtime::run(crate::extensions::configure(
        machine_id,
        reference,
        enabled,
        granted_tools,
        instructions_granted,
    ))
    .await
}

pub async fn extension_versions(
    machine_id: String,
    reference: PhoneExtensionRef,
    before: Option<i64>,
) -> Result<PhoneExtensionVersionPage, String> {
    runtime::run(crate::extensions::versions(machine_id, reference, before)).await
}

pub async fn rollback_extension(
    machine_id: String,
    reference: PhoneExtensionRef,
    version_revision: i64,
) -> Result<PhoneExtensionView, String> {
    runtime::run(crate::extensions::rollback(
        machine_id,
        reference,
        version_revision,
    ))
    .await
}

pub async fn uninstall_extension(
    machine_id: String,
    reference: PhoneExtensionRef,
) -> Result<(), String> {
    runtime::run(crate::extensions::uninstall(machine_id, reference)).await
}

/// One bounded page of the machine's saved MCP definitions.
pub async fn mcp_list(machine_id: String, after: Option<String>) -> Result<PhoneMcpPage, String> {
    runtime::run(crate::mcp::list(machine_id, after)).await
}

/// Imports a standard MCP config (`mcpServers`). Each `env` value becomes a named secret on the
/// machine; the servers start off and keep only the secret's name.
pub async fn import_mcp_servers(
    machine_id: String,
    json: String,
) -> Result<Vec<PhoneMcpServer>, String> {
    runtime::run(crate::mcp::import(machine_id, json)).await
}

pub async fn configure_mcp_server(
    machine_id: String,
    reference: PhoneMcpRef,
    enabled: bool,
    granted_tools: Vec<String>,
) -> Result<PhoneMcpServer, String> {
    runtime::run(crate::mcp::configure(
        machine_id,
        reference,
        enabled,
        granted_tools,
    ))
    .await
}

pub async fn discover_mcp_tools(
    machine_id: String,
    reference: PhoneMcpRef,
    operation_id: String,
) -> Result<PhoneMcpServer, String> {
    runtime::run(crate::mcp::discover(machine_id, reference, operation_id)).await
}

pub async fn inspect_mcp_discovery(
    machine_id: String,
    reference: PhoneMcpRef,
    operation_id: String,
) -> Result<PhoneMcpDiscovery, String> {
    runtime::run(crate::mcp::inspect(machine_id, reference, operation_id)).await
}

pub async fn remove_mcp_server(machine_id: String, reference: PhoneMcpRef) -> Result<(), String> {
    runtime::run(crate::mcp::remove(machine_id, reference)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneConnectorDetail {
    pub id: String,
    pub revision: i64,
    /// The saved draft, in the same form accepted by save_connector. No credentials.
    pub draft: String,
    pub bot_id: String,
    pub active_connection_id: Option<String>,
    pub binding_revision: i64,
    pub credential_configured: bool,
    pub platform_identity: Option<String>,
    pub last_activity_at: Option<i64>,
    pub status: String,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneConnectorDestination {
    pub source_id: String,
    pub conversation_id: String,
    pub thread_id: Option<String>,
    pub direct: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneConnectorTest {
    pub operation_id: String,
    pub connection_id: String,
    pub expected_revision: i64,
    pub expected_binding_revision: i64,
    pub destination: PhoneConnectorDestination,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneDeliveryState {
    Pending,
    Claimed,
    Sent,
    Rejected,
    Unknown,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneConnectorDelivery {
    pub id: String,
    pub state: PhoneDeliveryState,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneConnectorActivity {
    pub sequence: i64,
    pub connection_id: String,
    pub kind: String,
    pub at: i64,
    pub explanation: String,
    pub work_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneConnectorActivityPage {
    pub items: Vec<PhoneConnectorActivity>,
    pub next: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSenderGrant {
    pub id: String,
    pub revision: i64,
    pub enabled: bool,
    /// Saved restrictions only, in the same form accepted by the grant save.
    pub restrictions: String,
    pub requires_reconfirmation: bool,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSenderGrantPage {
    pub items: Vec<PhoneSenderGrant>,
    pub next_after: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSenderGrantReceipt {
    pub id: String,
    pub revision: i64,
}

pub async fn connector_detail(
    machine_id: String,
    connection_id: String,
) -> Result<PhoneConnectorDetail, String> {
    runtime::run(crate::connectors::detail(machine_id, connection_id)).await
}

pub async fn test_connector_message(
    machine_id: String,
    request: PhoneConnectorTest,
) -> Result<PhoneConnectorDelivery, String> {
    runtime::run(crate::connectors::test_message(machine_id, request)).await
}

pub async fn connector_activity(
    machine_id: String,
    connection_id: String,
    after: i64,
    limit: u16,
) -> Result<PhoneConnectorActivityPage, String> {
    runtime::run(crate::connectors::activity(
        machine_id,
        connection_id,
        after,
        limit,
    ))
    .await
}

pub async fn connector_sender_grants(
    machine_id: String,
    connection_id: String,
    after: Option<String>,
    limit: u16,
) -> Result<PhoneSenderGrantPage, String> {
    runtime::run(crate::connectors::grants(
        machine_id,
        connection_id,
        after,
        limit,
    ))
    .await
}

pub async fn save_connector_sender_grant(
    machine_id: String,
    request: String,
) -> Result<PhoneSenderGrantReceipt, String> {
    runtime::run(crate::connectors::save_grant(machine_id, request)).await
}

pub async fn revoke_connector_sender_grant(
    machine_id: String,
    grant_id: String,
    expected_revision: i64,
    confirmed: bool,
) -> Result<(), String> {
    runtime::run(crate::connectors::revoke_grant(
        machine_id,
        grant_id,
        expected_revision,
        confirmed,
    ))
    .await
}

/// One bot connector on the Connectors page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorRow {
    pub id: String,
    pub label: String,
    /// The bot platform, such as Discord.
    pub service: String,
    pub status: String,
    /// The backend's plain explanation of the connector's state.
    pub explanation: String,
}

/// The bot connectors configured on the machine.
pub async fn connectors_list(machine_id: String) -> Result<Vec<ConnectorRow>, String> {
    runtime::run(crate::connectors::list(machine_id)).await
}

/// Checks credentials at the revision shown in the connector detail.
pub async fn check_connector_credentials(
    machine_id: String,
    request: String,
) -> Result<String, String> {
    runtime::run(crate::connectors::check(machine_id, request)).await
}

/// Activates a saved connector, replacing a binding only with an explicit switch request.
pub async fn activate_connector(machine_id: String, request: String) -> Result<(), String> {
    runtime::run(crate::connectors::activate(machine_id, request)).await
}

/// A code someone sends the bot to pair their chat. Never kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorPairCodeView {
    pub code: String,
    /// Unix seconds.
    pub expires_at: i64,
}

/// A chat that sent the pair code: who sent it and from where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneConnectorPairCandidate {
    pub sender_id: String,
    pub destination: PhoneConnectorDestination,
}

/// Issues a pair code for a saved, active connector at this revision.
pub async fn connector_pair_code(
    machine_id: String,
    connection_id: String,
    revision: i64,
) -> Result<ConnectorPairCodeView, String> {
    runtime::run(crate::connectors::pair_code(
        machine_id,
        connection_id,
        revision,
    ))
    .await
}

/// The chats that sent the current pair code. Pairing grants nothing until saved.
pub async fn connector_pair_candidates(
    machine_id: String,
    connection_id: String,
    revision: i64,
) -> Result<Vec<PhoneConnectorPairCandidate>, String> {
    runtime::run(crate::connectors::pair_candidates(
        machine_id,
        connection_id,
        revision,
    ))
    .await
}

/// Removes a connector, at the revision shown.
pub async fn remove_connector(
    machine_id: String,
    connection_id: String,
    revision: i64,
) -> Result<(), String> {
    runtime::run(crate::connectors::remove(
        machine_id,
        connection_id,
        revision,
    ))
    .await
}

/// Asks a connector that gave up to connect again, at its current revision.
pub async fn connector_reconnect(machine_id: String, connection_id: String) -> Result<(), String> {
    runtime::run(crate::connectors::reconnect(machine_id, connection_id)).await
}

/// Loads the revisioned editor configuration without launching an editor or shell.
pub async fn editor_settings(machine_id: String) -> Result<String, String> {
    runtime::run(crate::editor_settings::load(machine_id)).await
}

/// Saves editor preferences against the configuration revision the page read.
pub async fn save_editor_settings(
    machine_id: String,
    configuration: String,
) -> Result<String, String> {
    runtime::run(crate::editor_settings::save(machine_id, configuration)).await
}

/// One stored secret on the Secrets page. Its value is never part of the row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRow {
    pub name: String,
    pub state: String,
    pub id: String,
    pub revision: i64,
    /// Safe metadata only; never the saved value.
    pub definition: String,
}

/// Saves write-only secret input and safe metadata under an exact revision.
/// Returns the saved row so the next edit uses its new revision.
pub async fn save_secret(machine_id: String, request: String) -> Result<SecretRow, String> {
    runtime::run(crate::secrets::save(machine_id, request)).await
}

/// A bounded audit page for the selected secret, in the service's JSON format.
pub async fn secret_audit(
    machine_id: String,
    id: String,
    before: Option<i64>,
) -> Result<String, String> {
    runtime::run(crate::secrets::audit(machine_id, id, before)).await
}

/// One page of candidates from the machine's proxy and MCP definitions.
pub async fn secret_consumer_candidates(
    machine_id: String,
    project_directory_id: Option<String>,
    after: Option<String>,
) -> Result<String, String> {
    runtime::run(crate::secrets::candidates(
        machine_id,
        project_directory_id,
        after,
    ))
    .await
}

pub async fn revoke_secret(machine_id: String, id: String, revision: i64) -> Result<(), String> {
    runtime::run(crate::secrets::revoke(machine_id, id, revision)).await
}

pub async fn delete_secret(machine_id: String, id: String, revision: i64) -> Result<(), String> {
    runtime::run(crate::secrets::delete(machine_id, id, revision)).await
}

/// Reads the selected machine's revisioned proxy configuration.
pub async fn network_settings(machine_id: String) -> Result<String, String> {
    runtime::run(crate::network_settings::load(machine_id)).await
}

/// Configured services that can be selected for a proxy override.
pub async fn network_targets(machine_id: String) -> Result<String, String> {
    runtime::run(crate::network_settings::targets(machine_id)).await
}

/// Saves proxy configuration against the revision the phone read.
pub async fn save_network_settings(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::network_settings::save(machine_id, request)).await
}

/// Owned bots available for portable chat export and import.
pub async fn backup_bots(machine_id: String) -> Result<String, String> {
    runtime::run(crate::backup_settings::bots(machine_id)).await
}

/// Portable agent profiles or visible bot chats, without credentials.
pub async fn export_backup(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::backup_settings::export(machine_id, request)).await
}

/// Validate an import without changing existing data.
pub async fn preview_backup_import(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::backup_settings::preview(machine_id, request)).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupImportOutcome {
    Applied,
    Refused,
}

/// Apply the exact reviewed import preview and revision.
pub async fn apply_backup_import(
    machine_id: String,
    request: String,
) -> Result<BackupImportOutcome, String> {
    runtime::run(crate::backup_settings::apply(machine_id, request)).await
}

/// Installed server build and update support.
pub async fn update_settings(machine_id: String) -> Result<String, String> {
    runtime::run(crate::update_settings::load(machine_id)).await
}

/// Notices shipped with the installed server build.
pub async fn server_licences(machine_id: String) -> Result<String, String> {
    runtime::run(crate::update_settings::licences(machine_id)).await
}

/// Checks without installing an update.
pub async fn check_server_update(machine_id: String, revision: u64) -> Result<String, String> {
    runtime::run(crate::update_settings::check(machine_id, revision)).await
}

/// Reviews restart effects before installation.
pub async fn preview_server_update(
    machine_id: String,
    revision: u64,
    candidate_id: String,
) -> Result<String, String> {
    runtime::run(crate::update_settings::preview(
        machine_id,
        revision,
        candidate_id,
    ))
    .await
}

/// Applies only the reviewed installation-owner preview.
pub async fn apply_server_update(machine_id: String, request: String) -> Result<String, String> {
    runtime::run(crate::update_settings::apply(machine_id, request)).await
}

/// Checks an uncertain operation without repeating installation.
pub async fn server_update_status(
    machine_id: String,
    operation_id: String,
) -> Result<String, String> {
    runtime::run(crate::update_settings::status(machine_id, operation_id)).await
}

/// Actual disk measurements and infrastructure paths on the selected machine.
pub async fn storage_settings(machine_id: String) -> Result<String, String> {
    runtime::run(crate::storage_settings::load(machine_id)).await
}

/// The stored secrets on the machine: names and states only.
pub async fn secrets_list(machine_id: String) -> Result<Vec<SecretRow>, String> {
    runtime::run(crate::secrets::list(machine_id)).await
}

/// Gives one of your secrets to a saved project (or takes it back). The value
/// never moves; the secret stays yours.
pub async fn set_project_secret_grant(
    machine_id: String,
    secret_id: String,
    revision: i64,
    project_id: i64,
    directory_id: String,
    granted: bool,
) -> Result<(), String> {
    runtime::run(crate::secrets::set_project_grant(
        machine_id,
        secret_id,
        revision,
        project_id,
        directory_id,
        granted,
    ))
    .await
}

/// The project's own secrets, then yours given to it.
pub async fn project_secrets(
    machine_id: String,
    project_directory_id: String,
) -> Result<Vec<SecretRow>, String> {
    runtime::run(crate::secrets::list_project(
        machine_id,
        Some(project_directory_id),
    ))
    .await
}

/// A bot's own secrets. They are private to it and never in the other lists.
pub async fn bot_secrets(machine_id: String, bot_id: String) -> Result<Vec<SecretRow>, String> {
    runtime::run(crate::secrets::list_bot(machine_id, bot_id)).await
}

pub async fn diagnostics_bundle(machine_id: String) -> Result<String, String> {
    runtime::run(crate::diagnostics::bundle(machine_id)).await
}

pub async fn check_network_settings(machine_id: String, revision: i64) -> Result<String, String> {
    runtime::run(crate::network_settings::check(machine_id, revision)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFileRow {
    pub directory_id: String,
    pub file: AttachmentInfo,
    pub kind: String,
    pub size_label: String,
    pub image_preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFilePage {
    pub directory_id: String,
    pub rows: Vec<SavedFileRow>,
    pub next_after: Option<String>,
}

pub async fn saved_files(
    machine_id: String,
    directory_id: String,
    after: Option<String>,
) -> Result<SavedFilePage, String> {
    runtime::run(crate::saved_files::list(machine_id, directory_id, after)).await
}

pub async fn attach_saved_file(
    machine_id: String,
    chat_id: i64,
    expected_revision: i64,
    directory_id: String,
    id: String,
    copy_to_chat: bool,
) -> Result<AttachmentInfo, String> {
    runtime::run(crate::saved_files::attach(
        machine_id,
        chat_id,
        expected_revision,
        directory_id,
        id,
        copy_to_chat,
    ))
    .await
}

pub async fn retire_saved_file(
    machine_id: String,
    directory_id: String,
    id: String,
) -> Result<String, String> {
    runtime::run(crate::saved_files::retire(machine_id, directory_id, id)).await
}

pub async fn saved_file_preview(
    machine_id: String,
    directory_id: String,
    id: String,
    expanded: bool,
) -> Result<Option<Vec<u8>>, String> {
    runtime::run(crate::saved_files::preview(
        machine_id,
        directory_id,
        id,
        expanded,
    ))
    .await
}

pub async fn saved_file_chunk(
    machine_id: String,
    directory_id: String,
    id: String,
    offset: u64,
) -> Result<AttachmentChunk, String> {
    runtime::run(crate::saved_files::chunk(
        machine_id,
        directory_id,
        id,
        offset,
    ))
    .await
}

// Phone tools. Revisions and session sequences come from the owning runtime.
#[derive(Debug, Clone)]
pub struct PhoneFileEntry {
    pub name: String,
    pub directory: bool,
}
#[derive(Debug, Clone)]
pub struct PhoneDirectory {
    pub entries: Vec<PhoneFileEntry>,
    pub truncated: bool,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone)]
pub struct PhoneFile {
    pub directory_id: String,
    pub path: String,
    pub revision: String,
    pub content: String,
}
#[derive(Debug, Clone)]
pub struct PhoneTerminalScope {
    pub runtime_id: String,
    pub directory_id: String,
    pub chat_id: i64,
}

/// What the phone can safely infer about a failed terminal request.
#[derive(Debug, Clone, Copy)]
pub enum PhoneTerminalError {
    Missing,
    Busy,
    Refused,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct PhoneTerminalView {
    pub session_id: String,
    pub next_sequence: u64,
    pub rows: Vec<Vec<PhoneTerminalCell>>,
    pub cursor_visible: bool,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub running: bool,
    pub detail: Option<String>,
    pub scope: PhoneTerminalScope,
    pub revision: u64,
    pub cleanup_confirmed: bool,
    pub failed: bool,
    pub application_cursor: bool,
    pub application_keypad: bool,
}

#[derive(Debug, Clone)]
pub struct PhoneTerminalCell {
    pub text: String,
    pub wide: bool,
    pub continuation: bool,
    pub foreground: Option<u32>,
    pub background: Option<u32>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneSubagentBar {
    pub label: String,
    pub agents: Vec<PhoneBarAgent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneBarAgent {
    pub chat_id: i64,
    pub name: String,
    pub task: String,
    pub live: bool,
}

#[derive(Debug, Clone)]
pub struct PhoneWorkers {
    pub root_chat_id: Option<i64>,
    pub workers: Vec<PhoneWorker>,
    pub more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneWorkerStatus {
    Queued,
    Running,
    Stopping,
    Done,
    Failed,
    Stopped,
    Interrupted,
}

#[derive(Debug, Clone)]
pub struct PhoneWorker {
    pub run_id: String,
    pub chat_id: i64,
    pub name: String,
    pub assignment: String,
    pub model: Option<String>,
    pub status: PhoneWorkerStatus,
    pub active: bool,
    pub error: Option<String>,
    /// Unix seconds, when recorded by the machine.
    pub created_at: Option<i64>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
}
#[derive(Debug, Clone)]
pub struct PhoneCheckout {
    pub branch: String,
    pub path: String,
    pub branches: Option<Vec<PhoneBranch>>,
    pub worktrees: Vec<PhoneWorktree>,
    /// Nothing is pinned: the chat works in the main checkout on its current branch.
    pub agent_picks: bool,
    pub directory_id: String,
}
#[derive(Debug, Clone)]
pub struct PhoneWorktree {
    pub path: String,
    /// None when the worktree has no attached branch.
    pub branch: Option<String>,
    pub main: bool,
    /// Files changed in it; None when the count couldn't be read.
    pub changed_files: Option<u32>,
}
#[derive(Debug, Clone)]
pub struct PhoneBranch {
    pub name: String,
    pub object_id: String,
    pub runtime_id: String,
    pub directory_id: String,
}
pub async fn phone_checkout(machine_id: String, chat_id: i64) -> Result<PhoneCheckout, String> {
    runtime::run(crate::workspace::checkout(machine_id, chat_id)).await
}
#[derive(Debug, Clone)]
pub struct PhoneCheckoutIssue {
    pub message: String,
    pub uncertain: bool,
    pub confirmed: bool,
}

/// Call after confirming the selected branch/worktree and saving editor changes. Neither a
/// branch nor a worktree is Agent picks. `stash` keeps uncommitted changes in a stash when
/// switching branch.
pub async fn phone_select_checkout(
    machine_id: String,
    chat_id: i64,
    directory_id: String,
    branch: Option<PhoneBranch>,
    worktree: Option<String>,
    stash: bool,
) -> Result<Option<PhoneCheckoutIssue>, String> {
    runtime::run(crate::workspace::select_checkout(
        machine_id,
        chat_id,
        directory_id,
        branch,
        worktree,
        stash,
    ))
    .await
}
pub async fn phone_files(
    machine_id: String,
    chat_id: i64,
    path: String,
    cursor: Option<String>,
) -> Result<PhoneDirectory, String> {
    runtime::run(crate::workspace::files(machine_id, chat_id, path, cursor)).await
}
pub async fn phone_open_file(
    machine_id: String,
    chat_id: i64,
    path: String,
) -> Result<PhoneFile, String> {
    runtime::run(crate::workspace::open_file(machine_id, chat_id, path)).await
}
/// Returns None on a revision conflict, not a transport failure.
pub async fn phone_save_file(
    machine_id: String,
    chat_id: i64,
    file: PhoneFile,
) -> Result<Option<PhoneFile>, String> {
    runtime::run(crate::workspace::save_file(machine_id, chat_id, file)).await
}
/// Resolves the scope to keep fixed across retries of a terminal start.
pub async fn phone_terminal_scope(
    machine_id: String,
    chat_id: i64,
) -> Result<PhoneTerminalScope, String> {
    runtime::run(crate::workspace::resolve_terminal_scope(
        machine_id, chat_id,
    ))
    .await
}

/// Call only after the person acknowledges full host OS access.
pub async fn phone_start_terminal(
    machine_id: String,
    scope: PhoneTerminalScope,
    operation_id: String,
    cols: u16,
    rows: u16,
    full_host_access: bool,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    runtime::run(async move {
        Ok(crate::workspace::start_terminal(
            machine_id,
            scope,
            operation_id,
            cols,
            rows,
            full_host_access,
        )
        .await)
    })
    .await
    .map_err(|_| PhoneTerminalError::Unknown)?
}

pub async fn phone_read_terminal(
    machine_id: String,
    scope: PhoneTerminalScope,
    session_id: String,
    after_revision: Option<u64>,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    runtime::run(async move {
        Ok(crate::workspace::read_terminal(machine_id, scope, session_id, after_revision).await)
    })
    .await
    .map_err(|_| PhoneTerminalError::Unknown)?
}

pub async fn phone_terminal_input(
    machine_id: String,
    scope: PhoneTerminalScope,
    session_id: String,
    sequence: u64,
    text: String,
    close: bool,
    paste: bool,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    runtime::run(async move {
        Ok(crate::workspace::terminal_input(
            machine_id, scope, session_id, sequence, text, close, paste,
        )
        .await)
    })
    .await
    .map_err(|_| PhoneTerminalError::Unknown)?
}

pub async fn phone_resize_terminal(
    machine_id: String,
    scope: PhoneTerminalScope,
    session_id: String,
    sequence: u64,
    cols: u16,
    rows: u16,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    runtime::run(async move {
        Ok(
            crate::workspace::resize_terminal(machine_id, scope, session_id, sequence, cols, rows)
                .await,
        )
    })
    .await
    .map_err(|_| PhoneTerminalError::Unknown)?
}

/// Encodes a phone key with the same terminal modes as the other clients.
#[flutter_rust_bridge::frb(sync)]
pub fn phone_encode_terminal_key(
    key: String,
    ctrl: bool,
    alt: bool,
    shift: bool,
    keypad: bool,
    application_cursor: bool,
    application_keypad: bool,
) -> Option<String> {
    use kanto_contracts::projects::terminal::TerminalModes;
    use kanto_frontend_shared::terminal::{encode_key, Key, KeyName};

    let name = match key.as_str() {
        "Enter" => KeyName::Enter,
        "Tab" => KeyName::Tab,
        "Backspace" => KeyName::Backspace,
        "Escape" => KeyName::Escape,
        "Up" => KeyName::Up,
        "Down" => KeyName::Down,
        "Left" => KeyName::Left,
        "Right" => KeyName::Right,
        "Home" => KeyName::Home,
        "End" => KeyName::End,
        "PageUp" => KeyName::PageUp,
        "PageDown" => KeyName::PageDown,
        "Insert" => KeyName::Insert,
        "Delete" => KeyName::Delete,
        name => {
            let mut chars = name.chars();
            let first = chars.next()?;
            if chars.next().is_none() {
                KeyName::Char(first)
            } else {
                KeyName::Function(name.strip_prefix('F')?.parse().ok()?)
            }
        }
    };
    encode_key(
        Key {
            name,
            ctrl,
            alt,
            shift,
            keypad,
        },
        TerminalModes {
            application_cursor,
            application_keypad,
            ..TerminalModes::default()
        },
    )
}

pub async fn phone_subagent_bar(
    machine_id: String,
    chat_id: i64,
    viewing_worker_chat: Option<i64>,
) -> Result<PhoneSubagentBar, String> {
    runtime::run(crate::workspace::subagent_bar(
        machine_id,
        chat_id,
        viewing_worker_chat,
    ))
    .await
}

/// Returns None when the read failed temporarily and can be retried.
pub async fn phone_subagents(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<PhoneWorkers>, String> {
    runtime::run(crate::workspace::subagents(machine_id, chat_id)).await
}

#[derive(Debug, Clone)]
pub struct PhoneBrowserTab {
    pub id: u32,
    pub url: String,
    pub title: String,
    pub active: bool,
    pub can_go_back: Option<bool>,
    pub can_go_forward: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct PhoneBrowserView {
    pub session: u64,
    pub revision: u64,
    pub tabs: Vec<PhoneBrowserTab>,
    pub url: String,
    pub title: String,
    pub lease: Vec<u8>,
    pub detail: Option<String>,
    pub agent_grant: Option<String>,
    pub running: Option<bool>,
    pub held_elsewhere: Option<bool>,
    /// An agent's command is running in this browser now.
    pub agent_busy: Option<bool>,
    pub viewport_width: u32,
    pub viewport_height: u32,
    /// The agent that asked you to take over the active tab (a CAPTCHA, a
    /// sign-in), while no one holds it.
    pub waiting_for_you: Option<PhoneBrowserWaiting>,
}

/// Who waits for you in the browser: its chat, and its bot when a bot asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneBrowserWaiting {
    pub chat_id: i64,
    pub bot_id: Option<String>,
}
#[derive(Debug, Clone)]
pub enum PhoneBrowserUpdate {
    View {
        view: PhoneBrowserView,
    },
    Frame {
        tab: u32,
        data: String,
        width: u32,
        height: u32,
        replayed: bool,
    },
    Audio {
        data: String,
        sample_rate: u32,
        channels: u16,
    },
    /// The live picture on the screen's texture changed: its size in pixels, the rows
    /// above and below the page it holds (never shown), and the decoder drawing it.
    /// Sent for the first picture, on every change, and after `phone_live_report_next`.
    Live {
        width: u32,
        height: u32,
        above: u32,
        below: u32,
        /// "mediacodec", "videotoolbox", "openh264" and such.
        decoder: String,
        hardware: bool,
    },
    Gap,
    Error {
        message: String,
    },
}
#[derive(Debug, Clone, Copy)]
pub enum PhoneBrowserAction {
    NewTab,
    SelectTab,
    CloseTab,
    Back,
    Forward,
    Reload,
    Navigate,
    Click,
    Type,
    ScrollUp,
    ScrollDown,
    Press,
}
#[flutter_rust_bridge::frb(opaque)]
pub struct BrowserWatch {
    cancelled: tokio::sync::watch::Sender<bool>,
}
#[flutter_rust_bridge::frb(sync)]
pub fn new_browser_watch() -> BrowserWatch {
    BrowserWatch {
        cancelled: tokio::sync::watch::channel(false).0,
    }
}
#[flutter_rust_bridge::frb(sync)]
pub fn cancel_browser_watch(watch: &BrowserWatch) {
    watch.cancelled.send_replace(true);
}
pub async fn phone_watch_browser(
    machine_id: String,
    profile: String,
    watch: &BrowserWatch,
    live: &PhoneLive,
    sink: StreamSink<PhoneBrowserUpdate>,
) {
    runtime::run_until_done(runtime::until_cancelled(
        watch.cancelled.subscribe(),
        crate::browser::watch(machine_id, profile, live.live.clone(), sink),
    ))
    .await;
}

/// One browser screen's live picture and input, across its watches.
#[flutter_rust_bridge::frb(opaque)]
pub struct PhoneLive {
    live: std::sync::Arc<crate::live::Live>,
}
#[flutter_rust_bridge::frb(sync)]
pub fn new_phone_live() -> PhoneLive {
    PhoneLive {
        live: Default::default(),
    }
}
/// The Flutter texture the live picture is drawn on; 0 for none.
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_texture(live: &PhoneLive, texture: i64) {
    live.live.set_texture(texture);
}
/// The browser is on screen. Only then does the phone hold the input channel that also
/// brings the live picture.
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_visible(live: &PhoneLive, visible: bool) {
    live.live.set_visible(visible);
}
/// Report the next live picture even if nothing about it changed.
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_report_next(live: &PhoneLive) {
    live.live.report_next();
}
/// A tap at x, y on the shown page picture, `width` x `height` logical pixels. False when
/// it did not go on the live channel; the app then clicks over HTTP.
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_tap(
    live: &PhoneLive,
    lease: Vec<u8>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> bool {
    crate::browser::lease(lease).is_ok_and(|lease| live.live.tap(lease, (x, y), (width, height)))
}
/// A finger at x, y dragging the page picture by dx, dy logical pixels; `page_width` is
/// the page's width in CSS pixels. False when it did not go on the live channel.
#[allow(clippy::too_many_arguments)]
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_pan(
    live: &PhoneLive,
    lease: Vec<u8>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    dx: f64,
    dy: f64,
    page_width: f64,
) -> bool {
    crate::browser::lease(lease).is_ok_and(|lease| {
        live.live
            .pan(lease, (x, y), (width, height), (dx, dy), page_width)
    })
}
/// A hardware keyboard key by its USB HID usage (Flutter's `usbHidUsage`), with the text
/// it typed on the way down. False when it did not go on the live channel; the app then
/// types or presses it over HTTP.
#[allow(clippy::too_many_arguments)]
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_key(
    live: &PhoneLive,
    lease: Vec<u8>,
    usage: u32,
    character: Option<String>,
    down: bool,
    shift: bool,
    shortcut: bool,
) -> bool {
    crate::browser::lease(lease).is_ok_and(|lease| {
        live.live.key(
            lease,
            crate::live::KeyPress {
                usage,
                character: character.as_deref(),
                down,
                shift,
                shortcut,
            },
        )
    })
}
/// Text from the page keyboard. Returns what did not go on the live channel, for the app
/// to type over HTTP; empty when all of it went.
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_text(live: &PhoneLive, lease: Vec<u8>, text: String) -> String {
    match crate::browser::lease(lease) {
        Ok(lease) => live.live.text(lease, &text).to_owned(),
        Err(_) => text,
    }
}
/// The key name (Enter, ArrowLeft, F5...) to press over HTTP for a key that types no text.
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_key_name(usage: u32) -> Option<String> {
    crate::live::named_key(crate::live::hid_code(usage)?)
}
/// The decoder now drawing the live picture and its counts; None while none runs.
#[flutter_rust_bridge::frb(sync)]
pub fn phone_live_stats(live: &PhoneLive) -> Option<PhoneLiveStats> {
    let stats = live.live.stats()?;
    Some(PhoneLiveStats {
        decoder: stats
            .decoder
            .map_or_else(String::new, |kind| kind.name.to_owned()),
        hardware: stats.decoder.is_some_and(|kind| kind.hardware),
        received: stats.received,
        decoded: stats.decoded,
        shown: stats.shown,
        skipped: stats.skipped,
        key_requests: stats.key_requests,
        fallbacks: stats.fallbacks,
    })
}

/// How the live picture decodes, for the app's log.
#[derive(Debug, Clone)]
pub struct PhoneLiveStats {
    pub decoder: String,
    pub hardware: bool,
    pub received: u64,
    pub decoded: u64,
    pub shown: u64,
    pub skipped: u64,
    pub key_requests: u64,
    /// Times a hardware decoder failed and the software one took over.
    pub fallbacks: u32,
}
pub async fn phone_browser_profiles(machine_id: String) -> Result<String, String> {
    runtime::run(crate::browser::profiles(machine_id)).await
}

pub async fn phone_change_browser_profiles(
    machine_id: String,
    request_json: String,
) -> Result<String, String> {
    runtime::run(crate::browser::change_profiles(machine_id, request_json)).await
}

/// Clears history, saved tabs and caches of the owner's browser profiles; sign-ins stay.
/// Returns how many profiles were cleared.
pub async fn phone_clear_browsing_data(machine_id: String) -> Result<u32, String> {
    runtime::run(crate::browser::clear_data(machine_id)).await
}

pub async fn phone_browser_control(
    machine_id: String,
    profile: String,
    take: bool,
    lease: Vec<u8>,
) -> Result<PhoneBrowserView, String> {
    runtime::run(crate::browser::control(machine_id, profile, take, lease)).await
}
pub async fn phone_browser_input(
    machine_id: String,
    profile: String,
    lease: Vec<u8>,
    action: PhoneBrowserAction,
    text: String,
    x: f64,
    y: f64,
) -> Result<PhoneBrowserView, String> {
    runtime::run(crate::browser::input(
        machine_id, profile, lease, action, text, x, y,
    ))
    .await
}
pub async fn phone_browser_grant(
    machine_id: String,
    profile: String,
    grant: String,
) -> Result<String, String> {
    runtime::run(crate::browser::set_grant(machine_id, profile, grant)).await
}

/// A chat's own desktop as the phone shows it.
#[derive(Debug, Clone)]
pub struct PhoneDesktopView {
    /// stopped, starting, running, stopping, failed or unavailable.
    pub state: String,
    pub session_id: Option<String>,
    /// You hold its input; the agent waits until you give it back.
    pub human_holding: bool,
    /// Present while you hold it. Input and Give back name it.
    pub lease: Option<String>,
    /// An agent's command is running on it now.
    pub agent_busy: bool,
    pub warning: Option<String>,
    /// Base64 JPEG; only in the reply to `Frame`.
    pub jpeg: Option<String>,
}

/// The keys a phone keyboard can't send to a desktop as text.
#[derive(Debug, Clone, Copy)]
pub enum PhoneDesktopKey {
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone)]
pub enum PhoneDesktopAction {
    Start,
    View,
    Take {
        session_id: String,
    },
    Release {
        session_id: String,
        lease: String,
    },
    Frame {
        session_id: String,
    },
    Click {
        session_id: String,
        lease: String,
        x: u16,
        y: u16,
    },
    Type {
        session_id: String,
        lease: String,
        text: String,
    },
    Press {
        session_id: String,
        lease: String,
        key: PhoneDesktopKey,
    },
    Stop {
        session_id: String,
    },
}

/// Starts, shows or drives the chat's desktop (a bot's, with `bot_id`).
pub async fn phone_desktop(
    machine_id: String,
    chat_id: i64,
    bot_id: Option<String>,
    action: PhoneDesktopAction,
) -> Result<PhoneDesktopView, String> {
    let reply = crate::desktop::act(machine_id, chat_id, bot_id, action);
    runtime::run(reply).await
}

/// Stops reading a background command's output. The command keeps running.
#[flutter_rust_bridge::frb(opaque)]
pub struct JobOutputWatch {
    cancelled: tokio::sync::watch::Sender<bool>,
}

#[flutter_rust_bridge::frb(sync)]
pub fn new_job_output_watch() -> JobOutputWatch {
    JobOutputWatch {
        cancelled: tokio::sync::watch::channel(false).0,
    }
}

#[flutter_rust_bridge::frb(sync)]
pub fn cancel_job_output_watch(watch: &JobOutputWatch) {
    watch.cancelled.send_replace(true);
}

/// What a background command printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneJobOutputUpdate {
    /// Output after the last read. Read on from `next_offset`; once `running` is
    /// false the command has ended and this is the last update.
    Output {
        next_offset: i64,
        running: bool,
        exit_code: Option<i32>,
        text: String,
    },
    /// The stream broke or was refused; nothing more comes.
    Error { message: String },
}

/// Streams a chat's background command output from `after_offset` (its retained
/// tail when none) until the command ends or this watch is cancelled.
pub async fn phone_watch_job_output(
    machine_id: String,
    chat_id: i64,
    job_id: String,
    after_offset: Option<i64>,
    watch: &JobOutputWatch,
    sink: StreamSink<PhoneJobOutputUpdate>,
) {
    let cancelled = watch.cancelled.subscribe();
    let output = crate::job_output::watch(machine_id, chat_id, job_id, after_offset, sink);
    runtime::run_until_done(runtime::until_cancelled(cancelled, output)).await;
}

/// Where a background command is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneJobState {
    Running,
    Done,
    Failed,
    Stopped,
}

/// One of a chat's background commands, for the row that started it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneBackgroundJob {
    pub id: String,
    pub state: PhoneJobState,
}

/// A chat's newest background commands.
pub async fn chat_background_jobs(
    machine_id: String,
    chat_id: i64,
) -> Result<Vec<PhoneBackgroundJob>, String> {
    runtime::run(crate::job_output::jobs(machine_id, chat_id)).await
}

/// Stops a chat's background command; its output stays readable.
pub async fn stop_background_job(
    machine_id: String,
    chat_id: i64,
    job_id: String,
) -> Result<(), String> {
    let stop = crate::job_output::stop(machine_id, chat_id, job_id);
    runtime::run(stop).await
}
