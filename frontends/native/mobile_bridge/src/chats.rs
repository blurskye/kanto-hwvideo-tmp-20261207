//! Chat operations on one paired runtime. Each call opens the saved connection it
//! needs. A watch keeps its state for the life of one run.

use crate::api::{
    ActiveRun, AskedChatView, ChatEditSnapshot, ChatGoal, ChatHistory, ChatSendFailure,
    ChatSidebar, ChatSummary, DraftState, EarlierRows, GoalIntent, PhoneRowStatus,
    PhoneUsageAccount, PhoneUsageLimit, ProjectGroup, RememberedChatSummary, RowTime, RowWriter,
    RunOutcome, RunStatus, RunUpdate, SendOutcome,
};
use crate::frb_generated::StreamSink;
use crate::machines::{self, describe};
use crate::runtime;
use crate::transcript::{self, Emitted, Item, LiveRun};
use futures_channel::mpsc::channel;
use futures_util::{future::join_all, FutureExt, SinkExt, StreamExt};
use kanto_client::{
    attention::AttentionConnection,
    connection::{
        ClientError, ClientSession, GoalConnection, ResourceContext, RunEvents,
        RunSubmissionConnection, RuntimeConnection,
    },
    conversations::{drafts::ComposerDraftConnection, ConversationConnection, SteerChatError},
    iroh::IrohConnection,
    providers::ProviderAccountsConnection,
    service::{ServiceConnection, Transport},
};
use kanto_contracts::{
    attention::AttentionFeed,
    conversations::{
        browse::{ChatGroup, ChatPageRequest, ChatPlacement},
        drafts::{ComposerDraft, SaveComposerDraft},
        sessions::{ChatProjectChange, StoredChatSummary},
        transcript::{TranscriptEntry, TranscriptRequest, PAGE_SIZE},
    },
    runs::{
        access::AccessScope,
        history::RunListRequest,
        questions::AnswerQuestion,
        submissions::{
            ComposerDraftDisposition, ComposerSubmissionReceipt, ComposerSubmissionReference,
            ComposerSubmissionStatus, SubmitComposerRun,
        },
        AgentChatIntent, AgentRunInspection, AgentRunMode, RunStop,
    },
};
use kanto_frontend_shared::commands::goal::{self, GoalCommand};
use kanto_frontend_shared::conversations::questions::AnswerDraft;
use kanto_frontend_shared::presentation::{
    relative_time::parse_timestamp,
    row_status::{facts_from, row_status, RowStatus, StatusFacts},
    runtime_selection::is_ready,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use tokio::time::sleep;

const ACTIVE_CHECK_CONCURRENCY: usize = 6;
/// Events that have already arrived are applied and sent as one update, up to this many.
const WATCH_BATCH_LIMIT: usize = 128;
/// Failed reconnects in a row before the watch reports the run as lost.
const WATCH_MAX_FAILURES: u32 = 12;
/// Transcript pages read backwards to find where a running chat's history ends.
const MAX_BOUNDARY_PAGES: usize = 50;

struct Page {
    items: Vec<Item>,
    next_before: Option<i64>,
    last_message_id: Option<i64>,
    started_by: Option<String>,
    times: Vec<RowTime>,
    writers: Vec<RowWriter>,
}

pub(crate) async fn list(machine_id: String) -> Result<Vec<ProjectGroup>, String> {
    let connection = machines::connection(&machine_id)?;
    let chats = connection.all_chats().await.map_err(describe)?;
    groups(&connection, chats).await
}

pub(crate) async fn sidebar(
    machine_id: String,
    after: Option<String>,
) -> Result<ChatSidebar, String> {
    let connection = machines::connection(&machine_id)?;
    let after = after
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| describe(ClientError::InvalidRequest))?;
    let page = connection
        .chat_page(ChatPageRequest {
            group: ChatGroup::All,
            query: String::new(),
            after,
            limit: 100,
        })
        .await
        .map_err(describe)?;
    let next = page
        .next
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| describe(ClientError::InvalidResponse))?;
    let groups = groups(&connection, page.chats).await?;
    Ok(ChatSidebar {
        revision: page.revision,
        groups,
        next,
    })
}

