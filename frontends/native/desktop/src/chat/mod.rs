//! The open chat: transcript, streaming run, ask-user questions, drafts and the
//! composer. Network calls run on the tokio side; results come back here on
//! GPUI's executor and are applied in batches.

mod dictation;
mod files;
pub(crate) mod markdown;
mod plan;
mod projects;
mod questions;
mod recovered;
use kanto_frontend_shared::conversations::replay;
pub(crate) mod access_memory;
mod approvals;
mod bot_intro;
pub(crate) mod browser;
mod command_output;
mod desktop;
pub(crate) mod retry;
mod rows;
mod sidebar;
mod subagent_bar;
#[cfg(test)]
mod tests;
pub(crate) mod transcript;
mod worktrees;

use crate::settings::appearance::background;
use crate::theme::px;
use crate::{
    composer::{
        attachments::{self, Chip},
        Category, Choice, Composer, ComposerEvent, ComposerState, ModelCatalogStatus, ModelChoice,
        RuntimeView,
    },
    icons, net,
    session::Session,
    theme::Theme,
};
use futures_util::{SinkExt, StreamExt};
use gpui::Image;
use gpui::{
    div, list, prelude::*, AnyElement, ClickEvent, Context, Entity, EventEmitter, ListAlignment,
    ListScrollEvent, ListState, Subscription, Task, Timer, Window,
};
use kanto_client::bots::BotConnection;
use kanto_client::projects::ProjectConnection;
use kanto_client::{
    connection::{
        ClientError, GoalConnection, ProviderSignInRequired, RunEvents, RunSubmissionConnection,
        RuntimeConnection,
    },
    conversations::{drafts::ComposerDraftConnection, ConversationConnection},
    native::NativeConnection,
    providers::{pools::PoolsConnection, ProviderAccountsConnection, ProviderCatalogConnection},
};
use kanto_contracts::projects::PrepareChatWorkspace;
use kanto_contracts::{
    configuration::StoredAgent,
    conversations::{
        drafts::{ComposerDraft, SaveComposerDraft, MAX_COMPOSER_DRAFT_BYTES},
        sessions::{ChatRuntimeSelection, DefaultRuntimeSelection},
        transcript::{TranscriptEntry, TranscriptPage, TranscriptRequest, PAGE_SIZE},
        ChatGoal,
    },
    providers::{
        accounts::ProviderAccountView,
        catalog::CatalogModelView,
        pools::{ListPools, ModelSelection},
        SpeedVariant, ThinkingVariant,
    },
    runs::{
        access::AccessScope,
        questions::PendingQuestion,
        submissions::{
            ComposerDraftDisposition, ComposerSubmissionReceipt, ComposerSubmissionReference,
            ComposerSubmissionStatus, SubmitComposerRun, UnsentMessage,
        },
        ActiveAgentRun, AgentChatIntent, AgentEvent, AgentRunMode, RunStop, SequencedAgentEvent,
        UsageLimitResume,
    },
};
use kanto_frontend_shared::conversations::run_projection::{
    MessageChange, RunProgress, RunProjection,
};
use kanto_frontend_shared::editor::link::EditorLink;
use kanto_frontend_shared::presentation::runtime_selection::{
    is_ready, ready_account, starting_provider,
};
use kanto_frontend_shared::presentation::usage::{context_usage, last_reply_label, ContextWindow};
use rows::{opening_rows, row_from_message, ActivityRow, Fold, Row};
use std::sync::Arc;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};

/// Quiet period after the last keystroke before a draft is saved.
const DRAFT_SAVE_DELAY: Duration = Duration::from_millis(400);
/// A send the server refused because the chat's model is gone.
const RUN_FAILURE: &str = "Failed";
const DRAFT_TOO_LONG: &str = "This draft is too long to save. Shorten it before sending.";
const SELECT_TEXT_NOTICE: &str = "Select some text first.";
const SEND_FAILURE: &str = "Couldn't send the message.";
const LIMIT_SAVE_FAILURE: &str = "Couldn't change the usage limit.";
const ACCESS_SAVE_FAILURE: &str = "Couldn't change access.";
const RUNTIME_SAVE_FAILURE: &str = "Couldn't save the agent or model settings.";
const TOOL_VIEW_SAVE_FAILURE: &str = "Couldn't save the Tool calls setting.";

/// A Ctrl+O view change that didn't save says so in the toast.
fn tool_view_saved(result: Result<(), crate::settings::prefs::SaveError>, cx: &mut gpui::App) {
    if result.is_err() {
        crate::toast::show(TOOL_VIEW_SAVE_FAILURE, cx);
    }
}

fn unix_seconds() -> i64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs() as i64
}

/// Width of the transcript and composer column, as in the web app.
fn column_width() -> f32 {
    if crate::settings::prefs::current().wide_chat {
        1008.
    } else {
        840.
    }
}

/// What the window needs to know about a chat view.
#[derive(Clone, Debug)]
pub enum ChatEvent {
    /// The view's new chat got its row on the first send.
    Created(i64, String),
    /// "Saved files" was chosen: the window opens the library for this chat. `None`
    /// for a new chat, which has no files yet.
    PoolsAndModels,
    SavedFiles(Option<i64>),
    /// A message's fork action was chosen and the fork exists: the window opens it in a tab.
    Forked(i64),
    /// A link to the editor was chosen: the window opens it in the editor tab.
    OpenEditor(EditorLink),
    /// The face of the bot that started the chat was chosen: the window opens its page.
    EditBot(String),
    /// A row of the side panel's bot place: the window opens its chat, schedule or project.
    Place(crate::settings::bot_place::PlaceEvent),
    /// The send button was the call button: nothing was typed.
    Call,
    /// The composer's project | access panel picked another project in a chat with messages: a
    /// new chat opens in it (Default: a plain new chat in Chat).
    NewChatIn(kanto_contracts::projects::ProjectTarget),
    /// The panel's "Add project…": the window opens the Add project dialog.
    AddProject,
    /// A signed-out notice's "Sign in again": Settings › Providers at that account.
    SignIn {
        provider_id: String,
        account_id: Option<String>,
    },
}

impl EventEmitter<ChatEvent> for ChatView {}

gpui::actions!(chat, [AddSelectedText]);

pub(crate) fn surface_selection_pill(theme: Theme) -> impl IntoElement {
    markdown::selection_pill(
        markdown::ADD_TO_CHAT,
        icons::PLUS,
        theme,
        |_, window, cx| {
            window.dispatch_action(Box::new(AddSelectedText), cx);
        },
    )
}

pub struct ChatView {
    session: Session,
    chat_id: Option<i64>,
    /// Bumped on every chat switch. Late replies from an older chat are dropped.
    epoch: u64,
    rows: Vec<Row>,
    deferred: Vec<(usize, TranscriptEntry)>,
    reading_message: Option<Task<()>>,
    folds: Vec<Fold>,
    activity: Vec<ActivityRow>,
    last_visible_row: Option<usize>,
    last_user_row: Option<usize>,
    flipped_activity: HashSet<usize>,
    new_row: Option<usize>,
    reveal_new: bool,
    mark_after_render: Option<i64>,
    failed_seen: Option<i64>,
    transcript_visible: bool,
    list: ListState,
    /// Whether the list is bottom-anchored: the transcript overflows the pane.
    list_bottom: bool,
    /// The overflow the last layout measured. A change means the next frame decides again.
    list_overflow: gpui::Pixels,
    /// The settings generation the list was last measured at.
    seen_generation: u64,
    /// Folded runs the user opened, by the row index of their first call.
    open_runs: HashSet<usize>,
    /// Calls the reader opened or closed against the view's default, by row index.
    flipped_calls: HashSet<usize>,
    /// Script outputs the reader unfolded past their first lines, by row index.
    unfolded_outputs: HashSet<usize>,
    /// Settings › Chat › Transcript, cycled with Ctrl+O. A change drops the choices above.
    tool_view: kanto_contracts::device_preferences::ToolCallView,
    codemode: kanto_contracts::device_preferences::CodemodeCallView,
    /// The calls each script card lists, by the exec's row index.
    scripts: rows::Scripts,
    thinking: kanto_contracts::device_preferences::ThinkingView,
    closed_reasoning: HashSet<usize>,
    /// Reminder lines opened or closed, by row index, with when, so the chevron turns.
    reminders: HashMap<usize, (bool, Instant)>,
    /// When each row's message was written, and which bot replied, beside `rows`.
    stamps: Vec<rows::Stamp>,
    /// The day lines of a chat with a bot, by the row they sit above.
    day_lines: HashMap<usize, String>,
    transcript_focus: gpui::FocusHandle,
    browser_quote: Option<String>,
    answer_pick: std::rc::Rc<std::cell::RefCell<Option<markdown::AnswerPick>>>,
    subagent_bar: Option<Entity<subagent_bar::SubagentBar>>,
    viewing: HashMap<i64, i64>,
    panel_focus: gpui::FocusHandle,
    questions: Vec<PendingQuestion>,
    forms: HashMap<String, questions::Form>,
    question_names: HashMap<String, String>,
    run: Option<ActiveRun>,
    retry_turn: retry::RetryTurn,
    /// Tool approvals for this chat from the attention feed.
    approvals: approvals::Approvals,
    limit_menu: bool,
    limit_saving: bool,
    limit_accounts: Option<Vec<ProviderAccountView>>,
    /// Transcript snapshot for this chat; older pages are read through it.
    through: i64,
    installed_tail: Option<i64>,
    /// Number of rows from the installed transcript, before any local or live rows.
    installed_rows: usize,
    reconcile_pending: bool,
    older: Option<i64>,
    loading: bool,
    load_failed: bool,
    loading_older: bool,
    /// Only the newest preference request may reconcile this view.
    preference_change: u64,
    preference_saved: Option<futures_channel::oneshot::Receiver<()>>,
    runtime: Option<RuntimeChoice>,
    context_usage: Option<kanto_contracts::conversations::sessions::ChatContextUsage>,
    access: AccessScope,
    /// The access was picked by hand in this chat, or is the chat's own saved level: a late read
    /// of the remembered levels leaves it alone.
    access_set: bool,
    /// The speed picked in the Model panel's foot. A new model or chat goes back to Default.
    speed: SpeedVariant,
    /// Provider catalogs and the pool catalog (None), in picker order.
    model_sources: BTreeMap<Option<&'static str>, ModelSource>,
    model_catalog: ModelCatalogStatus,
    model_reads: Arc<tokio::sync::Semaphore>,
    /// The first send or attachment batch has claimed the new draft.
    creating: bool,
    /// The chat whose plan Execute plan is sending.
    plan_sending: Option<i64>,
    goal_requests: HashMap<u64, GoalRequest>,
    /// The agent roster for the main picker and @ mentions.
    agents: Option<Vec<StoredAgent>>,
    agents_loading: bool,
    /// The project the open chat is saved in, shown in the composer's strip.
    project_name: Option<String>,
    project_made_by: Option<String>,
    projects: Option<Vec<kanto_contracts::projects::ProjectDirectory>>,
    projects_failed: bool,
    project_ready: bool,
    project_changes: HashSet<Option<i64>>,
    project_reload_pending: bool,
    /// The project the open chat is in, and the scratch folder its files go to.
    project_id: Option<i64>,
    folder: Option<String>,
    /// The scratch folder's path, which the composer names Chat.
    scratch: Option<String>,
    /// Where chats with no project work on this machine (e.g. /tmp/kanto): Chat's path until
    /// the chat has its own folder.
    temp_folder: Option<String>,
    asking_temp_folder: bool,
    /// The chat's project folder as directory id and path; `None` without a project.
    project_folder: Option<(String, String)>,
    /// The chat's worktree path inside the project; `None` runs in the project folder.
    worktree: Option<String>,
    worktrees: Option<Vec<crate::composer::WorktreeChoice>>,
    creating_worktrees: HashMap<worktrees::CreationKey, bool>,
    /// The ID assigned to this view's draft, which keeps its worktree creation key.
    draft_chat_id: Option<i64>,
    /// The branch last read, with the project folder id and worktree it was read for.
    branch: Option<((String, Option<String>), String)>,
    /// The last reply's figures in words, for the strip under the composer.
    last_reply: String,
    /// The backdrop's fade, from an empty chat's look (0) to a conversation's (1).
    backdrop_fade: crate::motion::Transition,
    /// Thumbnails of the stored images the chat's messages sent, by file id.
    thumbnails: HashMap<String, Arc<Image>>,
    thumbnails_pending: HashSet<(i64, Option<i64>, String)>,
    thumbnail_slots: Arc<tokio::sync::Semaphore>,
    /// The last key given to a composer chip. Keys are unique across this view's chats.
    chip_keys: u64,
    drafts: HashMap<i64, Draft>,
    new_chat_draft_move: Option<NewChatDraftMove>,
    /// The model the chat used is gone; a dialog asks for another one.
    model_unavailable: Option<String>,
    /// The account the signed-out notice names is signed in again, so it offers Retry.
    sign_in_ready: bool,
    sign_in_read: Option<Task<()>>,
    /// The signed-out notice's Retry is in flight.
    signed_out_retrying: bool,
    /// The Recovered drafts dialog, while open.
    recovery: Option<recovered::Recovery>,
    recovery_read: Option<Task<()>>,
    /// The clip the mic beside send is recording, or the text it is turning into.
    dictation: Option<dictation::Dictating>,
    /// The longest clip in seconds when this machine may dictate; None turns the mic off.
    dictation_limit: Option<u64>,
    dictation_read: Option<Task<()>>,
    dictation_task: Option<Task<()>>,
    /// A fork of this chat is being made.
    forking: bool,
    composer: Entity<Composer>,
    tasks: Tasks,
    _subscriptions: Vec<Subscription>,
    /// Whether the right sidebar is open.
    sidebar_open: bool,
    sidebar_slide: crate::motion::Slide,
    /// A tab switch's glide of the side panel: the width the tab before showed it at, and when.
    pane_glide: Option<(f32, Instant)>,
    /// The composer's glide between its centred and bottom places, and from the tab before.
    glide: std::rc::Rc<std::cell::RefCell<crate::motion::GlideState>>,
    /// Whether the last draw was the empty chat, so the first message glides the composer down.
    was_landing: bool,
    /// Tab switches into this chat; each fades the chat in around the composer.
    switches: usize,
    /// The question flying off as the first message goes, while it does.
    intro_leaving: Option<usize>,
    intro_moves: usize,
    /// The right sidebar. It is built the first time it opens.
    sidebar: Option<Entity<sidebar::ChatSidebar>>,
    _sidebar_events: Option<Subscription>,
    /// The bot that started this chat, and its name and face once read.
    started_by: Option<String>,
    starter: Option<kanto_contracts::bots::Bot>,
    chat_bots_read: Option<Task<()>>,
    /// The bot a new chat is started with: its intro shows, and the first send binds it.
    pending_bot: Option<kanto_contracts::bots::Bot>,
    /// The bots in this chat, lead first, as its transcript lists them.
    bot_ids: Vec<String>,
    lead_bot_name: Option<String>,
}

