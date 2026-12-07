//! A bot messaged a project's agent. The conversation lives in the project; the
//! bot's chat keeps this one card. Its head is one line in every state: Asking
//! (a spinner), Done, or Didn't finish (with Retry when that chat's run
//! failed), and Open. Below it only what there is: the answer, and Review when
//! the bot's copy of the project has changes: each changed file's diff right
//! here, to Merge or Discard. Design: the mock's `lib/botchat/AskedCard.svelte`.
use crate::components::shared::avatar::BotAvatar;
use crate::features::conversations::state::{
    ChatMessage, MessageRole, ToolCallDisplay, ToolStatus,
};
use crate::models::AppState;
use crate::primitives::controls::Button;
use dioxus::prelude::*;
use kanto_client::{
    bots::BotConnection, connection::ClientError, conversations::ConversationConnection,
};
use kanto_contracts::bots::{
    BotChange, BotChangeFile, BotChangeFileRequest, BotChangeFileSide, BotChangeTarget, BotMerge,
};
use kanto_contracts::runs::submissions::{RetryOutcome, RetryRequest};
use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind};
use kanto_frontend_shared::presentation::row_status::RowStatus;

/// The bot-only tool that starts a project agent's conversation.
pub(crate) const TOOL: &str = "message_project_agent";

/// A row that draws as the card.
pub(crate) fn row(message: &ChatMessage) -> bool {
    message.role == MessageRole::Tool && message.tool.as_ref().is_some_and(|tool| tool.name == TOOL)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum State {
    Asking,
    Done,
    Failed,
}

/// What the call says: the project it asked and, once started, the chat and
/// run on the project's side.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Call {
    pub project: String,
    pub chat: Option<i64>,
    pub run: Option<String>,
}

pub(crate) fn call(tool: &ToolCallDisplay) -> Call {
    let field = |json: &str, key: &str| {
        serde_json::from_str::<serde_json::Value>(json)
            .ok()
            .and_then(|value| value.get(key).cloned())
    };
    let started = tool.status == ToolStatus::Succeeded;
    Call {
        project: field(&tool.arguments_json, "project_id")
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default(),
        chat: field(&tool.details, "chat_id")
            .and_then(|value| value.as_i64())
            .filter(|id| started && *id > 0),
        run: field(&tool.details, "run_id")
            .and_then(|value| value.as_str().map(str::to_owned))
            .filter(|_| started),
    }
}

/// The card's state from the call and, once it started a chat, how that chat
/// is doing. A chat that waits on you is still being asked.
pub(crate) fn state(tool: ToolStatus, chat: Option<RowStatus>) -> State {
    match (tool, chat) {
        (ToolStatus::Pending | ToolStatus::Running, _) => State::Asking,
        (ToolStatus::Succeeded, Some(RowStatus::Failed)) => State::Failed,
        (ToolStatus::Succeeded, Some(RowStatus::Done | RowStatus::Idle)) => State::Done,
        (ToolStatus::Succeeded, _) => State::Asking,
        _ => State::Failed,
    }
}

/// The card's words as one line.
pub(crate) fn title(state: State, project: &str) -> String {
    match state {
        State::Asking => format!("Asking {project}…"),
        State::Failed => format!("Didn't finish asking {project}"),
        State::Done => format!("Asked {project}"),
    }
}

/// What Review read from the bot's copy: the revision that guards Discard,
/// each listed file's two sides, and how many changed files it didn't list.
#[derive(Clone, Debug, PartialEq)]
struct Review {
    revision: String,
    files: Vec<BotChangeFile>,
    more: u32,
}