pub(crate) async fn remembered(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<RememberedChatSummary>, String> {
    remembered_from(&machines::connection(&machine_id)?, chat_id).await
}

async fn remembered_from<T: Transport>(
    connection: &ServiceConnection<T>,
    chat_id: i64,
) -> Result<Option<RememberedChatSummary>, String> {
    let chats = connection
        .chat_summaries(&[chat_id])
        .await
        .map_err(describe)?;
    Ok(chats.into_iter().next().map(remembered_row))
}

/// The project chat a bot asked: its status and, once settled, what the
/// project's agent said last. A gone chat reads as idle with no chat.
pub(crate) async fn asked(machine_id: String, chat_id: i64) -> Result<AskedChatView, String> {
    let connection = machines::connection(&machine_id)?;
    let stored = connection
        .chat_summaries(&[chat_id])
        .await
        .map_err(describe)?
        .into_iter()
        .next();
    let Some(stored) = stored else {
        return Ok(AskedChatView {
            chat: None,
            status: PhoneRowStatus::Idle,
            answer: None,
            answered_at: None,
        });
    };
    let (running, attention) =
        futures_util::join!(connection.active_run(chat_id), connection.attention());
    let running = matches!(running, Ok(Some(_)));
    // A failed attention read must not hide the chat's own state.
    let attention = attention.unwrap_or_else(|_| AttentionFeed {
        rows: Vec::new(),
        count: 0,
    });
    let status = phone_status(row_status(&facts_from(&attention, &stored, running)));
    let settled = matches!(status, PhoneRowStatus::Done | PhoneRowStatus::Idle);
    let reply = if settled {
        connection
            .transcript_page(TranscriptRequest {
                chat_id,
                before: None,
                through: i64::MAX,
                limit: PAGE_SIZE,
            })
            .await
            .ok()
            .and_then(|page| last_reply(&page.entries))
    } else {
        None
    };
    let (answer, answered_at) = reply.unzip();
    Ok(AskedChatView {
        chat: Some(remembered_row(stored)),
        status,
        answer,
        answered_at: answered_at.flatten(),
    })
}

/// The newest non-empty reply of the chat's agent, with when it came.
fn last_reply(entries: &[TranscriptEntry]) -> Option<(String, Option<i64>)> {
    entries
        .iter()
        .rev()
        .map(|entry| &entry.message)
        .find(|message| message.role == "assistant" && !message.content.trim().is_empty())
        .map(|message| (message.content.clone(), message.created_at))
}

fn remembered_row(chat: StoredChatSummary) -> RememberedChatSummary {
    RememberedChatSummary {
        project_id: chat.project_id,
        chat: ChatSummary {
            id: chat.id,
            title: chat.title,
            bot_ids: chat.bot_ids,
            updated_at: parse_timestamp(&chat.updated_at),
            seen_through: chat.seen_through,
            last_message_id: chat.last_message_id,
            unread: chat.unread,
            running_run_id: None,
            status: None,
            bot_status: None,
        },
    }
}

async fn groups(
    connection: &IrohConnection,
    chats: Vec<StoredChatSummary>,
) -> Result<Vec<ProjectGroup>, String> {
    let projects = connection.list_projects().await.map_err(describe)?;
    let (mut running, attention) = futures_util::join!(
        running_runs(connection, chats.iter().map(|chat| chat.id).collect()),
        connection.attention(),
    );
    // A failed attention read must not hide the chat list or its seen cursors.
    let attention = attention.unwrap_or_else(|_| AttentionFeed {
        rows: Vec::new(),
        count: 0,
    });

    let mut groups: Vec<ProjectGroup> = projects
        .into_iter()
        .map(|project| ProjectGroup {
            project_id: Some(project.id),
            title: project.title,
            chats: Vec::new(),
        })
        .collect();
    let mut loose = ProjectGroup {
        project_id: None,
        title: "Chats".to_owned(),
        chats: Vec::new(),
    };
    for chat in chats {
        let running_run_id = running.remove(&chat.id);
        let (status, bot_status) =
            phone_statuses(facts_from(&attention, &chat, running_run_id.is_some()));
        let summary = ChatSummary {
            running_run_id,
            status: Some(status),
            bot_status: Some(bot_status),
            seen_through: chat.seen_through,
            last_message_id: chat.last_message_id,
            unread: chat.unread,
            id: chat.id,
            title: chat.title,
            bot_ids: chat.bot_ids,
            updated_at: parse_timestamp(&chat.updated_at),
        };
        let project = chat
            .project_id
            .and_then(|id| groups.iter_mut().find(|group| group.project_id == Some(id)));
        match project {
            Some(group) => group.chats.push(summary),
            None => loose.chats.push(summary),
        }
    }
    if !loose.chats.is_empty() {
        groups.push(loose);
    }
    Ok(groups)
}

fn phone_statuses(facts: StatusFacts) -> (PhoneRowStatus, PhoneRowStatus) {
    let status = phone_status(row_status(&facts));
    (status, status)
}

fn phone_status(status: RowStatus) -> PhoneRowStatus {
    match status {
        RowStatus::Ask => PhoneRowStatus::Ask,
        RowStatus::Question => PhoneRowStatus::Question,
        RowStatus::Limited => PhoneRowStatus::Limited,
        RowStatus::Working => PhoneRowStatus::Working,
        RowStatus::Failed => PhoneRowStatus::Failed,
        RowStatus::Done => PhoneRowStatus::Done,
        RowStatus::Idle => PhoneRowStatus::Idle,
    }
}

pub(crate) async fn mark_seen(
    machine_id: String,
    chat_id: i64,
    through: i64,
) -> Result<(), String> {
    machines::connection(&machine_id)?
        .mark_read(chat_id, through)
        .await
        .map_err(describe)
}

/// Chats whose active run the runtime reports. A chat whose state cannot be read
/// counts as idle here; opening it shows the problem.
async fn running_runs(connection: &IrohConnection, chat_ids: Vec<i64>) -> HashMap<i64, String> {
    let mut running = HashMap::new();
    for batch in chat_ids.chunks(ACTIVE_CHECK_CONCURRENCY) {
        let checks = batch.iter().map(|&id| connection.active_run(id));
        for (id, result) in batch.iter().zip(join_all(checks).await) {
            if let Ok(Some(run)) = result {
                running.insert(*id, run.run_id);
            }
        }
    }
    running
}

pub(crate) async fn edit_snapshot(
    machine_id: String,
    chat_id: i64,
) -> Result<ChatEditSnapshot, String> {
    let snapshot = machines::connection(&machine_id)?
        .chat_edit_snapshot(chat_id)
        .await
        .map_err(describe)?;
    Ok(ChatEditSnapshot {
        title: snapshot.title,
        project_id: snapshot.project_id,
        project_title: snapshot.project_title,
        last_message_id: snapshot.last_message_id,
    })
}

pub(crate) async fn edit(
    machine_id: String,
    chat_id: i64,
    expected_title: String,
    expected_project_id: Option<i64>,
    title: Option<String>,
    last_message_id: i64,
) -> Result<bool, String> {
    use kanto_contracts::conversations::edit::{ChatAction, ChatEdit};
    let result = machines::connection(&machine_id)?
        .edit_chat(ChatEdit {
            chat_id,
            expected_title,
            expected_project_id,
            action: match title {
                Some(title) => ChatAction::Rename { title },
                None => ChatAction::Delete { last_message_id },
            },
        })
        .await;
    match result {
        Ok(()) => Ok(true),
        Err(ClientError::Conflict) => Ok(false),
        Err(error) => Err(describe(error)),
    }
}

pub(crate) async fn move_to(
    machine_id: String,
    chat_id: i64,
    project_id: Option<i64>,
    expected_project_id: Option<i64>,
) -> Result<(), String> {
    machines::connection(&machine_id)?
        .move_chat(ChatProjectChange {
            chat_id,
            project_id,
            expected_project_id,
        })
        .await
        .map_err(describe)
}

pub(crate) async fn place(
    machine_id: String,
    chat_id: i64,
    anchor_id: i64,
    after: bool,
    revision: i64,
) -> Result<i64, String> {
    let request = ChatPlacement {
        chat_id,
        anchor_id,
        after,
        revision,
    };
    machines::connection(&machine_id)?
        .place_chat(request)
        .await
        .map_err(|_| "Couldn't move the chat.".into())
}

pub(crate) async fn fork(
    machine_id: String,
    chat_id: i64,
    message_id: i64,
) -> Result<ChatSummary, String> {
    let chat = machines::connection(&machine_id)?
        .fork_chat(chat_id, message_id)
        .await
        .map_err(describe)?;
    Ok(ChatSummary {
        id: chat.id,
        title: chat.title,
        running_run_id: None,
        status: None,
        bot_status: None,
        seen_through: chat.seen_through,
        last_message_id: chat.last_message_id,
        unread: chat.unread,
        bot_ids: chat.bot_ids,
        updated_at: parse_timestamp(&chat.updated_at),
    })
}

pub(crate) async fn create_project(machine_id: String, title: String) -> Result<i64, String> {
    machines::connection(&machine_id)?
        .create_project(title, None)
        .await
        .map_err(describe)
}

pub(crate) async fn create(machine_id: String, project_id: Option<i64>) -> Result<i64, String> {
    let connection = machines::connection(&machine_id)?;
    let chat_id = connection
        .create_chat("New chat".to_owned())
        .await
        .map_err(describe)?;
    if let Some(project_id) = project_id {
        connection
            .move_chat(ChatProjectChange {
                chat_id,
                project_id: Some(project_id),
                expected_project_id: None,
            })
            .await
            .map_err(describe)?;
    }
    Ok(chat_id)
}

pub(crate) async fn create_with_bot(machine_id: String, bot_id: String) -> Result<i64, String> {
    machines::connection(&machine_id)?
        .create_chat_with_bot("New chat".to_owned(), bot_id)
        .await
        .map_err(describe)
}

pub(crate) fn parse_goal(text: &str) -> Option<GoalIntent> {
    Some(match goal::parse(text)? {
        GoalCommand::Show => GoalIntent::Show,
        GoalCommand::Set(value) => GoalIntent::Set { value },
        GoalCommand::Clear => GoalIntent::Clear,
    })
}

pub(crate) async fn apply_goal(
    machine_id: String,
    chat_id: i64,
    intent: GoalIntent,
    expected_revision: Option<i64>,
) -> Result<ChatGoal, String> {
    let connection = machines::connection(&machine_id)?;
    let principal_id =
        kanto_client::machines_client::paired_principal(&machine_id).map_err(describe)?;
    let runtime_id = machines::runtime_id(&machine_id, &connection).await?;
    let session = ClientSession::new(
        connection,
        ResourceContext {
            runtime_id,
            principal_id,
            project_directory_id: None,
        },
    );
    apply_goal_to(&session, chat_id, intent, expected_revision)
        .await
        .map_err(describe)
}

async fn apply_goal_to(
    session: &ClientSession<impl GoalConnection>,
    chat_id: i64,
    intent: GoalIntent,
    expected_revision: Option<i64>,
) -> Result<ChatGoal, ClientError> {
    if chat_id > 0 && intent == GoalIntent::Clear && expected_revision.is_none() {
        return Err(ClientError::Conflict);
    }
    let expected_revision = expected_revision
        .map(u64::try_from)
        .transpose()
        .map_err(|_| ClientError::InvalidRequest)?;
    let command = match &intent {
        GoalIntent::Show => GoalCommand::Show,
        GoalIntent::Set { value } => GoalCommand::Set(value.clone()),
        GoalIntent::Clear => GoalCommand::Clear,
    };
    let result = session
        .apply_goal(chat_id, command, expected_revision)
        .await
        .into_current(session)?;
    match &intent {
        GoalIntent::Set { value } if result.value.as_deref() != Some(value.trim()) => {
            return Err(ClientError::InvalidResponse);
        }
        GoalIntent::Clear if result.value.is_some() => return Err(ClientError::InvalidResponse),
        _ => {}
    }
    Ok(ChatGoal {
        chat_id: result.chat_id,
        revision: i64::try_from(result.revision).map_err(|_| ClientError::InvalidResponse)?,
        value: result.value,
    })
}

/// The newest history of a chat. A running chat's history ends where its live
/// replay begins, so no persisted row is shown twice and none falls between them.
pub(crate) async fn open(machine_id: String, chat_id: i64) -> Result<ChatHistory, String> {
    let connection = machines::connection(&machine_id)?;
    let active = connection.active_run(chat_id).await.map_err(describe)?;
    let through = match &active {
        Some(run) => history_boundary(&connection, chat_id, run.transcript_message_id).await?,
        None => i64::MAX,
    };
    let page = load_page(&connection, chat_id, None, through, None, active.is_some()).await?;
    Ok(ChatHistory {
        rows: transcript::fold_rows(&page.items),
        next_before: page.next_before,
        active_run: active.map(|run| ActiveRun {
            run_id: run.run_id,
            replay_after: run.replay_after,
        }),
        last_message_id: page.last_message_id,
        started_by: page.started_by,
        times: page.times,
        writers: page.writers,
    })
}

async fn checked_run(
    connection: &IrohConnection,
    chat_id: i64,
    run_id: &str,
) -> Result<AgentRunInspection, String> {
    connection
        .inspect_run(run_id)
        .await
        .map_err(describe)?
        .filter(|run| run.chat_id == chat_id && run.parent_run_id.is_none())
        .ok_or_else(|| describe(ClientError::InvalidRequest))
}

pub(crate) async fn read_usage_limit(
    machine_id: String,
    chat_id: i64,
    run_id: String,
) -> Result<PhoneUsageLimit, String> {
    let connection = machines::connection(&machine_id)?;
    let run = checked_run(&connection, chat_id, &run_id).await?;
    let state = run
        .usage_limit
        .ok_or_else(|| describe(ClientError::InvalidRequest))?;
    Ok(transcript::usage_limit(
        run_id,
        state,
        run.latest_continuation_run_id,
    ))
}

pub(crate) async fn set_resume_at_reset(
    machine_id: String,
    chat_id: i64,
    run_id: String,
    on: bool,
) -> Result<PhoneUsageLimit, String> {
    let connection = machines::connection(&machine_id)?;
    checked_run(&connection, chat_id, &run_id).await?;
    let state = connection
        .set_resume_at_reset(&run_id, on)
        .await
        .map_err(describe)?;
    Ok(transcript::usage_limit(run_id, state, None))
}

async fn available_accounts(
    connection: &IrohConnection,
    stop: &RunStop,
) -> Result<Vec<PhoneUsageAccount>, String> {
    let RunStop::UsageLimit {
        provider,
        account_id,
        ..
    } = stop;
    let rows = connection
        .list_provider_accounts(provider.clone())
        .await
        .map_err(describe)?;
    Ok(rows
        .into_iter()
        .filter(|account| &account.id != account_id && is_ready(account))
        .map(|account| PhoneUsageAccount {
            id: account.id,
            label: account.label,
        })
        .collect())
}

pub(crate) async fn usage_accounts(
    machine_id: String,
    chat_id: i64,
    run_id: String,
) -> Result<Vec<PhoneUsageAccount>, String> {
    let connection = machines::connection(&machine_id)?;
    let run = checked_run(&connection, chat_id, &run_id).await?;
    let state = run
        .usage_limit
        .ok_or_else(|| describe(ClientError::InvalidRequest))?;
    if !state.can_resume || run.latest_continuation_run_id.is_some() {
        return Err(describe(ClientError::InvalidRequest));
    }
    available_accounts(&connection, &state.stop).await
}

pub(crate) async fn resume_on_account(
    machine_id: String,
    chat_id: i64,
    run_id: String,
    account_id: String,
) -> Result<PhoneUsageLimit, String> {
    let connection = machines::connection(&machine_id)?;
    let run = checked_run(&connection, chat_id, &run_id).await?;
    let state = run
        .usage_limit
        .ok_or_else(|| describe(ClientError::InvalidRequest))?;
    let account = available_accounts(&connection, &state.stop)
        .await?
        .into_iter()
        .find(|account| account.id == account_id)
        .ok_or_else(|| describe(ClientError::InvalidRequest))?;
    let started = connection
        .resume_run(&run_id, &account_id)
        .await
        .map_err(describe)?;
    // An accepted continuation must not turn into a failed write if a read
    // cannot confirm it. The admission response already gives us its identity.
    let mut limit = transcript::usage_limit(run_id, state, Some(started.run_id));
    limit.resume_at_reset = false;
    limit.resumed_at_reset = false;
    limit.resumed_account = Some(account.label);
    limit.can_resume = false;
    Ok(limit)
}

/// Where a running chat's history ends, found from the newest transcript pages.
/// The live replay starts after the run's last assistant completion, so the
/// history must include everything up to that completion and nothing after it.
async fn history_boundary(
    connection: &IrohConnection,
    chat_id: i64,
    through: i64,
) -> Result<i64, String> {
    let mut before = None;
    for _ in 0..MAX_BOUNDARY_PAGES {
        let page = connection
            .transcript_page(TranscriptRequest {
                chat_id,
                before,
                through,
                limit: PAGE_SIZE,
            })
            .await
            .map_err(describe)?;
        if let Some(boundary) = boundary_in(&page.entries) {
            return Ok(boundary);
        }
        match page.next_before {
            Some(next) => before = Some(next),
            None => break,
        }
    }
    Ok(0)
}

/// The newest row in an ascending page that ends a turn, or None.
fn boundary_in(entries: &[TranscriptEntry]) -> Option<i64> {
    entries
        .iter()
        .rev()
        .find(|entry| {
            matches!(entry.message.role.as_str(), "user" | "assistant")
                || entry.usage_limit.is_some()
        })
        .map(|entry| entry.message.id)
}

pub(crate) async fn earlier(
    machine_id: String,
    chat_id: i64,
    before: i64,
) -> Result<EarlierRows, String> {
    let connection = machines::connection(&machine_id)?;
    // The exclusive cursor also names the first message on the already-loaded
    // page, whose role decides whether the previous page ended a response.
    let next = connection
        .transcript_page(TranscriptRequest {
            chat_id,
            before: None,
            through: before,
            limit: 1,
        })
        .await
        .map_err(describe)?
        .entries
        .into_iter()
        .next()
        .filter(|entry| entry.message.id == before)
        .ok_or_else(|| describe(ClientError::InvalidResponse))?;
    let page = load_page(
        &connection,
        chat_id,
        Some(before),
        i64::MAX,
        Some(&next.message.role),
        false,
    )
    .await?;
    Ok(EarlierRows {
        rows: transcript::fold_rows(&page.items),
        next_before: page.next_before,
        times: page.times,
        writers: page.writers,
    })
}

async fn load_page(
    connection: &IrohConnection,
    chat_id: i64,
    before: Option<i64>,
    through: i64,
    next_role: Option<&str>,
    run_active: bool,
) -> Result<Page, String> {
    let page = connection
        .transcript_page(TranscriptRequest {
            chat_id,
            before,
            through,
            limit: PAGE_SIZE,
        })
        .await
        .map_err(describe)?;
    let mut items = Vec::with_capacity(page.entries.len());
    let mut last_message_id = None;
    let mut times = Vec::new();
    let mut writers = Vec::new();
    let mut boundary = next_role.map_or(!run_active, |role| role == "user");
    for mut entry in page.entries.into_iter().rev() {
        let final_answer = history_final(&mut boundary, &entry.message.role);
        let created_at = entry.message.created_at;
        if let Some(notice) = entry.usage_limit.take() {
            let id = format!("m:{}", entry.message.id);
            if let Some(at) = created_at {
                times.push(RowTime { id: id.clone(), at });
            }
            items.push(Item::UsageLimit {
                id,
                limit: transcript::usage_limit(notice.run_id, notice.state, None),
            });
            continue;
        }
        let entry = load_full_entry(connection, chat_id, entry).await?;
        if let Some(item) =
            transcript::stored_item(&entry.message, entry.tool_call_id, entry.failed_run)
        {
            last_message_id.get_or_insert(entry.message.id);
            if let Some(at) = created_at {
                times.push(RowTime {
                    id: item.id().to_owned(),
                    at,
                });
            }
            if let Some(bot_id) = transcript::writer(&entry.message) {
                writers.push(RowWriter {
                    id: item.id().to_owned(),
                    bot_id,
                });
            }
            items.push(item.with_final_answer(final_answer));
        }
    }
    items.reverse();
    times.reverse();
    writers.reverse();
    Ok(Page {
        items,
        next_before: page.next_before,
        last_message_id,
        started_by: page.started_by,
        times,
        writers,
    })
}

/// Scan backwards so only the last assistant in each finished turn is eligible.
fn history_final(boundary: &mut bool, role: &str) -> bool {
    let final_answer = *boundary && role == "assistant";
    match role {
        "user" => *boundary = true,
        "compaction" => {}
        _ => *boundary = false,
    }
    final_answer
}

/// The whole stored message. A transcript page carries only its first chunk, and
/// a deferred tool presentation is fetched separately.
async fn load_full_entry(
    connection: &IrohConnection,
    chat_id: i64,
    mut entry: TranscriptEntry,
) -> Result<TranscriptEntry, String> {
    connection
        .hydrate_transcript_entry(chat_id, &mut entry)
        .await
        .map_err(describe)?;
    Ok(entry)
}

pub(crate) async fn load_draft(machine_id: String, chat_id: i64) -> Result<DraftState, String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .load_composer_draft(chat_id)
        .await
        .map(draft_state)
        .map_err(describe)
}

