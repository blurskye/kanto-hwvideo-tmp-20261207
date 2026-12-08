//! The latest failed turn can start a new run using the daemon's retry receipt.
//! A failed turn is one quiet line: an icon, "Failed", the reason, Retry (mock transcript/RunNotice.svelte).
use crate::{
    features::{attention::Live, run_view, settings::kit::SkIcon},
    models::AppState,
    primitives::controls::Button,
};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_contracts::attention::{AttentionFeed, AttentionKind};
use kanto_contracts::runs::submissions::{RetryOutcome, RetryRequest};

const FAILURE: &str = "Couldn't retry";

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// Why this run failed: the saved turn's own reason, else (a failure seen
/// live, before the page is read again) what the attention feed says. First
/// line only; the transcript never shows the raw error row.
fn reason(
    state: Option<&AppState>,
    feed: Option<&AttentionFeed>,
    run_id: Option<&str>,
) -> Option<String> {
    let run_id = run_id?;
    let saved = state.and_then(|state| {
        state
            .chat
            .history
            .failed_runs
            .values()
            .find(|notice| notice.run_id == run_id)
            .and_then(|notice| first_line(&notice.reason))
    });
    saved.or_else(|| {
        feed?.rows.iter().find_map(|row| match &row.kind {
            AttentionKind::FailedRun {
                run_id: id,
                message,
                ..
            } if id == run_id => first_line(message),
            _ => None,
        })
    })
}

fn use_reason(run_id: Option<&str>) -> Option<String> {
    let app = use_hook(try_consume_context::<Signal<AppState>>);
    let live = use_hook(try_consume_context::<Live>);
    let feed = live.and_then(|live| live.feed.read().clone());
    let state = app.as_ref().map(|app| app.read());
    reason(state.as_deref(), feed.as_ref(), run_id)
}

/// An older failed turn: the record, with no button.
#[component]
pub(super) fn FailedLabel(#[props(default)] run_id: Option<String>) -> Element {
    let reason = use_reason(run_id.as_deref());
    rsx! {
        div { class: "run-notice", "data-type": "failed", role: "status",
            span { class: "run-notice-icon", SkIcon { name: "error" } }
            span { class: "run-notice-body",
                span { class: "run-notice-text", "Failed" }
                if let Some(reason) = reason { span { class: "run-notice-meta", "{reason}" } }
            }
        }
    }
}

#[derive(Default)]
struct Attempt {
    pending: bool,
    accepted: bool,
    failure: bool,
    unconfirmed: Option<RetryRequest>,
}

impl Attempt {
    fn disabled(&self) -> bool {
        self.pending || self.accepted
    }

    fn begin(&mut self) -> bool {
        if self.disabled() {
            return false;
        }
        self.pending = true;
        self.failure = false;
        true
    }

    fn finish(
        &mut self,
        request: RetryRequest,
        result: Result<RetryOutcome, ClientError>,
        observing: bool,
    ) {
        self.pending = false;
        self.accepted =
            matches!(&result, Ok(RetryOutcome::Accepted(receipt)) if receipt.matches(&request));
        self.failure = !self.accepted;
        self.unconfirmed = match result {
            Ok(RetryOutcome::NotObserved) => Some(request),
            Err(error) if observing || !error.definitely_rejected() => Some(request),
            _ => None,
        };
    }
}

/// The newest turn's saved notice takes precedence over a live observation.
pub(super) fn saved_failure(
    state: &AppState,
) -> Option<(
    usize,
    &kanto_contracts::conversations::transcript::FailedRunNotice,
)> {
    let chat = &state.chat;
    if chat.history.chat != chat.selected_chat as i64 {
        return None;
    }
    chat.messages
        .iter()
        .rev()
        .take_while(|message| message.role != super::MessageRole::User)
        .find_map(|message| {
            chat.history
                .failed_runs
                .get(&message.id)
                .map(|notice| (message.id, notice))
        })
}

