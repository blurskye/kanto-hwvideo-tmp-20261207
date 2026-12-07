//! Keep the opening boundary after acknowledging the rendered page.
#[cfg(any(target_arch = "wasm32", test))]
use super::ChatMessage;

pub(super) const ANCHOR: &str = "new-divider";

#[cfg(any(target_arch = "wasm32", test))]
fn first_unseen(messages: &[ChatMessage], seen: Option<i64>, through: i64) -> Option<usize> {
    let seen = seen?;
    messages
        .iter()
        .find(|message| {
            let id = message.id as i64;
            message.persisted && seen < id && id <= through
        })
        .map(|message| message.id)
}

#[cfg(any(target_arch = "wasm32", test))]
fn has_gap(seen: Option<i64>, before: Option<i64>) -> bool {
    // The next page is exclusive of before, which is already loaded.
    before.is_some_and(|before| before > seen.unwrap_or(0).saturating_add(1))
}

#[cfg(target_arch = "wasm32")]
pub(super) fn use_opening(
    app: dioxus::prelude::Signal<crate::models::AppState>,
    messages: &[ChatMessage],
) -> (Option<usize>, bool) {
    use crate::features::{attention, conversations::history, run_view, settings_services};
    use dioxus::prelude::*;

    // A refresh or new reply must not move the opening's seen boundary or
    // acknowledge a message that was not part of the opening.
    let mut opened = use_signal(|| None::<(Option<i64>, i64)>);
    let live = try_consume_context::<attention::Live>();
    let summary = use_resource(move || {
        let needs_summary = opened.peek().is_none();
        if let Some(live) = live {
            let _ = (live.runs)();
        }
        let source = run_view::capture(app);
        async move {
            if !needs_summary || source.chat_id <= 0 {
                return None;
            }
            let row = source
                .owner_endpoint()
                .ok()?
                .chat_summary(source.chat_id)
                .await
                .ok()??;
            if !source.file_current() {
                return None;
            }
            Some((row.seen_through, row.last_message_id?))
        }
    });

    let opening = *opened.read();
    let summary = *summary.read();
    let state = app.read();
    let ready = !state.chat.loading_chat
        && state.chat.history.chat > 0
        && state.chat.history.chat == state.chat.selected_chat as i64
        && !history::replacing(&state.chat.history);
    let before = state.chat.history.before;
    let through = state
        .chat
        .history
        .entries
        .last_key_value()
        .map(|(id, _)| *id as i64);
    drop(state);
    let initial = if ready {
        summary
            .flatten()
            .zip(through)
            .map(|((seen, last), through)| (seen, through.min(last)))
    } else {
        None
    };
    use_effect(use_reactive!(|initial| {
        if opened.peek().is_none() {
            if let Some(initial) = initial {
                opened.set(Some(initial));
            }
        }
    }));

    let mut marking = use_signal(|| false);
    let mut marked = use_signal(|| false);
    let mut last_attempt = use_signal(|| None);
    let gap = opening.is_some_and(|(seen, _)| has_gap(seen, before));
    let mark = opening.and_then(|(seen, through)| {
        (ready && !gap && seen.unwrap_or(0) < through).then_some(through)
    });
    use_effect(use_reactive!(|mark| {
        // The existing stream sends an All invalidation on reconnection.
        let revision = live.map(|live| (live.runs)());
        if let Some(through) = mark.filter(|_| !*marked.peek() && !marking()) {
            let attempt = (through, revision);
            if *last_attempt.peek() == Some(attempt) {
                return;
            }
            // If a newer invalidation arrives while marking, clearing marking
            // will try that revision once, but won't retry this one again.
            last_attempt.set(Some(attempt));
            let source = run_view::capture(app);
            marking.set(true);
            spawn(async move {
                crate::platform::frame::next().await;
                let result = settings_services::retry_read(
                    || source.file_current(),
                    || async {
                        source
                            .owner_endpoint()?
                            .mark_read(source.chat_id, through)
                            .await
                    },
                )
                .await;
                if result.is_ok() && source.file_current() {
                    marked.set(true);
                    let mut app = source.app;
                    app.with_mut(|state| {
                        if let Some(summary) = state
                            .projects
                            .chat_activity
                            .get_mut(&(source.chat_id as usize))
                            .and_then(|activity| activity.summary.as_mut())
                        {
                            summary.seen_through =
                                Some(summary.seen_through.unwrap_or(0).max(through));
                        }
                        crate::features::projects::state::invalidate_chat_list_epoch(state);
                    });
                }
                marking.set(false);
            });
        }
    }));
    let divider = opening
        .and_then(|(seen, through)| first_unseen(messages, seen.or(gap.then_some(0)), through));
    (divider, gap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::conversations::state::MessageRole;

    fn rows() -> Vec<ChatMessage> {
        [10, 12, 15]
            .into_iter()
            .map(|id| ChatMessage {
                id,
                role: MessageRole::Assistant,
                persisted: id != 15,
                attachments: Vec::new(),
                content: "Answer".into(),
                plan_request: false,
                tool: None,
                reminder_names: Vec::new(),
            })
            .collect()
    }

    #[test]
    fn divider_goes_before_the_first_unseen_message() {
        assert_eq!(first_unseen(&rows(), Some(10), 15), Some(12));
        assert!(!has_gap(Some(9), Some(10)));
        assert!(has_gap(Some(8), Some(10)));
    }

    #[test]
    fn already_seen_messages_have_no_divider() {
        assert_eq!(first_unseen(&rows(), Some(12), 15), None);
        assert_eq!(first_unseen(&rows(), None, 15), None);
    }
}