/// One run this window is following.
struct ActiveRun {
    run_id: String,
    clock: Option<(Duration, Instant)>,
    cancel_pending: bool,
    retry: Option<rows::Retry>,
    after: i64,
    projection: RunProjection,
    /// Row index of each projection message, by message index.
    live_rows: Vec<usize>,
    cancel_requested: bool,
    /// Replayed reasoning the transcript already shows is left out.
    replay: replay::Replay,
    /// The missing live prefix must be recovered from storage at run end.
    skipped_replay: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct RuntimeChoice {
    agent_id: String,
    provider_id: String,
    model_id: String,
    model_label: String,
    thinking_variant: ThinkingVariant,
    /// Exact account/protocol or pool selected for execution.
    model_selection: Option<kanto_contracts::providers::pools::ModelSelection>,
}

/// The composer text of one chat, kept in step with the server's draft.
#[derive(Default)]
struct Draft {
    text: String,
    revision: u64,
    loaded: bool,
    dirty: bool,
    saving: bool,
    /// A send of this chat's text is in flight.
    sending: bool,
    pending_send: Option<PendingSend>,
    /// Goal commands stay in the draft until their plan is admitted.
    submitted_goal: Option<String>,
    /// Files attached to this chat, shown in the composer until a run takes them.
    attachments: Vec<Chip>,
    timer: Option<Task<()>>,
    read: Option<Task<()>>,
}

struct NewChatDraftMove {
    destination: i64,
    /// None once this exact copy has been saved in the destination.
    text: Option<String>,
    /// None while the source's last autosave is in flight.
    source_revision: Option<u64>,
}

struct GoalRequest {
    chat_id: i64,
    text: String,
    command: kanto_frontend_shared::commands::goal::GoalCommand,
    plan: Option<PendingSend>,
}

struct PendingSend {
    text: String,
    intent: AgentChatIntent,
    epoch: u64,
}

/// Named slots: starting a new request replaces (and cancels) the old one.
#[derive(Default)]
struct Tasks {
    load: Option<Task<()>>,
    return_to_chat: Option<Task<()>>,
    completed: Option<Task<()>>,
    fork: Option<Task<()>>,
    stream: Option<Task<()>>,
    activity_clock: Option<Task<()>>,
    mark_seen: Option<Task<()>>,
    limit_read: Option<Task<()>>,
    retry_read: Option<Task<()>>,
    retry_send: Option<Task<()>>,
    limit_choices: Option<Task<()>>,
    older: Option<Task<()>>,
    models: HashMap<Option<&'static str>, Task<()>>,
    agents: Option<Task<()>>,
    projects: Option<Task<()>>,
    worktrees: Option<Task<()>>,
    branch: Option<Task<()>>,
}

/// Everything a chat needs when it opens, read in one background pass.
struct Loaded {
    page: TranscriptPage,
    active: Option<ActiveAgentRun>,
    chat_runtime: Option<ChatRuntimeSelection>,
    default_runtime: Option<DefaultRuntimeSelection>,
    draft: ComposerDraft,
    through: i64,
    context_usage: Option<kanto_contracts::conversations::sessions::ChatContextUsage>,
}

/// Eager reads for unread messages and run replay share the same cap.
const MAX_OPEN_ENTRIES: usize = 5_000;

/// Submit a run. An unknown acknowledgement never makes accepted work resendable, so it
/// asks until the runtime says what became of it.
async fn admit(
    connection: &NativeConnection,
    submitted: SubmitComposerRun,
) -> Result<ComposerSubmissionReceipt, ClientError> {
    match connection.submit_original_composer(submitted.clone()).await {
        Ok(admission) => Ok(admission.receipt),
        Err(error) if error == ClientError::Rejected(410) || error.definitely_rejected() => {
            Err(error)
        }
        Err(_) => loop {
            if let Ok(ComposerSubmissionStatus::Accepted(receipt)) =
                connection.original_composer_status_for(&submitted).await
            {
                break Ok(receipt);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        },
    }
}

/// Retry a kept message. A lost reply is settled by asking after its reference, never by
/// sending again.
async fn admit_unsent(
    connection: &NativeConnection,
    reference: ComposerSubmissionReference,
    message: UnsentMessage,
) -> Result<ComposerSubmissionReceipt, ClientError> {
    match connection
        .send_unsent_message(reference.clone(), message)
        .await
    {
        Ok(admission) => Ok(admission.receipt),
        Err(error) if error == ClientError::Rejected(410) || error.definitely_rejected() => {
            Err(error)
        }
        Err(_) => loop {
            if let Ok(ComposerSubmissionStatus::Accepted(receipt)) =
                connection.original_composer_status(reference.clone()).await
            {
                break Ok(receipt);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        },
    }
}

async fn load_chat(connection: NativeConnection, chat_id: i64) -> Result<Loaded, ClientError> {
    let chat_runtime = connection.load_chat_runtime(chat_id).await?;
    let default_runtime = if chat_runtime.is_some() {
        None
    } else {
        connection.load_default_runtime().await?
    };
    let active = connection.active_run(chat_id).await?;
    // A live run's persisted rows stop at its snapshot; its events replay the rest.
    let through = active
        .as_ref()
        .map_or(i64::MAX, |run| run.transcript_message_id);
    let page = opening_page(chat_id, through, active.is_some(), |request| {
        connection.transcript_page(request)
    })
    .await?;
    let draft = connection.load_composer_draft(chat_id).await?;
    let context_usage = connection.load_chat_context_usage(chat_id).await?;
    Ok(Loaded {
        context_usage,
        page,
        active,
        chat_runtime,
        default_runtime,
        draft,
        through,
    })
}

async fn opening_page<F: std::future::Future<Output = Result<TranscriptPage, ClientError>>>(
    chat_id: i64,
    through: i64,
    active: bool,
    mut fetch: impl FnMut(TranscriptRequest) -> F,
) -> Result<TranscriptPage, ClientError> {
    let mut page = fetch(TranscriptRequest {
        chat_id,
        before: None,
        through,
        limit: PAGE_SIZE,
    })
    .await?;
    // Keep the original mark and the older-page cursor. If the cap leaves the mark
    // outside the loaded window, the first visible message is already unread.
    while let Some(before) = page.next_before {
        let remaining = MAX_OPEN_ENTRIES - page.entries.len();
        if remaining == 0 || !(active || page.seen_through.is_some_and(|seen| before > seen)) {
            break;
        }
        let more = fetch(TranscriptRequest {
            chat_id,
            before: Some(before),
            through,
            limit: remaining.min(usize::from(PAGE_SIZE)) as u16,
        })
        .await?;
        page.entries.extend(more.entries);
        page.next_before = more.next_before;
    }
    Ok(page)
}

fn runtime_choice(
    chat: Option<ChatRuntimeSelection>,
    default: Option<DefaultRuntimeSelection>,
) -> (Option<RuntimeChoice>, Option<AccessScope>) {
    match chat {
        Some(selection) => (
            Some(RuntimeChoice {
                agent_id: selection.agent_id,
                provider_id: selection.provider_id,
                model_label: selection.model_id.clone(),
                model_id: selection.model_id,
                thinking_variant: selection.thinking_variant,
                model_selection: selection.model_selection,
            }),
            selection.access_scope,
        ),
        None => (
            default.map(|selection| RuntimeChoice {
                agent_id: selection.agent_id,
                provider_id: selection.provider_id,
                model_label: selection.model_id.clone(),
                model_id: selection.model_id,
                thinking_variant: selection.thinking_variant,
                model_selection: selection.model_selection,
            }),
            None,
        ),
    }
}

// Allowlist the known adapter notice; catalog prose is not user-facing copy.
const CLAUDE_AGENT_SDK_NOTICE: &str =
    "Official Claude Agent SDK with Kanto tools. Uses your Claude \
    sign-in and the installed pinned helper. Individual HTTP inference attempts/output caps and \
    token-reservation pool limits cannot be enforced inside the SDK; finite model-attempt limits \
    are refused. Tool/time limits and session capacity remain enforced. SDK private sessions stay \
    bound to this account, model and captured instructions.";

/// The model choices a catalog offers for a chat: its conversation models, as the picker lists them.
pub(crate) fn model_choices(
    provider_id: &str,
    account_id: &str,
    models: &[CatalogModelView],
) -> Vec<ModelChoice> {
    models
        .iter()
        .filter(|model| model.is_conversation())
        .map(|model| ModelChoice {
            speeds: model.speed_variants.clone(),
            selection: Some(kanto_contracts::providers::pools::ModelSelection::Direct {
                provider_id: provider_id.to_owned(),
                account_id: account_id.to_owned(),
                model_id: model.id.clone(),
                protocol: model.protocol,
            }),
            notice: match model.selection_notice.as_deref() {
                Some(CLAUDE_AGENT_SDK_NOTICE) => {
                    Some("Some limits are set by the provider.".into())
                }
                _ => None,
            },
            efforts: model
                .capabilities
                .reasoning
                .value()
                .filter(|reasoning| reasoning.supported && reasoning.wire_format.value().is_some())
                .map(|reasoning| {
                    // Effort lists the model's real levels only: no Default row and no None,
                    // which is a model without levels, shown as no effort at all.
                    reasoning
                        .variants
                        .iter()
                        .copied()
                        .filter(|variant| {
                            !matches!(
                                variant,
                                kanto_contracts::providers::ThinkingVariant::Default
                                    | kanto_contracts::providers::ThinkingVariant::None
                            )
                        })
                        .map(|variant| Choice {
                            id: variant.label().to_owned(),
                            label: variant.label().to_owned(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            id: model.id.clone(),
            label: model.label.clone(),
            account_label: None,
            stale: false,
            context_window: model.capabilities.context_window.value().copied(),
        })
        .collect()
}

/// Retry a catalog read once when reaching the runtime failed temporarily.
async fn read_catalog<T, F, Fut>(mut read: F) -> Result<T, ClientError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, ClientError>>,
{
    match read().await {
        Err(ClientError::Offline | ClientError::Rejected(502..=504)) => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            read().await
        }
        result => result,
    }
}

/// Each account's read replaces only its own models. Pools have no account.
pub(crate) type ModelBatch = BTreeMap<Option<String>, Result<Vec<ModelChoice>, ClientError>>;

#[derive(Default)]
struct ModelSource {
    models: BTreeMap<Option<String>, Vec<ModelChoice>>,
    failed: bool,
}

impl ModelSource {
    fn apply(&mut self, batch: Result<ModelBatch, ClientError>) {
        self.failed = false;
        match batch {
            Ok(batch) => {
                self.models.retain(|account, _| batch.contains_key(account));
                for (account, result) in batch {
                    match result {
                        Ok(models) => {
                            self.models.insert(account, models);
                        }
                        Err(_) => {
                            self.failed = true;
                            for model in self.models.get_mut(&account).into_iter().flatten() {
                                model.stale = true;
                            }
                        }
                    }
                }
            }
            Err(_) => {
                self.failed = true;
                for model in self.models.values_mut().flatten() {
                    model.stale = true;
                }
            }
        }
    }
}

pub(crate) async fn read_provider_models(
    connection: &NativeConnection,
    provider: &str,
    pinned: Option<&str>,
) -> Result<ModelBatch, ClientError> {
    let accounts = read_catalog(|| connection.list_provider_accounts(provider.to_owned())).await?;
    let ready: Vec<_> = accounts
        .iter()
        .filter(|account| is_ready(account))
        .collect();
    let pinned = pinned.filter(|id| ready.iter().any(|account| account.id.as_str() == *id));
    let mut batch = BTreeMap::new();
    for account in ready
        .iter()
        .filter(|account| pinned.is_none_or(|id| account.id.as_str() == id))
    {
        let result = read_catalog(|| {
            connection.list_provider_models(provider.to_owned(), account.id.clone())
        })
        .await
        .map(|catalog| {
            let mut models = model_choices(provider, &account.id, &catalog.models);
            if ready.len() > 1 {
                let label = if account.label.is_empty()
                    || ready
                        .iter()
                        .any(|other| other.id != account.id && other.label == account.label)
                {
                    &account.id
                } else {
                    &account.label
                };
                for model in &mut models {
                    model.account_label = Some(label.clone());
                }
            }
            models
        });
        batch.insert(Some(account.id.clone()), result);
    }
    Ok(batch)
}

pub(crate) async fn read_pool_models(
    connection: &NativeConnection,
) -> Result<Vec<ModelChoice>, ClientError> {
    let mut models = Vec::new();
    let mut request = ListPools::default();
    loop {
        let page = read_catalog(|| connection.list_pools(request.clone())).await?;
        for pool in page.pools {
            if pool.retired || pool.configuration.paused {
                continue;
            }
            for alias in pool.configuration.aliases {
                let Some(alias_id) = alias.id else { continue };
                models.push(ModelChoice {
                    speeds: Vec::new(),
                    id: format!("{}/{}", pool.id, alias_id),
                    label: format!("{} / {}", pool.configuration.label, alias.label),
                    selection: Some(ModelSelection::PoolAlias {
                        pool_id: pool.id.clone(),
                        alias_id,
                        revision: pool.revision,
                    }),
                    notice: None,
                    account_label: None,
                    stale: false,
                    context_window: None,
                    efforts: Vec::new(),
                });
            }
        }
        let Some(after) = page.next_after else {
            return Ok(models);
        };
        request.after = Some(after);
    }
}

/// The new chat's runtime when the daemon stores no default. It follows the web: the provider is
/// the default one when it has a ready account, else the first provider that has one. Its only
/// ready account supplies the models, and the first conversation model is chosen with the default
/// effort and the default main agent.
async fn default_selection(
    connection: &NativeConnection,
) -> Result<(Option<RuntimeChoice>, Vec<ModelChoice>), ClientError> {
    let mut accounts = Vec::new();
    for provider in kanto_contracts::providers::inventory::all_providers() {
        let rows = connection
            .list_provider_accounts(provider.id.to_owned())
            .await?;
        accounts.extend(rows);
    }
    let provider = starting_provider(&accounts);
    let provider_accounts: Vec<ProviderAccountView> = accounts
        .into_iter()
        .filter(|account| account.provider_id == provider)
        .collect();
    let Some(account) = ready_account(&provider_accounts) else {
        return Ok((None, Vec::new()));
    };
    let catalog = connection
        .list_provider_models(provider.clone(), account.id.clone())
        .await?;
    let runtime = catalog
        .models
        .iter()
        .find(|model| model.is_conversation())
        .map(|model| RuntimeChoice {
            agent_id: String::new(),
            provider_id: provider.clone(),
            model_label: model.label.clone(),
            model_id: model.id.clone(),
            thinking_variant: ThinkingVariant::Default,
            model_selection: Some(kanto_contracts::providers::pools::ModelSelection::Direct {
                provider_id: provider.clone(),
                account_id: account.id.clone(),
                model_id: model.id.clone(),
                protocol: model.protocol,
            }),
        });
    Ok((
        runtime,
        model_choices(&provider, &account.id, &catalog.models),
    ))
}

/// A transcript list. Bottom-anchored, it keeps the newest row in view once the transcript
/// overflows the pane. Top-aligned, a shorter transcript starts at the top of the pane.
fn new_transcript_list(cx: &mut Context<ChatView>, bottom: bool, count: usize) -> ListState {
    let alignment = if bottom {
        ListAlignment::Bottom
    } else {
        ListAlignment::Top
    };
    let list = ListState::new(count, alignment, px(1200.));
    // Scrolling to the top loads older transcript pages. The load runs on a
    // later executor turn, never inside the list's own layout pass.
    let weak = cx.entity().downgrade();
    list.set_scroll_handler(move |event: &ListScrollEvent, _window, cx| {
        let at_top = event.visible_range.start == 0;
        let weak = weak.clone();
        cx.spawn(async move |cx| {
            weak.update(cx, |chat, cx| {
                if at_top {
                    chat.load_older(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    });
    list
}

impl ChatView {
    fn latest_shown(&self) -> bool {
        !self.rows.is_empty()
            && self.list_bottom
            && self.list.logical_scroll_top().item_ix < self.list.item_count()
    }

    fn jump_latest(&mut self, cx: &mut Context<Self>) {
        // Keep every list slot, including a live line waiting for its first step.
        // Clear GPUI's reading offset so new rows are followed again.
        self.list.reset(self.list.item_count());
        cx.notify();
    }

    /// The list the transcript draws. GPUI fixes a list's alignment when it is created, so the
    /// list is created again when the transcript crosses between fitting the pane and overflowing
    /// it. The last layout measures the overflow, so a frame is requested when it changes and the
    /// next frame decides again.
    fn transcript_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> ListState {
        let overflow = self.list.max_offset_for_scrollbar().height;
        if overflow != self.list_overflow {
            self.list_overflow = overflow;
            window.request_animation_frame();
        }
        let bottom = overflow > px(0.);
        if bottom != self.list_bottom {
            self.list_bottom = bottom;
            self.list = new_transcript_list(cx, bottom, self.activity.len());
        }
        self.list.clone()
    }

    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let chat = cx.entity().downgrade();
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(cx);
            composer.set_mention_connection(session.connection.clone());
            composer.set_question_renderer(Box::new(move |theme, window, cx| {
                chat.update(cx, |chat, cx| chat.render_question(theme, window, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            }));
            composer
        });
        let subscription = cx.subscribe(
            &composer,
            |this: &mut Self, _composer, event: &ComposerEvent, cx| {
                this.on_composer_event(event.clone(), cx);
            },
        );
        let worktree_picker = cx.observe(&composer, |chat: &mut Self, composer, cx| {
            if !composer.read(cx).worktree_picker_open() {
                chat.tasks.worktrees = None;
            }
        });
        // A chat opened before the remembered levels were read follows them once they are.
        let remembered = cx.observe_global::<access_memory::Loaded>(|chat: &mut Self, cx| {
            chat.follow_remembered_access(cx)
        });
        let list = new_transcript_list(cx, false, 0);
        let access = access_memory::access_for(&session.last_chat_key(), None);
        Self {
            session,
            chat_id: None,
            epoch: 0,
            rows: Vec::new(),
            deferred: Vec::new(),
            reading_message: None,
            folds: Vec::new(),
            activity: Vec::new(),
            last_visible_row: None,
            last_user_row: None,
            flipped_activity: HashSet::new(),
            new_row: None,
            reveal_new: false,
            mark_after_render: None,
            failed_seen: None,
            transcript_visible: true,
            list,
            list_bottom: false,
            list_overflow: px(0.),
            seen_generation: crate::settings::prefs::generation(),
            open_runs: HashSet::new(),
            flipped_calls: HashSet::new(),
            unfolded_outputs: HashSet::new(),
            tool_view: crate::settings::prefs::current().tool_calls,
            codemode: crate::settings::prefs::current().codemode_calls,
            scripts: Default::default(),
            thinking: crate::settings::prefs::current().thinking,
            closed_reasoning: HashSet::new(),
            reminders: HashMap::new(),
            stamps: Vec::new(),
            day_lines: HashMap::new(),
            transcript_focus: cx.focus_handle(),
            browser_quote: None,
            answer_pick: Default::default(),
            subagent_bar: None,
            viewing: HashMap::new(),
            panel_focus: cx.focus_handle(),
            questions: Vec::new(),
            forms: HashMap::new(),
            question_names: HashMap::new(),
            run: None,
            limit_menu: false,
            retry_turn: retry::RetryTurn::default(),
            approvals: Default::default(),
            limit_saving: false,
            limit_accounts: None,
            through: i64::MAX,
            installed_tail: None,
            installed_rows: 0,
            reconcile_pending: false,
            older: None,
            loading: false,
            load_failed: false,
            loading_older: false,
            preference_change: 0,
            preference_saved: None,
            runtime: None,
            context_usage: None,
            access,
            access_set: false,
            speed: SpeedVariant::Default,
            model_sources: BTreeMap::new(),
            model_catalog: ModelCatalogStatus::Idle,
            model_reads: Arc::new(tokio::sync::Semaphore::new(8)),
            creating: false,
            plan_sending: None,
            goal_requests: HashMap::new(),
            agents: None,
            agents_loading: false,
            project_name: None,
            project_made_by: None,
            projects: None,
            projects_failed: false,
            project_ready: true,
            project_changes: HashSet::new(),
            project_reload_pending: false,
            project_id: None,
            folder: None,
            scratch: None,
            temp_folder: None,
            asking_temp_folder: false,
            project_folder: None,
            worktree: None,
            worktrees: None,
            creating_worktrees: HashMap::new(),
            draft_chat_id: None,
            branch: None,
            last_reply: String::new(),
            backdrop_fade: crate::motion::Transition::new(0., background::FADE),
            thumbnails: HashMap::new(),
            thumbnails_pending: HashSet::new(),
            thumbnail_slots: Arc::new(tokio::sync::Semaphore::new(files::THUMBNAIL_READS)),
            chip_keys: 0,
            drafts: HashMap::new(),
            new_chat_draft_move: None,
            model_unavailable: None,
            sign_in_ready: false,
            sign_in_read: None,
            signed_out_retrying: false,
            recovery: None,
            recovery_read: None,
            dictation: None,
            dictation_limit: None,
            dictation_read: None,
            dictation_task: None,
            forking: false,
            composer,
            tasks: Tasks::default(),
            _subscriptions: vec![subscription, worktree_picker, remembered],
            sidebar_open: false,
            sidebar_slide: crate::motion::Slide::with_duration(false, crate::motion::SIDEBAR),
            pane_glide: None,
            glide: Default::default(),
            was_landing: false,
            switches: 0,
            intro_leaving: None,
            intro_moves: 0,
            sidebar: None,
            _sidebar_events: None,
            started_by: None,
            starter: None,
            chat_bots_read: None,
            pending_bot: None,
            bot_ids: Vec::new(),
            lead_bot_name: None,
        }
    }

    /// Whether a run is going in this chat. Its tab shows the running glyph.
    pub(crate) fn running(&self) -> bool {
        self.run.is_some()
    }

    pub(crate) fn close_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.limit_menu {
            self.dismiss_limit_menu(cx);
            return true;
        }
        if self
            .composer
            .update(cx, |composer, cx| composer.escape(window, cx))
        {
            return true;
        }
        if self.sidebar_open {
            if let Some(sidebar) = &self.sidebar {
                sidebar.update(cx, |sidebar, cx| {
                    sidebar.key(
                        &gpui::KeyDownEvent {
                            keystroke: gpui::Keystroke::parse("escape").unwrap(),
                            is_held: false,
                        },
                        window,
                        cx,
                    )
                });
            }
            return true;
        }
        self.model_unavailable.is_some()
    }

    pub(crate) fn editing_composer(&self, window: &Window, cx: &gpui::App) -> bool {
        self.composer.read(cx).editing(window, cx)
    }

    fn add_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_open
            && self.sidebar.as_ref().is_some_and(|side| {
                side.update(cx, |side, cx| side.add_browser_selection(window, cx))
            })
        {
            return;
        }
        let chip = if self.transcript_focus.is_focused(window) {
            markdown::AnswerPick::take(&mut self.answer_pick.borrow_mut())
        } else if self.sidebar_open {
            self.sidebar
                .as_ref()
                .and_then(|side| side.read(cx).selection_for_chat(window, cx))
        } else {
            None
        };
        self.composer.update(cx, |composer, cx| {
            if let Some(chip) = chip {
                composer.insert_selection(chip, window, cx);
            } else {
                crate::toast::show(SELECT_TEXT_NOTICE, cx);
            }
        });
        cx.notify();
    }

    /// The composer as a pane for Ctrl+h, j, k and l: sideways it fills the chat's column.
    fn composer_pane(&self, theme: Theme, cx: &Context<Self>) -> crate::panes::Region {
        let composer = self.composer.downgrade();
        let chat = cx.entity().downgrade();
        crate::panes::view_region(
            move |window, cx| {
                composer
                    .upgrade()
                    .is_some_and(|composer| composer.read(cx).editing(window, cx))
            },
            move |window, cx| {
                let _ = chat.update(cx, |chat, cx| chat.focus_composer(window, cx));
            },
            crate::panes::Kind::Span,
            theme.accent,
            self.composer.clone(),
        )
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
    }

    /// The chat's name for a model, or its id when the chat uses another one.
    pub(crate) fn model_name(&self, model_id: &str) -> String {
        match &self.runtime {
            Some(runtime) if runtime.model_id == model_id => runtime.model_label.clone(),
            _ if model_id.is_empty() => "This model".to_owned(),
            _ => model_id.to_owned(),
        }
    }

    pub fn choose_category(
        &mut self,
        category: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer.update(cx, |composer, cx| {
            composer.choose_category(category, window, cx)
        });
    }

    /// Closes the composer's open menu when the chat is left.
    pub fn dismiss_menus(&mut self, cx: &mut Context<Self>) {
        self.dismiss_limit_menu(cx);
        self.composer
            .update(cx, |composer, cx| composer.dismiss_menu(cx));
    }

    pub fn toggle_reasoning(&mut self, cx: &mut Context<Self>) {
        use kanto_contracts::device_preferences::ThinkingView;
        self.thinking = if self.thinking == ThinkingView::Full {
            ThinkingView::Compressed
        } else {
            ThinkingView::Full
        };
        self.closed_reasoning.clear();
        self.relayout_folds();
        self.list.reset(self.activity.len());
        crate::toast::show(
            if self.thinking == ThinkingView::Full {
                "Reasoning shown"
            } else {
                "Reasoning hidden"
            },
            cx,
        );
        cx.notify();
    }

    /// Opens a reminder line to the words that were sent, reading the rest of a long one first.
    fn toggle_reminder(&mut self, index: usize, cx: &mut Context<Self>) {
        let open = !self.reminders.get(&index).is_some_and(|(open, _)| *open);
        self.reminders.insert(index, (open, Instant::now()));
        if open && self.message_body_incomplete(index) {
            self.load_more_message(index, cx);
        }
        self.list.splice(index..index + 1, 1);
        cx.notify();
    }

    fn toggle_reasoning_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.closed_reasoning.remove(&index) {
            self.closed_reasoning.insert(index);
        }
        self.list.splice(index..index + 1, 1);
        cx.notify();
    }

    pub fn copy_last_response(&mut self, cx: &mut Context<Self>) {
        if let Some((index, text)) =
            self.rows
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, row)| match row {
                    Row::Assistant { text, .. }
                        if self.run.is_none()
                            || self.rows[index + 1..]
                                .iter()
                                .any(|row| matches!(row, Row::User { .. })) =>
                    {
                        Some((index, text))
                    }
                    _ => None,
                })
        {
            if self.message_body_incomplete(index) {
                crate::toast::show("Load the full message before copying.", cx);
            } else {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                crate::toast::show("Last response copied", cx);
            }
        } else {
            crate::toast::show("No completed response to copy", cx);
        }
    }

    pub fn focus_transcript(&self, window: &mut Window) {
        window.focus(&self.transcript_focus);
    }

    pub fn focus_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_open {
            window.focus(&self.panel_focus);
            if let Some(side) = &self.sidebar {
                side.update(cx, |side, _| side.request_focus());
                cx.notify();
            }
        } else {
            self.focus_composer(window, cx);
        }
    }

    /// Ctrl+O: Full, Minimal, Compressed, then Full again. Saved like a pick in Settings.
    pub fn toggle_tools(&mut self, cx: &mut Context<Self>) {
        use kanto_contracts::device_preferences::ToolCallView;
        crate::settings::prefs::set(
            cx,
            |prefs| {
                // Step from the previous queued write, not the last rendered view.
                prefs.tool_calls = match prefs.tool_calls {
                    ToolCallView::Full => ToolCallView::Minimal,
                    ToolCallView::Minimal => ToolCallView::Compressed,
                    ToolCallView::Compressed => ToolCallView::Full,
                };
            },
            |_, result, cx| tool_view_saved(result, cx),
        );
    }

    /// Show calls in other views. Each call and stretch goes back to the view's default.
    fn show_views(
        &mut self,
        tools: kanto_contracts::device_preferences::ToolCallView,
        codemode: kanto_contracts::device_preferences::CodemodeCallView,
        cx: &mut Context<Self>,
    ) {
        self.tool_view = tools;
        self.codemode = codemode;
        self.flipped_calls.clear();
        self.open_runs.clear();
        self.flipped_activity.clear();
        self.unfolded_outputs.clear();
        self.relayout_folds();
        self.list.reset(self.activity.len());
        cx.notify();
    }

    /// Open a chat: restore its draft at once, then load its transcript and any live run.
    /// A new chat takes the daemon's default runtime, as a saved chat without one does.
    /// Forks the chat at a message, as the web's fork action does. The fork opens in a tab.
    fn fork_from(&mut self, message: i64, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id else {
            return;
        };
        if self.forking {
            return;
        }
        self.forking = true;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            connection
                .fork_chat(chat_id, message)
                .await
                .map(|fork| fork.id)
                .map_err(|error| error.to_string())
        });
        self.tasks.fork = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| chat.on_forked(result, cx)).ok();
        }));
        cx.notify();
    }

