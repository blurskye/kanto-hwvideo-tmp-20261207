//! What the wide sidebar's Bots view shows under each name: the bot's own
//! newest chat, its last words and when it last moved; and the group chats
//! (more than one bot), each with its faces. Fetched on load and whenever the
//! bots, the chat list or the running chat change. Live updates come with the
//! machine event stream.
use crate::models::AppState;
use dioxus::prelude::*;
use futures_util::{stream, StreamExt};
use kanto_client::{bots::BotConnection, conversations::ConversationConnection};
use kanto_contracts::conversations::{
    sessions::StoredChatSummary,
    transcript::{TranscriptEntry, TranscriptRequest, PAGE_SIZE},
};
use std::collections::BTreeMap;

/// One chat a bot row or group row opens.
#[derive(Clone, PartialEq)]
pub(crate) struct Thread {
    pub chat: crate::features::conversations::state::SidebarChat,
    pub bot_ids: Vec<String>,
    /// Unix seconds.
    pub updated_at: Option<i64>,
    /// The last thing said in it, flattened to one line; empty when nothing was.
    pub preview: String,
    /// Answers that landed since you last read it. The server does not send
    /// this count yet, so it stays 0 and the row's unread pill stays hidden.
    pub unread: u32,
}

/// The second line of a bot or group row: what a bot is running ("Running ·
/// Morning price check"), else the last thing said, else "No chats yet". A
/// group row passes `running: false`; its spinner face says it is working.
pub(crate) fn row_detail(thread: Option<&Thread>, running: bool) -> String {
    match thread {
        Some(thread) if running => format!("Running · {}", thread.chat.title),
        Some(thread) if !thread.preview.is_empty() => thread.preview.clone(),
        _ => "No chats yet".to_owned(),
    }
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Latest {
    /// Bot id to its own newest chat. A bot without one is absent.
    pub threads: BTreeMap<String, Thread>,
    /// Chats with more than one bot, newest first.
    pub groups: Vec<Thread>,
    /// When you last wrote to each row, by row key ("bot:<id>", "group:<chat>"),
    /// unix seconds. What a bot does on its own never moves its row.
    pub asked: BTreeMap<String, i64>,
}

/// One line of plain text: markdown marks dropped, whitespace collapsed.
pub(crate) fn one_line(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '#' | '*' | '_' | '`' | '>' | '[' | ']'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The newest message you or a bot wrote, ignoring tools, thinking and errors.
pub(crate) fn last_words(entries: &[TranscriptEntry]) -> String {
    entries
        .iter()
        .rev()
        .map(|entry| &entry.message)
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .map(|message| one_line(&message.content))
        .find(|text| !text.is_empty())
        .unwrap_or_default()
}

/// When you last wrote in this page, unix seconds; 0 when you did not.
pub(crate) fn last_asked(entries: &[TranscriptEntry]) -> i64 {
    entries
        .iter()
        .rev()
        .map(|entry| &entry.message)
        .find(|message| message.role == "user")
        .and_then(|message| message.created_at)
        .unwrap_or(0)
}

/// Chats with more than one bot, newest first.
pub(crate) fn groups(chats: &[StoredChatSummary]) -> Vec<&StoredChatSummary> {
    use kanto_frontend_shared::presentation::relative_time::parse_timestamp;
    let mut groups: Vec<_> = chats.iter().filter(|chat| chat.bot_ids.len() > 1).collect();
    groups.sort_by_key(|chat| {
        std::cmp::Reverse((parse_timestamp(&chat.updated_at).unwrap_or(0), chat.id))
    });
    groups
}

pub(crate) fn use_latest(app: Signal<AppState>) -> Memo<Latest> {
    let key = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.projects.chat_list_epoch.clone(),
            state.chat.pending_run_chat_id,
            state
                .bots
                .items
                .iter()
                .map(|bot| (bot.id.clone(), bot.revision))
                .collect::<Vec<_>>(),
        )
    });
    let latest = use_resource(move || {
        let (_, _, _, bots) = key();
        let source = crate::features::run_view::capture(app);
        async move {
            let endpoint = source.endpoint().ok()?;
            let chats = endpoint.all_chats().await.ok()?;
            let page = |chat_id: i64| async move {
                endpoint
                    .transcript_page(TranscriptRequest {
                        chat_id,
                        before: None,
                        through: i64::MAX,
                        limit: PAGE_SIZE,
                    })
                    .await
                    .map(|page| (last_words(&page.entries), last_asked(&page.entries)))
                    .unwrap_or_default()
            };
            let activity = endpoint.bot_activity().await.unwrap_or_default();
            let thread = |chat: &StoredChatSummary, preview: String| Thread {
                chat: crate::features::conversations::state::sidebar_chat_from_store(chat.clone()),
                bot_ids: chat.bot_ids.clone(),
                updated_at: kanto_frontend_shared::presentation::relative_time::parse_timestamp(
                    &chat.updated_at,
                ),
                preview,
                unread: 0,
            };
            let owned = stream::iter(&bots)
                .map(|(id, _)| async move {
                    let chat_id = endpoint.bot_thread(id.clone()).await.ok().flatten()?;
                    Some((id.clone(), chat_id, page(chat_id).await.0))
                })
                .buffer_unordered(4)
                .collect::<Vec<_>>()
                .await;
            let by_id: BTreeMap<_, _> = chats.iter().map(|chat| (chat.id, chat)).collect();
            let mut latest = Latest::default();
            latest.asked = activity
                .into_iter()
                .map(|row| (format!("bot:{}", row.bot_id), row.last_user_message_at))
                .collect();
            for (id, chat_id, preview) in owned.into_iter().flatten() {
                if let Some(chat) = by_id.get(&chat_id) {
                    latest.threads.insert(id, thread(chat, preview));
                }
            }
            let grouped = groups(&chats);
            let previews = stream::iter(&grouped)
                .map(|chat| page(chat.id))
                .buffered(4)
                .collect::<Vec<_>>()
                .await;
            latest.groups = grouped
                .into_iter()
                .zip(previews)
                .map(|(chat, (preview, asked))| {
                    latest.asked.insert(format!("group:{}", chat.id), asked);
                    thread(chat, preview)
                })
                .collect();
            if !source.authority_current() {
                return None;
            }
            let mut app = app;
            app.with_mut(|state| {
                for chat in &chats {
                    crate::features::conversations::browse::record_activity(state, chat);
                }
            });
            Some(latest)
        }
    });
    use_memo(move || latest.read().clone().flatten().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::conversations::transcript::TranscriptMessage;

    #[test]
    fn a_row_says_working_then_its_last_words_then_no_chats() {
        let thread = Thread {
            chat: crate::features::conversations::state::SidebarChat {
                id: 4,
                title: "T".into(),
                project_id: None,
            },
            bot_ids: vec!["a".into()],
            updated_at: Some(10),
            preview: "Done".into(),
            unread: 0,
        };
        assert_eq!(row_detail(Some(&thread), true), "Running · T");
        assert_eq!(row_detail(Some(&thread), false), "Done");
        let silent = Thread {
            preview: String::new(),
            ..thread
        };
        assert_eq!(row_detail(Some(&silent), false), "No chats yet");
        assert_eq!(row_detail(None, false), "No chats yet");
    }

    fn entry(role: &str, content: &str) -> TranscriptEntry {
        TranscriptEntry {
            signed_out: None,
            message: TranscriptMessage {
                created_at: None,
                reminder_prompt_names: Vec::new(),
                sender: None,
                steered: false,
                attachments: Vec::new(),
                id: 1,
                chat_id: 1,
                role: role.into(),
                content: content.into(),
                tool_name: None,
                tool_title: None,
                tool_target: None,
                tool_success: None,
                tool_presentation_json: None,
                bot_id: None,
            },
            content_chars: content.chars().count() as u64,
            tool_call_id: None,
            presentation_deferred: false,
            usage_limit: None,
            failed_run: None,
        }
    }

    #[test]
    fn a_bot_row_shows_the_last_thing_said_on_one_line() {
        let entries = [
            entry("user", "Check the **tests**"),
            entry(
                "assistant",
                "## Done\n\nThree checks   now run `before` anything.",
            ),
            entry("tool", "ls -la"),
            entry("assistant", "  "),
        ];
        assert_eq!(
            last_words(&entries),
            "Done Three checks now run before anything."
        );
        assert_eq!(last_words(&entries[2..]), "");
    }

    #[test]
    fn only_chats_with_several_bots_are_groups_newest_first() {
        let chat = |id: i64, at: &str, bots: &[&str]| StoredChatSummary {
            started_by: None,
            running_since: None,
            queued: false,
            unread: 0,
            order: None,
            id,
            title: format!("Chat {id}"),
            updated_at: at.into(),
            seen_through: None,
            last_message_id: None,
            project_id: None,
            bot_ids: bots.iter().map(|b| (*b).into()).collect(),
            limited: false,
            resets_at: None,
            stop: None,
        };
        let chats = [
            chat(1, "2026-11-14 10:00:00", &["a", "b"]),
            chat(2, "2026-11-14 11:00:00", &["a"]),
            chat(3, "2026-11-14 12:00:00", &["b", "c", "a"]),
            chat(4, "2026-11-14 13:00:00", &[]),
        ];
        let ids: Vec<_> = groups(&chats).iter().map(|chat| chat.id).collect();
        assert_eq!(ids, [3, 1]);
    }
}