pub(crate) async fn save_draft(
    machine_id: String,
    chat_id: i64,
    expected_revision: i64,
    text: String,
) -> Result<DraftState, String> {
    let connection = machines::connection(&machine_id)?;
    let request = SaveComposerDraft {
        chat_id,
        expected_revision: revision(expected_revision)?,
        text,
    };
    connection
        .save_composer_draft(request)
        .await
        .map(draft_state)
        .map_err(describe)
}

fn draft_state(draft: ComposerDraft) -> DraftState {
    DraftState {
        text: draft.text,
        revision: draft.revision as i64,
    }
}

fn revision(value: i64) -> Result<u64, String> {
    u64::try_from(value).map_err(|_| "The draft changed. Reopen the chat.".to_owned())
}

/// Submits `text` as a new run, taking it out of the saved draft.
///
/// `draft_revision` is the revision the send began at. A retry of an unconfirmed
/// send passes that same revision, so it derives the same submission reference.
/// The runtime answers an accepted reference with its first receipt, so a retry
/// reconciles first and only submits when the runtime has no record of it.
pub(crate) async fn send(
    machine_id: String,
    chat_id: i64,
    text: String,
    draft_revision: i64,
    attachment_ids: Vec<String>,
    speed: String,
    bot_id: Option<String>,
    queued_id: Option<String>,
    read_only: bool,
) -> Result<SendOutcome, ChatSendFailure> {
    if text.trim().is_empty() && attachment_ids.is_empty() {
        return Err(ChatSendFailure::Rejected);
    }
    // Goal commands are sent through apply_chat_goal, not as model requests.
    if parse_goal(&text).is_some() {
        return Err(ChatSendFailure::Rejected);
    }
    let began_at = revision(draft_revision).map_err(|_| ChatSendFailure::Rejected)?;
    let connection = machines::connection(&machine_id).map_err(|_| ChatSendFailure::Rejected)?;
    let runtime_id = machines::runtime_id(&machine_id, &connection)
        .await
        .map_err(|_| ChatSendFailure::Rejected)?;
    let reference = ComposerSubmissionReference {
        runtime_id,
        nonce: queued_id
            .clone()
            .unwrap_or_else(|| submission_nonce(chat_id, began_at, &text)),
    };
    if let ComposerSubmissionStatus::Accepted(receipt) = connection
        .original_composer_status(reference.clone())
        .await
        .map_err(|_| ChatSendFailure::Rejected)?
    {
        return Ok(send_outcome(receipt, began_at, true));
    }
    if read_only {
        return Err(ChatSendFailure::NotObserved);
    }
    let selection = connection
        .load_chat_runtime(chat_id)
        .await
        .map_err(|_| ChatSendFailure::Rejected)?;
    let access_scope = selection
        .as_ref()
        .and_then(|runtime| runtime.access_scope)
        .unwrap_or_default();

    // A queued send does not touch the live draft. A normal send must never
    // replace a draft written by another client after this send began.
    let saved = if queued_id.is_some() {
        None
    } else {
        let current = connection
            .load_composer_draft(chat_id)
            .await
            .map_err(|_| ChatSendFailure::Rejected)?;
        Some(if current.revision == began_at && current.text == text {
            current
        } else {
            connection
                .save_composer_draft(SaveComposerDraft {
                    chat_id,
                    expected_revision: began_at,
                    text: text.clone(),
                })
                .await
                .map_err(|error| match error {
                    ClientError::Conflict => ChatSendFailure::DraftChanged,
                    _ => ChatSendFailure::Rejected,
                })?
        })
    };
    let plan = kanto_contracts::plan_command::parse(&text);
    let mode = if plan.is_some() {
        AgentRunMode::Plan
    } else {
        AgentRunMode::Build
    };
    let prompt = plan.map(str::to_owned).unwrap_or(text);
    let submitted = SubmitComposerRun {
        reference,
        intent: AgentChatIntent {
            codemode: None,
            project_directory_id: None,
            preferred_account_id: None,
            model_selection: selection
                .as_ref()
                .and_then(|runtime| runtime.model_selection.clone()),
            chat_id,
            bot_id,
            access_scope,
            mode,
            prompt,
            agent_id: selection
                .as_ref()
                .map(|runtime| runtime.agent_id.clone())
                .filter(|id| !id.is_empty()),
            preferred_provider_id: selection
                .as_ref()
                .filter(|runtime| {
                    !matches!(
                        runtime.model_selection,
                        Some(kanto_contracts::providers::pools::ModelSelection::PoolAlias { .. })
                    )
                })
                .map(|runtime| runtime.provider_id.clone()),
            preferred_model_id: selection
                .as_ref()
                .filter(|runtime| {
                    !matches!(
                        runtime.model_selection,
                        Some(kanto_contracts::providers::pools::ModelSelection::PoolAlias { .. })
                    )
                })
                .map(|runtime| runtime.model_id.clone()),
            thinking_variant: selection.as_ref().map(|runtime| runtime.thinking_variant),
            speed_variant: Some(crate::composer::parse_speed(&speed)),
            attachment_ids,
            worktree: selection
                .as_ref()
                .and_then(|runtime| runtime.worktree.clone()),
        },
        composer_draft: saved.clone(),
    };
    let admission = connection
        .submit_original_composer(submitted)
        .await
        .map_err(chat_send_failure)?;
    Ok(send_outcome(
        admission.receipt,
        saved.map_or(began_at, |draft| draft.revision),
        false,
    ))
}