/// A changed file as the diff draws it. A missing side is an empty file (added
/// or deleted); a side that can't be shown (binary, linked, too big) leaves
/// only what can, with a line saying so.
pub(crate) fn presentation(file: &BotChangeFile) -> ToolPresentation {
    let side = |side: &BotChangeFileSide| match side {
        BotChangeFileSide::Missing => Some(String::new()),
        BotChangeFileSide::Text(text) => Some(text.clone()),
        BotChangeFileSide::Unavailable => None,
    };
    let (before, after) = (side(&file.before), side(&file.after));
    let whole = before.is_some() && after.is_some();
    ToolPresentation {
        kind: ToolPresentationKind::Edit,
        target: Some(file.path.clone()),
        before: before.filter(|_| whole),
        after,
        preview_omitted: (!whole).then(|| "This file can't be shown.".to_owned()),
        ..Default::default()
    }
}

/// "and 3 more files": changed files the review didn't list.
fn more_files(more: u32) -> Option<String> {
    match more {
        0 => None,
        1 => Some("and 1 more file".into()),
        more => Some(format!("and {more} more files")),
    }
}

/// "3 files".
fn files(count: u32) -> String {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files")
    }
}

#[component]
pub(crate) fn AskedCard(
    app: Signal<AppState>,
    tool: ToolCallDisplay,
    bot: Option<String>,
) -> Element {
    let live = crate::features::attention::use_live(app);
    let call = call(&tool);
    let (name, made_by, chat_status) = {
        let state = app.read();
        let directory = state
            .projects
            .registered
            .iter()
            .find(|directory| directory.id == call.project);
        let name =
            directory.map_or_else(|| call.project.clone(), |directory| directory.label.clone());
        let made_by = directory
            .and_then(|directory| directory.record_id)
            .and_then(|record| {
                state
                    .projects
                    .items
                    .iter()
                    .find(|item| item.id as i64 == record)
            })
            .and_then(|item| item.made_by.clone());
        let feed = live.feed.read();
        let status = call
            .chat
            .and_then(|chat| usize::try_from(chat).ok())
            .map(|chat| {
                crate::features::attention::sidebar_status(
                    &state,
                    Some(live),
                    feed.as_ref(),
                    chat,
                    None,
                )
            });
        (name, made_by, status)
    };
    let mut retrying = use_signal(|| false);
    let mut settled = use_signal(|| None::<&'static str>);
    let mut reviewing = use_signal(|| false);
    let mut review = use_signal(|| None::<Review>);
    let mut loading = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let now_state = if retrying() {
        State::Asking
    } else {
        state(tool.status, chat_status)
    };
    // Once its chat has settled, what the project's agent said last.
    let chat = call.chat;
    let done = now_state == State::Done;
    let answer = use_resource(use_reactive!(|chat, done| {
        let source = crate::features::run_view::capture(app);
        async move {
            let chat = chat.filter(|_| done)?;
            let page = source
                .endpoint()
                .ok()?
                .transcript_page(
                    kanto_contracts::conversations::transcript::TranscriptRequest {
                        chat_id: chat,
                        before: None,
                        through: i64::MAX,
                        limit: kanto_contracts::conversations::transcript::PAGE_SIZE,
                    },
                )
                .await
                .ok()?;
            page.entries
                .iter()
                .rev()
                .map(|entry| &entry.message)
                .find(|message| message.role == "assistant" && !message.content.trim().is_empty())
                .map(|message| (message.content.clone(), message.created_at))
        }
    }));
    let reply = answer.read().clone().flatten();
    let change: Option<BotChange> = bot.as_ref().and_then(|bot| {
        live.changes
            .read()
            .iter()
            .find(|change| {
                &change.bot_id == bot && change.project_id == call.project && change.files > 0
            })
            .cloned()
    });
    let change = change.filter(|_| now_state == State::Done && settled().is_none());
    let body = reply.is_some() || change.is_some() || settled().is_some();
    let retry_run = call.run.clone().filter(|_| now_state == State::Failed);
    let can_retry = retry_run.is_some();
    let title_text = title(now_state, &name);
    let head = if now_state == State::Asking {
        format!("Asking {name}…")
    } else {
        format!("Asked {name}")
    };
    let done_meta = reply
        .as_ref()
        .and_then(|(_, at)| *at)
        .map(|at| {
            format!(
                "Done · {}",
                crate::features::attention::needs::age(at, crate::platform::clock::now_seconds())
            )
        })
        .unwrap_or_else(|| "Done".into());
    let open = move |_| {
        if let Some(chat) = chat.and_then(|chat| usize::try_from(chat).ok()) {
            crate::features::conversations::open_listed_chat(app, chat);
        }
    };
    let retry = move |_| {
        let (Some(run), Some(chat)) = (retry_run.clone(), chat) else {
            return;
        };
        if retrying() {
            return;
        }
        retrying.set(true);
        let source = crate::features::run_view::capture(app);
        spawn(async move {
            let accepted = async {
                let runtime = &source
                    .identity()
                    .ok_or(ClientError::Unauthorized)?
                    .runtime_id;
                let reference = crate::platform::submission_identity::new_reference(runtime)
                    .map_err(|_| ClientError::InvalidRequest)?;
                let request = RetryRequest {
                    runtime_id: reference.runtime_id,
                    operation_id: reference.nonce,
                    chat_id: chat,
                    source_run_id: run,
                };
                match source.owner_endpoint()?.retry_run(&request).await? {
                    RetryOutcome::Accepted(_) => Ok(()),
                    _ => Err(ClientError::Conflict),
                }
            }
            .await;
            retrying.set(false);
            if !source.authority_current() {
                return;
            }
            // The chat's new run turns the card back to asking.
            live.reload();
            if accepted.is_err() {
                crate::features::notice::show(app, "Couldn't retry. Open the chat to try again.");
            }
        });
    };
    let mut decide = move |merge: bool, target: BotChangeTarget| {
        if busy() {
            return;
        }
        busy.set(true);
        let source = crate::features::run_view::capture(app);
        spawn(async move {
            let result = async {
                source.revalidate_retained().await?;
                let endpoint = source.retained_endpoint()?;
                if merge {
                    endpoint
                        .merge_bot_changes(target)
                        .await
                        .map(|merged| match merged {
                            BotMerge::Merged { .. } => None,
                            failed => Some(failed.into_message()),
                        })
                } else {
                    // Only what Review showed: a copy that changed since is refused.
                    let revision = review.peek().as_ref().map(|review| review.revision.clone());
                    endpoint
                        .discard_bot_changes(target, revision)
                        .await
                        .map(|()| None)
                }
            }
            .await;
            busy.set(false);
            if !source.authority_current() {
                return;
            }
            match result {
                Ok(None) => {
                    settled.set(Some(if merge { "Merged" } else { "Discarded" }));
                    reviewing.set(false);
                    live.reload();
                }
                Ok(Some(message)) => crate::features::notice::show(app, &message),
                Err(_) => {
                    // The copy may have changed: the next Review reads it again.
                    review.set(None);
                    reviewing.set(false);
                    crate::features::notice::show(
                        app,
                        if merge {
                            "Couldn't merge. Try again."
                        } else {
                            "Couldn't discard. Try again."
                        },
                    );
                }
            }
        });
    };
    // Review opens the changed files; the first time, it reads them.
    let mut toggle_review = move |target: BotChangeTarget| {
        if reviewing() {
            reviewing.set(false);
            return;
        }
        reviewing.set(true);
        if review.peek().is_some() || loading() {
            return;
        }
        loading.set(true);
        let source = crate::features::run_view::capture(app);
        spawn(async move {
            let result = async {
                source.revalidate_retained().await?;
                let endpoint = source.retained_endpoint()?;
                let inventory = endpoint.review_bot_changes(target.clone()).await?;
                let reads = inventory.paths.iter().map(|path| {
                    endpoint.bot_change_file(BotChangeFileRequest {
                        target: target.clone(),
                        revision: inventory.revision.clone(),
                        path: path.clone(),
                    })
                });
                let files = futures_util::future::join_all(reads)
                    .await
                    .into_iter()
                    .collect::<Result<Vec<_>, ClientError>>()?;
                let listed = u32::try_from(inventory.paths.len()).unwrap_or(u32::MAX);
                Ok::<_, ClientError>(Review {
                    more: inventory.files.saturating_sub(listed),
                    revision: inventory.revision,
                    files,
                })
            }
            .await;
            loading.set(false);
            if !source.authority_current() {
                return;
            }
            match result {
                Ok(read) => review.set(Some(read)),
                Err(_) => {
                    reviewing.set(false);
                    crate::features::notice::show(app, "Couldn't load the changes.");
                }
            }
        });
    };
    rsx! {
        section { class: if body { "bc-card bc-asked open" } else { "bc-card bc-asked" },
            tabindex: "-1", "data-state": match now_state { State::Asking => "asking", State::Done => "done", State::Failed => "failed" },
            aria_label: "{title_text}", aria_busy: now_state == State::Asking,
            header { class: "bc-asked-head",
                span { class: "bc-asked-mark",
                    if let Some(maker) = made_by.clone() {
                        BotAvatar { id: maker, size: 16, row: true, badge: false }
                    } else {
                        crate::features::settings::kit::SkIcon { name: "folder".to_owned(), size: 14 }
                    }
                }
                span { class: "bc-asked-title", "{head}" }
                span { class: "bc-asked-meta",
                    if now_state == State::Asking {
                        i { class: "k-spinner", "aria-hidden": "true" }
                    } else if now_state == State::Done {
                        span { class: "bc-asked-done", "{done_meta}" }
                    } else {
                        span { "Didn't finish" }
                        if can_retry {
                            Button { r#type: "button", class: "sk-btn bc-asked-small", onclick: retry, "Retry" }
                        }
                    }
                }
                if chat.is_some() {
                    Button { r#type: "button", class: "sk-btn bc-asked-small", aria_label: "Open the chat in {name}", onclick: open, "Open" }
                }
            }
            crate::primitives::motion::Collapse { open: body,
                div { class: "bc-asked-body",
                    if let Some((text, _)) = reply.clone() {
                        div { class: "bc-asked-answer",
                            crate::features::conversations::transcript::Markdown { content: text, class: "transcript-markdown".to_owned() }
                        }
                    }
                    if let Some(change) = change.clone() {
                        div { class: "bc-asked-actions",
                            Button { r#type: "button", class: "sk-btn", aria_expanded: reviewing(), aria_busy: loading(),
                                onclick: {
                                    let target = BotChangeTarget { bot_id: change.bot_id.clone(), project_id: change.project_id.clone() };
                                    move |_| toggle_review(target.clone())
                                },
                                "Review {files(change.files)}" }
                        }
                    } else if let Some(word) = settled() {
                        div { class: "bc-asked-actions",
                            span { class: if word == "Merged" { "bc-settled" } else { "bc-settled denied" }, role: "status",
                                if word == "Merged" { super::IconCheck {} }
                                "{word}"
                            }
                        }
                    }
                    crate::primitives::motion::Collapse { open: reviewing() && change.is_some() && review().is_some(),
                        if let (Some(change), Some(read)) = (change.clone().filter(|_| reviewing()), review()) {
                            div { class: "bc-asked-review",
                                for file in read.files.iter() {
                                    crate::features::tool_message::FileWriteMessage { key: "{file.path}", open: true, presentation: presentation(file) }
                                }
                                if let Some(more) = more_files(read.more) { p { class: "bc-asked-more", "{more}" } }
                                div { class: "bc-asked-actions end",
                                    Button { r#type: "button", class: "sk-btn", disabled: busy(),
                                        onclick: {
                                            let target = BotChangeTarget { bot_id: change.bot_id.clone(), project_id: change.project_id.clone() };
                                            move |_| decide(false, target.clone())
                                        },
                                        "Discard" }
                                    Button { r#type: "button", class: "sk-btn primary", disabled: busy(),
                                        onclick: {
                                            let target = BotChangeTarget { bot_id: change.bot_id.clone(), project_id: change.project_id.clone() };
                                            move |_| decide(true, target.clone())
                                        },
                                        "Merge into {name}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(status: ToolStatus, details: &str) -> ToolCallDisplay {
        ToolCallDisplay {
            id: "call".into(),
            name: TOOL.into(),
            title: "Message project agent".into(),
            target: None,
            presentation_json: None,
            arguments_json: r#"{"project_id":"site","message":"Fix the footer"}"#.into(),
            details: details.into(),
            status,
            duration_ms: None,
        }
    }

    #[test]
    fn the_card_reads_the_project_and_the_chat_it_started() {
        let started = tool(
            ToolStatus::Succeeded,
            r#"{"run_id":"r1","chat_id":42,"status":"started"}"#,
        );
        assert_eq!(
            call(&started),
            Call {
                project: "site".into(),
                chat: Some(42),
                run: Some("r1".into())
            }
        );
        // A failed call started nothing, whatever its text says.
        let failed = tool(ToolStatus::Failed, r#"{"chat_id":42}"#);
        assert_eq!(call(&failed).chat, None);
        assert_eq!(call(&failed).project, "site");
    }

    #[test]
    fn a_reviewed_file_draws_both_sides_or_says_it_cannot() {
        let file = |before, after| BotChangeFile {
            path: "src/a.rs".into(),
            before,
            after,
        };
        let added = presentation(&file(
            BotChangeFileSide::Missing,
            BotChangeFileSide::Text("new\n".into()),
        ));
        assert_eq!(
            (added.before.as_deref(), added.after.as_deref()),
            (Some(""), Some("new\n"))
        );
        assert_eq!(added.preview_omitted, None);
        let deleted = presentation(&file(
            BotChangeFileSide::Text("old".into()),
            BotChangeFileSide::Missing,
        ));
        assert_eq!(
            (deleted.before.as_deref(), deleted.after.as_deref()),
            (Some("old"), Some(""))
        );
        let binary = presentation(&file(
            BotChangeFileSide::Unavailable,
            BotChangeFileSide::Text("x".into()),
        ));
        assert_eq!(binary.before, None);
        assert_eq!(binary.after.as_deref(), Some("x"));
        assert_eq!(
            binary.preview_omitted.as_deref(),
            Some("This file can't be shown.")
        );
        assert_eq!(more_files(0), None);
        assert_eq!(more_files(1).as_deref(), Some("and 1 more file"));
        assert_eq!(more_files(4).as_deref(), Some("and 4 more files"));
    }

    #[test]
    fn asking_until_the_project_chat_settles() {
        assert_eq!(state(ToolStatus::Running, None), State::Asking);
        assert_eq!(
            state(ToolStatus::Succeeded, Some(RowStatus::Working)),
            State::Asking
        );
        assert_eq!(
            state(ToolStatus::Succeeded, Some(RowStatus::Ask)),
            State::Asking,
            "it waits on you"
        );
        assert_eq!(
            state(ToolStatus::Succeeded, Some(RowStatus::Done)),
            State::Done
        );
        assert_eq!(
            state(ToolStatus::Succeeded, Some(RowStatus::Idle)),
            State::Done
        );
        assert_eq!(
            state(ToolStatus::Succeeded, Some(RowStatus::Failed)),
            State::Failed
        );
        assert_eq!(state(ToolStatus::Failed, None), State::Failed);
        assert_eq!(title(State::Failed, "Site"), "Didn't finish asking Site");
        assert_eq!(title(State::Asking, "Site"), "Asking Site…");
    }
}