    fn on_forked(&mut self, result: Result<i64, String>, cx: &mut Context<Self>) {
        self.forking = false;
        match result {
            Ok(chat_id) => cx.emit(ChatEvent::Forked(chat_id)),
            Err(_) => crate::toast::show("Couldn't fork the chat.", cx),
        }
        cx.notify();
    }

    pub fn start_new(&mut self, cx: &mut Context<Self>) {
        self.pending_bot = None;
        self.set_chat_bots(None, Vec::new(), cx);
        self.sync_place(cx);
        // A new chat starts with the access last picked where it is (Chat or its project).
        if self.is_blank() {
            self.access = self.remembered_access();
            self.access_set = false;
        }
        self.load_remembered_access(false, cx);
        self.sync_composer(cx);
        self.reload_draft(0, cx);
        self.read_recovered(cx);
        self.reset_dictation(cx);
        self.load_agents(cx);
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            match net::retry_read(|| connection.load_default_runtime()).await? {
                Some(default) => Ok((runtime_choice(None, Some(default)).0, Vec::new())),
                None => net::retry_read(|| default_selection(&connection)).await,
            }
        });
        self.tasks.load = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                // Don't replace a model the user picked while the default was loading.
                if chat.epoch == epoch && chat.chat_id.is_none() && chat.runtime.is_none() {
                    if let Ok((runtime, models)) = result {
                        chat.runtime = runtime;
                        chat.load_default_models(models, cx);
                        chat.sync_composer(cx);
                    }
                }
            })
            .ok();
        }));
    }

    /// Opens or closes the right sidebar. Its files, terminal and subagents follow the chat shown.
    pub(crate) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        if self.sidebar_open && self.sidebar.is_none() {
            let session = self.session.clone();
            let side = cx.new(|cx| sidebar::ChatSidebar::new(session, cx));
            self._sidebar_events = Some(cx.subscribe(
                &side,
                |this, _, event: &sidebar::SidebarEvent, cx| match event {
                    sidebar::SidebarEvent::Quote(text) if this.sidebar_open => {
                        this.browser_quote = Some(text.clone());
                        cx.notify();
                    }
                    sidebar::SidebarEvent::Quote(_) => {}
                    sidebar::SidebarEvent::EditBot(id) => cx.emit(ChatEvent::EditBot(id.clone())),
                    sidebar::SidebarEvent::Place(event) => cx.emit(ChatEvent::Place(event.clone())),
                    sidebar::SidebarEvent::Close => {
                        this.sidebar_open = false;
                        this.sync_sidebar(cx);
                        this.composer
                            .update(cx, |composer, cx| composer.request_focus(cx));
                        cx.notify();
                    }
                },
            ));
            self.sidebar = Some(side);
            self.sync_place(cx);
        }
        if let Some(side) = &self.sidebar {
            side.update(cx, |side, cx| {
                if self.sidebar_open {
                    side.resume_browser(cx);
                    side.request_focus();
                } else {
                    side.pause_surface(cx);
                }
            });
        }
        if !self.sidebar_open {
            self.composer
                .update(cx, |composer, cx| composer.request_focus(cx));
        }
        self.sync_sidebar(cx);
        cx.notify();
    }

    /// A spawned-agent row's open action: the right panel's Subagents tab, on that agent.
    fn open_agent(&mut self, run_id: String, cx: &mut Context<Self>) {
        if !self.sidebar_open {
            self.toggle_sidebar(cx);
        }
        if let Some(side) = &self.sidebar {
            side.update(cx, |side, cx| side.open_subagent(run_id, cx));
        }
    }

    pub(crate) fn panel_tab_command(
        &mut self,
        command: crate::navigation::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(side) = self
            .sidebar
            .as_ref()
            .filter(|side| self.sidebar_open && side.read(cx).contains_focus(window, cx))
            .cloned()
        else {
            return false;
        };
        side.update(cx, |side, cx| side.tab_command(command, window, cx));
        true
    }

    pub(crate) fn panel_command(
        &mut self,
        command: crate::navigation::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::navigation::Command;
        use kanto_frontend_shared::presentation::subagent_bar::AgentMove;
        if command == Command::MainChat || command == Command::NextSubagent {
            self.move_subagent(
                if command == Command::MainChat {
                    AgentMove::Main
                } else {
                    AgentMove::Next
                },
                window,
                cx,
            );
            return;
        }
        if command.panel().is_some() {
            // Website and Editor keys act on the tab an open panel shows, and do nothing else.
            if let Some(side) = self.sidebar.as_ref().filter(|_| self.sidebar_open) {
                side.update(cx, |side, cx| side.page_command(command, window, cx));
            }
            return;
        }
        if !self.sidebar_open {
            self.toggle_sidebar(cx);
        }
        if let Some(side) = &self.sidebar {
            side.update(cx, |side, cx| match command {
                Command::AddressBar => side.focus_address(window, cx),
                Command::ShowSubagents => {
                    side.open_subagents(cx);
                    side.request_focus();
                }
                _ => unreachable!(),
            });
        }
    }

    /// What the open side panel shows, for the leader's Website and Editor groups.
    pub(crate) fn panel_shows(&self, cx: &gpui::App) -> Option<crate::navigation::PanelShows> {
        use crate::navigation::PanelShows;
        let side = self.sidebar.as_ref().filter(|_| self.sidebar_open)?;
        match side.read(cx).shown()? {
            sidebar::SidebarTab::Browser => Some(PanelShows::Website),
            sidebar::SidebarTab::Editor => Some(PanelShows::Editor),
            _ => None,
        }
    }

    /// Stops the terminal in the right sidebar, when the chat's tab closes.
    pub(crate) fn stop_terminal(&self, cx: &mut Context<Self>) {
        if let Some(side) = &self.sidebar {
            side.update(cx, |side, cx| side.stop_terminal(cx));
        }
    }

    /// A chat without a saved project works in its own scratch folder. The sidebar lists that folder,
    /// the one the composer's uploads go to.
    fn load_chat_folder(&self, chat_id: i64, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let epoch = self.epoch;
        let request = net::spawn(cx, async move {
            connection
                .prepare_chat_workspace(PrepareChatWorkspace {
                    operation_id: format!("files-{chat_id}"),
                    chat_id,
                })
                .await
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if let (Some(current), Ok(workspace)) = (chat.chat_id, result) {
                    if chat.epoch == epoch && current == chat_id && chat.folder.is_none() {
                        chat.folder = Some(workspace.directory_id);
                        chat.scratch = Some(workspace.path);
                        chat.sync_composer(cx);
                        chat.sync_sidebar(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Points the sidebar at the chat being shown.
    fn sync_sidebar(&self, cx: &mut Context<Self>) {
        if let Some(side) = &self.sidebar {
            let (chat_id, folder) = (self.chat_id, self.folder.clone());
            side.update(cx, |side, cx| {
                side.set_chat(chat_id, folder, cx);
                side.set_visible(self.sidebar_open && self.transcript_visible, cx);
            });
        }
    }

    pub fn open(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        if self.chat_id == Some(chat_id) {
            return;
        }
        self.leave_chat(cx);
        self.open_subagent_owner(chat_id, cx);
        self.load(chat_id, cx);
    }

    pub(crate) fn set_transcript_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.transcript_visible == visible {
            return;
        }
        self.transcript_visible = visible;
        self.sync_sidebar(cx);
        if !visible {
            self.tasks.return_to_chat = None;
            self.tasks.mark_seen = None;
            self.reveal_new = false;
            if let Some(index) = self.new_row.take() {
                self.list.splice(index..index + 1, 1);
            }
        } else if let Some(chat_id) = self.chat_id {
            self.failed_seen = None;
            if !self.loading && self.run.is_none() && (!self.project_ready || self.load_failed) {
                self.load(chat_id, cx);
                return;
            }
            self.reconcile_chat(cx);
        }
        self.load_branch(cx);
        cx.notify();
    }

    pub(crate) fn machine_reconnected(&mut self, cx: &mut Context<Self>) {
        self.tasks.mark_seen = None;
        self.failed_seen = None;
        self.reconcile_chat(cx);
        cx.notify();
    }

    pub(crate) fn current_chat_id(&self) -> Option<i64> {
        self.chat_id
    }

    /// Recheck a visible, idle transcript on activation and machine updates.
    pub(crate) fn reconcile_chat(&mut self, cx: &mut Context<Self>) {
        if self.transcript_visible {
            self.check_sign_in(cx);
        }
        let Some(chat_id) = self.chat_id else { return };
        if !self.transcript_visible {
            return;
        }
        if self.reconciliation_blocked() {
            self.reconcile_pending = true;
            return;
        }
        self.reconcile_pending = false;
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            if connection.active_run(chat_id).await?.is_some() {
                return Ok::<_, ClientError>((true, None));
            }
            let page = connection
                .transcript_page(TranscriptRequest {
                    chat_id,
                    before: None,
                    through: i64::MAX,
                    limit: 1,
                })
                .await?;
            Ok((false, page.entries.last().map(|entry| entry.message.id)))
        });
        self.tasks.return_to_chat = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |chat, cx| {
                if chat.epoch != epoch {
                    return;
                }
                chat.tasks.return_to_chat = None;
                if let Ok((active, tail)) = result {
                    if active
                        || tail != chat.installed_tail
                        || chat.installed_rows != chat.rows.len()
                    {
                        if chat.reconciliation_blocked() {
                            chat.reconcile_pending = true;
                        } else {
                            chat.load(chat_id, cx);
                        }
                    }
                }
                chat.reconcile_if_pending(cx);
                cx.notify();
            });
        }));
    }

    fn reconciliation_blocked(&self) -> bool {
        self.loading
            || self.load_failed
            || self.run.is_some()
            || self.tasks.return_to_chat.is_some()
            || self.tasks.completed.is_some()
            || self.sending()
            || self.project_changing()
    }

    fn reconcile_if_pending(&mut self, cx: &mut Context<Self>) {
        if self.reconcile_pending {
            self.reconcile_chat(cx);
        }
    }

    /// Show `chat_id` as loaded from the server. Replies to any earlier load or
    /// run in this view are ignored from now on.
    fn load(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        self.load_with_replay(chat_id, None, cx);
    }

    fn load_with_replay(
        &mut self,
        chat_id: i64,
        overflowed_run: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.cancel_worktree_selection();
        self.epoch += 1;
        self.tasks.worktrees = None;
        self.tasks.branch = None;
        let switching = self.chat_id != Some(chat_id);
        if !switching && self.project_changing() {
            self.project_reload_pending = true;
            return;
        }
        self.epoch += 1;
        self.project_reload_pending = false;
        self.chat_id = Some(chat_id);
        if switching {
            self.speed = SpeedVariant::Default;
            self.reset_dictation(cx);
            self.set_chat_bots(None, Vec::new(), cx);
            self.project_ready = false;
            self.folder = None;
            self.scratch = None;
            self.sync_sidebar(cx);
            self.rows.clear();
            self.stamps.clear();
            self.day_lines.clear();
            self.thumbnails.clear();
            self.deferred.clear();
            self.folds.clear();
            self.activity.clear();
            self.flipped_activity.clear();
            self.new_row = None;
            self.reveal_new = false;
            self.mark_after_render = None;
            self.list.reset(0);
            self.open_runs.clear();
            self.flipped_calls.clear();
            self.unfolded_outputs.clear();
            self.closed_reasoning.clear();
            self.reminders.clear();
            self.questions.clear();
            self.forms.clear();
            self.question_names.clear();
            self.refresh_question_slot(cx);
            self.older = None;
            self.installed_tail = None;
            self.installed_rows = 0;
            self.failed_seen = None;
            self.reconcile_pending = false;
            self.runtime = None;
            self.context_usage = None;
            self.project_id = None;
            self.project_name = None;
            self.project_made_by = None;
            self.folder = None;
            self.scratch = None;
            self.project_folder = None;
            self.worktree = None;
            self.worktrees = None;
            self.branch = None;
            self.last_reply.clear();
            self.access = crate::settings::prefs::current().access;
            self.model_sources.clear();
        }
        self.run = None;
        self.limit_menu = false;
        self.browser_quote = None;
        self.retry_turn = retry::RetryTurn::default();
        self.tasks.retry_read = None;
        self.tasks.retry_send = None;
        self.limit_saving = false;
        self.limit_accounts = None;
        self.tasks.limit_read = None;
        self.tasks.limit_choices = None;
        self.tasks.activity_clock = None;
        self.relayout_folds();
        self.loading_older = false;
        self.loading = true;
        self.load_failed = false;
        self.tasks.mark_seen = None;
        self.sync_sidebar(cx);
        self.model_catalog = ModelCatalogStatus::Idle;
        // A send still in flight finishes in the background; if it failed, its
        // text goes back into that chat's draft.
        self.tasks.load = None;
        self.tasks.return_to_chat = None;
        self.tasks.completed = None;
        self.tasks.agents = None;
        self.agents_loading = false;
        self.tasks.stream = None;
        self.tasks.older = None;
        self.tasks.models.clear();
        self.reading_message = None;
        if switching {
            let text = self
                .drafts
                .get(&chat_id)
                .map(|draft| draft.text.clone())
                .unwrap_or_default();
            self.composer
                .update(cx, |composer, cx| composer.set_text(&text, cx));
        }
        self.sync_composer(cx);

        // A project change started on a previous visit can still commit. Its
        // completion starts this load with a fresh project snapshot.
        if self.project_changing() {
            cx.notify();
            return;
        }
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            net::retry_read(|| load_chat(connection.clone(), chat_id)).await
        });
        self.tasks.load = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch == epoch {
                    chat.on_loaded(result, overflowed_run, cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Read the starter's face and the composer recipient's name from the same bot roster.
    fn set_chat_bots(
        &mut self,
        started_by: Option<String>,
        bot_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.started_by == started_by && self.bot_ids == bot_ids {
            return;
        }
        let lead = bot_ids.first().cloned();
        self.started_by = started_by.clone();
        self.bot_ids = bot_ids;
        self.starter = None;
        self.lead_bot_name = None;
        self.sync_place(cx);
        self.chat_bots_read = (started_by.is_some() || lead.is_some()).then(|| {
            let connection = self.session.connection.clone();
            net::run_owned(
                cx,
                async move { connection.bots().await },
                move |chat: &mut Self, result, cx| {
                    if chat.started_by != started_by || chat.bot_ids.first() != lead.as_ref() {
                        return;
                    }
                    chat.chat_bots_read = None;
                    if let Ok(bots) = result {
                        chat.lead_bot_name = lead
                            .as_ref()
                            .and_then(|id| bots.iter().find(|bot| &bot.id == id))
                            .map(|bot| bot.name.clone());
                        chat.starter = started_by
                            .as_ref()
                            .and_then(|id| bots.into_iter().find(|bot| &bot.id == id));
                        chat.sync_composer(cx);
                        cx.notify();
                    }
                },
            )
        });
    }

    /// The starter, when it sent this message.
    pub(super) fn said_by(&self, bot: Option<&str>) -> Option<&kanto_contracts::bots::Bot> {
        self.starter
            .as_ref()
            .filter(|starter| bot == Some(starter.id.as_str()))
    }

    fn on_loaded(
        &mut self,
        result: Result<Loaded, ClientError>,
        overflowed_run: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.loading = false;
        let Some(chat_id) = self.chat_id else { return };
        match result {
            Ok(loaded) => {
                self.set_chat_bots(
                    loaded.page.started_by.clone(),
                    loaded.page.bot_ids.clone(),
                    cx,
                );
                let TranscriptPage {
                    mut entries,
                    next_before,
                    project,
                    seen_through,
                    ..
                } = loaded.page;
                let (record, directory) = project.map_or((None, None), |selection| {
                    (selection.record, selection.directory)
                });
                self.project_ready = true;
                self.project_id = record.as_ref().map(|record| record.id);
                self.project_made_by = record.as_ref().and_then(|record| record.made_by.clone());
                self.project_name = record.map(|record| record.title);
                self.project_folder = directory
                    .as_ref()
                    .map(|directory| (directory.id.clone(), directory.path.clone()));
                self.folder = directory.map(|directory| directory.id);
                self.worktrees = None;
                self.worktree = self
                    .project_folder
                    .as_ref()
                    .and(loaded.chat_runtime.as_ref())
                    .and_then(|runtime| runtime.worktree.clone());
                if self.folder.is_none() && self.project_id.is_none() {
                    self.load_chat_folder(chat_id, cx);
                }
                self.sync_sidebar(cx);
                entries.sort_by_key(|entry| entry.message.id);
                let position = (!self.rows.is_empty()).then(|| self.list.logical_scroll_top());
                self.open_runs.clear();
                self.flipped_activity.clear();
                self.flipped_calls.clear();
                self.unfolded_outputs.clear();
                self.closed_reasoning.clear();
                self.reminders.clear();
                self.answer_pick.borrow_mut().take();
                (self.rows, self.new_row, self.deferred, self.stamps) =
                    opening_rows(&entries, seen_through);
                self.reveal_new = self.new_row.is_some();
                self.installed_tail = entries.last().map(|entry| entry.message.id);
                self.installed_rows = self.rows.len();
                // A kept signed-out message: its line offers Retry once the account is back.
                self.check_sign_in(cx);
                self.mark_after_render = self
                    .installed_tail
                    .filter(|&last| seen_through.is_none_or(|seen| seen < last));
                self.load_thumbnails(0..self.rows.len(), cx);
                self.older = next_before;
                self.through = loaded.through;
                self.activity
                    .resize(self.rows.len(), ActivityRow::default());
                self.list.reset(self.rows.len());
                self.relayout_folds();
                if let Some(position) = position {
                    self.list.scroll_to(position);
                }
                let (mut runtime, access) =
                    runtime_choice(loaded.chat_runtime, loaded.default_runtime);
                if let Some(next) = runtime.as_mut() {
                    if let Some(label) = self
                        .models()
                        .find(|model| {
                            model.matches_runtime(
                                &next.provider_id,
                                &next.model_id,
                                next.model_selection.as_ref(),
                            )
                        })
                        .map(|model| &model.label)
                        .or_else(|| {
                            self.runtime
                                .as_ref()
                                .filter(|current| {
                                    current.provider_id == next.provider_id
                                        && current.model_id == next.model_id
                                        && current.model_selection == next.model_selection
                                })
                                .map(|current| &current.model_label)
                        })
                    {
                        next.model_label.clone_from(label);
                    }
                }
                self.runtime = runtime;
                self.context_usage = loaded.context_usage;
                self.access = access.unwrap_or_default();
                self.access_set = access.is_some();
                self.load_agents(cx);
                self.load_branch(cx);
                self.load_last_reply(cx);
                // The catalog gives the model its display name and tells which efforts it offers.
                self.load_models(cx);
                self.apply_draft(chat_id, loaded.draft, cx);
                if let Some(active) = loaded.active {
                    let skip_replay = overflowed_run.as_deref() == Some(active.run_id.as_str());
                    self.resume_run(active, skip_replay, cx);
                } else if self.limit_notice().is_some() {
                    self.read_limit(true, cx);
                    self.start_limit_clock(cx);
                } else if let Some(failure) = entries
                    .iter()
                    .rev()
                    .take_while(|entry| entry.message.role != "user")
                    .find(|entry| entry.failed_run.is_some())
                {
                    self.find_retry(None, Some(failure), cx);
                }
            }
            Err(_) => self.load_failed = true,
        }
        self.reconcile_if_pending(cx);
        self.sync_composer(cx);
        cx.notify();
    }

    /// Follow a run that is still going: replay its unfinished tail and keep streaming.
    fn resume_run(&mut self, active: ActiveAgentRun, skip_replay: bool, cx: &mut Context<Self>) {
        // After an overflow, show canonical history and follow new events.
        let after = if skip_replay {
            active.snapshot_sequence
        } else {
            active.replay_after
        };
        // Calls already shown from the transcript are bound to their rows, so the
        // replayed results update those calls instead of adding new ones.
        let mut projection = RunProjection::new(active.chat_id);
        let mut live_rows = Vec::new();
        let mut settled_tools = std::collections::HashSet::new();
        // Only the live turn can be replayed. Older rows keep the call ids they had.
        let turn_start = rows::live_turn_start(&self.rows);
        for (row_index, row) in self.rows.iter().enumerate().skip(turn_start) {
            if let Row::Tool(tool) = row {
                let index = projection.restore_tool(tool.clone(), tool.details.clone(), true);
                if index == live_rows.len() {
                    if !tool.status.is_running() {
                        settled_tools.insert(tool.id.clone());
                    }
                    live_rows.push(row_index);
                }
            }
        }
        self.run = Some(ActiveRun {
            run_id: active.run_id.clone(),
            clock: None,
            cancel_pending: false,
            retry: None,
            after,
            projection,
            live_rows,
            cancel_requested: active.status == kanto_contracts::runs::RunLifecycleState::Cancelling,
            replay: replay::Replay::new(active.snapshot_sequence),
            skipped_replay: skip_replay,
        });
        for question in active.pending_questions {
            self.remember_question_name(&question);
            self.on_question_update(question, cx);
        }
        self.relayout_folds();
        self.start_activity_clock(&active.run_id, cx);
        self.start_stream(active.run_id, after, cx);
    }

    /// Anchor the serving machine's elapsed time to a local monotonic clock.
    fn start_activity_clock(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        let run_id = run_id.to_owned();
        let wanted = run_id.clone();
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let elapsed = connection.inspect_run(&wanted).await.ok()??.elapsed_ms?;
            let elapsed = elapsed.min(kanto_contracts::runs::MAX_LIVE_ELAPSED_MS);
            Some((Duration::from_millis(elapsed), Instant::now()))
        });
        self.tasks.activity_clock = Some(cx.spawn(async move |this, cx| {
            let Some(clock) = request.await else { return };
            while this
                .update(cx, |chat, cx| {
                    if chat.epoch != epoch {
                        return false;
                    }
                    let Some(run) = chat.run.as_mut().filter(|run| run.run_id == run_id) else {
                        return false;
                    };
                    run.clock = Some(clock);
                    if chat.transcript_visible {
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false)
            {
                Timer::after(Duration::from_secs(1)).await;
            }
        }));
    }

    fn limit_notice(&self) -> Option<(usize, Option<&str>, &UsageLimitResume)> {
        if self.run.is_some() || self.loading {
            return None;
        }
        let index = self.rows.len().checked_sub(1)?;
        match &self.rows[index] {
            Row::UsageLimit { run_id, state } => Some((index, run_id.as_deref(), state)),
            _ => None,
        }
    }

    fn current_limit(&self) -> Option<(usize, Option<&str>, &UsageLimitResume)> {
        self.limit_notice().filter(|(_, _, state)| state.can_resume)
    }

    fn start_limit_clock(&mut self, cx: &mut Context<Self>) {
        self.tasks.activity_clock = Some(cx.spawn(async move |this, cx| {
            while this
                .update(cx, |chat, cx| {
                    let Some((_, _, state)) = chat.limit_notice() else {
                        return false;
                    };
                    if state.resumed.is_some() {
                        return false;
                    }
                    let RunStop::UsageLimit { resets_at, .. } = state.stop;
                    if chat.transcript_visible {
                        cx.notify();
                    }
                    resets_at.is_some_and(|at| at > unix_seconds())
                })
                .unwrap_or(false)
            {
                Timer::after(Duration::from_secs(1)).await;
            }
        }));
    }

    /// Follow a continuation announced by the machine's existing push stream.
    pub(crate) fn limit_successor_announced(&mut self, cx: &mut Context<Self>) {
        if self.tasks.limit_read.is_none() {
            self.read_limit(true, cx);
        }
    }

    pub(crate) fn limit_run_changed(&mut self, run_id: &str, cx: &mut Context<Self>) {
        if self
            .limit_notice()
            .is_some_and(|(_, id, _)| id == Some(run_id))
        {
            // A read already in flight may have started before the change.
            self.read_limit(true, cx);
        }
    }

    fn read_limit(&mut self, follow: bool, cx: &mut Context<Self>) {
        let (Some(chat_id), Some((_, run_id, state))) = (self.chat_id, self.limit_notice()) else {
            return;
        };
        if self.limit_saving || state.resumed.is_some() {
            return;
        }
        let Some(run_id) = run_id.map(str::to_owned) else {
            return;
        };
        let stop = state.stop.clone();
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let inspection = connection.inspect_run(&run_id).await.ok()??;
            let state = inspection.usage_limit?;
            (inspection.chat_id == chat_id && state.stop == stop).then_some((
                run_id,
                state,
                inspection.latest_continuation_run_id,
            ))
        });
        self.tasks.limit_read = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if epoch != chat.epoch {
                    return;
                }
                chat.tasks.limit_read = None;
                let Some((index, current_id, current)) = chat.limit_notice() else {
                    return;
                };
                if let Some((run_id, state, successor)) = result {
                    if chat.limit_saving
                        || current_id.is_some_and(|id| id != run_id.as_str())
                        || current.stop != state.stop
                    {
                        return;
                    }
                    let resumed = state.resumed.is_some();
                    let can_resume = state.can_resume;
                    chat.replace_row(
                        index,
                        Row::UsageLimit {
                            run_id: Some(run_id),
                            state,
                        },
                    );
                    if !can_resume {
                        chat.dismiss_limit_menu(cx);
                    }
                    if let Some(successor) = successor.filter(|_| resumed && follow) {
                        chat.follow_fresh_run(successor, cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn dismiss_limit_menu(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.limit_menu) {
            self.tasks.limit_choices = None;
            cx.notify();
        }
    }

    fn open_limit_menu(&mut self, cx: &mut Context<Self>) {
        let Some((_, Some(_), state)) = self.current_limit() else {
            return;
        };
        if self.limit_saving || self.sending() {
            return;
        }
        let RunStop::UsageLimit {
            provider,
            account_id,
            ..
        } = &state.stop;
        let (provider, account_id) = (provider.clone(), account_id.clone());
        self.limit_menu = true;
        self.limit_accounts = None;
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            net::retry_read(|| async {
                connection.list_provider_accounts(provider.clone()).await
                    .map(|accounts| accounts.into_iter()
                        .filter(|account| account.id != account_id &&
                            kanto_frontend_shared::presentation::runtime_selection::is_ready(account))
                        .collect())
            }).await
        });
        self.tasks.limit_choices = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch == epoch && chat.limit_menu {
                    chat.limit_accounts = result.ok();
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Toggle the reset timer or continue the stopped turn on the chosen account.
    fn change_limit(&mut self, account: Option<String>, cx: &mut Context<Self>) {
        let Some((index, Some(run_id), state)) = self.current_limit() else {
            return;
        };
        if self.limit_saving || self.sending() {
            return;
        }
        let (run_id, mut state) = (run_id.to_owned(), state.clone());
        let expected = run_id.clone();
        let epoch = self.epoch;
        self.limit_saving = true;
        self.dismiss_limit_menu(cx);
        self.tasks.limit_read = None;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let successor = if let Some(account) = account {
                let started = connection.resume_run(&run_id, &account).await?;
                // The admission is already committed; reading the label must not turn a
                // successful continuation into a write error.
                if let Ok(Some(inspection)) = connection.inspect_run(&run_id).await {
                    if let Some(saved) = inspection.usage_limit {
                        state = saved;
                    }
                }
                Some(started.run_id)
            } else {
                state = connection
                    .set_resume_at_reset(&run_id, !state.resume_at_reset)
                    .await?;
                None
            };
            Ok::<_, ClientError>((run_id, state, successor))
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch != epoch {
                    return;
                }
                chat.limit_saving = false;
                // Older pages may have been prepended while the write was in flight.
                chat.sync_composer(cx);
                let Some((index, Some(current), _)) = chat.current_limit() else {
                    chat.reconcile_if_pending(cx);
                    return;
                };
                if current != expected {
                    chat.reconcile_if_pending(cx);
                    return;
                }
                match result {
                    Ok((run_id, state, successor)) => {
                        chat.replace_row(
                            index,
                            Row::UsageLimit {
                                run_id: Some(run_id),
                                state,
                            },
                        );
                        if let Some(successor) = successor {
                            chat.follow_fresh_run(successor, cx);
                        } else {
                            // The run may have changed on another client during the save.
                            chat.read_limit(true, cx);
                        }
                    }
                    Err(_) => {
                        crate::toast::show(LIMIT_SAVE_FAILURE, cx);
                        chat.list.splice(index..index + 1, 1);
                        chat.read_limit(true, cx);
                    }
                }
                chat.reconcile_if_pending(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        self.list.splice(index..index + 1, 1);
        self.sync_composer(cx);
        cx.notify();
    }

    fn follow_fresh_run(&mut self, run_id: String, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id else { return };
        self.run = Some(ActiveRun {
            run_id: run_id.clone(),
            clock: None,
            cancel_pending: false,
            retry: None,
            after: 0,
            projection: RunProjection::new(chat_id),
            live_rows: Vec::new(),
            cancel_requested: false,
            replay: replay::Replay::default(),
            skipped_replay: false,
        });
        self.relayout_folds();
        self.sync_composer(cx);
        self.start_activity_clock(&run_id, cx);
        self.start_stream(run_id, 0, cx);
    }

    fn start_stream(&mut self, run_id: String, after: i64, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let (mut sender, mut receiver) = futures_channel::mpsc::channel::<SequencedAgentEvent>(32);
        // Reading happens on tokio; the sender side ends when the stream does.
        let expected = run_id.clone();
        let request = net::spawn(cx, async move {
            let mut events = connection.subscribe_run(&run_id, after).await?;
            while let Some(event) = RunEvents::next(&mut events).await? {
                if sender.send(event).await.is_err() {
                    break;
                }
            }
            Ok::<(), ClientError>(())
        });
        self.tasks.stream = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = receiver.next().await {
                // Everything already waiting is applied together: one layout pass per batch.
                let mut batch = vec![first];
                while batch.len() < 16 {
                    let Ok(more) = receiver.try_recv() else { break };
                    batch.push(more);
                }
                let keep_going = this
                    .update(cx, |chat, cx| chat.apply_events(epoch, batch, cx))
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1))
                    .await;
            }
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.run.as_ref().is_some_and(|run| run.run_id == expected) {
                    chat.on_stream_closed(epoch, result, cx);
                }
            })
            .ok();
        }));
    }

    fn apply_events(
        &mut self,
        epoch: u64,
        batch: Vec<SequencedAgentEvent>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.epoch != epoch {
            return false;
        }
        let Some(mut run) = self.run.take() else {
            return false;
        };
        // Reasoning the transcript already shows is left out of the replay.
        let mut events = Vec::new();
        for frame in batch {
            if frame.sequence <= run.after {
                continue;
            }
            run.after = frame.sequence;
            match run.replay.push(frame) {
                Ok(projected) => events.extend(projected),
                Err(_) => {
                    if let Some(chat_id) = self.chat_id {
                        self.load_with_replay(chat_id, Some(run.run_id), cx);
                    }
                    return false;
                }
            }
        }
        let workers_changed = events.iter().any(|event| {
            matches!(
                event,
                AgentEvent::ChildRunStarted { .. }
                    | AgentEvent::ChildRunProgress { .. }
                    | AgentEvent::ChildRunCompleted { .. }
            )
        });
        let ended = self.apply_run_events(&mut run, events, cx);
        if workers_changed || ended {
            if let Some(sidebar) = &self.sidebar {
                sidebar.update(cx, |sidebar, cx| sidebar.workers_changed(cx));
            }
        }
        if !ended {
            self.run = Some(run);
        } else if let Some(chat_id) = self.chat_id {
            if run.skipped_replay {
                // Canonical history now has the complete answer, even if no
                // answer delta arrived after the snapshot we skipped.
                self.load(chat_id, cx);
                return false;
            }
            self.tasks.activity_clock = None;
            if self.limit_notice().is_some() {
                self.start_limit_clock(cx);
                self.limit_run_changed(&run.run_id, cx);
            }
            self.refresh_completed_messages(chat_id, run.run_id, cx);
            // The agent may have switched branches, and the reply has new figures.
            self.load_branch(cx);
            self.load_last_reply(cx);
        }
        self.relayout_folds();
        self.sync_composer(cx);
        cx.notify();
        !ended
    }

    /// Confirm the streamed rows against this run's stored transcript before marking them seen.
    fn refresh_completed_messages(&mut self, chat_id: i64, run_id: String, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let installed_tail = self.installed_tail;
        let live = &self.rows[self.installed_rows..];
        let count = live.len();
        let answers: Vec<_> = live
            .iter()
            .filter_map(|row| match row {
                Row::Assistant { text, .. } => Some((text.chars().count() as u64, text.clone())),
                _ => None,
            })
            .collect();
        let request = net::spawn(cx, async move {
            let run = net::retry_read(|| connection.inspect_run(&run_id))
                .await?
                .filter(|run| run.chat_id == chat_id && !run.status.is_active())
                .ok_or(ClientError::InvalidResponse)?;
            let Some(through) = run.settled_through else {
                return Ok(None);
            };
            let mut entries = Vec::new();
            let mut before = None;
            let limit = count
                .saturating_add(usize::from(PAGE_SIZE))
                .min(MAX_OPEN_ENTRIES);
            loop {
                let page = net::retry_read(|| {
                    connection.transcript_page(TranscriptRequest {
                        chat_id,
                        before,
                        through,
                        limit: PAGE_SIZE,
                    })
                })
                .await?;
                let reached_tail = page.entries.first().is_some_and(|entry| {
                    installed_tail.is_some_and(|tail| entry.message.id <= tail)
                });
                entries.extend(page.entries);
                before = page.next_before;
                if reached_tail || before.is_none() {
                    break;
                }
                if entries.len() >= limit {
                    return Ok(None);
                }
            }
            if installed_tail.is_some_and(|tail| !entries.iter().any(|e| e.message.id == tail)) {
                // A retry can hide the old terminal row, not just append new rows.
                return Ok(None);
            }
            entries.retain(|entry| installed_tail.is_none_or(|tail| entry.message.id > tail));
            if entries.iter().any(|entry| entry.message.steered) {
                // Steering from another client is not rendered by this stream.
                return Ok(None);
            }
            let connection = &connection;
            for entry in &mut entries {
                let original = &*entry;
                if original.message.role == "assistant"
                    && answers.iter().any(|(len, text)| {
                        *len == original.content_chars
                            && text.starts_with(original.message.content.as_str())
                    })
                {
                    // Retry just this body, not the pages already read. Never replace
                    // an answer on screen with a partial read.
                    if let Ok(hydrated) = net::retry_read(|| {
                        let mut hydrated = original.clone();
                        async move {
                            connection
                                .hydrate_transcript_entry(chat_id, &mut hydrated)
                                .await?;
                            Ok(hydrated)
                        }
                    })
                    .await
                    {
                        *entry = hydrated;
                    }
                }
            }
            entries.sort_by_key(|entry| entry.message.id);
            let last = entries.last().map(|entry| entry.message.id);
            let (stored, _, _, stamps) = opening_rows(&entries, None);
            let failure = entries
                .into_iter()
                .rev()
                .take_while(|entry| entry.message.role != "user")
                .find(|entry| entry.failed_run.is_some());
            Ok::<_, ClientError>(Some((last, stored, stamps, failure)))
        });
        self.tasks.completed = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch != epoch || chat.chat_id != Some(chat_id) {
                    return;
                }
                chat.tasks.completed = None;
                if let Ok(Some((last, stored, stamps, failure))) = result {
                    if chat.confirm_completed_rows(count, stored, stamps) {
                        chat.installed_tail = chat.installed_tail.max(last);
                        chat.mark_after_render = chat.mark_after_render.max(last);
                        if let Some(failure) = failure.as_ref() {
                            chat.find_retry(None, Some(failure), cx);
                        }
                    } else {
                        chat.reconcile_pending = true;
                    }
                } else {
                    chat.reconcile_pending = true;
                }
                chat.reconcile_if_pending(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn confirm_completed_rows(
        &mut self,
        count: usize,
        stored: Vec<Row>,
        stamps: Vec<rows::Stamp>,
    ) -> bool {
        // Older pages shift installed_rows; later sends may append after this range.
        let start = self.installed_rows;
        let Some(live) = self.rows.get(start..start + count) else {
            return false;
        };
        let matches = live.len() == stored.len()
            && live
                .iter()
                .zip(&stored)
                .all(|(live, saved)| match (live, saved) {
                    (
                        Row::Assistant { text: live, id },
                        Row::Assistant {
                            text: saved,
                            id: saved_id,
                        },
                    ) => live == saved && id.is_none_or(|id| Some(id) == *saved_id),
                    (Row::Tool(live), Row::Tool(saved)) => {
                        live.id == saved.id && live.status == saved.status
                    }
                    _ => live == saved,
                });
        if !matches {
            return false;
        }
        for (offset, row) in stored.into_iter().enumerate() {
            if matches!(&row, Row::Assistant { .. }) {
                self.replace_row(start + offset, row);
            }
        }
        // The saved times and reply bots replace the live guesses.
        if let Some(live) = self.stamps.get_mut(start..start + count) {
            live.clone_from_slice(&stamps);
        }
        self.installed_rows += count;
        self.relayout_folds();
        true
    }

    /// Apply a run's events, in order, to its projection and the rows. Returns
    /// true when one of them ends the run.
    fn apply_run_events(
        &mut self,
        run: &mut ActiveRun,
        events: Vec<AgentEvent>,
        cx: &mut Context<Self>,
    ) -> bool {
        for event in events {
            // Diagnostics are not assistant prose or lifecycle events. The typed
            // ending supplies the visible notice and final tool states.
            let event = match event {
                AgentEvent::Error { .. } => continue,
                AgentEvent::RunFailed {
                    stop, user_started, ..
                } => AgentEvent::RunFailed {
                    message: RUN_FAILURE.to_owned(),
                    stop,
                    user_started,
                },
                AgentEvent::RunInterrupted { .. } => AgentEvent::RunInterrupted {
                    message: RUN_FAILURE.to_owned(),
                },
                event => event,
            };
            match &event {
                AgentEvent::QuestionUpdated { question } => {
                    if question.run_id == run.run_id {
                        self.remember_question_name(question);
                    }
                    self.on_question_update(question.clone(), cx);
                }
                AgentEvent::CancellationRequested => run.cancel_requested = true,
                AgentEvent::ModelUnavailable { model_id, .. } => {
                    self.model_unavailable = Some(self.model_name(model_id));
                }
                _ => {}
            }
            // Desktop draws the typed stop below, not the shared projection's
            // fallback assistant sentence for readers without a notice row.
            let update = if let AgentEvent::RunFailed {
                stop: Some(_),
                user_started,
                ..
            } = &event
            {
                run.projection.apply(&AgentEvent::RunFailed {
                    message: RUN_FAILURE.into(),
                    stop: None,
                    user_started: *user_started,
                })
            } else {
                run.projection.apply(&event)
            };
            match (&update.progress, &event) {
                (
                    Some(RunProgress::Retry(_)),
                    AgentEvent::RetryScheduled {
                        attempt,
                        max,
                        delay_ms,
                        ..
                    },
                ) => {
                    run.retry = Some(rows::Retry::new(*attempt, *max, *delay_ms));
                }
                _ if update.activity_changed
                    || matches!(event, AgentEvent::RetryScheduled { .. }) =>
                {
                    run.retry = None;
                }
                _ => {}
            }
            if update.context_usage_changed {
                self.context_usage = run.projection.context_usage.clone();
            }
            self.sync_messages(&update.messages, &run.projection, &mut run.live_rows);
            if matches!(event, AgentEvent::RunCancelled { .. }) {
                // The shared projection ends cancellation with a synthetic message.
                if let Some(&index) = run.live_rows.last() {
                    self.replace_row(index, Row::Notice("Stopped.".into()));
                }
            }
            if update.ending.is_some() {
                self.tasks.retry_read = None;
                match event {
                    AgentEvent::RunFailed {
                        stop: Some(stop),
                        user_started: true,
                        ..
                    } => {
                        self.push_row(Row::UsageLimit {
                            run_id: Some(run.run_id.clone()),
                            state: UsageLimitResume {
                                stop,
                                can_resume: false,
                                resume_at_reset: false,
                                resumed: None,
                            },
                        });
                    }
                    AgentEvent::RunFailed {
                        stop: None,
                        user_started,
                        ..
                    } => {
                        self.retry_turn = retry::RetryTurn::default();
                        self.push_row(Row::Failed(None));
                        self.find_retry(user_started.then_some(run.run_id.as_str()), None, cx);
                    }
                    AgentEvent::RunInterrupted { .. } => {
                        self.retry_turn = retry::RetryTurn::default();
                        self.push_row(Row::Failed(None));
                    }
                    _ => {}
                }
                return true;
            }
        }
        false
    }

    /// Apply projection changes to the rows. Each projection message keeps its
    /// row, so a change re-measures only that row.
    fn sync_messages(
        &mut self,
        changes: &[MessageChange],
        projection: &RunProjection,
        live_rows: &mut Vec<usize>,
    ) {
        for change in changes {
            match change {
                MessageChange::Added { index, .. }
                | MessageChange::Appended { index, .. }
                | MessageChange::Completed(index)
                | MessageChange::Paused(index)
                | MessageChange::Promoted(index)
                | MessageChange::ToolChanged(index) => {
                    self.sync_message(projection, live_rows, *index);
                }
                MessageChange::Flush => {
                    for index in 0..projection.messages.len() {
                        self.sync_message(projection, live_rows, index);
                    }
                }
            }
        }
    }

    fn sync_message(
        &mut self,
        projection: &RunProjection,
        live_rows: &mut Vec<usize>,
        index: usize,
    ) {
        let Some(message) = projection.messages.get(index) else {
            return;
        };
        let row = row_from_message(message);
        match live_rows.get(index).copied() {
            Some(row_index) => self.replace_row(row_index, row),
            None if index == live_rows.len() => {
                live_rows.push(self.rows.len());
                self.push_row(row);
            }
            None => {}
        }
    }

    fn on_stream_closed(
        &mut self,
        epoch: u64,
        result: Result<(), ClientError>,
        cx: &mut Context<Self>,
    ) {
        if self.epoch != epoch {
            return;
        }
        let Some(run) = self.run.as_ref() else { return };
        let run_id = run.run_id.clone();
        let after = run.after;
        if result.as_ref().is_err_and(ClientError::definitely_rejected) {
            self.run_unavailable(cx);
            return;
        }
        let connection = self.session.connection.clone();
        let wanted = run_id.clone();
        let request = net::spawn(cx, async move { connection.inspect_run(&wanted).await });
        self.tasks.stream = Some(cx.spawn(async move |this, cx| {
            let inspection = request.await;
            Timer::after(Duration::from_secs(1)).await;
            this.update(cx, |chat, cx| {
                if chat.epoch != epoch || !chat.run.as_ref().is_some_and(|run| run.run_id == run_id)
                {
                    return;
                }
                match inspection {
                    Ok(None) => chat.run_unavailable(cx),
                    Err(error) if error.definitely_rejected() => chat.run_unavailable(cx),
                    Ok(Some(run)) if !run.status.is_active() && run.last_sequence <= after => {
                        if let Some(chat_id) = chat.chat_id {
                            chat.load(chat_id, cx);
                        }
                    }
                    _ => chat.start_stream(run_id, after, cx),
                }
            })
            .ok();
        }));
    }

    fn run_unavailable(&mut self, cx: &mut Context<Self>) {
        self.run = None;
        self.tasks.activity_clock = None;
        self.load_failed = true;
        self.relayout_folds();
        self.sync_composer(cx);
        cx.notify();
    }

    fn on_composer_event(&mut self, event: ComposerEvent, cx: &mut Context<Self>) {
        match event {
            ComposerEvent::Edited => self.on_edited(cx),
            ComposerEvent::ArmSubagents => self.arm_subagents(cx),
            ComposerEvent::RecallPrompt { older } => {
                let prompts = self.rows.iter().rev().filter_map(|row| match row {
                    Row::User { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
                    _ => None,
                });
                self.composer.update(cx, |composer, cx| {
                    composer.recall_prompt(older, prompts, cx)
                });
            }
            ComposerEvent::Submit => self.send(cx),
            ComposerEvent::AnswerQuestion => self.answer_current_question(cx),
            ComposerEvent::Stop => self.stop(cx),
            ComposerEvent::Access(scope) => self.set_access(scope, cx),
            ComposerEvent::ProjectsOpened => {
                if !self.loading && !self.project_ready {
                    if let Some(chat_id) = self.chat_id {
                        self.load(chat_id, cx);
                    }
                }
                self.load_projects(cx);
                self.load_temp_folder(cx);
            }
            ComposerEvent::Project(target) => self.select_project(target, cx),
            ComposerEvent::NewChatIn(target) => cx.emit(ChatEvent::NewChatIn(target)),
            ComposerEvent::AddProject => cx.emit(ChatEvent::AddProject),
            ComposerEvent::WorktreesOpened => self.load_worktrees(cx),
            ComposerEvent::Worktree(path) => self.select_worktree(path, cx),
            ComposerEvent::NewWorktree(branch) => self.new_worktree(branch, cx),
            ComposerEvent::CategoryOpened(Category::Agent) => self.load_agents(cx),
            ComposerEvent::CategoryOpened(Category::Model | Category::Effort) => {
                self.load_models(cx)
            }
            ComposerEvent::Agent(agent_id) => self.set_agent(agent_id, cx),
            ComposerEvent::Effort(label) => self.set_effort(label, cx),
            ComposerEvent::Speed(speed) => {
                self.speed = speed;
                self.sync_composer(cx);
            }
            ComposerEvent::Model(selection) => self.set_model(selection, cx),
            // A chat's picker lists no "Chat's model" row.
            ComposerEvent::InheritModel => {}
            ComposerEvent::UploadFiles => self.choose_files(cx),
            ComposerEvent::PasteFiles(saved) => self.paste_files(saved, cx),
            ComposerEvent::SavedFiles => {
                if self.may_attach(cx) {
                    cx.emit(ChatEvent::SavedFiles(self.chat_id));
                }
            }
            ComposerEvent::RemoveAttachment(key) => self.remove_attachment(key, cx),
            ComposerEvent::Call => cx.emit(ChatEvent::Call),
            ComposerEvent::Dictate => self.toggle_dictation(cx),
            ComposerEvent::DictationDone => self.finish_dictation(cx),
            ComposerEvent::DictationCancel => self.cancel_dictation(cx),
            ComposerEvent::RecoveredDrafts => self.open_recovery(cx),
        }
    }

    /// The project the open chat is in, whose folder holds its files.
    /// A link in the chat text was chosen. Only the app's own editor links act.
    pub(crate) fn open_link(&mut self, link: EditorLink, cx: &mut Context<Self>) {
        cx.emit(ChatEvent::OpenEditor(link));
    }

    pub(crate) fn project_id(&self) -> Option<i64> {
        self.project_id
    }

    /// Send the composer text as a new run. The draft is saved first, then the
    /// run consumes that exact saved draft.
    fn send(&mut self, cx: &mut Context<Self>) {
        if self.run.is_some()
            || self.loading
            || self.sending()
            || self.creating
            || self.project_changing()
            || self.load_failed
        {
            return;
        }
        let text = self.composer.read(cx).text(cx);
        if text.len() > MAX_COMPOSER_DRAFT_BYTES {
            crate::toast::show(DRAFT_TOO_LONG, cx);
            return;
        }
        if let Some(command) = kanto_frontend_shared::commands::goal::parse(&text) {
            self.apply_goal(text, command, cx);
            return;
        }
        let chips = self.chips();
        // A file still moving, or one whose upload failed, holds the send.
        if attachments::blocks_send(chips) {
            return;
        }
        let attachment_ids = attachments::stored_ids(chips);
        if text.trim().is_empty() && attachment_ids.is_empty() {
            return;
        }
        let Some(runtime) = self.runtime.clone() else {
            crate::toast::show("Choose a model before sending.", cx);
            return;
        };
        let chat_id = self.chat_id.unwrap_or(0);
        if !self.drafts.get(&chat_id).is_some_and(|draft| draft.loaded) {
            if chat_id == 0 {
                self.set_draft_text(0, text, cx);
                self.reload_draft(0, cx);
            }
            crate::toast::show("This chat is still loading.", cx);
            return;
        }
        if self.first_send_waits_for_access(cx) {
            return;
        }
        // The message stays in the editor until the daemon accepts it, so a refusal never
        // clears and refills the composer.
        if chat_id == 0 || self.drafts[&chat_id].text != text {
            self.set_draft_text(chat_id, text.clone(), cx);
        }
        let pending = self.send_intent(chat_id, text, attachment_ids, runtime, self.epoch);
        self.send_to(pending, cx);
    }

    fn apply_goal(
        &mut self,
        text: String,
        command: kanto_frontend_shared::commands::goal::GoalCommand,
        cx: &mut Context<Self>,
    ) {
        use kanto_frontend_shared::commands::goal::GoalCommand;
        if attachments::blocks_send(self.chips()) {
            return;
        }
        if !command.has_required_model(
            self.runtime
                .as_ref()
                .is_some_and(|runtime| !runtime.model_id.is_empty()),
        ) {
            crate::toast::show("Choose a model before sending.", cx);
            return;
        }
        // Setting a goal sends the plan: the first one waits for the access as a message does.
        if matches!(command, GoalCommand::Set(_)) && self.first_send_waits_for_access(cx) {
            return;
        }
        let epoch = self.epoch;
        let chat_id = self.chat_id.unwrap_or(0);
        let plan = match (&command, self.runtime.clone()) {
            (GoalCommand::Set(value), Some(runtime)) => Some(self.send_intent(
                chat_id,
                format!("/plan {value}"),
                attachments::stored_ids(self.chips()),
                runtime,
                epoch,
            )),
            _ => None,
        };
        self.goal_requests.insert(
            epoch,
            GoalRequest {
                chat_id,
                text,
                command: command.clone(),
                plan,
            },
        );
        self.sync_composer(cx);
        match self.chat_id {
            Some(chat_id) => self.save_goal(chat_id, command, epoch, cx),
            None if matches!(command, GoalCommand::Set(_)) => {
                let connection = self.session.connection.clone();
                let title = match &command {
                    GoalCommand::Set(value) => value.chars().take(80).collect(),
                    _ => unreachable!(),
                };
                let directory = self.project_folder.as_ref().map(|(id, _)| id.clone());
                let bot = self.pending_bot_id(0);
                let request = net::spawn(cx, async move {
                    let chat_id = match bot {
                        Some(bot_id) => connection.create_chat_with_bot(title, bot_id).await?,
                        None => connection.create_chat(title).await?,
                    };
                    if let Some(id) = directory {
                        connection
                            .open_project(
                                kanto_contracts::projects::ProjectTarget::Registered(id),
                                Some(chat_id),
                            )
                            .await?;
                    }
                    Ok::<_, ClientError>(chat_id)
                });
                cx.spawn(async move |this, cx| {
                    let result = request.await;
                    this.update(cx, |chat, cx| {
                        chat.on_goal_created(epoch, result.map_err(|error| error.to_string()), cx);
                    })
                    .ok();
                })
                .detach();
            }
            None => self.on_goal_saved(
                epoch,
                Ok(ChatGoal {
                    chat_id: 0,
                    revision: 0,
                    value: None,
                }),
                cx,
            ),
        }
    }

    fn on_goal_created(&mut self, epoch: u64, result: Result<i64, String>, cx: &mut Context<Self>) {
        let Some(request) = self.goal_requests.get_mut(&epoch) else {
            return;
        };
        match result {
            Ok(chat_id) => {
                request.chat_id = chat_id;
                let command = request.command.clone();
                if let Some(plan) = &mut request.plan {
                    plan.intent.chat_id = chat_id;
                    plan.intent.project_directory_id = None;
                }
                let title = match &command {
                    kanto_frontend_shared::commands::goal::GoalCommand::Set(value) => {
                        value.chars().take(80).collect()
                    }
                    _ => unreachable!(),
                };
                self.adopt_created_chat(chat_id, title, epoch, true, cx);
                self.save_goal(chat_id, command, epoch, cx);
            }
            Err(message) => self.on_goal_saved(epoch, Err(message), cx),
        }
    }

    fn save_goal(
        &mut self,
        chat_id: i64,
        command: kanto_frontend_shared::commands::goal::GoalCommand,
        epoch: u64,
        cx: &mut Context<Self>,
    ) {
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            use kanto_frontend_shared::commands::goal::GoalCommand;
            let current = connection
                .goal(chat_id)
                .await
                .map_err(|error| error.to_string())?;
            if command == GoalCommand::Show {
                return Ok(current);
            }
            let value = match command {
                GoalCommand::Set(value) => Some(value),
                _ => None,
            };
            connection
                .save_goal(chat_id, current.revision, value)
                .await
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| chat.on_goal_saved(epoch, result, cx))
                .ok();
        })
        .detach();
    }

    fn on_goal_saved(
        &mut self,
        epoch: u64,
        result: Result<ChatGoal, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = self.goal_requests.remove(&epoch) else {
            return;
        };
        let visible = self.epoch == epoch && self.chat_id.unwrap_or(0) == request.chat_id;
        match result {
            Ok(goal) => {
                if let Some(plan) = request.plan {
                    self.drafts.entry(goal.chat_id).or_default().submitted_goal =
                        Some(request.text);
                    self.send_to(plan, cx);
                } else if visible {
                    if self.composer.read(cx).text(cx) == request.text {
                        self.composer
                            .update(cx, |composer, cx| composer.set_text("", cx));
                        self.set_draft_text(goal.chat_id, String::new(), cx);
                    }
                    crate::toast::show(
                        goal.value.map_or_else(
                            || "No goal is set.".to_owned(),
                            |value| format!("Goal: {value}"),
                        ),
                        cx,
                    );
                }
            }
            Err(_) if visible => crate::toast::show("Couldn't save the goal.", cx),
            Err(_) => {}
        }
        self.reconcile_if_pending(cx);
        self.sync_composer(cx);
    }

    /// A chat this view created, for a send or for attached files. The view takes it
    /// when it still shows the new chat, and the window lists it either way.
    fn adopt_created_chat(
        &mut self,
        chat_id: i64,
        title: String,
        epoch: u64,
        move_saved_draft: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.drafts.entry(chat_id).or_insert_with(|| Draft {
            loaded: true,
            ..Draft::default()
        });
        let adopted = self.epoch == epoch && self.chat_id.is_none();
        if adopted {
            if let Some(draft) = self.drafts.get(&0) {
                let move_draft = move_saved_draft
                    && draft.loaded
                    && (!draft.text.is_empty() || draft.dirty || draft.saving);
                if move_draft {
                    self.new_chat_draft_move = Some(NewChatDraftMove {
                        destination: chat_id,
                        text: Some(draft.text.clone()),
                        source_revision: (!draft.saving).then_some(draft.revision),
                    });
                }
                if move_draft || !draft.text.is_empty() {
                    self.set_draft_text(chat_id, draft.text.clone(), cx);
                }
            }
            self.chat_id = Some(chat_id);
            self.draft_chat_id = Some(chat_id);
            self.open_subagent_owner(chat_id, cx);
        }
        cx.emit(ChatEvent::Created(chat_id, title));
        adopted
    }

    fn send_intent(
        &self,
        chat_id: i64,
        text: String,
        attachment_ids: Vec<String>,
        runtime: RuntimeChoice,
        epoch: u64,
    ) -> PendingSend {
        let plan = kanto_contracts::plan_command::parse(&text);
        let speed_variant = self.speed_variant(&runtime);
        let mut intent = AgentChatIntent {
            codemode: None,
            project_directory_id: if chat_id == 0 {
                self.project_folder.as_ref().map(|(id, _)| id.clone())
            } else {
                None
            },
            preferred_account_id: None,
            model_selection: runtime.model_selection.clone(),
            chat_id,
            bot_id: self.pending_bot_id(chat_id),
            access_scope: self.access,
            mode: if plan.is_some() {
                AgentRunMode::Plan
            } else {
                AgentRunMode::Build
            },
            prompt: plan.unwrap_or(&text).to_owned(),
            agent_id: (!runtime.agent_id.is_empty()).then_some(runtime.agent_id),
            preferred_provider_id: Some(runtime.provider_id),
            preferred_model_id: Some(runtime.model_id),
            thinking_variant: Some(runtime.thinking_variant),
            speed_variant,
            attachment_ids,
            worktree: self.project_folder.as_ref().and(self.worktree.clone()),
        };
        kanto_frontend_shared::commands::model_selection::bind(
            &mut intent,
            runtime.model_selection,
        );
        PendingSend {
            text,
            intent,
            epoch,
        }
    }

    fn send_to(&mut self, pending: PendingSend, cx: &mut Context<Self>) {
        let chat_id = pending.intent.chat_id;
        let (revision, saved_text) = match self.drafts.get_mut(&chat_id) {
            Some(draft) if draft.loaded => {
                draft.sending = true;
                if draft.saving {
                    draft.pending_send = Some(pending);
                    self.sync_composer(cx);
                    return;
                }
                (
                    draft.revision,
                    draft
                        .submitted_goal
                        .as_ref()
                        .unwrap_or(&pending.text)
                        .clone(),
                )
            }
            _ => {
                if self.epoch == pending.epoch {
                    crate::toast::show("This chat is still loading.", cx);
                }
                return;
            }
        };
        let PendingSend {
            text,
            intent,
            epoch,
        } = pending;
        let attachment_ids = intent.attachment_ids.clone();
        // A goal's plan shows at once: its text isn't the composer's. A typed message shows
        // when the daemon accepts it, in the same frame the composer lets it go.
        let goal = self
            .drafts
            .get(&chat_id)
            .is_some_and(|draft| draft.submitted_goal.is_some());
        if goal && self.epoch == epoch && self.chat_id == Some(chat_id) && !text.trim().is_empty() {
            let files = self.sent_files(chat_id, &attachment_ids);
            self.push_row(Row::User {
                text: text.clone(),
                files,
                bot: None,
            });
            self.load_thumbnails(0..self.rows.len(), cx);
        }
        self.sync_composer(cx);

        let connection = self.session.connection.clone();
        let reference = self.submission_reference();
        let (saved_tx, saved_rx) = futures_channel::oneshot::channel();
        let moving = self.new_chat_draft_move.as_ref().is_some_and(|moved| {
            moved.destination == chat_id && moved.text.as_ref() == Some(&saved_text)
        });
        let request = net::spawn(cx, async move {
            let saved = connection
                .save_composer_draft(SaveComposerDraft {
                    chat_id,
                    expected_revision: revision,
                    text: saved_text,
                })
                .await?;
            let _ = saved_tx.send((saved.revision, moving.then(|| saved.text.clone())));
            let submitted = SubmitComposerRun {
                reference,
                intent,
                composer_draft: Some(saved),
            };
            admit(&connection, submitted).await
        });
        // Detached, so the reply still lands after the user switches chats.
        cx.spawn(async move |this, cx| {
            if let Ok((revision, moved)) = saved_rx.await {
                let _ = this.update(cx, |chat, cx| {
                    // The daemon holds the sent text at this revision now, so a later save of
                    // what the composer shows starts from it.
                    if let Some(draft) = chat.drafts.get_mut(&chat_id) {
                        draft.revision = draft.revision.max(revision);
                    }
                    if let Some(saved_text) = moved {
                        chat.on_moved_draft_saved(chat_id, &saved_text, cx);
                    }
                });
            }
            let result = request.await;
            this.update(cx, |chat, cx| {
                chat.on_sent(epoch, chat_id, text, attachment_ids, result, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn submission_reference(&self) -> ComposerSubmissionReference {
        ComposerSubmissionReference {
            runtime_id: self.session.runtime_id.clone(),
            nonce: format!(
                "desktop-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ),
        }
    }

    /// Follow a run this view just started.
    fn follow_run(&mut self, chat_id: i64, run_id: String, cx: &mut Context<Self>) {
        self.run = Some(ActiveRun {
            run_id: run_id.clone(),
            clock: None,
            cancel_pending: false,
            retry: None,
            after: 0,
            projection: RunProjection::new(chat_id),
            live_rows: Vec::new(),
            cancel_requested: false,
            replay: replay::Replay::default(),
            skipped_replay: false,
        });
        self.start_activity_clock(&run_id, cx);
        self.start_stream(run_id, 0, cx);
    }

    fn on_sent(
        &mut self,
        epoch: u64,
        chat_id: i64,
        sent: String,
        attachment_ids: Vec<String>,
        result: Result<ComposerSubmissionReceipt, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let first_send = chat_id == 0;
        let visible = self.epoch == epoch && self.chat_id.unwrap_or(0) == chat_id;
        // A goal's plan showed when it went; a typed message shows now.
        let goal = self
            .drafts
            .get(&chat_id)
            .is_some_and(|draft| draft.submitted_goal.is_some());
        let sent_files = self.sent_files(chat_id, &attachment_ids);
        let mut target = chat_id;
        let mut refresh_draft = false;
        if let Some(draft) = self.drafts.get_mut(&chat_id) {
            draft.sending = false;
            if let Ok(receipt) = &result {
                attachments::remove_sent(&mut draft.attachments, &attachment_ids);
                let submitted_goal = draft.submitted_goal.take();
                let shown_text = submitted_goal.as_deref().unwrap_or(&sent);
                match receipt.draft {
                    ComposerDraftDisposition::Consumed {
                        resulting_revision, ..
                    } => {
                        if resulting_revision >= draft.revision {
                            draft.revision = resulting_revision;
                            if draft.text == shown_text {
                                draft.text.clear();
                                draft.dirty = false;
                            } else if !first_send && submitted_goal.is_none() {
                                // Typing after Enter went on after the sent text: keep only it.
                                if let Some(rest) = draft.text.strip_prefix(shown_text) {
                                    draft.text = rest.trim_start_matches('\n').to_owned();
                                    draft.dirty = true;
                                }
                            }
                        }
                    }
                    ComposerDraftDisposition::Retained { .. } => {
                        refresh_draft = true;
                        if !first_send && draft.text == shown_text {
                            // The daemon kept another draft; the sent text is not it.
                            draft.text.clear();
                            draft.dirty = false;
                        }
                    }
                    ComposerDraftDisposition::NotSubmitted => {}
                }
            }
        }
        if let Ok(receipt) = &result {
            if first_send {
                target = receipt.run.chat_id;
                if refresh_draft && visible {
                    if let Some(draft) = self.drafts.get_mut(&chat_id) {
                        if draft.text == sent {
                            // The submitted text isn't a follow-up to carry into the new chat.
                            draft.text.clear();
                        }
                    }
                }
                // Admission either consumed slot 0 or left someone else's draft there.
                let adopted = self.adopt_created_chat(
                    target,
                    sent.chars().take(80).collect(),
                    epoch,
                    false,
                    cx,
                );
                if adopted && refresh_draft {
                    if let Some(draft) = self.drafts.get_mut(&chat_id) {
                        // Any follow-up now belongs to the new chat. Read slot 0 without
                        // writing that follow-up over the draft the daemon retained there.
                        draft.dirty = false;
                        draft.timer = None;
                    }
                }
                if visible {
                    let text = self.drafts[&target].text.clone();
                    self.composer
                        .update(cx, |composer, cx| composer.set_text(&text, cx));
                    self.push_row(Row::User {
                        text: sent.clone(),
                        files: Vec::new(),
                        bot: None,
                    });
                    if self.folder.is_none() && self.project_id.is_none() {
                        self.load_chat_folder(target, cx);
                    }
                    self.sync_sidebar(cx);
                }
            } else if visible {
                let text = &self.drafts[&chat_id].text;
                if self.composer.read(cx).text(cx) != *text {
                    self.composer
                        .update(cx, |composer, cx| composer.set_text(text, cx));
                }
            }
            if refresh_draft && (!first_send || visible) {
                self.reload_draft(chat_id, cx);
            }
            if !refresh_draft || first_send {
                self.save_draft(target, cx);
            }
        }
        // Rows and the stream belong to the view the send started in. Another view
        // of the same chat reads its run from the server when it opens.
        let same_view = self.epoch == epoch && self.chat_id == Some(target);
        match result {
            Ok(receipt) => {
                let started = receipt.run;
                if same_view {
                    // The message shows in the frame the composer lets it go.
                    if !first_send && !goal && (!sent.trim().is_empty() || !sent_files.is_empty()) {
                        self.push_row(Row::User {
                            text: sent.clone(),
                            files: sent_files,
                            bot: None,
                        });
                        self.load_thumbnails(0..self.rows.len(), cx);
                    }
                    self.follow_run(target, started.run_id, cx);
                } else if self.chat_id == Some(target) {
                    // The user left and came back before the send was accepted, so this
                    // view loaded before the run existed. Load the chat again to follow it.
                    self.load(target, cx);
                }
            }
            Err(error) => {
                // A signed-out send the daemon kept shows in the chat. One it couldn't keep (a
                // message with files) stays in the composer, as any refused send does.
                let kept = visible
                    && matches!(&error, ClientError::ProviderSignInRequired(refusal)
                        if refusal.saved.is_some());
                // Only a goal's plan showed before the answer; a kept one stays.
                if goal
                    && !kept
                    && same_view
                    && matches!(self.rows.last(), Some(Row::User { text, .. }) if *text == sent)
                {
                    self.pop_row();
                }
                if !first_send {
                    self.restore_unsent(chat_id, cx);
                }
                match error {
                    ClientError::ProviderSignInRequired(refusal) if kept => {
                        let message = (!goal).then_some(sent_files);
                        self.signed_out(refusal, chat_id, epoch, sent, message, attachment_ids, cx);
                    }
                    error => {
                        self.reload_draft(chat_id, cx);
                        if visible {
                            self.show_send_failure(error, cx);
                        }
                    }
                }
            }
        }
        if visible {
            self.relayout_folds();
        }
        self.reconcile_if_pending(cx);
        self.sync_composer(cx);
        cx.notify();
    }

    /// The stored files a send takes, as its message shows them.
    fn sent_files(
        &self,
        chat_id: i64,
        attachment_ids: &[String],
    ) -> Vec<kanto_contracts::attachments::StoredAttachment> {
        self.drafts
            .get(&chat_id)
            .map(|draft| attachments::sent_files(&draft.attachments))
            .unwrap_or_default()
            .into_iter()
            .filter(|file| attachment_ids.contains(&file.id))
            .collect()
    }

    /// A send the chosen model's account refused because it is signed out, which the daemon kept
    /// in its chat (a new chat's send made the chat) and took out of the draft. As in the mock,
    /// the message shows with one line under it naming the provider, and the composer lets it
    /// go. The message is None when its row already shows (a goal's or a plan's).
    #[allow(clippy::too_many_arguments)]
    fn signed_out(
        &mut self,
        refusal: ProviderSignInRequired,
        chat_id: i64,
        epoch: u64,
        text: String,
        message: Option<Vec<kanto_contracts::attachments::StoredAttachment>>,
        attachment_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(kept) = refusal.saved else {
            return;
        };
        if message.is_some() {
            let rest = self.drafts.get_mut(&chat_id).and_then(|draft| {
                attachments::remove_sent(&mut draft.attachments, &attachment_ids);
                if draft.text == text {
                    Some(String::new())
                } else {
                    draft
                        .text
                        .strip_prefix(text.as_str())
                        .map(|rest| rest.trim_start_matches('\n').to_owned())
                }
            });
            if let Some(rest) = rest {
                if self.composer.read(cx).text(cx) != rest {
                    self.composer
                        .update(cx, |composer, cx| composer.set_text(&rest, cx));
                }
                self.set_draft_text(chat_id, rest, cx);
            }
        }
        if kept.chat_id != chat_id {
            // The send made the chat: this view becomes it. A view that moved on finds the
            // message there when the chat opens.
            let title = text.chars().take(80).collect();
            if !self.adopt_created_chat(kept.chat_id, title, epoch, false, cx) {
                return;
            }
            if let Some(draft) = self.drafts.get_mut(&chat_id) {
                // What is left of the draft went with it.
                draft.text.clear();
                draft.dirty = false;
                draft.timer = None;
            }
        }
        // Every row so far is the daemon's: with these two it still is, so a later check of
        // the chat finds nothing new.
        let installed = self.installed_rows == self.rows.len() && message.is_some();
        if let Some(files) = message {
            self.push_row(Row::User {
                text,
                files,
                bot: None,
            });
            self.load_thumbnails(0..self.rows.len(), cx);
        }
        self.push_row(Row::SignedOut {
            provider_id: refusal.provider_id,
            account_id: refusal.account_id,
            label: refusal.provider_label,
            message: kept,
        });
        if installed {
            self.installed_rows = self.rows.len();
            self.installed_tail = Some(kept.message_id);
        }
        self.sign_in_ready = false;
        self.check_sign_in(cx);
    }

    /// Reads whether the account the signed-out line names is signed in again, so the line
    /// offers Retry instead of Sign in again.
    fn check_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(Row::SignedOut {
            provider_id,
            account_id,
            ..
        }) = self.rows.last()
        else {
            self.sign_in_read = None;
            return;
        };
        let (provider, account) = (provider_id.clone(), account_id.clone());
        let connection = self.session.connection.clone();
        let wanted = account.clone();
        let read = net::spawn(cx, async move {
            connection
                .list_provider_accounts(provider)
                .await
                .map(|accounts| {
                    accounts
                        .into_iter()
                        .any(|row| row.id == wanted && row.credential_present && row.enabled)
                })
        });
        self.sign_in_read = Some(cx.spawn(async move |this, cx| {
            let ready = read.await;
            this.update(cx, |chat, cx| {
                chat.sign_in_read = None;
                let current = matches!(
                    chat.rows.last(),
                    Some(Row::SignedOut { account_id, .. }) if *account_id == account
                );
                if let (true, Ok(ready)) = (current, ready) {
                    if chat.sign_in_ready != ready {
                        chat.sign_in_ready = ready;
                        let index = chat.rows.len() - 1;
                        chat.list.splice(index..index + 1, 1);
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    /// The signed-out line's Retry: the kept message goes, as the chat keeps it. While the
    /// account is still signed out it changes nothing.
    pub(super) fn retry_signed_out(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(Row::SignedOut { message, .. }) = self
            .rows
            .get(index)
            .filter(|_| index + 1 == self.rows.len())
        else {
            return;
        };
        if self.run.is_some() || self.loading || self.load_failed || self.sending() {
            return;
        }
        let (message, epoch) = (*message, self.epoch);
        self.signed_out_retrying = true;
        self.sync_composer(cx);
        let connection = self.session.connection.clone();
        let reference = self.submission_reference();
        let request = net::spawn(cx, async move {
            admit_unsent(&connection, reference, message).await
        });
        // Detached, so the reply still lands after the user switches chats.
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                chat.on_signed_out_retry(epoch, message.chat_id, result, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn on_signed_out_retry(
        &mut self,
        epoch: u64,
        chat_id: i64,
        result: Result<ComposerSubmissionReceipt, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.signed_out_retrying = false;
        let visible = self.epoch == epoch && self.chat_id == Some(chat_id);
        match result {
            Ok(receipt) if visible => {
                // The kept message is the run's turn now; only its line goes.
                if matches!(self.rows.last(), Some(Row::SignedOut { .. })) {
                    self.pop_row();
                    self.installed_rows = self.installed_rows.min(self.rows.len());
                }
                self.follow_run(receipt.run.chat_id, receipt.run.run_id, cx);
                self.relayout_folds();
            }
            Ok(_) => {
                if self.chat_id == Some(chat_id) {
                    self.load(chat_id, cx);
                }
            }
            // Still signed out: the line stays as it is, asking to sign in again.
            Err(ClientError::ProviderSignInRequired(_)) if visible => {
                self.sign_in_ready = false;
                if let Some(index) = self.rows.len().checked_sub(1) {
                    self.list.splice(index..index + 1, 1);
                }
                self.check_sign_in(cx);
            }
            Err(error) if visible => self.show_send_failure(error, cx),
            Err(_) => {}
        }
        self.reconcile_if_pending(cx);
        self.sync_composer(cx);
        cx.notify();
    }

    fn show_send_failure(&mut self, error: ClientError, cx: &mut Context<Self>) {
        match error {
            // Not kept (a message with files): it stays in the composer.
            ClientError::ProviderSignInRequired(refusal) => {
                crate::toast::show(format!("{} is signed out", refusal.provider_label), cx)
            }
            ClientError::Rejected(410) => {
                let model = self
                    .runtime
                    .as_ref()
                    .map(|runtime| runtime.model_id.as_str());
                self.model_unavailable = Some(self.model_name(model.unwrap_or_default()));
            }
            _ => crate::toast::show(SEND_FAILURE, cx),
        }
    }

    fn model_unavailable_dialog(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let model = self.model_unavailable.as_ref()?;
        let close = |chat: &mut Self, cx: &mut Context<Self>| {
            chat.model_unavailable = None;
            cx.notify();
        };
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                crate::settings::layout::outline_button(
                    "model-unavailable-later",
                    "Not now",
                    theme,
                )
                .focus_hover()
                .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| close(chat, cx))),
            )
            .child(
                crate::settings::layout::primary_button(
                    "model-unavailable-choose",
                    "Choose model",
                    theme,
                )
                .focus_hover()
                .on_click(cx.listener(|chat, _: &ClickEvent, window, cx| {
                    chat.model_unavailable = None;
                    chat.choose_category(Category::Model, window, cx);
                })),
            );
        let body = div()
            .text_size(px(13.))
            .text_color(theme.secondary)
            .child(format!(
                "{model} isn't available anymore. Pick another model to keep going."
            ));
        Some(crate::settings::modal::render(
            "Model not available",
            body,
            footer,
            theme,
            window,
            cx,
            close,
        ))
    }

    /// A goal's send that didn't go: admission saved the plan text, so put the retained command
    /// or a newer edit back. A typed message never left the composer, so it needs nothing.
    fn restore_unsent(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        if self
            .drafts
            .get_mut(&chat_id)
            .and_then(|draft| draft.submitted_goal.take())
            .is_some()
        {
            let text = self.drafts[&chat_id].text.clone();
            self.set_draft_text(chat_id, text, cx);
        }
    }

    /// Whether closing a new chat should keep its draft and project selection.
    pub(crate) fn has_unsent_work(&self, cx: &gpui::App) -> bool {
        self.creating
            || self
                .goal_requests
                .values()
                .any(|request| request.chat_id == 0)
            || self.project_changing()
            || self.project_id.is_some()
            || self.project_folder.is_some()
            || !self.composer.read(cx).text(cx).is_empty()
            || self
                .drafts
                .get(&0)
                .is_some_and(|draft| !draft.attachments.is_empty())
    }

    fn sending(&self) -> bool {
        self.composer_held()
            || self.signed_out_retrying
            || self
                .drafts
                .get(&self.chat_id.unwrap_or(0))
                .is_some_and(|draft| draft.sending)
    }

    /// What holds the composer visibly. A send in flight doesn't: the composer stays as it
    /// was until the daemon answers, so a refusal changes nothing under it.
    fn composer_held(&self) -> bool {
        self.limit_saving
            || self.creating
            || (self.chat_id.is_some() && self.plan_sending == self.chat_id)
            || self.retry_pending()
            || self
                .goal_requests
                .values()
                .any(|request| request.chat_id == self.chat_id.unwrap_or(0))
    }

    pub(crate) fn stop(&mut self, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        let Some(run) = self.run.as_mut() else { return };
        if run.cancel_requested || run.cancel_pending {
            return;
        }
        run.cancel_pending = true;
        let run_id = run.run_id.clone();
        let failed_run_id = run_id.clone();
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            connection
                .cancel_run(&run_id)
                .await
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            if let Err(message) = request.await {
                this.update(cx, |chat, cx| {
                    chat.stop_failed(epoch, &failed_run_id, message, cx)
                })
                .ok();
            }
        })
        .detach();
        self.sync_composer(cx);
    }

    /// A lost reply cannot undo a cancellation already observed on the stream.
    fn stop_failed(&mut self, epoch: u64, run_id: &str, _message: String, cx: &mut Context<Self>) {
        if self.epoch != epoch {
            return;
        }
        let Some(run) = self.run.as_mut().filter(|run| run.run_id == run_id) else {
            return;
        };
        run.cancel_pending = false;
        if run.cancel_requested {
            return;
        }
        crate::toast::show("Couldn't stop the reply.", cx);
        self.sync_composer(cx);
    }

    /// The user picked a level: the chat takes it, and new chats where this one is (Chat or
    /// its project) start with it. Remembering it fails quietly.
    fn set_access(&mut self, scope: AccessScope, cx: &mut Context<Self>) {
        self.access_set = true;
        let machine = self.session.last_chat_key();
        let project = self.access_key();
        access_memory::pick(&machine, project.as_deref(), scope);
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .remember_access(project.as_deref(), scope)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |_, _, _| access_memory::written(&machine),
        );
        self.apply_access(scope, cx);
    }

    /// The chat's access, saved with the chat once it has one.
    fn apply_access(&mut self, scope: AccessScope, cx: &mut Context<Self>) {
        self.access = scope;
        if let Some(chat_id) = self.chat_id {
            let connection = self.session.connection.clone();
            self.save_preference(
                async move {
                    connection
                        .save_chat_access(chat_id, scope)
                        .await
                        .map_err(|error| error.to_string())
                },
                true,
                cx,
            );
        }
        self.sync_composer(cx);
    }

    fn load_default_models(&mut self, models: Vec<ModelChoice>, cx: &mut Context<Self>) {
        let Some(ModelSelection::Direct {
            provider_id,
            account_id,
            ..
        }) = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.model_selection.as_ref())
        else {
            // A stored default names only the model: the catalog gives its display name and
            // efforts, as it does for an open chat.
            if self.runtime.is_some() {
                self.load_models(cx);
            }
            return;
        };
        let Some(provider) = kanto_contracts::providers::inventory::find_provider(provider_id)
        else {
            self.load_models(cx);
            return;
        };
        if self.model_catalog != ModelCatalogStatus::Idle {
            // The picker fetched this provider without the new default's pin.
            self.load_model_source(Some(provider.id), cx);
        } else if models.is_empty() {
            // A stored default names only the model, so its pill would show the raw id: the
            // catalog gives its display name and efforts.
            self.load_models(cx);
        } else {
            self.model_sources
                .entry(Some(provider.id))
                .or_default()
                .models
                .insert(Some(account_id.clone()), models);
        }
    }

    fn load_models(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.model_catalog == ModelCatalogStatus::Loading {
            return;
        }
        self.load_model_source(None, cx);
        for provider in kanto_contracts::providers::inventory::all_providers() {
            self.load_model_source(Some(provider.id), cx);
        }
        self.sync_composer(cx);
    }

    fn load_model_source(&mut self, provider: Option<&'static str>, cx: &mut Context<Self>) {
        self.model_catalog = ModelCatalogStatus::Loading;
        let epoch = self.epoch;
        let selection = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.model_selection.as_ref());
        let pinned = match selection {
            Some(ModelSelection::Direct {
                provider_id,
                account_id,
                ..
            }) if provider == Some(provider_id.as_str()) => Some(account_id.clone()),
            _ => None,
        };
        let connection = self.session.connection.clone();
        let reads = self.model_reads.clone();
        let request = net::spawn(cx, async move {
            let _permit = reads
                .acquire()
                .await
                .expect("the model read semaphore is never closed");
            match provider {
                Some(provider) => {
                    read_provider_models(&connection, provider, pinned.as_deref()).await
                }
                None => Ok(BTreeMap::from([(
                    None,
                    read_pool_models(&connection).await,
                )])),
            }
        });
        self.tasks.models.insert(
            provider,
            cx.spawn(async move |this, cx| {
                let result = request.await;
                this.update(cx, |chat, cx| {
                    if chat.epoch == epoch {
                        chat.on_models(provider, result, cx);
                    }
                })
                .ok();
            }),
        );
    }

    fn on_models(
        &mut self,
        provider: Option<&'static str>,
        result: Result<ModelBatch, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.tasks.models.remove(&provider);
        let source = self.model_sources.entry(provider).or_default();
        let had_models = source.models.values().any(|models| !models.is_empty());
        source.apply(result);
        if !had_models && source.models.values().all(Vec::is_empty) && !self.tasks.models.is_empty()
        {
            return;
        }
        if let Some(runtime) = self.runtime.as_mut() {
            if let Some(model) = source.models.values().flatten().find(|model| {
                model.matches_runtime(
                    &runtime.provider_id,
                    &runtime.model_id,
                    runtime.model_selection.as_ref(),
                )
            }) {
                runtime.model_label = model.label.clone();
            }
        }
        if self.tasks.models.is_empty() {
            self.model_catalog = if self.model_sources.values().any(|source| source.failed) {
                ModelCatalogStatus::Incomplete
            } else {
                ModelCatalogStatus::Ready
            };
        }
        self.sync_composer(cx);
        cx.notify();
    }

    fn models(&self) -> impl Iterator<Item = &ModelChoice> {
        self.model_sources
            .values()
            .flat_map(|source| source.models.values().flatten())
    }

    fn load_agents(&mut self, cx: &mut Context<Self>) {
        if self.agents.is_some() || self.agents_loading {
            return;
        }
        self.agents_loading = true;
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            net::retry_read(|| async { connection.list_agents().await }).await
        });
        self.tasks.agents = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch == epoch {
                    chat.on_agents(result.map_err(|error| error.to_string()), cx);
                }
            })
            .ok();
        }));
    }

    fn on_agents(&mut self, result: Result<Vec<StoredAgent>, String>, cx: &mut Context<Self>) {
        self.agents_loading = false;
        if let Ok(agents) = result {
            self.agents = Some(agents);
        }
        if let Some(run_id) = self.run.as_ref().map(|run| run.run_id.clone()) {
            for pending in self.questions.clone().iter().filter(|q| q.run_id == run_id) {
                self.remember_question_name(pending);
            }
        }
        self.sync_composer(cx);
    }

    fn set_model(&mut self, selection: ModelSelection, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let Some(model) = self
            .models()
            .find(|model| model.selection.as_ref() == Some(&selection))
        else {
            return;
        };
        // As the web does, a new model starts at its default speed.
        let keeps_speed = model.speeds.contains(&self.speed);
        let next = RuntimeChoice {
            agent_id: self
                .runtime
                .as_ref()
                .map_or_else(String::new, |runtime| runtime.agent_id.clone()),
            provider_id: model.provider().to_owned(),
            model_id: model.id.clone(),
            model_label: model.label.clone(),
            thinking_variant: self
                .runtime
                .as_ref()
                .map_or(ThinkingVariant::Default, |runtime| runtime.thinking_variant),
            model_selection: Some(selection),
        };
        if !keeps_speed {
            self.speed = SpeedVariant::Default;
        }
        self.change_runtime(next, cx);
    }

    /// The speed a run asks for: the one picked, while the run's model offers it.
    fn speed_variant(&self, runtime: &RuntimeChoice) -> Option<SpeedVariant> {
        let offered = self.models().any(|model| {
            model.matches_runtime(
                &runtime.provider_id,
                &runtime.model_id,
                runtime.model_selection.as_ref(),
            ) && model.speeds.contains(&self.speed)
        });
        (self.speed != SpeedVariant::Default && offered).then_some(self.speed)
    }

    /// As the web does, an agent brings its own effort, and a subagent its own model.
    fn set_agent(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let (Some(runtime), Some(agent)) = (
            self.runtime.clone(),
            self.agents
                .as_ref()
                .and_then(|agents| {
                    agents
                        .iter()
                        .find(|agent| agent.is_main_agent && agent.id == agent_id)
                })
                .cloned(),
        ) else {
            return;
        };
        let next = RuntimeChoice {
            agent_id: agent.id.clone(),
            thinking_variant: ThinkingVariant::from_label(&agent.default_thinking_variant),
            ..runtime
        };
        self.change_runtime(next, cx);
    }

    fn set_effort(&mut self, label: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        self.change_runtime(
            RuntimeChoice {
                thinking_variant: ThinkingVariant::from_label(&label),
                ..runtime
            },
            cx,
        );
    }

    /// Show `next` at once and keep that intent if its save is rejected.
    fn change_runtime(&mut self, next: RuntimeChoice, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id else {
            self.runtime = Some(next);
            self.sync_composer(cx);
            return;
        };
        let selection = ChatRuntimeSelection {
            access_scope: Some(self.access),
            model_selection: next.model_selection.clone(),
            chat_id,
            agent_id: next.agent_id.clone(),
            provider_id: next.provider_id.clone(),
            model_id: next.model_id.clone(),
            thinking_variant: next.thinking_variant,
            worktree: None,
        };
        self.runtime = Some(next);
        self.sync_composer(cx);
        let connection = self.session.connection.clone();
        self.save_preference(
            async move {
                connection
                    .save_chat_runtime(selection)
                    .await
                    .map_err(|error| error.to_string())
            },
            false,
            cx,
        );
    }

    fn save_preference(
        &mut self,
        save: impl std::future::Future<Output = Result<(), String>> + Send + 'static,
        access_picker: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(chat_id) = self.chat_id else { return };
        self.preference_change += 1;
        let change = self.preference_change;
        let epoch = self.epoch;
        let (finished, waiting) = futures_channel::oneshot::channel();
        let previous = self.preference_saved.replace(waiting);
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let result = save.await;
            let saved = if result.is_err() {
                Some(
                    async {
                        let chat = connection
                            .load_chat_runtime(chat_id)
                            .await
                            .map_err(|e| e.to_string())?;
                        let default = if chat.is_none() {
                            connection
                                .load_default_runtime()
                                .await
                                .map_err(|e| e.to_string())?
                        } else {
                            None
                        };
                        Ok::<_, String>(runtime_choice(chat, default))
                    }
                    .await,
                )
            } else {
                None
            };
            let _ = finished.send(());
            (result, saved)
        });
        cx.spawn(async move |this, cx| {
            let (result, saved) = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch != epoch || chat.preference_change != change {
                    return;
                }
                chat.on_preference_saved(result, saved.and_then(Result::ok), access_picker, cx);
            })
            .ok();
        })
        .detach();
    }

    fn on_preference_saved(
        &mut self,
        result: Result<(), String>,
        saved: Option<(Option<RuntimeChoice>, Option<AccessScope>)>,
        access_picker: bool,
        cx: &mut Context<Self>,
    ) {
        let confirmed = result.is_ok()
            || saved.is_some_and(|(runtime, access)| {
                if access_picker {
                    access == Some(self.access)
                } else {
                    runtime
                        .as_ref()
                        .zip(self.runtime.as_ref())
                        .is_some_and(|(saved, intent)| {
                            saved.agent_id == intent.agent_id
                                && saved.provider_id == intent.provider_id
                                && saved.model_id == intent.model_id
                                && saved.model_selection == intent.model_selection
                                && saved.thinking_variant == intent.thinking_variant
                        })
                }
            });
        if !confirmed {
            crate::toast::show(
                if access_picker {
                    ACCESS_SAVE_FAILURE
                } else {
                    RUNTIME_SAVE_FAILURE
                },
                cx,
            );
        }
        self.sync_composer(cx);
    }

    /// The effort the pill shows, as the mock's `effortFor`: the saved level when the model
    /// offers it (a chat saved with the provider's default wants its agent's level), else
    /// Medium, else the model's first level. Effort is always a real level, never "Default";
    /// a model without levels shows none. Until the catalog loads, the wanted level is shown.
    fn effort_choice(&self, model_id: &str, variant: ThinkingVariant) -> Option<Choice> {
        let model = self.models().find(|model| {
            self.runtime.as_ref().is_some_and(|runtime| {
                model.matches_runtime(
                    &runtime.provider_id,
                    model_id,
                    runtime.model_selection.as_ref(),
                )
            })
        });
        let wanted = if variant == ThinkingVariant::Default {
            self.runtime
                .as_ref()
                .and_then(|runtime| {
                    self.agents
                        .iter()
                        .flatten()
                        .find(|agent| agent.id == runtime.agent_id)
                })
                .map(|agent| ThinkingVariant::from_label(&agent.default_thinking_variant))
                .filter(|agent| *agent != ThinkingVariant::Default)
        } else {
            Some(variant)
        };
        let level = match model {
            Some(model) => {
                let offers = |candidate: ThinkingVariant| {
                    model
                        .efforts
                        .iter()
                        .any(|effort| effort.id == candidate.label())
                };
                wanted
                    .filter(|wanted| offers(*wanted))
                    .or_else(|| offers(ThinkingVariant::Medium).then_some(ThinkingVariant::Medium))
                    .or_else(|| {
                        model
                            .efforts
                            .first()
                            .map(|effort| ThinkingVariant::from_label(&effort.id))
                    })
            }
            // None is no level at all, so it never shows as one.
            None if self.model_catalog != ModelCatalogStatus::Ready => {
                Some(wanted.unwrap_or(ThinkingVariant::Medium))
                    .filter(|level| *level != ThinkingVariant::None)
            }
            None => None,
        }?;
        Some(Choice {
            id: level.label().to_owned(),
            label: level.label().to_owned(),
        })
    }

    /// Reads the chat's last request figures for the context panel. Nothing is shown until they arrive,
    /// and a chat without a reply has none.
    fn load_last_reply(&mut self, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id else { return };
        let connection = self.session.connection.clone();
        let epoch = self.epoch;
        net::run(
            cx,
            async move {
                connection
                    .inspect_context(kanto_contracts::inspection::InspectionRequest {
                        chat_id,
                        ..Default::default()
                    })
                    .await
                    .map_err(|error| error.to_string())
            },
            move |chat, result, cx| {
                if chat.epoch != epoch {
                    return;
                }
                // The figures are a nicety: a failed read shows none instead of a notice.
                chat.last_reply = result
                    .ok()
                    .and_then(|page| page.metrics)
                    .map(|metrics| last_reply_label(&metrics))
                    .unwrap_or_default();
                chat.sync_composer(cx);
            },
        );
    }

    fn composer_recipient(&self) -> Option<&str> {
        if let Some(bot) = self.pending_bot() {
            return Some(&bot.name);
        }
        if let Some(lead) = self.bot_ids.first() {
            return Some(self.lead_bot_name.as_deref().unwrap_or(lead));
        }
        self.started_by
            .as_deref()
            .map(|id| self.starter.as_ref().map_or(id, |bot| bot.name.as_str()))
    }

    fn composer_bot_place(&self) -> Option<String> {
        let starter = self.started_by.as_deref()?;
        let project = self.project_name.as_deref()?;
        if !self.bot_ids.is_empty() || self.pending_bot().is_some() {
            return None;
        }
        if self.project_made_by.as_deref() == Some(starter) {
            Some(project.to_owned())
        } else {
            let name = self
                .starter
                .as_ref()
                .map_or(starter, |bot| bot.name.as_str());
            Some(format!("{project}, {name}\u{2019}s copy"))
        }
    }

    fn sync_composer(&self, cx: &mut Context<Self>) {
        let runtime = match &self.runtime {
            // No runtime at all: the web shows the main agent, the default provider and
            // an effort it cannot reach. The provider is the one the web falls back to.
            None => RuntimeView {
                agent: self
                    .agents
                    .iter()
                    .flatten()
                    .find(|agent| agent.is_main_agent)
                    .map(|agent| Choice {
                        id: agent.id.clone(),
                        label: agent.name.clone(),
                    }),
                provider: kanto_contracts::providers::inventory::default_provider()
                    .id
                    .to_owned(),
                model: None,
                model_selection: None,
                effort: None,
            },
            Some(runtime) => RuntimeView {
                // An agent the list does not have shows as the web's placeholder.
                agent: Some(
                    // A blank agent means the roster's default main agent, as the web and the
                    // backend resolve it.
                    self.agents
                        .iter()
                        .flatten()
                        .filter(|agent| agent.is_main_agent)
                        .find(|agent| {
                            let wanted = if runtime.agent_id.is_empty() {
                                kanto_contracts::configuration::default_main_agent_id(
                                    self.agents
                                        .iter()
                                        .flatten()
                                        .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
                                )
                            } else {
                                Some(runtime.agent_id.as_str())
                            };
                            wanted == Some(agent.id.as_str())
                        })
                        .map(|agent| Choice {
                            id: agent.id.clone(),
                            label: agent.name.clone(),
                        })
                        .unwrap_or_else(|| Choice {
                            id: String::new(),
                            label: "Agent".to_owned(),
                        }),
                ),
                provider: runtime.provider_id.clone(),
                model: (!runtime.model_id.is_empty()).then(|| Choice {
                    id: runtime.model_id.clone(),
                    label: runtime.model_label.clone(),
                }),
                model_selection: runtime.model_selection.clone(),
                effort: self.effort_choice(&runtime.model_id, runtime.thinking_variant),
            },
        };
        let usage = self.chat_id.zip(self.runtime.as_ref()).map_or_else(
            Default::default,
            |(chat_id, runtime)| {
                let window = self
                    .models()
                    .find(|model| {
                        model.matches_runtime(
                            &runtime.provider_id,
                            &runtime.model_id,
                            runtime.model_selection.as_ref(),
                        )
                    })
                    .and_then(|model| model.context_window);
                context_usage(
                    self.context_usage.as_ref(),
                    chat_id,
                    &runtime.provider_id,
                    &runtime.model_id,
                    ContextWindow::RecordedFirst(window),
                )
            },
        );
        let recipient = self.composer_recipient();
        let state = ComposerState {
            messenger: recipient.is_some(),
            write_to: recipient.map(str::to_owned),
            bot_place: self.composer_bot_place(),
            goal_enabled: !self.composer_held()
                && !self.loading
                && !self.load_failed
                && !self.creating
                && !self.project_changing()
                && !attachments::blocks_send(self.chips()),
            enabled: !self.composer_held()
                && !self.loading
                && !self.load_failed
                && !self.creating
                && !self.project_changing()
                && !attachments::blocks_send(self.chips())
                && self
                    .runtime
                    .as_ref()
                    .is_some_and(|runtime| !runtime.model_id.is_empty()),
            busy: self.run.is_some(),
            stopping: self
                .run
                .as_ref()
                .is_some_and(|run| run.cancel_pending || run.cancel_requested),
            access: self.access,
            runtime,
            context_usage: usage,
            checkout: self.activity.is_empty()
                && self.started_by.is_none()
                && self.pending_bot.is_none(),
            project: self.project_name.clone(),
            project_id: self.project_id,
            projects: self.projects.clone(),
            projects_failed: self.projects_failed,
            project_loading: self.project_loading(),
            project_load_failed: !self.loading && !self.project_ready,
            started: !self.activity.is_empty(),
            scratch: self.scratch.clone().or_else(|| self.temp_folder.clone()),
            project_locked: self.project_loading()
                || self.run.is_some()
                || self.load_failed
                || self.composer_held()
                || self.project_changing()
                || self.creating
                || !self.chips().is_empty(),
            worktree: self.worktree.clone(),
            branch: self.known_branch(),
            stats: if crate::settings::prefs::current().response_stats {
                self.last_reply.clone()
            } else {
                String::new()
            },
            worktrees: self.worktrees.clone(),
            worktree_ready: self.project_folder.is_some()
                && !self.loading
                && !self.load_failed
                && self.run.is_none()
                && !self.sending()
                && !self.project_changing(),
            creating_worktree: self.creating_worktree(),
            attachments: self.chips().to_vec(),
            models: Some(self.models().cloned().collect()),
            model_catalog: self.model_catalog,
            send_blocked: self.send_blocked(),
            mention_root: self.project_folder.as_ref().map(|(id, _)| {
                kanto_contracts::projects::file_tree::DirectoryTarget {
                    project_directory_id: id.clone(),
                    path: self.worktree.clone().unwrap_or_default(),
                }
            }),
            mention_agents: self
                .agents
                .iter()
                .flatten()
                .filter(|agent| agent.is_subagent)
                .map(|agent| agent.name.clone())
                .collect(),
            agents: self.agents.as_ref().map(|agents| {
                agents
                    .iter()
                    .filter(|agent| agent.is_main_agent)
                    .map(|agent| Choice {
                        id: agent.id.clone(),
                        label: agent.name.clone(),
                    })
                    .collect()
            }),
            inherit: None,
            speed: self.speed,
        };
        self.composer
            .update(cx, |composer, cx| composer.set_state(state, cx));
    }

    // Drafts ---------------------------------------------------------------

    /// Keep the composer text for the chat being left, and save it.
    fn leave_chat(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.chat_id else { return };
        let text = self.composer.read(cx).text(cx);
        let changed = self
            .drafts
            .get(&previous)
            .is_none_or(|draft| draft.text != text);
        if changed {
            self.set_draft_text(previous, text, cx);
        }
        self.save_draft(previous, cx);
    }

    fn on_edited(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let chat_id = self.chat_id.unwrap_or(0);
        let text = self.composer.read(cx).text(cx);
        if text.len() > MAX_COMPOSER_DRAFT_BYTES {
            crate::toast::show(DRAFT_TOO_LONG, cx);
        }
        self.set_draft_text(chat_id, text, cx);
    }

    /// Store new draft text and save it after a short quiet period.
    fn set_draft_text(&mut self, chat_id: i64, text: String, cx: &mut Context<Self>) {
        let draft = self.drafts.entry(chat_id).or_default();
        draft.text = text;
        draft.dirty = true;
        draft.timer = Some(cx.spawn(async move |this, cx| {
            Timer::after(DRAFT_SAVE_DELAY).await;
            this.update(cx, |chat, cx| chat.save_draft(chat_id, cx))
                .ok();
        }));
    }

    fn save_draft(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get_mut(&chat_id) else {
            return;
        };
        if !draft.loaded
            || !draft.dirty
            || draft.saving
            || draft.sending
            || draft.text.len() > MAX_COMPOSER_DRAFT_BYTES
        {
            return;
        }
        draft.saving = true;
        let text = draft.text.clone();
        let revision = draft.revision;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let saved = connection
                .save_composer_draft(SaveComposerDraft {
                    chat_id,
                    expected_revision: revision,
                    text: text.clone(),
                })
                .await;
            saved.map(|draft| (text, draft))
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat_id == 0 {
                    if let Some(moved) = &mut chat.new_chat_draft_move {
                        // Only this write can advance the clear's expected revision.
                        // A stale same-text save can return an unrelated later revision.
                        moved.source_revision = Some(match &result {
                            Ok((_, saved)) if saved.revision <= revision + 1 => saved.revision,
                            _ => revision,
                        });
                        chat.clear_moved_new_chat_draft(cx);
                        return;
                    }
                }
                chat.on_draft_saved(chat_id, result, cx);
            })
            .ok();
        })
        .detach();
    }

    fn on_moved_draft_saved(&mut self, chat_id: i64, text: &str, cx: &mut Context<Self>) {
        if let Some(moved) = &mut self.new_chat_draft_move {
            if moved.destination == chat_id && moved.text.as_deref() == Some(text) {
                moved.text = None;
                self.clear_moved_new_chat_draft(cx);
            }
        }
    }

    fn clear_moved_new_chat_draft(&mut self, cx: &mut Context<Self>) {
        let Some(moved) = &self.new_chat_draft_move else {
            return;
        };
        let Some(revision) = moved.source_revision.filter(|_| moved.text.is_none()) else {
            return;
        };
        self.new_chat_draft_move = None;
        let connection = self.session.connection.clone();
        // Never rebase this clear against another device's draft.
        net::spawn(cx, async move {
            let _ = connection
                .save_composer_draft(SaveComposerDraft {
                    chat_id: 0,
                    expected_revision: revision,
                    text: String::new(),
                })
                .await;
        })
        .detach();
    }

    fn on_draft_saved(
        &mut self,
        chat_id: i64,
        result: Result<(String, ComposerDraft), ClientError>,
        cx: &mut Context<Self>,
    ) {
        if let Ok((saved_text, _)) = &result {
            self.on_moved_draft_saved(chat_id, saved_text, cx);
        }
        let Some(draft) = self.drafts.get_mut(&chat_id) else {
            return;
        };
        draft.saving = false;
        let pending = draft.pending_send.take();
        if result.is_err() {
            if let Some(pending) = pending {
                draft.sending = false;
                if chat_id != 0 {
                    self.restore_unsent(chat_id, cx);
                }
                if self.chat_id.unwrap_or(0) == chat_id && self.epoch == pending.epoch {
                    crate::toast::show(SEND_FAILURE, cx);
                }
                self.reconcile_if_pending(cx);
                self.sync_composer(cx);
            }
        } else if let Some(pending) = pending {
            if let Ok((_, saved)) = &result {
                draft.revision = draft.revision.max(saved.revision);
            }
            self.send_to(pending, cx);
            return;
        }
        let draft = self.drafts.get_mut(&chat_id).expect("draft exists");
        match result {
            Ok((saved_text, saved)) => {
                // A reply older than the revision this view already holds changes
                // nothing. Edits typed since still need their own save below.
                if saved.revision >= draft.revision {
                    draft.revision = saved.revision;
                    if draft.text == saved_text {
                        draft.dirty = false;
                    }
                }
            }
            // Another client changed the draft: take its revision and keep the typed text.
            Err(ClientError::Conflict) => {
                self.reload_draft(chat_id, cx);
                return;
            }
            Err(error) if error.definitely_rejected() => return,
            Err(_) => {
                // Re-read before another conditional save: an acknowledgement
                // may have been lost even though the draft was stored.
                draft.timer = Some(cx.spawn(async move |this, cx| {
                    Timer::after(Duration::from_secs(1)).await;
                    this.update(cx, |chat, cx| chat.reload_draft(chat_id, cx))
                        .ok();
                }));
                return;
            }
        }
        // Typing that continued while the save was in flight is saved now.
        if self.drafts.get(&chat_id).is_some_and(|draft| draft.dirty) {
            self.save_draft(chat_id, cx);
        }
    }

    fn reload_draft(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            net::retry_read(|| connection.load_composer_draft(chat_id)).await
        });
        let task = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if let Ok(draft) = result {
                    chat.apply_draft(chat_id, draft, cx);
                    chat.sync_composer(cx);
                    cx.notify();
                }
            })
            .ok();
        });
        self.drafts.entry(chat_id).or_default().read = Some(task);
    }

    /// Take the server's draft when the local text has no unsaved edits.
    fn apply_draft(&mut self, chat_id: i64, server: ComposerDraft, cx: &mut Context<Self>) {
        let draft = self.drafts.entry(chat_id).or_default();
        // Revisions only grow. A reply older than what this view has saved or
        // applied would take back newer text, so it is dropped.
        if draft.loaded && server.revision < draft.revision {
            return;
        }
        draft.loaded = true;
        draft.revision = server.revision;
        let show = !draft.dirty;
        if show {
            draft.text = server.text.clone();
        }
        let dirty = draft.dirty;
        if self.chat_id.unwrap_or(0) == chat_id && show {
            self.composer
                .update(cx, |composer, cx| composer.set_text(&server.text, cx));
        }
        if dirty {
            self.save_draft(chat_id, cx);
        }
    }

    fn deferred_at(&self, index: usize) -> Option<&TranscriptEntry> {
        self.deferred
            .binary_search_by_key(&index, |(index, _)| *index)
            .ok()
            .map(|position| &self.deferred[position].1)
    }

    fn message_body_incomplete(&self, index: usize) -> bool {
        self.deferred_at(index).is_some_and(|entry| {
            (entry.message.content.chars().count() as u64) < entry.content_chars
        })
    }

    fn load_more_message(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.loading || self.reading_message.is_some() {
            return;
        }
        let (Some(chat_id), Some(mut entry)) = (self.chat_id, self.deferred_at(index).cloned())
        else {
            return;
        };
        let message_id = entry.message.id;
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            connection
                .extend_transcript_entry(chat_id, &mut entry)
                .await?;
            Ok::<_, ClientError>(entry)
        });
        self.reading_message = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |chat, cx| {
                if chat.epoch != epoch {
                    return;
                }
                chat.reading_message = None;
                let Some(position) = chat
                    .deferred
                    .iter()
                    .position(|(_, entry)| entry.message.id == message_id)
                else {
                    return;
                };
                match result {
                    Ok(entry) => {
                        let (index, preview) = &chat.deferred[position];
                        let index = *index;
                        let mut row =
                            rows::row_from_stored(&entry.message, entry.tool_call_id.clone());
                        if let (Some(Row::Tool(current)), Row::Tool(extended)) =
                            (chat.rows.get(index), &mut row)
                        {
                            let previous = rows::row_from_stored(
                                &preview.message,
                                preview.tool_call_id.clone(),
                            );
                            if let Row::Tool(previous) = previous {
                                // Fill missing fields without replacing newer stream data.
                                if current != &previous {
                                    let mut tool = current.clone();
                                    if tool.id == previous.id {
                                        if tool.details == previous.details {
                                            tool.details = std::mem::take(&mut extended.details);
                                        }
                                        if tool.presentation_json == previous.presentation_json {
                                            tool.presentation_json =
                                                extended.presentation_json.take();
                                        }
                                    }
                                    *extended = tool;
                                }
                                if let Some(run) = &mut chat.run {
                                    if let Some(projected) =
                                        run.live_rows.iter().position(|&row| row == index).and_then(
                                            |index| run.projection.messages.get_mut(index),
                                        )
                                    {
                                        projected.content = extended.details.clone();
                                        projected.tool = Some(extended.clone());
                                    }
                                }
                            }
                        }
                        if entry.presentation_deferred
                            || (entry.message.content.chars().count() as u64) < entry.content_chars
                        {
                            chat.deferred[position].1 = entry;
                        } else {
                            chat.deferred.remove(position);
                        }
                        chat.answer_pick.borrow_mut().take();
                        chat.replace_row(index, row);
                        chat.relayout_folds();
                    }
                    Err(_) => crate::toast::show("Couldn't load more of the message.", cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    // Rows -------------------------------------------------------------------

    fn push_row(&mut self, row: Row) {
        let index = self.rows.len();
        // What you send is dated now; a live reply gets its time and bot once it's saved.
        self.stamps.push(rows::Stamp {
            at: matches!(row, Row::User { .. }).then(unix_seconds),
            bot: None,
        });
        self.rows.push(row);
        self.folds.push(Fold::Plain);
        self.activity.insert(index, ActivityRow::default());
        self.list.splice(index..index, 1);
    }

    fn replace_row(&mut self, index: usize, row: Row) {
        self.rows[index] = row;
        self.list.splice(index..index + 1, 1);
        // A script's card lists this call: measure the card again.
        if let Some(&exec) = self
            .scripts
            .iter()
            .find_map(|(exec, calls)| calls.contains(&index).then_some(exec))
        {
            self.list.splice(exec..exec + 1, 1);
        }
    }

    fn pop_row(&mut self) {
        if self.rows.pop().is_none() {
            return;
        }
        self.stamps.pop();
        self.folds.pop();
        let index = self.rows.len();
        self.activity.remove(index);
        self.list.splice(index..index + 1, 0);
    }

    /// Recompute folds and re-measure only the rows whose fold changed.
    fn relayout_folds(&mut self) {
        let thinking = self
            .run
            .as_ref()
            .is_some_and(|run| run.projection.activity.as_deref() == Some("Thinking"))
            && !matches!(self.rows.last(), Some(Row::Assistant { .. }));
        let (next, scripts, activity) = rows::transcript_folds(
            &self.rows,
            self.tool_view,
            self.codemode,
            &self.open_runs,
            &self.flipped_activity,
            self.run.is_some(),
            thinking,
            self.thinking != kanto_contracts::device_preferences::ThinkingView::Compressed,
            self.pending_bot.is_some() || self.stamps.iter().any(|stamp| stamp.bot.is_some()),
        );
        let day_lines =
            rows::day_lines(&self.rows, &self.stamps, chrono::Local::now().naive_local());
        let count = self.activity.len();
        let shared = count.min(activity.len());
        let mut changed = (0..shared).filter(|&index| {
            self.day_lines.get(&index) != day_lines.get(&index)
                || self.activity[index] != activity[index]
                || self.folds.get(index) != next.get(index)
                || self.scripts.get(&index) != scripts.get(&index)
        });
        if let Some(first) = changed.next() {
            let last = changed.next_back().unwrap_or(first);
            self.list.splice(first..last + 1, last + 1 - first);
        }
        if count != activity.len() {
            self.list.splice(shared..count, activity.len() - shared);
        }
        self.last_visible_row = activity.iter().enumerate().rev().find_map(|(index, row)| {
            (row.line.is_some()
                || (row.step != rows::ActivityStep::Hidden
                    && next.get(index).is_some_and(|fold| !fold.is_gone())))
            .then_some(index)
        });
        self.last_user_row = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Row::User { .. }));
        self.folds = next;
        self.scripts = scripts;
        self.activity = activity;
        self.day_lines = day_lines;
    }

    fn toggle_group(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.open_runs.remove(&index) {
            self.open_runs.insert(index);
        }
        self.relayout_folds();
        cx.notify();
    }

    fn toggle_activity(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.flipped_activity.remove(&index) {
            self.flipped_activity.insert(index);
        }
        self.relayout_folds();
        cx.notify();
    }

    fn toggle_output(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.unfolded_outputs.remove(&index) {
            self.unfolded_outputs.insert(index);
        }
        self.list.splice(index..index + 1, 1);
        cx.notify();
    }

    fn toggle_call(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.flipped_calls.remove(&index) {
            self.flipped_calls.insert(index);
        }
        self.list.splice(index..index + 1, 1);
        cx.notify();
    }

    /// Older transcript page, prepended above the rows the user is reading.
    fn load_older(&mut self, cx: &mut Context<Self>) {
        let (Some(chat_id), Some(before)) = (self.chat_id, self.older) else {
            return;
        };
        if self.loading_older {
            return;
        }
        self.loading_older = true;
        let epoch = self.epoch;
        let through = self.through;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            net::retry_read(|| {
                connection.transcript_page(TranscriptRequest {
                    chat_id,
                    before: Some(before),
                    through,
                    limit: PAGE_SIZE,
                })
            })
            .await
        });
        self.tasks.older = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch == epoch {
                    chat.on_older(result.map_err(|error| error.to_string()), cx);
                }
            })
            .ok();
        }));
    }

    fn on_older(&mut self, result: Result<TranscriptPage, String>, cx: &mut Context<Self>) {
        self.loading_older = false;
        match result {
            Ok(page) => {
                let TranscriptPage {
                    mut entries,
                    next_before,
                    ..
                } = page;
                entries.sort_by_key(|entry| entry.message.id);
                let (older, _, mut deferred, stamps) = opening_rows(&entries, None);
                let count = older.len();
                if count > 0 {
                    self.answer_pick.borrow_mut().take();
                    self.rows.splice(0..0, older);
                    self.stamps.splice(0..0, stamps);
                    self.load_thumbnails(0..count, cx);
                    self.installed_rows += count;
                    for (index, _) in &mut self.deferred {
                        *index += count;
                    }
                    deferred.append(&mut self.deferred);
                    self.deferred = deferred;
                    if let Some(index) = &mut self.new_row {
                        *index += count;
                    }
                    self.folds.splice(0..0, vec![Fold::Plain; count]);
                    self.activity
                        .splice(0..0, vec![ActivityRow::default(); count]);
                    self.list.splice(0..0, count);
                    // Rows moved down; the live run's row indices move with them.
                    if let Some(run) = self.run.as_mut() {
                        for row in &mut run.live_rows {
                            *row += count;
                        }
                    }
                    for set in [
                        &mut self.open_runs,
                        &mut self.flipped_activity,
                        &mut self.flipped_calls,
                        &mut self.unfolded_outputs,
                    ] {
                        *set = set.iter().map(|index| index + count).collect();
                    }
                    self.closed_reasoning = self
                        .closed_reasoning
                        .iter()
                        .map(|index| index + count)
                        .collect();
                    self.reminders = self
                        .reminders
                        .drain()
                        .map(|(index, state)| (index + count, state))
                        .collect();
                    self.relayout_folds();
                }
                self.older = next_before;
            }
            Err(_) => {}
        }
        cx.notify();
    }
}