pub(crate) async fn steer(
    machine_id: String,
    chat_id: i64,
    run_id: String,
    text: String,
    attachment_ids: Vec<String>,
    client_id: String,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    match connection
        .steer_chat(chat_id, run_id, text, attachment_ids, client_id)
        .await
    {
        Ok(()) => Ok(()),
        Err(SteerChatError::RunChanged) => {
            Err("The run changed before the message was sent.".into())
        }
        Err(SteerChatError::Request(error)) => Err(describe(error)),
    }
}

fn chat_send_failure(error: ClientError) -> ChatSendFailure {
    if error.definitely_rejected() {
        ChatSendFailure::Rejected
    } else {
        ChatSendFailure::Unconfirmed
    }
}

/// A retry must find the original send even after the chat's choices change.
/// A new send from a later draft revision still gets a new reference.
fn submission_nonce(chat_id: i64, began_at: u64, text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("kanto-mobile-send\n{chat_id}\n{began_at}\n").as_bytes());
    hasher.update(text.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn send_outcome(
    receipt: ComposerSubmissionReceipt,
    fallback_revision: u64,
    reconciled: bool,
) -> SendOutcome {
    let (draft_revision, draft_consumed) = match receipt.draft {
        ComposerDraftDisposition::Consumed {
            resulting_revision, ..
        } => (resulting_revision, true),
        ComposerDraftDisposition::Retained {
            submitted_revision, ..
        } => (submitted_revision, false),
        ComposerDraftDisposition::NotSubmitted => (fallback_revision, false),
    };
    SendOutcome {
        run_id: receipt.run.run_id,
        user_message_id: receipt.user_message_id,
        draft_revision: draft_revision as i64,
        draft_consumed,
        reconciled,
    }
}

/// Validates the answer against the question the runtime is waiting on, with the
/// same rules every frontend uses, then submits it.
pub(crate) async fn answer(
    machine_id: String,
    chat_id: i64,
    question_id: String,
    selected: Vec<Vec<u32>>,
    other: Vec<String>,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    let pending = connection
        .active_run(chat_id)
        .await
        .map_err(describe)?
        .and_then(|run| {
            run.pending_questions
                .into_iter()
                .find(|question| question.id == question_id)
        })
        .ok_or_else(|| "This question is no longer waiting for an answer.".to_owned())?;
    let draft = AnswerDraft {
        selected: selected
            .into_iter()
            .map(|choices| choices.into_iter().map(|index| index as usize).collect())
            .collect(),
        other,
    };
    let answers = draft.answers(&pending.questions).map_err(str::to_owned)?;
    connection
        .answer_question(AnswerQuestion {
            question_id,
            answers,
        })
        .await
        .map_err(describe)?;
    Ok(())
}

pub(crate) async fn dismiss(
    machine_id: String,
    run_id: String,
    question_id: String,
) -> Result<bool, String> {
    match machines::connection(&machine_id)?
        .dismiss_question(&run_id, &question_id)
        .await
    {
        Ok(_) => Ok(true),
        Err(ClientError::Conflict) => Ok(false),
        Err(error) => Err(describe(error)),
    }
}

pub(crate) async fn stop(machine_id: String, run_id: String) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection.cancel_run(&run_id).await.map_err(describe)
}