pub(in crate::features::conversations) fn failed_run_id(state: &AppState) -> Option<&str> {
    let chat = &state.chat;
    if chat.selected_chat == 0
        || chat.loading_chat
        || chat.pending_run_chat_id.is_some()
        || chat.pending_submission.is_some()
        || chat.activity_run.is_some()
    {
        return None;
    }
    if let Some((_, notice)) = saved_failure(state) {
        return notice.retry_allowed.then_some(notice.run_id.as_str());
    }
    chat.live_failed_run
        .as_ref()
        .filter(|(id, _)| *id == chat.selected_chat as i64)
        .map(|(_, run_id)| run_id.as_str())
}

#[component]
pub(super) fn RetryTurn(mut app: Signal<AppState>, id: String) -> Element {
    let mut attempt = use_signal(Attempt::default);
    let reason = use_reason(Some(id.as_str()));
    let disabled = attempt.read().disabled();
    let pending = attempt.read().pending;
    if attempt.read().accepted {
        return rsx! {};
    }
    rsx! {
        div { class: "run-notice", "data-type": "failed", role: "status",
        span { class: "run-notice-icon", SkIcon { name: "error" } }
        span { class: "run-notice-body",
        span { class: "run-notice-text", "Failed" }
        if let Some(reason) = reason { span { class: "run-notice-meta", "{reason}" } }
        Button {
            r#type: "button", class: "run-notice-action", disabled, aria_busy: pending,
            onclick: move |_| {
                if failed_run_id(&app.peek()) != Some(id.as_str()) || !attempt.write().begin() { return; }
                let source = run_view::capture(app);
                let retained = attempt.peek().unconfirmed.clone();
                let observing = retained.is_some();
                let request = retained.map(Ok).unwrap_or_else(|| {
                    let runtime = &source.identity().ok_or(ClientError::Unauthorized)?.runtime_id;
                    let reference = crate::platform::submission_identity::new_reference(runtime)
                        .map_err(|_| ClientError::InvalidRequest)?;
                    Ok::<_, ClientError>(RetryRequest {
                        runtime_id: reference.runtime_id, operation_id: reference.nonce,
                        chat_id: source.chat_id, source_run_id: id.clone(),
                    })
                });
                let Ok(request) = request else {
                    let mut state = attempt.write();
                    state.pending = false;
                    state.failure = true;
                    drop(state);
                    crate::features::notice::show(app, FAILURE);
                    return;
                };
                let accepted_source = request.source_run_id.clone();
                spawn(async move {
                    let result = async {
                        if !source.file_current() { return Err(ClientError::StaleContext); }
                        source.revalidate_retained().await?;
                        if !source.file_current() || failed_run_id(&app.peek()) != Some(request.source_run_id.as_str()) {
                            return Err(ClientError::StaleContext);
                        }
                        let endpoint = source.owner_endpoint()?;
                        if observing {
                            endpoint.retry_unconfirmed(&request).await
                        } else {
                            endpoint.retry_run(&request).await
                        }
                    }.await;
                    attempt.write().finish(request, result, observing);
                    if !source.file_current() { return; }
                    if attempt.peek().failure {
                        crate::features::notice::show(app, FAILURE);
                    }
                    if attempt.peek().accepted {
                        if failed_run_id(&app.peek()) == Some(accepted_source.as_str()) {
                            let mut state = app.write();
                            state.chat.live_failed_run = None;
                            for notice in state.chat.history.failed_runs.values_mut() {
                                if notice.run_id == accepted_source {
                                    notice.retry_allowed = false;
                                }
                            }
                        }
                        super::super::run::resume_chat_run(app, source.chat_id);
                    }
                });
            },
            "Retry"
        }
        }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::{submissions::RetryReceipt, StartedAgentRun};

    #[test]
    fn failed_turn_is_one_notice_line_with_its_error_glyph_and_retry() {
        use crate::features::settings::kit::icon_path;

        let mut dom = VirtualDom::new(|| {
            crate::primitives::focus::provide();
            let app = use_signal(AppState::default);
            rsx! { RetryTurn { app, id: "failed".to_string() } }
        });
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains(r#"class="run-notice""#) && html.contains(r#"data-type="failed""#),
            "{html}"
        );
        let (failed, retry) = html
            .split_once("<button")
            .expect("Retry must render as a button");
        let path = icon_path("error").expect("failed-turn glyph must be registered");
        assert!(failed.contains(&format!(r#"d="{path}""#)), "{html}");
        assert!(
            failed.contains(r#"width="14""#) && failed.contains(">Failed<"),
            "{failed}"
        );
        assert!(
            retry.contains("run-notice-action") && retry.contains("Retry"),
            "{retry}"
        );
    }

    #[test]
    fn the_reason_is_the_feed_rows_first_line_for_that_run() {
        use kanto_contracts::attention::AttentionRow;
        let row = |run: &str, message: &str| AttentionRow {
            event_id: run.into(),
            kind: AttentionKind::FailedRun {
                run_id: run.into(),
                title: "t".into(),
                message: message.into(),
                settled_at: 0,
            },
            bot_id: None,
            project_id: None,
            chat_id: Some(1),
            since: 0,
            seen: false,
        };
        let feed = AttentionFeed {
            rows: vec![
                row("other", "Nope"),
                row("failed", "\n  The provider timed out\nstack"),
            ],
            count: 2,
        };
        assert_eq!(
            reason(None, Some(&feed), Some("failed")).as_deref(),
            Some("The provider timed out")
        );
        assert_eq!(reason(None, Some(&feed), Some("missing")), None);
        assert_eq!(reason(None, None, Some("failed")), None);
        // The saved turn's own reason comes first.
        let mut state = AppState::default();
        state.chat.history.failed_runs.insert(
            4,
            kanto_contracts::conversations::transcript::FailedRunNotice {
                run_id: "failed".into(),
                retry_allowed: true,
                reason: "
Key was revoked
more"
                    .into(),
            },
        );
        assert_eq!(
            reason(Some(&state), Some(&feed), Some("failed")).as_deref(),
            Some("Key was revoked")
        );
    }

    fn request() -> RetryRequest {
        RetryRequest {
            chat_id: 1,
            runtime_id: "runtime".into(),
            source_run_id: "failed".into(),
            operation_id: "operation".into(),
        }
    }

    #[test]
    fn only_an_observed_live_failure_supplies_a_retry_id() {
        use crate::features::conversations::state::RunEnding;

        let mut state = AppState::default();
        state.chat.selected_chat = 7;
        state.chat.last_run_ending = Some((7, RunEnding::Failed));
        assert_eq!(
            failed_run_id(&state),
            None,
            "an ending or saved row is not an ID"
        );

        state.chat.live_failed_run = Some((7, "exact-live-run".into()));
        assert_eq!(failed_run_id(&state), Some("exact-live-run"));
        state.chat.pending_run_chat_id = Some(7);
        assert_eq!(failed_run_id(&state), None);
        state.chat.pending_run_chat_id = None;
        state.chat.selected_chat = 8;
        assert_eq!(failed_run_id(&state), None);
        crate::features::chat_sessions::state::clear_rendered(&mut state.chat);
        assert!(state.chat.live_failed_run.is_none());
    }

    #[test]
    fn retry_waits_for_its_own_fresh_receipt() {
        let mut state = Attempt::default();
        assert!(state.begin());
        assert!(state.disabled());
        assert!(!state.begin());
        let request = request();
        state.finish(
            request.clone(),
            Ok(RetryOutcome::Accepted(RetryReceipt {
                request,
                run: StartedAgentRun {
                    run_id: "fresh".into(),
                    chat_id: 1,
                    title: "Chat".into(),
                },
            })),
            false,
        );
        assert!(state.accepted && !state.pending && !state.failure);
    }

    #[test]
    fn retry_failure_is_quiet_and_unconfirmed_submission_keeps_its_key() {
        let mut state = Attempt::default();
        state.begin();
        state.finish(request(), Err(ClientError::Offline), false);
        assert!(state.failure && !state.disabled());
        assert_eq!(FAILURE, "Couldn't retry");
        assert_eq!(state.unconfirmed, Some(request()));
        state.begin();
        state.finish(request(), Err(ClientError::Unauthorized), true);
        assert_eq!(state.unconfirmed, Some(request()));
        state.begin();
        state.finish(request(), Ok(RetryOutcome::Ineligible), true);
        assert!(state.failure && !state.disabled());
        assert!(state.unconfirmed.is_none());
    }
}