impl ChatView {
    fn after_transcript_layout(&mut self, cx: &mut Context<Self>) {
        // Let the normal top/bottom alignment settle before checking what's on screen.
        if (self.list.max_offset_for_scrollbar().height > px(0.)) != self.list_bottom {
            cx.notify();
            return;
        }
        let viewport = self.list.viewport_bounds();
        if viewport.size.height <= px(0.) {
            return;
        }
        if std::mem::take(&mut self.reveal_new) {
            if let Some(index) = self.new_row {
                let visible = self.list.bounds_for_item(index).is_some_and(|item| {
                    let top = item.top() + px(transcript::NEW_DIVIDER_TOP);
                    top >= viewport.top()
                        && top + px(crate::theme::TEXT_CAPTION) <= viewport.bottom()
                });
                if !visible {
                    self.list.scroll_to(gpui::ListOffset {
                        item_ix: index,
                        offset_in_item: px(0.),
                    });
                    // Mark it after the divider's newly scrolled frame is drawn.
                    cx.notify();
                    return;
                }
            }
        }
        if self.tasks.mark_seen.is_some() {
            return;
        }
        if let (Some(chat_id), Some(through)) = (self.chat_id, self.ready_seen_mark()) {
            let epoch = self.epoch;
            let connection = self.session.connection.clone();
            let request = net::spawn(
                cx,
                async move { connection.mark_read(chat_id, through).await },
            );
            self.tasks.mark_seen = Some(cx.spawn(async move |this, cx| {
                let result = request.await;
                let _ = this.update(cx, |chat, cx| {
                    if chat.epoch == epoch {
                        chat.tasks.mark_seen = None;
                        if result.as_ref().is_err_and(net::is_transient) {
                            chat.failed_seen = Some(through);
                        } else if chat.mark_after_render == Some(through) {
                            chat.mark_after_render = None;
                        }
                        if chat.ready_seen_mark().is_some() {
                            cx.notify();
                        }
                    }
                });
            }));
        }
    }