/// Streams one run's rows until it settles or the Dart side stops listening.
/// Dropped connections are retried from the last applied event.
pub(crate) async fn watch_run(
    machine_id: String,
    chat_id: i64,
    run_id: String,
    after_sequence: i64,
    sink: StreamSink<RunUpdate>,
) {
    let mut watch = Watch {
        machine_id,
        run_id: run_id.clone(),
        after: after_sequence,
        live: LiveRun::new(run_id, chat_id),
        emitted: Emitted::default(),
        sink,
        progressed: false,
    };
    // A saved machine that cannot be found now will not appear on a retry.
    if let Err(reason) = machines::connection(&watch.machine_id) {
        watch.report(RunStatus::Lost { reason });
        return;
    }
    // Questions open at the start of this watch may have events before the replay point.
    if let Ok(connection) = machines::connection(&watch.machine_id) {
        if let Ok(Some(active)) = connection.active_run(chat_id).await {
            if active.run_id == watch.run_id {
                watch.live.seed_questions(&active.pending_questions);
            }
        }
    }

    let mut failures = 0_u32;
    loop {
        match watch.stream().await {
            Ok(Stop::Ended(outcome)) => {
                watch.report(RunStatus::Ended { outcome });
                return;
            }
            Ok(Stop::Closed) => return,
            Err(reason) => {
                failures = if watch.progressed { 1 } else { failures + 1 };
                if failures > WATCH_MAX_FAILURES {
                    watch.report(RunStatus::Lost { reason });
                    return;
                }
                if !watch.report(RunStatus::Reconnecting { reason }) {
                    return;
                }
                sleep(kanto_client::events::reconnect_delay(failures)).await;
            }
        }
    }
}

enum Stop {
    Ended(RunOutcome),
    Closed,
}

struct Watch {
    machine_id: String,
    run_id: String,
    after: i64,
    live: LiveRun,
    emitted: Emitted,
    sink: StreamSink<RunUpdate>,
    /// Set when this attempt applied at least one new event.
    progressed: bool,
}

impl Watch {
    /// One subscription, read until it ends, settles or fails. The transport is
    /// read on its own task, so a read is never cancelled while events are applied.
    async fn stream(&mut self) -> Result<Stop, String> {
        self.progressed = false;
        let connection = machines::connection(&self.machine_id)?;
        let mut events = connection
            .subscribe_run(&self.run_id, self.after)
            .await
            .map_err(describe)?;
        let (mut sender, mut received) = channel(WATCH_BATCH_LIMIT);
        let _reader = runtime::spawn_detached(async move {
            loop {
                let item = match events.next().await {
                    Ok(Some(event)) => Ok(event),
                    Ok(None) => Err("The run stream closed.".to_owned()),
                    Err(error) => Err(describe(error)),
                };
                let stop = item.is_err();
                if sender.send(item).await.is_err() || stop {
                    return;
                }
            }
        });
        loop {
            let first = match received.next().await {
                Some(Ok(event)) => event,
                Some(Err(reason)) => return Err(reason),
                None => return Err("The run stream closed.".to_owned()),
            };
            let mut batch = vec![first];
            let mut stalled = None;
            while batch.len() < WATCH_BATCH_LIMIT {
                match received.next().now_or_never() {
                    Some(Some(Ok(event))) => batch.push(event),
                    Some(Some(Err(reason))) => {
                        stalled = Some(reason);
                        break;
                    }
                    Some(None) => {
                        stalled = Some("The run stream closed.".to_owned());
                        break;
                    }
                    None => break,
                }
            }

            let mut outcome = None;
            for event in batch {
                if event.sequence <= self.after {
                    continue;
                }
                self.after = event.sequence;
                self.progressed = true;
                if let Some(settled) = self.live.apply(&event.event) {
                    outcome = Some(settled);
                    break;
                }
            }

            let (order, rows, appends) = self.emitted.diff(self.live.rows());
            if order.is_some() || !rows.is_empty() || !appends.is_empty() {
                let update = RunUpdate {
                    run_id: self.run_id.clone(),
                    last_sequence: self.after,
                    order,
                    rows,
                    appends,
                    status: RunStatus::Running,
                };
                if self.sink.add(update).is_err() {
                    return Ok(Stop::Closed);
                }
            }
            if let Some(outcome) = outcome {
                return Ok(Stop::Ended(outcome));
            }
            if let Some(reason) = stalled {
                return Err(reason);
            }
        }
    }