    fn ready_seen_mark(&self) -> Option<i64> {
        self.mark_after_render
            .filter(|through| self.failed_seen.is_none_or(|failed| *through > failed))
    }

    /// The empty chat's question: "What’s next in <project>?" or "What’s on your mind?".
    fn heading(&self, theme: Theme) -> gpui::Div {
        // The project name is its own run: a weight highlight inside one StyledText did not
        // draw heavier than the medium question around it.
        let question = match self.project_name.as_deref() {
            Some(name) if self.project_id.is_some() => div()
                .flex()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .child("What’s next in")
                .child(
                    div()
                        .ml(px(7.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(name.to_owned()),
                )
                .child("?"),
            _ => div().child("What’s on your mind?"),
        };
        div()
            .debug_selector(|| "chat-empty-heading".into())
            .text_center()
            .text_size(px(27.))
            .line_height(px(34.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(question)
    }

    /// The question flying off as the first message goes: up 16px while it fades, 220ms
    /// cubicOut, above the composer as it glides down (the mock's composer-intro out:fly).
    fn leaving_intro(&self, theme: Theme) -> Option<AnyElement> {
        use gpui::AnimationExt;
        let leaving = self.intro_leaving?;
        let heading = self.heading(theme).relative().with_animation(
            ("chat-intro-leave", leaving),
            gpui::Animation::new(crate::motion::SLOW).with_easing(crate::motion::cubic_out),
            |heading, progress| heading.top(px(-16. * progress)).opacity(1. - progress),
        );
        Some(
            div()
                .absolute()
                .left_0()
                .bottom(gpui::relative(1.))
                .w_full()
                .pb(px(32.))
                .child(heading)
                .into_any_element(),
        )
    }

    fn leave_intro(&mut self, cx: &mut Context<Self>) {
        self.intro_moves += 1;
        let leaving = self.intro_moves;
        self.intro_leaving = Some(leaving);
        cx.spawn(async move |chat, cx| {
            cx.background_executor()
                .timer(crate::motion::SLOW + Duration::from_millis(40))
                .await;
            chat.update(cx, |chat, cx| {
                if chat.intro_leaving == Some(leaving) {
                    chat.intro_leaving = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// After a tab switch the chat around the composer fades in while the composer glides.
    fn switch_fade(&self, part: gpui::Div, name: &'static str) -> AnyElement {
        use gpui::AnimationExt;
        if self.switches == 0 {
            return part.into_any_element();
        }
        part.with_animation(
            (name, self.switches),
            gpui::Animation::new(crate::motion::SWITCH_FADE)
                .with_easing(crate::motion::css_ease_out),
            |part, progress| part.opacity(progress),
        )
        .into_any_element()
    }

    /// The mock's empty chat: the composer centred, the question 32px above it and, in a
    /// project, "or just chat" under the question. The first message moves the
    /// composer to the bottom.
    fn landing(&self, theme: Theme, composer_bottom: bool, cx: &mut Context<Self>) -> AnyElement {
        let heading = self.heading(theme);
        // A run, files or a project change in flight keeps the chat where it is.
        let locked = self.project_loading()
            || self.run.is_some()
            || self.sending()
            || self.project_changing()
            || !self.chips().is_empty();
        let skip = self.project_id.is_some().then(|| {
            div()
                .id("chat-empty-skip")
                .mt(px(6.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(6.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child("or just chat")
                .when(!locked, |skip| {
                    skip.cursor_pointer()
                        .hover(move |style| style.text_color(theme.secondary))
                        .on_click(cx.listener(|chat, _: &ClickEvent, _, cx| {
                            let none = kanto_contracts::projects::ProjectTarget::Default;
                            chat.select_project(none, cx)
                        }))
                })
        });
        // Equal room above and below keeps the composer centred; the question sits at the
        // foot of the room above it.
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .px(px(20.))
            .child(
                self.switch_fade(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .justify_end()
                        .items_center()
                        .pb(px(32.))
                        .map(|top| match self.pending_bot() {
                            Some(bot) => top.child(self.bot_intro(bot, theme, cx)),
                            None => top.child(heading).children(skip),
                        }),
                    "chat-switch-intro",
                ),
            )
            .child(crate::motion::glide(
                &self.glide,
                true,
                div()
                    .debug_selector(|| "chat-empty-composer".into())
                    .flex_none()
                    .w_full()
                    .max_w(px(column_width()))
                    .child(self.composer_pane(theme, cx)),
            ))
            .when(composer_bottom, |body| body.pb(px(22.)))
            .when(!composer_bottom, |body| {
                body.child(div().flex_1().min_h_0().w_full().pt(px(32.)))
            })
            .into_any_element()
    }

    /// Why Send is off, as the mock's quiet line under the composer.
    fn send_blocked(&self) -> Option<String> {
        if self.run.is_some() {
            return None;
        }
        match &self.runtime {
            // A catalog miss cannot distinguish a removed model from a signed-out
            // account. Admission reports the actual cause for the saved selection.
            Some(runtime) if !runtime.model_id.is_empty() => None,
            _ if self.models().next().is_some() => Some("Pick a model to send".into()),
            _ => Some("Connect a provider to send".into()),
        }
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_sidebar(cx);
        if let Some(text) = self.browser_quote.take().filter(|_| self.sidebar_open) {
            self.composer.update(cx, |composer, cx| {
                composer.insert_selection(
                    kanto_frontend_shared::conversations::chips::ChipKind::Quote {
                        text,
                        note: String::new(),
                    },
                    window,
                    cx,
                );
            });
        }
        if !self.transcript_focus.is_focused(window) {
            self.answer_pick.borrow_mut().take();
        }
        let generation = crate::settings::prefs::generation();
        if generation != self.seen_generation {
            self.seen_generation = generation;
            let prefs = crate::settings::prefs::current();
            self.thinking = prefs.thinking;
            self.closed_reasoning.clear();
            if (prefs.tool_calls, prefs.codemode_calls) != (self.tool_view, self.codemode) {
                self.show_views(prefs.tool_calls, prefs.codemode_calls, cx);
            } else {
                self.relayout_folds();
            }
            // Measured row heights belong to the sizes they were measured at.
            self.list.reset(self.activity.len());
        }
        let theme = Theme::for_appearance(window.appearance());
        let landing = self.activity.is_empty() && self.questions.is_empty() && !self.loading;
        // Switch motion: a tab switch glides the composer and the side panel from where the tab
        // before showed them and fades the chat in; the first message glides the centred
        // composer to the bottom while the question flies off. Reduced motion shows it in place.
        if let Some(shown) = crate::motion::take_switch() {
            if theme.motion {
                if let Some(top) = shown.composer_top {
                    self.glide.borrow_mut().arm(
                        top,
                        crate::motion::SWITCH,
                        crate::motion::ease_out,
                    );
                }
                if let Some(width) = shown.pane_width {
                    self.sidebar_slide.jump(self.sidebar_open);
                    self.pane_glide = Some((width, Instant::now()));
                }
                self.switches += 1;
            }
        } else if self.was_landing && !landing && theme.motion {
            let top = self.glide.borrow().top();
            if let Some(top) = top {
                self.glide.borrow_mut().arm(
                    top,
                    crate::motion::SEND_GLIDE,
                    crate::motion::send_glide_ease,
                );
            }
            if self.pending_bot().is_none() {
                self.leave_intro(cx);
            }
        }
        self.was_landing = landing;
        let body: AnyElement = if landing {
            self.landing(theme, crate::settings::prefs::current().composer_bottom, cx)
        } else {
            let weak = cx.entity().downgrade();
            // A chat that fits the pane starts at its top. One that overflows stays anchored
            // to its newest row.
            let rows = self.transcript_list(window, cx);
            if self.transcript_visible
                && self.tasks.return_to_chat.is_none()
                && !self.loading
                && (self.reveal_new || self.ready_seen_mark().is_some())
            {
                let epoch = self.epoch;
                let chat = weak.clone();
                window.on_next_frame(move |_, cx| {
                    let _ = chat.update(cx, |chat, cx| {
                        if chat.epoch == epoch && chat.transcript_visible && !chat.loading {
                            chat.after_transcript_layout(cx);
                        }
                    });
                });
            }
            let transcript = list(rows, move |index, window, cx| {
                weak.update(cx, |chat, cx| chat.render_row(index, window, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
            .size_full();
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(crate::panes::region(
                    &self.transcript_focus,
                    crate::panes::Kind::Stack,
                    theme.accent,
                    div()
                        .track_focus(&self.transcript_focus)
                        .flex_1()
                        .min_h_0()
                        .pt(px(26.))
                        .on_scroll_wheel(cx.listener(|this, _: &gpui::ScrollWheelEvent, _, cx| {
                            if this.answer_pick.borrow_mut().take().is_some() {
                                cx.notify();
                            }
                        }))
                        .child(transcript),
                ))
                .map(|part| self.switch_fade(part, "chat-switch-transcript"))
        };
        let reopen = self.chat_id.filter(|_| self.load_failed).map(|id| {
            div()
                .w_full()
                .max_w(px(column_width()))
                .mx_auto()
                .px_4()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_sm()
                .child("Couldn't open the chat.")
                .child(
                    crate::settings::layout::outline_button("reopen-chat", "Reopen", theme)
                        .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                            chat.load(id, cx);
                        })),
                )
        });
        // A landing chat shows the composer in the body instead.
        let bottom_composer = div()
            .w_full()
            .px(px(18.))
            .pb(px(22.))
            .child(crate::motion::glide(
                &self.glide,
                true,
                div()
                    .max_w(px(column_width()))
                    .mx_auto()
                    .relative()
                    .children(self.leaving_intro(theme))
                    .child(self.composer_pane(theme, cx))
                    .when(self.latest_shown(), |column| {
                        column.child(
                            div()
                                .absolute()
                                .top(px(-40.))
                                .left_0()
                                .w_full()
                                .flex()
                                .justify_center()
                                .child(
                                    crate::motion::feedback(
                                        crate::dropdown::surface(theme)
                                            .id("jump-latest")
                                            .debug_selector(|| "jump-latest".into())
                                            .flex_row()
                                            .items_center()
                                            .h(px(28.))
                                            .p_0()
                                            .px(px(10.))
                                            .gap(px(7.))
                                            .rounded(px(6.))
                                            .text_size(px(12.))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                                this.jump_latest(cx)
                                            }))
                                            .on_key_down(cx.listener(
                                                |this, event: &gpui::KeyDownEvent, _, cx| {
                                                    if matches!(
                                                        event.keystroke.key.as_str(),
                                                        "enter" | "space"
                                                    ) {
                                                        cx.stop_propagation();
                                                        this.jump_latest(cx);
                                                    }
                                                },
                                            )),
                                        theme.panel,
                                        theme.hover,
                                        theme.hover,
                                        theme.motion,
                                    )
                                    .timing(crate::motion::HOVER, crate::motion::ease)
                                    .focus_outline(theme.secondary)
                                    .child(icons::icon(icons::ARROW_DOWN, px(13.), theme.text))
                                    .child("Latest"),
                                ),
                        )
                    }),
            ));
        // The art fades as the first message arrives; the reading column comes in with it.
        let fade = self
            .backdrop_fade
            .draw(if landing { 0. } else { 1. }, theme.motion, window);
        let main = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(background::backdrop(
                background::scene(false, !landing),
                fade,
                Some(column_width()),
                theme,
            ))
            .child(crate::panes::column(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(div().relative().flex_1().min_h_0().child(body))
                    .children(reopen)
                    .children((!landing).then_some(bottom_composer))
                    .children(self.model_unavailable_dialog(theme, window, cx))
                    .children(self.recovery_dialog(theme, window, cx)),
            ));
        let mut row = div()
            .debug_selector(|| "chat-view".into())
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .child(main)
            .on_action(cx.listener(|this, _: &AddSelectedText, window, cx| {
                this.add_selection(window, cx);
            }))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.question_key(event, window, cx) || this.subagent_key(event, window, cx) {
                    cx.stop_propagation();
                } else if markdown::add_key(event) {
                    cx.stop_propagation();
                    if !event.is_held {
                        this.add_selection(window, cx);
                    }
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if let Some(side) = &this.sidebar {
                    side.update(cx, |side, cx| side.drag_move(event, cx));
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
                    if let Some(side) = &this.sidebar {
                        side.update(cx, |side, _| side.end_drag());
                    }
                }),
            );
        let progress = self
            .sidebar_slide
            .draw(self.sidebar_open, theme.motion, window);
        let width = self
            .sidebar
            .as_ref()
            .map(|side| side.read(cx).pane_width(window));
        // A tab switch glides the panel from the width the tab before showed it at to this
        // tab's (mock switch-motion.ts), 340ms eased; the slide rests underneath.
        let open_width = width
            .filter(|_| self.sidebar_open)
            .map_or(0., |width| width + 1.);
        let gliding = self.pane_glide.and_then(|(from, started)| {
            let t = started.elapsed().as_secs_f32() / crate::motion::SWITCH.as_secs_f32();
            (t < 1.).then(|| from + (open_width - from) * crate::motion::ease_out(t))
        });
        if gliding.is_some() {
            window.request_animation_frame();
        } else {
            self.pane_glide = None;
        }
        let shown = gliding.unwrap_or_else(|| width.map_or(0., |width| (width + 1.) * progress));
        crate::motion::show_pane(shown);
        if let Some((side, width)) = self.sidebar.as_ref().zip(width).filter(|_| shown > 0.) {
            // Sliding open, the panel comes in from the right; gliding, it keeps its left edge.
            let left = if gliding.is_some() {
                0.
            } else {
                width * (1. - progress)
            };
            row = row.child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(shown))
                    .h_full()
                    .overflow_hidden()
                    .child(
                        crate::panes::region(
                            &self.panel_focus,
                            crate::panes::Kind::Plain,
                            theme.accent,
                            div()
                                .absolute()
                                .left(px(left))
                                .h_full()
                                .track_focus(&self.panel_focus)
                                .border_l_1()
                                .border_color(theme.line)
                                .child(side.clone()),
                        )
                        .entry({
                            let chat = cx.entity().downgrade();
                            move |window, cx| {
                                let _ = chat.update(cx, |chat, cx| chat.focus_panel(window, cx));
                            }
                        }),
                    ),
            );
        }
        // The right panel's toggle sits in the content panel's top-right corner, over the
        // panel's header while it is open.
        row.child(
            div().absolute().top(px(8.)).right(px(8.)).child(
                crate::workspace::chrome_button(
                    "conversation-surfaces",
                    icons::PANEL_RIGHT,
                    if self.sidebar_open {
                        theme.text
                    } else {
                        theme.muted
                    },
                    theme,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_sidebar(cx))),
            ),
        )
    }
}