    /// Sends a status-only update. Returns false once the Dart side has stopped listening.
    fn report(&self, status: RunStatus) -> bool {
        self.sink
            .add(RunUpdate {
                run_id: self.run_id.clone(),
                last_sequence: self.after,
                order: None,
                rows: Vec::new(),
                appends: Vec::new(),
                status,
            })
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::conversations::transcript::TranscriptMessage;

    fn row(id: i64, role: &str, content: &str) -> TranscriptEntry {
        TranscriptEntry {
            signed_out: None,
            message: TranscriptMessage {
                created_at: None,
                reminder_prompt_names: Vec::new(),
                sender: None,
                steered: false,
                bot_id: None,
                attachments: Vec::new(),
                id,
                chat_id: 1,
                role: role.to_owned(),
                content: content.to_owned(),
                tool_name: None,
                tool_title: None,
                tool_target: None,
                tool_success: None,
                tool_presentation_json: None,
            },
            content_chars: content.chars().count() as u64,
            tool_call_id: None,
            presentation_deferred: false,
            usage_limit: None,
            failed_run: None,
        }
    }

    #[tokio::test]
    async fn remembered_chat_needs_only_the_authorized_summary() {
        use kanto_client::in_process::{InProcessBody, InProcessConnection};
        use serde_json::json;

        let connection = InProcessConnection::from_dispatch(|path, body, stream| {
            assert!(!stream);
            assert_eq!(path, "/api/app/chats", "no project or status lookup");
            let rows = match body["chat_ids"][0].as_i64() {
                Some(7) => json!([{
                    "id": 7, "title": "Remembered", "updated_at": "2026-11-21T00:00:00Z",
                    "project_id": 12, "bot_ids": ["research"],
                    "seen_through": 3, "last_message_id": 5,
                }]),
                Some(8) => json!([]),
                _ => panic!("expected a by-ID lookup"),
            };
            Box::pin(async move {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&rows).unwrap(),
                ))
            })
        });
        let result = remembered_from(&connection, 7).await.unwrap().unwrap();
        assert_eq!(result.project_id, Some(12));
        assert_eq!(result.chat.id, 7);
        assert_eq!(result.chat.bot_ids, ["research"]);
        assert_eq!(result.chat.seen_through, Some(3));
        assert_eq!(result.chat.last_message_id, Some(5));
        assert_eq!(result.chat.running_run_id, None);
        assert!(remembered_from(&connection, 8).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn phone_retry_rejects_invalid_requests_for_both_operations() {
        for read_only in [false, true] {
            let result = crate::api::retry_failed_turn(
                "not-paired".into(),
                r#"{"chat_id":1,"source_run_id":"failed"}"#.into(),
                read_only,
            )
            .await;
            assert_eq!(result, Err(describe(ClientError::InvalidRequest)));
        }
    }

    #[tokio::test]
    async fn goal_commands_use_typed_requests_and_the_observed_revision() {
        use kanto_client::in_process::{InProcessBody, InProcessConnection};
        use serde_json::json;
        let connection = InProcessConnection::from_dispatch(|path, body, stream| {
            assert!(!stream);
            let answer = match (path, body) {
                ("/api/conversations/goal", body) if body == json!({"chat_id": 5}) => {
                    json!({"chat_id": 5, "revision": 2, "value": null})
                }
                ("/api/conversations/goal/save", body)
                    if body == json!({"chat_id": 5, "expected_revision": 2, "value": "雪"}) =>
                {
                    json!({"chat_id": 5, "revision": 3, "value": "雪"})
                }
                ("/api/conversations/goal/save", body)
                    if body == json!({"chat_id": 5, "expected_revision": 3, "value": null}) =>
                {
                    json!({"chat_id": 5, "revision": 4, "value": null})
                }
                _ => panic!("unexpected goal request"),
            };
            Box::pin(async move {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&answer).unwrap(),
                ))
            })
        });
        let session = ClientSession::new(
            connection,
            ResourceContext {
                runtime_id: "test".into(),
                principal_id: "phone".into(),
                project_directory_id: None,
            },
        );
        let shown = apply_goal_to(&session, 5, parse_goal("/goal").unwrap(), None)
            .await
            .unwrap();
        let set = apply_goal_to(
            &session,
            5,
            parse_goal("/goal 雪").unwrap(),
            Some(shown.revision),
        )
        .await
        .unwrap();
        let cleared = apply_goal_to(
            &session,
            5,
            parse_goal("/goal --clear").unwrap(),
            Some(set.revision),
        )
        .await
        .unwrap();
        assert_eq!((cleared.revision, cleared.value), (4, None));
    }

    #[tokio::test]
    async fn an_unsent_goal_returns_the_created_chat_without_a_model_request() {
        use kanto_client::in_process::{InProcessBody, InProcessConnection};
        let connection = InProcessConnection::from_dispatch(|path, body, stream| {
            assert_eq!(path, "/api/conversations/goal/create");
            assert_eq!(body, serde_json::json!({"value": "First goal"}));
            assert!(!stream);
            Box::pin(async {
                Ok(InProcessBody::from_bytes(
                    br#"{"chat_id":91,"revision":1,"value":"First goal"}"#.to_vec(),
                ))
            })
        });
        let session = ClientSession::new(
            connection,
            ResourceContext {
                runtime_id: "test".into(),
                principal_id: "phone".into(),
                project_directory_id: None,
            },
        );
        let result = apply_goal_to(&session, 0, parse_goal("/goal First goal").unwrap(), None)
            .await
            .unwrap();
        assert_eq!(result.chat_id, 91);
    }

    #[test]
    fn only_the_completed_final_answer_is_marked_live_and_in_history() {
        use crate::api::ChatRow;
        use kanto_contracts::runs::AgentEvent;
        let mut live = LiveRun::new("run".into(), 1);
        let finals = |rows: Vec<ChatRow>| {
            rows.into_iter()
                .filter_map(|row| match row {
                    ChatRow::Assistant {
                        final_answer: true,
                        text,
                        ..
                    } => Some(text),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        live.apply(&AgentEvent::AssistantDelta {
            text: "Intermediate".into(),
        });
        live.apply(&AgentEvent::AssistantMessageCompleted);
        live.apply(&AgentEvent::ToolStarted {
            call_id: "lookup".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
        });
        live.apply(&AgentEvent::AssistantDelta {
            text: "Final".into(),
        });
        live.apply(&AgentEvent::AssistantMessageCompleted);
        assert!(finals(live.rows()).is_empty());
        live.apply(&AgentEvent::RunCompleted);
        assert_eq!(finals(live.rows()), ["Final"]);
        let mut boundary = true;
        let mut history = vec![];
        for (i, text) in ["Final", "Intermediate"].into_iter().enumerate() {
            let message = row(2 - i as i64, "assistant", text).message;
            let final_answer = history_final(&mut boundary, &message.role);
            history.push(
                transcript::stored_item(&message, None, None)
                    .unwrap()
                    .with_final_answer(final_answer),
            );
        }
        history.reverse();
        assert_eq!(finals(transcript::fold_rows(&history)), finals(live.rows()));
        assert!(!history_final(&mut false, "assistant"));
    }

    #[test]
    fn bot_asks_outrank_questions_in_chat_and_bot_rows() {
        assert_eq!(
            phone_statuses(StatusFacts {
                bot_ask: true,
                question: true,
                working: true,
                ..StatusFacts::default()
            }),
            (PhoneRowStatus::Ask, PhoneRowStatus::Ask)
        );
    }

    #[test]
    fn history_ends_at_the_last_completion_after_empty_tool_call_turns() {
        // user → reasoning → empty tool-call turn → tool → reasoning → empty tool-call turn
        let entries = [
            row(1, "user", "Check the file"),
            row(2, "thinking", "I should read it."),
            row(3, "assistant", ""),
            row(4, "tool", "contents"),
            row(5, "thinking", "Now the summary."),
            row(6, "assistant", ""),
        ];
        assert_eq!(boundary_in(&entries), Some(6));
    }

    #[test]
    fn rows_after_the_last_completion_are_left_to_the_live_replay() {
        let entries = [
            row(1, "user", "Check the file"),
            row(2, "assistant", ""),
            row(3, "tool", "contents"),
            row(4, "thinking", "Next step."),
        ];
        assert_eq!(boundary_in(&entries), Some(2));
    }

    #[test]
    fn a_turn_with_no_completion_ends_at_its_user_message() {
        let entries = [
            row(1, "user", "Check the file"),
            row(2, "thinking", "Reading."),
            row(3, "tool", "contents"),
        ];
        assert_eq!(boundary_in(&entries), Some(1));
    }
}

/// Forward the selected machine and the exact identity retained before retry.
pub(crate) async fn retry_failed_turn(
    machine_id: String,
    request: String,
    read_only: bool,
) -> Result<String, String> {
    let request: kanto_contracts::runs::submissions::RetryRequest =
        serde_json::from_str(&request).map_err(|_| describe(ClientError::InvalidRequest))?;
    let connection = machines::connection(&machine_id)?;
    if request.runtime_id != machines::runtime_id(&machine_id, &connection).await? {
        return Err(describe(ClientError::StaleContext));
    }
    let result = if read_only {
        connection.retry_status(&request).await
    } else {
        connection.retry_run(&request).await
    }
    .map_err(describe)?;
    serde_json::to_string(&result).map_err(describe)
}
