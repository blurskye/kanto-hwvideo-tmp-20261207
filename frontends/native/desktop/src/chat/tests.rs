//! View-level tests on GPUI's test context. They feed the chat the same run
//! events the daemon streams, through the real projection and fold code. No
//! daemon is started; the session points at a loopback origin nothing listens on.

use super::rows::{ActivityRow, ActivityStep, Fold};
use super::{
    opening_page, opening_rows, ActiveRun, ChatView, Draft, Row, Session, MAX_OPEN_ENTRIES,
};
use gpui::{AppContext, Entity, TestAppContext};
use kanto_client::{connection::ClientError, http::HttpConnection};
use kanto_contracts::device_preferences::{CodemodeCallView, ThinkingView, ToolCallView};
use kanto_contracts::{
    conversations::{
        drafts::ComposerDraft,
        transcript::{TranscriptEntry, TranscriptPage},
    },
    providers::accounts::ProviderAccountView,
    runs::{AgentEvent, SequencedAgentEvent},
};
use kanto_frontend_shared::conversations::run_projection::{RunProjection, ToolCall, ToolStatus};
use kanto_frontend_shared::presentation::runtime_selection::ready_account;

pub(super) fn session() -> Session {
    let session = unread_session("test-runtime");
    // The remembered access counts as read (failed: the default stands in), so these chats
    // send at once. A test of the first-send hold uses `unread_session`.
    super::access_memory::loaded(&session.last_chat_key(), None);
    session
}

/// A session on its own machine key, whose remembered access hasn't been read.
pub(super) fn unread_session(runtime_id: &str) -> Session {
    let origin = "http://localhost:9";
    Session {
        machine: None,
        connection: HttpConnection::new(origin, "test-session-token")
            .expect("the loopback test origin is accepted")
            .into(),
        runtime_id: runtime_id.to_owned(),
    }
}

pub(super) fn opening_entry(id: i64) -> TranscriptEntry {
    TranscriptEntry {
        signed_out: None,
        message: serde_json::from_value(serde_json::json!({
            "chat_id": 7, "id": id, "role": "assistant", "content": "Reply"
        }))
        .unwrap(),
        content_chars: 5,
        tool_call_id: None,
        presentation_deferred: false,
        usage_limit: None,
        failed_run: None,
    }
}

#[tokio::test]
async fn absent_seen_mark_loads_the_chat_without_a_divider() {
    let page = opening_page(7, i64::MAX, false, |request| {
        assert_eq!(request.before, None, "do not scan for an unknown mark");
        std::future::ready(Ok(TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![opening_entry(42)],
            next_before: Some(42),
        }))
    })
    .await
    .unwrap();
    let (rows, divider, _, _) = opening_rows(&page.entries, page.seen_through);
    assert!(matches!(&rows[..], [Row::Assistant { id: Some(42), .. }]));
    assert_eq!(divider, None);
}

#[tokio::test]
async fn older_seen_mark_caps_the_open_and_shows_the_divider_at_the_top() {
    let tail = MAX_OPEN_ENTRIES as i64 + 100;
    let mut page = opening_page(7, tail, false, |request| {
        let end = request.before.unwrap_or(tail + 1);
        let start = end - i64::from(request.limit);
        assert!(
            start > 1,
            "the eager read must stop before reaching the mark"
        );
        std::future::ready(Ok(TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: request.before.is_none().then_some(1),
            entries: (start..end).map(opening_entry).collect(),
            next_before: Some(start),
        }))
    })
    .await
    .unwrap();
    assert_eq!(page.entries.len(), MAX_OPEN_ENTRIES);
    assert_eq!(page.next_before, Some(101), "older history stays available");
    page.entries.sort_by_key(|entry| entry.message.id);
    assert_eq!(opening_rows(&page.entries, page.seen_through).1, Some(0));
}

#[gpui::test]
fn composer_names_the_bot_and_distinguishes_its_project_copy(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, _| {
        assert_eq!(chat.composer_recipient(), None);
        assert_eq!(chat.composer_bot_place(), None);

        chat.chat_id = Some(7);
        chat.started_by = Some("Scout".into());
        chat.project_name = Some("Research lab".into());
        assert_eq!(chat.composer_recipient(), Some("Scout"));
        assert_eq!(
            chat.composer_bot_place().as_deref(),
            Some("Research lab, Scout\u{2019}s copy")
        );
        chat.project_made_by = chat.started_by.clone();
        assert_eq!(chat.composer_bot_place().as_deref(), Some("Research lab"));

        chat.bot_ids = vec!["lead".into()];
        chat.lead_bot_name = Some("Sage".into());
        assert_eq!(chat.composer_recipient(), Some("Sage"));
        assert_eq!(chat.composer_bot_place(), None);
    });
}

#[gpui::test]
fn failed_history_reads_keep_rows_cursor_and_position(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.chat_id = Some(7);
        chat.rows = vec![Row::Assistant {
            text: "Complete reply".into(),
            id: Some(9),
        }];
        chat.activity.resize(1, ActivityRow::default());
        chat.list.reset(1);
        chat.older = Some(8);
        let position = chat.list.logical_scroll_top();
        chat.load(7, cx);
        chat.on_loaded(Err(ClientError::Rejected(404)), None, cx);
        chat.on_older(Err("raw page failure".into()), cx);
        assert_eq!(
            chat.rows,
            vec![Row::Assistant {
                text: "Complete reply".into(),
                id: Some(9)
            }]
        );
        assert_eq!(chat.older, Some(8));
        assert_eq!(chat.list.logical_scroll_top().item_ix, position.item_ix);
        assert_eq!(
            chat.list.logical_scroll_top().offset_in_item,
            position.offset_in_item
        );
        assert!(chat.load_failed && crate::toast::shown(cx).is_none());
    });
}

#[gpui::test]
fn failed_catalog_refresh_keeps_last_choices_without_a_chat_notice(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        let provider = Some("opencode-zen");
        let account = Some("account".to_owned());
        let model = super::ModelChoice {
            speeds: Vec::new(),
            id: "model".into(),
            label: "Model".into(),
            selection: None,
            notice: None,
            account_label: None,
            stale: false,
            context_window: None,
            efforts: vec![super::Choice {
                id: "High".into(),
                label: "High".into(),
            }],
        };
        chat.on_models(
            provider,
            Ok(BTreeMap::from([(account.clone(), Ok(vec![model]))])),
            cx,
        );
        chat.load_models(cx);
        assert_eq!(chat.model_catalog, super::ModelCatalogStatus::Loading);
        assert!(!chat.models().next().unwrap().stale);

        for source in chat.tasks.models.keys().copied().collect::<Vec<_>>() {
            let batch = if source == provider {
                BTreeMap::from([(account.clone(), Err(ClientError::Offline))])
            } else {
                BTreeMap::new()
            };
            chat.on_models(source, Ok(batch), cx);
        }
        chat.agents = Some(vec![]);
        chat.on_agents(Err("raw agent failure".into()), cx);
        let model = chat.models().next().unwrap();
        assert_eq!(model.label, "Model");
        assert_eq!(model.efforts[0].id, "High");
        assert!(model.stale);
        assert_eq!(chat.model_catalog, super::ModelCatalogStatus::Incomplete);
        assert!(chat.agents.is_some() && crate::toast::shown(cx).is_none());

        chat.on_models(provider, Ok(BTreeMap::from([(account, Ok(vec![]))])), cx);
        assert!(chat.models().next().is_none());
        assert_eq!(chat.model_catalog, super::ModelCatalogStatus::Ready);
    });
}

#[gpui::test]
fn a_stored_default_reads_the_catalog_so_the_pill_names_the_model(cx: &mut TestAppContext) {
    use kanto_contracts::{
        conversations::sessions::DefaultRuntimeSelection,
        providers::{catalog::ModelProtocol, pools::ModelSelection},
    };
    use std::collections::BTreeMap;

    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        let selection = ModelSelection::Direct {
            provider_id: "claude".into(),
            account_id: "account".into(),
            model_id: "claude-haiku-5-5".into(),
            protocol: ModelProtocol::ClaudeAgentSdk,
        };
        // What a new chat gets from a stored default: the model's id and no catalog.
        chat.runtime = super::runtime_choice(
            None,
            Some(DefaultRuntimeSelection {
                agent_id: "coding".into(),
                provider_id: "claude".into(),
                model_id: "claude-haiku-5-5".into(),
                thinking_variant: Default::default(),
                model_selection: Some(selection.clone()),
            }),
        )
        .0;
        assert_eq!(
            chat.runtime.as_ref().unwrap().model_label,
            "claude-haiku-5-5"
        );
        chat.load_default_models(Vec::new(), cx);
        assert!(
            chat.tasks.models.contains_key(&Some("claude")),
            "the catalog is read"
        );
        let haiku = super::ModelChoice {
            speeds: Vec::new(),
            id: "claude-haiku-5-5".into(),
            label: "Haiku".into(),
            selection: Some(selection),
            notice: None,
            account_label: None,
            stale: false,
            context_window: None,
            efforts: vec![],
        };
        chat.on_models(
            Some("claude"),
            Ok(BTreeMap::from([(
                Some("account".to_owned()),
                Ok(vec![haiku]),
            )])),
            cx,
        );
        assert_eq!(chat.runtime.as_ref().unwrap().model_label, "Haiku");
    });
}

#[gpui::test]
fn interactive_throttle_counts_down_on_the_live_line(cx: &mut TestAppContext) {
    let chat = following_a_run(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_events(
            0,
            vec![event(
                1,
                AgentEvent::RetryScheduled {
                    turn: 1,
                    attempt: 2,
                    max: 5,
                    delay_ms: 1500,
                    reason: kanto_contracts::providers::ProviderFailureReason::RateLimit,
                    user_started: true,
                },
            )],
            cx,
        );
        let retry = chat.run.as_ref().unwrap().retry.as_ref().unwrap();
        assert!(retry
            .label(std::time::Instant::now())
            .starts_with("Retrying"));
        chat.apply_events(
            0,
            vec![event(
                2,
                AgentEvent::TurnStarted {
                    turn: 1,
                    attempt: 3,
                },
            )],
            cx,
        );
        assert!(chat.run.as_ref().unwrap().retry.is_none());
    });
}

#[gpui::test]
fn live_and_reloaded_failures_show_one_action_line(cx: &mut TestAppContext) {
    for failure in [
        AgentEvent::Error {
            message: "raw provider failure".into(),
        },
        AgentEvent::RunFailed {
            message: "raw run failure".into(),
            stop: None,
            user_started: true,
        },
        AgentEvent::RunInterrupted {
            message: "raw interruption".into(),
        },
    ] {
        let chat = following_a_run(cx);
        chat.update(cx, |chat, cx| {
            chat.apply_events(0, vec![event(1, failure),
                event(2, AgentEvent::RunFailed {
                    message: "duplicate".into(),
                    stop: None,
                    user_started: true,
                })], cx);
            assert_eq!(chat.rows, vec![Row::Failed(None)]);
            let entry = serde_json::from_value::<kanto_contracts::conversations::transcript::TranscriptEntry>(
                serde_json::json!({
                    "message": { "id": 9, "chat_id": 7, "role": "error", "content": "raw stored failure" },
                    "content_chars": 18, "tool_call_id": null, "presentation_deferred": false
                })).unwrap();
            assert_eq!(
                super::rows::rows_from_stored(&[entry.clone(), entry.clone()]),
                chat.rows
            );
            let mut continuation = entry.clone();
            continuation.message.id += 1;
            assert_eq!(
                super::rows::rows_from_stored(&[entry, continuation]),
                vec![Row::Failed(None), Row::Failed(None)]
            );
        });
    }
    let chat = following_a_run(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_events(
            0,
            vec![event(
                1,
                AgentEvent::RunCancelled {
                    message: "Run cancelled.".into(),
                },
            )],
            cx,
        );
        assert_eq!(chat.rows, vec![Row::Notice("Stopped.".into())]);
    });
}

#[gpui::test]
fn failed_tool_is_pinned_and_keeps_its_complete_output(cx: &mut TestAppContext) {
    let chat = following_a_run(cx);
    chat.update(cx, |chat, cx| {
        let output = "Traceback\nprint('authored code')\nterminal output";
        let failed = event(
            2,
            AgentEvent::ToolResult {
                call_id: "a".into(),
                name: "file_read".into(),
                target: Some("src/a.rs".into()),
                presentation_json: read("src/a.rs"),
                output: output.into(),
                ok: false,
                outcome: None,
                duration_ms: Some(3),
            },
        );
        chat.apply_events(0, vec![tool_started(1, "a", "src/a.rs"), failed], cx);
        chat.show_views(ToolCallView::Compressed, CodemodeCallView::Tools, cx);
        assert_eq!(chat.activity[0].step, ActivityStep::Pinned);
        assert_eq!(chat.folds[0], Fold::Plain);
        let Row::Tool(tool) = &chat.rows[0] else {
            panic!("missing tool")
        };
        assert_eq!(tool.details, output);
        assert_eq!(
            tool.status,
            kanto_frontend_shared::conversations::run_projection::ToolStatus::Failed
        );
    });
}

pub(super) fn network(cx: &mut TestAppContext) {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
    toasts(cx);
}

/// The window's toast, which the chat's one-line problems go to.
pub(super) fn toasts(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::toast::install(cx);
    });
}

fn choice() -> super::RuntimeChoice {
    super::RuntimeChoice {
        agent_id: "coding".into(),
        provider_id: "openai".into(),
        model_id: "model".into(),
        model_label: "Model".into(),
        thinking_variant: Default::default(),
        model_selection: None,
    }
}

#[test]
fn saved_chat_and_default_keep_exact_account_and_pool_selections() {
    use kanto_contracts::{
        conversations::sessions::{ChatRuntimeSelection, DefaultRuntimeSelection},
        providers::{catalog::ModelProtocol, pools::ModelSelection},
    };
    for selection in [
        ModelSelection::Direct {
            provider_id: "custom".into(),
            account_id: "second-account".into(),
            model_id: "model".into(),
            protocol: ModelProtocol::OpenAiResponses,
        },
        ModelSelection::PoolAlias {
            pool_id: "pool".into(),
            alias_id: "alias".into(),
            revision: 9,
        },
    ] {
        let defaults = DefaultRuntimeSelection {
            agent_id: "agent".into(),
            provider_id: "custom".into(),
            model_id: "model".into(),
            thinking_variant: Default::default(),
            model_selection: Some(selection.clone()),
        };
        let (runtime, _) = super::runtime_choice(None, Some(defaults.clone()));
        assert_eq!(runtime.unwrap().model_selection, Some(selection.clone()));
        let chat = ChatRuntimeSelection {
            chat_id: 1,
            access_scope: None,
            agent_id: defaults.agent_id,
            provider_id: defaults.provider_id,
            model_id: defaults.model_id,
            thinking_variant: defaults.thinking_variant,
            model_selection: Some(selection.clone()),
            worktree: None,
        };
        let (runtime, _) = super::runtime_choice(Some(chat), None);
        assert_eq!(runtime.unwrap().model_selection, Some(selection));
    }
}

#[test]
fn model_choices_keep_exact_pins_and_only_the_plain_sdk_caption() {
    use kanto_contracts::providers::{
        catalog::*, operations::ProviderOperation, pools::ModelSelection,
    };
    let model = CatalogModelView {
        family: None,
        id: "model".into(),
        label: "Model".into(),
        protocol: ModelProtocol::OpenAiResponses,
        speed_variants: vec![],
        supports_forced_tool_choice: false,
        operations: vec![ProviderOperation::Conversation],
        capabilities: Default::default(),
        selection_notice: Some("Official Claude Agent SDK with Kanto tools. Uses your Claude sign-in and the installed pinned helper. Individual HTTP inference attempts/output caps and token-reservation pool limits cannot be enforced inside the SDK; finite model-attempt limits are refused. Tool/time limits and session capacity remain enforced. SDK private sessions stay bound to this account, model and captured instructions.".into()),
        cached_at: 0,
    };
    let choices = super::model_choices("custom", "second-account", &[model.clone()]);
    assert_eq!(
        choices[0].notice.as_deref(),
        Some("Some limits are set by the provider.")
    );
    let mut unknown = model;
    unknown.selection_notice = Some("Private transport details".into());
    assert!(
        super::model_choices("custom", "second-account", &[unknown])[0]
            .notice
            .is_none()
    );
    assert_eq!(
        choices[0].selection,
        Some(ModelSelection::Direct {
            provider_id: "custom".into(),
            account_id: "second-account".into(),
            model_id: "model".into(),
            protocol: ModelProtocol::OpenAiResponses,
        })
    );
}

#[gpui::test]
fn switching_provider_keeps_the_models_exact_account(cx: &mut TestAppContext) {
    use kanto_contracts::providers::{catalog::ModelProtocol, pools::ModelSelection};
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.runtime = Some(choice());
        let selection = ModelSelection::Direct {
            provider_id: "custom".into(),
            account_id: "second-account".into(),
            model_id: "model".into(),
            protocol: ModelProtocol::OpenAiResponses,
        };
        let first = ModelSelection::Direct {
            provider_id: "custom".into(),
            account_id: "first-account".into(),
            model_id: "model".into(),
            protocol: ModelProtocol::OpenAiResponses,
        };
        let model = |selection, account: &str| super::ModelChoice {
            speeds: Vec::new(),
            id: "model".into(),
            label: "Other model".into(),
            selection: Some(selection),
            notice: None,
            account_label: Some(account.to_owned()),
            stale: false,
            context_window: None,
            efforts: vec![],
        };
        chat.on_models(
            Some("custom"),
            Ok(std::collections::BTreeMap::from([
                (
                    Some("first-account".into()),
                    Ok(vec![model(first, "First")]),
                ),
                (
                    Some("second-account".into()),
                    Ok(vec![model(selection.clone(), "Second")]),
                ),
            ])),
            cx,
        );
        chat.set_model(selection.clone(), cx);
        let runtime = chat.runtime.as_ref().unwrap();
        assert_eq!(runtime.provider_id, "custom");
        assert_eq!(runtime.model_id, "model");
        assert_eq!(runtime.model_selection, Some(selection));
    });
}

#[gpui::test]
fn first_send_failure_keeps_exact_multiline_text(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.runtime = Some(choice());
        chat.composer
            .update(cx, |composer, cx| composer.set_text("first\n日本語\n", cx));
        chat.drafts.insert(
            0,
            Draft {
                loaded: true,
                ..Default::default()
            },
        );
        chat.send(cx);
        assert!(chat.drafts[&0].sending);
        assert_eq!(chat.composer.read(cx).text(cx), "first\n日本語\n");
        chat.on_sent(
            chat.epoch,
            0,
            "first\n日本語\n".into(),
            vec![],
            Err(ClientError::Offline),
            cx,
        );
        assert_eq!(chat.composer.read(cx).text(cx), "first\n日本語\n");
        assert_eq!(chat.drafts[&0].text, "first\n日本語\n");
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't send the message.")
        );
    });
}

#[gpui::test]
fn first_send_transfers_newer_typing_without_consuming_it(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.runtime = Some(choice());
        chat.composer
            .update(cx, |composer, cx| composer.set_text("first\nmessage", cx));
        chat.drafts.insert(
            0,
            Draft {
                loaded: true,
                ..Default::default()
            },
        );
        chat.send(cx);
        chat.composer
            .update(cx, |composer, cx| composer.set_text("next\nmessage\n", cx));
        chat.on_edited(cx);
        use kanto_contracts::runs::submissions::*;
        chat.on_sent(
            chat.epoch,
            0,
            "first\nmessage".into(),
            vec![],
            Ok(ComposerSubmissionReceipt {
                reference: ComposerSubmissionReference {
                    runtime_id: chat.session.runtime_id.clone(),
                    nonce: "desktop-test-receipt".into(),
                },
                run: kanto_contracts::runs::StartedAgentRun {
                    chat_id: 7,
                    run_id: "run-1".into(),
                    title: "First message".into(),
                },
                user_message_id: 1,
                accepted_at: 1,
                draft: ComposerDraftDisposition::Consumed {
                    chat_id: 0,
                    submitted_revision: 1,
                    resulting_revision: 2,
                },
            }),
            cx,
        );
        chat.apply_draft(
            7,
            ComposerDraft {
                chat_id: 7,
                revision: 2,
                text: String::new(),
            },
            cx,
        );
        assert_eq!(chat.drafts[&7].text, "next\nmessage\n");
        assert_eq!(chat.composer.read(cx).text(cx), "next\nmessage\n");
        assert!(matches!(&chat.rows[0], Row::User { text, .. } if text == "first\nmessage"));
    });
}

#[gpui::test]
fn first_send_preserves_the_server_draft_when_admission_retains_it(cx: &mut TestAppContext) {
    use kanto_contracts::runs::submissions::*;

    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.drafts.insert(
            0,
            Draft {
                text: "follow-up".into(),
                loaded: true,
                dirty: true,
                sending: true,
                revision: 1,
                ..Default::default()
            },
        );
        chat.on_sent(
            chat.epoch,
            0,
            "first prompt".into(),
            vec![],
            Ok(ComposerSubmissionReceipt {
                reference: ComposerSubmissionReference {
                    runtime_id: chat.session.runtime_id.clone(),
                    nonce: "retained-draft-test".into(),
                },
                run: kanto_contracts::runs::StartedAgentRun {
                    chat_id: 7,
                    run_id: "run-1".into(),
                    title: "First prompt".into(),
                },
                user_message_id: 1,
                accepted_at: 1,
                draft: ComposerDraftDisposition::Retained {
                    chat_id: 0,
                    submitted_revision: 1,
                },
            }),
            cx,
        );
        chat.apply_draft(
            0,
            ComposerDraft {
                chat_id: 0,
                revision: 2,
                text: "draft from another device".into(),
            },
            cx,
        );
        assert_eq!(chat.drafts[&0].text, "draft from another device");
        assert!(!chat.drafts[&0].dirty && !chat.drafts[&0].saving);
        assert_eq!(chat.composer.read(cx).text(cx), "follow-up");
        assert!(chat.drafts[&7].saving);
    });
}

fn event(sequence: i64, event: AgentEvent) -> SequencedAgentEvent {
    SequencedAgentEvent { sequence, event }
}

/// A chat that is following run `run-1` in chat 7, with no rows yet.
fn following_a_run(cx: &mut TestAppContext) -> Entity<ChatView> {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, _| {
        chat.chat_id = Some(7);
        chat.run = Some(ActiveRun {
            run_id: "run-1".to_owned(),
            clock: None,
            cancel_pending: false,
            retry: None,
            after: 0,
            projection: RunProjection::new(7),
            live_rows: Vec::new(),
            cancel_requested: false,
            replay: Default::default(),
            skipped_replay: false,
        });
    });
    chat
}

#[gpui::test]
fn menu_escape_and_held_escape_leave_the_run_going(cx: &mut TestAppContext) {
    network(cx);
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let local = session();
        crate::workspace::Workspace::new(local.clone(), local, || Some(Vec::new()), None, cx)
    });
    let chat = workspace.read_with(cx, |workspace, _| workspace.active_chat().unwrap().clone());
    chat.update_in(cx, |chat, window, cx| {
        chat.run = Some(ActiveRun {
            run_id: "run-1".into(),
            clock: None,
            cancel_pending: false,
            retry: None,
            after: 0,
            projection: RunProjection::new(7),
            live_rows: vec![],
            cancel_requested: false,
            replay: Default::default(),
            skipped_replay: false,
        });
        chat.choose_category(crate::composer::Category::Model, window, cx);
    });
    cx.simulate_keystrokes("escape");
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("escape").unwrap(),
        is_held: true,
    });
    chat.update_in(cx, |chat, window, cx| {
        assert!(!chat.run.as_ref().unwrap().cancel_requested);
        assert!(
            !chat.close_surface(window, cx),
            "direct picker Escape must leave no parent menu open"
        );
    });
}

#[gpui::test]
fn bare_escape_requests_stop_once_and_ignores_repeats(cx: &mut TestAppContext) {
    network(cx);
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let local = session();
        crate::workspace::Workspace::new(local.clone(), local, || Some(Vec::new()), None, cx)
    });
    let chat = workspace.read_with(cx, |workspace, _| workspace.active_chat().unwrap().clone());
    chat.update_in(cx, |chat, window, cx| {
        chat.run = Some(ActiveRun {
            run_id: "run-1".into(),
            clock: None,
            cancel_pending: false,
            retry: None,
            after: 0,
            projection: RunProjection::new(7),
            live_rows: vec![],
            cancel_requested: false,
            replay: Default::default(),
            skipped_replay: false,
        });
        chat.focus_composer(window, cx);
    });
    workspace.update_in(cx, |workspace, window, cx| {
        for is_held in [false, true, false] {
            workspace.on_key_down(
                &gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("escape").unwrap(),
                    is_held,
                },
                window,
                cx,
            );
            assert!(chat.read(cx).run.as_ref().unwrap().cancel_pending);
        }
    });
}

#[gpui::test]
fn reasoning_disclosure_keeps_full_text_and_toggles_each_block(cx: &mut TestAppContext) {
    toasts(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        let text = "Long reasoning 日本語\n".repeat(500);
        chat.rows = vec![
            Row::Thinking { text: text.clone() },
            Row::Thinking {
                text: "second".into(),
            },
        ];
        chat.activity.resize(2, ActivityRow::default());
        chat.list.reset(2);
        chat.toggle_reasoning_row(0, cx);
        assert!(chat.closed_reasoning.contains(&0));
        assert!(!chat.closed_reasoning.contains(&1));
        assert_eq!(chat.rows[0], Row::Thinking { text });
        chat.toggle_reasoning_row(0, cx);
        assert!(chat.closed_reasoning.is_empty());
        chat.toggle_reasoning(cx);
        assert_eq!(chat.thinking, ThinkingView::Compressed);
        assert_eq!(crate::toast::shown(cx).as_deref(), Some("Reasoning hidden"));
        chat.toggle_reasoning_row(1, cx);
        assert!(chat.closed_reasoning.contains(&1));
        chat.toggle_reasoning(cx);
        assert_eq!(chat.thinking, ThinkingView::Full);
        assert_eq!(crate::toast::shown(cx).as_deref(), Some("Reasoning shown"));
        assert!(chat.closed_reasoning.is_empty());
    });
}

#[gpui::test]
fn a_reminder_line_opens_to_its_words_and_closes_again(cx: &mut TestAppContext) {
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.rows = vec![Row::Reminder {
            text: "Stay in budget.".into(),
            names: vec!["Budget".into()],
        }];
        chat.activity.resize(1, ActivityRow::default());
        chat.list.reset(1);
        assert!(chat.reminders.get(&0).is_none());
        chat.toggle_reminder(0, cx);
        assert!(chat.reminders.get(&0).is_some_and(|(open, _)| *open));
        chat.toggle_reminder(0, cx);
        assert!(chat.reminders.get(&0).is_some_and(|(open, _)| !*open));
        assert_eq!(
            chat.rows[0],
            Row::Reminder {
                text: "Stay in budget.".into(),
                names: vec!["Budget".into()],
            }
        );
    });
}

#[gpui::test]
fn copy_last_response_does_not_copy_an_unfinished_turn(cx: &mut TestAppContext) {
    let chat = following_a_run(cx);
    chat.update(cx, |chat, cx| {
        chat.copy_last_response(cx);
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("No completed response to copy")
        );
        chat.rows = vec![
            Row::Assistant {
                text: "Completed 日本語".into(),
                id: Some(1),
            },
            Row::User {
                text: "Next".into(),
                files: vec![],
                bot: None,
            },
            Row::Assistant {
                text: "Still streaming".into(),
                id: None,
            },
        ];
        chat.copy_last_response(cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("Completed 日本語")
        );
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Last response copied")
        );
        chat.run = None;
        chat.copy_last_response(cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("Still streaming")
        );
    });
}

/// A file read's presentation, which the views fold.
fn read(target: &str) -> Option<String> {
    Some(format!(
        r#"{{"version":1,"kind":"read","title":"Read","target":"{target}","arguments":{{}},"before":null,"after":null,"preview_omitted":null,"duration_ms":null}}"#
    ))
}

fn tool_started(sequence: i64, call_id: &str, target: &str) -> SequencedAgentEvent {
    event(
        sequence,
        AgentEvent::ToolStarted {
            call_id: call_id.to_owned(),
            name: "file_read".to_owned(),
            target: Some(target.to_owned()),
            presentation_json: read(target),
        },
    )
}

fn tool_finished(sequence: i64, call_id: &str, target: &str) -> SequencedAgentEvent {
    event(
        sequence,
        AgentEvent::ToolResult {
            call_id: call_id.to_owned(),
            name: "file_read".to_owned(),
            target: Some(target.to_owned()),
            presentation_json: read(target),
            output: "contents".to_owned(),
            ok: true,
            outcome: None,
            duration_ms: Some(3),
        },
    )
}

#[gpui::test]
fn streamed_text_appends_to_one_row(cx: &mut TestAppContext) {
    let chat = following_a_run(cx);
    let batch = vec![
        event(
            1,
            AgentEvent::AssistantDelta {
                text: "Hel".to_owned(),
            },
        ),
        event(
            2,
            AgentEvent::AssistantDelta {
                text: "lo".to_owned(),
            },
        ),
    ];
    let kept = chat.update(cx, |chat, cx| chat.apply_events(0, batch, cx));
    assert!(kept, "the run is still going");
    chat.read_with(cx, |chat, _| {
        assert_eq!(chat.rows.len(), 1, "tokens extend the same row");
        match &chat.rows[0] {
            Row::Assistant { text, .. } => assert_eq!(text, "Hello"),
            other => panic!("expected assistant text, got {other:?}"),
        }
    });
}

/// Three finished reads in a row.
fn three_reads(cx: &mut TestAppContext) -> Entity<ChatView> {
    let chat = following_a_run(cx);
    let batch = vec![
        tool_started(1, "a", "src/a.rs"),
        tool_finished(2, "a", "src/a.rs"),
        tool_started(3, "b", "src/b.rs"),
        tool_finished(4, "b", "src/b.rs"),
        tool_started(5, "c", "src/c.rs"),
        tool_finished(6, "c", "src/c.rs"),
    ];
    chat.update(cx, |chat, cx| {
        chat.apply_events(0, batch, cx);
    });
    chat
}

#[gpui::test]
fn completed_turn_shows_one_summary_and_full_opens_its_steps(cx: &mut TestAppContext) {
    let chat = following_a_run(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_events(
            0,
            vec![
                tool_started(1, "a", "src/a.rs"),
                tool_finished(2, "a", "src/a.rs"),
                event(
                    3,
                    AgentEvent::AssistantDelta {
                        text: "One more check.".into(),
                    },
                ),
                tool_started(4, "b", "src/b.rs"),
                tool_finished(5, "b", "src/b.rs"),
                event(6, AgentEvent::RunCompleted),
            ],
            cx,
        );
        chat.show_views(ToolCallView::Minimal, CodemodeCallView::Tools, cx);
        assert_eq!(
            chat.activity[0].line.as_ref().unwrap().label,
            "Worked for 1s · 2 steps"
        );
        assert!(chat.activity[1..].iter().all(|row| row.line.is_none()));
        assert_eq!(
            chat.activity[1].step,
            ActivityStep::Plain,
            "the answer stays visible"
        );
        assert_eq!(chat.activity[2].step, ActivityStep::Hidden);
        chat.toggle_activity(0, cx);
        assert_eq!(chat.activity[2].step, ActivityStep::Inset);
        chat.show_views(ToolCallView::Full, CodemodeCallView::Tools, cx);
        assert!(chat.activity[0].line.as_ref().unwrap().open);
        assert_eq!(chat.activity[2].step, ActivityStep::Inset);
    });
}

#[gpui::test]
fn minimal_and_full_keep_each_call_on_its_own_line(cx: &mut TestAppContext) {
    let chat = three_reads(cx);
    for view in [ToolCallView::Minimal, ToolCallView::Full] {
        chat.update(cx, |chat, cx| {
            chat.show_views(view, CodemodeCallView::Tools, cx)
        });
        chat.read_with(cx, |chat, _| {
            assert!(chat.folds.iter().all(|fold| *fold == Fold::Plain));
        });
    }
}

#[gpui::test]
fn changing_the_tool_view_drops_calls_opened_by_hand(cx: &mut TestAppContext) {
    let chat = three_reads(cx);
    chat.update(cx, |chat, cx| {
        chat.show_views(ToolCallView::Minimal, CodemodeCallView::Tools, cx);
        chat.toggle_call(1, cx);
        chat.toggle_output(2, cx);
    });
    chat.read_with(cx, |chat, _| {
        assert!(chat.flipped_calls.contains(&1));
        assert!(chat.unfolded_outputs.contains(&2));
    });
    chat.update(cx, |chat, cx| {
        chat.show_views(ToolCallView::Full, CodemodeCallView::Tools, cx)
    });
    chat.read_with(cx, |chat, _| {
        assert!(
            chat.flipped_calls.is_empty(),
            "every call takes the new view"
        );
        assert!(chat.unfolded_outputs.is_empty());
    });
}

#[gpui::test]
fn drafts_are_kept_separately_for_each_chat(cx: &mut TestAppContext) {
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.set_draft_text(1, "first chat".to_owned(), cx);
        chat.set_draft_text(2, "second chat".to_owned(), cx);
    });
    chat.read_with(cx, |chat, _| {
        let first: &Draft = &chat.drafts[&1];
        let second: &Draft = &chat.drafts[&2];
        assert_eq!(first.text, "first chat");
        assert_eq!(second.text, "second chat");
        assert!(first.dirty && second.dirty, "both wait for their save");
    });
}

#[gpui::test]
fn a_run_end_releases_the_composer(cx: &mut TestAppContext) {
    let chat = following_a_run(cx);
    let batch = vec![
        event(
            1,
            AgentEvent::AssistantDelta {
                text: "Done".to_owned(),
            },
        ),
        event(2, AgentEvent::RunCompleted),
    ];
    let kept = chat.update(cx, |chat, cx| chat.apply_events(0, batch, cx));
    assert!(!kept, "a terminal event ends the stream");
    chat.read_with(cx, |chat, _| assert!(chat.run.is_none()));
}

#[gpui::test]
fn a_stale_draft_reply_cannot_replace_newer_text(cx: &mut TestAppContext) {
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.drafts.insert(
            7,
            Draft {
                text: "newer".to_owned(),
                revision: 5,
                loaded: true,
                ..Default::default()
            },
        );
        chat.apply_draft(
            7,
            ComposerDraft {
                chat_id: 7,
                revision: 4,
                text: "older".to_owned(),
            },
            cx,
        );
    });
    chat.read_with(cx, |chat, _| {
        let draft = &chat.drafts[&7];
        assert_eq!(draft.text, "newer");
        assert_eq!(draft.revision, 5);
    });
}

#[gpui::test]
fn a_failed_stop_request_leaves_the_run_stoppable(cx: &mut TestAppContext) {
    let chat = following_a_run(cx);
    chat.update(cx, |chat, cx| {
        chat.run.as_mut().expect("a run is going").cancel_pending = true;
        chat.stop_failed(chat.epoch, "run-1", "offline".to_owned(), cx);
    });
    chat.read_with(cx, |chat, cx| {
        let run = chat.run.as_ref().expect("the run is still going");
        assert!(
            !run.cancel_pending && !run.cancel_requested,
            "Stop can be pressed again"
        );
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't stop the reply.")
        );
    });
}

#[gpui::test]
fn send_waits_for_autosave_and_keeps_follow_up_text_separate(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.chat_id = Some(7);
        chat.runtime = Some(choice());
        chat.drafts.insert(
            7,
            Draft {
                text: "AB".into(),
                revision: 4,
                loaded: true,
                dirty: true,
                saving: true,
                ..Default::default()
            },
        );
        chat.composer
            .update(cx, |composer, cx| composer.set_text("AB", cx));
        chat.send(cx);
        assert!(chat.rows.is_empty(), "send must wait for the earlier save");
        assert_eq!(chat.drafts[&7].pending_send.as_ref().unwrap().text, "AB");
        chat.composer
            .update(cx, |composer, cx| composer.set_text("follow up", cx));
        chat.on_edited(cx);
        chat.save_draft(7, cx);
        chat.on_draft_saved(
            7,
            Ok((
                "A".into(),
                ComposerDraft {
                    chat_id: 7,
                    revision: 5,
                    text: "A".into(),
                },
            )),
            cx,
        );
        assert_eq!(chat.drafts[&7].revision, 5);
        assert!(chat.drafts[&7].sending);
        assert!(
            !chat.drafts[&7].saving,
            "follow-up autosave waits for submission"
        );
        assert!(chat.drafts[&7].pending_send.is_none());
        assert_eq!(chat.drafts[&7].text, "follow up");
        assert!(
            chat.rows.is_empty(),
            "the message shows once the daemon accepts it"
        );
        chat.save_draft(7, cx);
        assert!(!chat.drafts[&7].saving);
    });
}

/// The send the owner recorded: Enter on a model whose account is signed out. The composer never
/// clears, greys or refills while it is in flight; the daemon keeps the message, the refusal puts
/// it and one signed-out line in the chat and lets the composer go, with no toast, and nothing
/// appears or disappears under the composer.
#[gpui::test]
fn a_signed_out_send_never_clears_greys_or_refills_the_composer(cx: &mut TestAppContext) {
    use kanto_contracts::runs::submissions::{ProviderSignInRequired, UnsentMessage};
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.chat_id = Some(7);
        chat.runtime = Some(choice());
        chat.drafts.insert(
            7,
            Draft {
                loaded: true,
                ..Default::default()
            },
        );
        chat.composer
            .update(cx, |composer, cx| composer.set_text("Hello", cx));
        chat.on_edited(cx);
        chat.sync_composer(cx);
        let could_send = chat.composer.read(cx).can_send(cx);
        let blocked = chat.send_blocked();
        chat.send(cx);
        assert!(chat.drafts[&7].sending);
        assert_eq!(chat.composer.read(cx).text(cx), "Hello");
        assert_eq!(chat.composer.read(cx).can_send(cx), could_send);
        assert!(chat.rows.is_empty(), "nothing shows before the daemon answers");
        assert_eq!(chat.send_blocked(), blocked);
        let kept = UnsentMessage {
            chat_id: 7,
            message_id: 41,
        };
        let refusal = ProviderSignInRequired {
            provider_id: "openai".into(),
            account_id: "account-1".into(),
            provider_label: "OpenAI".into(),
            saved: Some(kept),
        };
        chat.on_sent(
            chat.epoch,
            7,
            "Hello".into(),
            vec![],
            Err(ClientError::ProviderSignInRequired(refusal.clone())),
            cx,
        );
        assert!(matches!(
            &chat.rows[..],
            [Row::User { text, .. }, Row::SignedOut { label, account_id, message, .. }]
                if text == "Hello" && label == "OpenAI" && account_id == "account-1" && *message == kept
        ));
        assert_eq!(chat.installed_rows, 2, "the daemon holds both rows");
        assert_eq!(chat.installed_tail, Some(41));
        assert_eq!(chat.composer.read(cx).text(cx), "");
        assert_eq!(chat.drafts[&7].text, "");
        assert!(crate::toast::shown(cx).is_none());
        assert_eq!(chat.send_blocked(), blocked);
        assert!(!chat.sign_in_ready, "the line asks to sign in again first");
        // Retrying while still signed out adds nothing.
        chat.on_signed_out_retry(
            chat.epoch,
            7,
            Err(ClientError::ProviderSignInRequired(refusal)),
            cx,
        );
        assert_eq!(chat.rows.len(), 2);
        assert!(crate::toast::shown(cx).is_none());
        assert_eq!(chat.composer.read(cx).text(cx), "");
    });
}

/// A signed-out send the daemon couldn't keep (a message with files) stays in the composer:
/// no row, and one toast naming the provider.
#[gpui::test]
fn a_signed_out_send_the_daemon_could_not_keep_stays_in_the_composer(cx: &mut TestAppContext) {
    use kanto_contracts::runs::submissions::ProviderSignInRequired;
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.chat_id = Some(7);
        chat.runtime = Some(choice());
        chat.drafts.insert(
            7,
            Draft {
                loaded: true,
                ..Default::default()
            },
        );
        chat.composer
            .update(cx, |composer, cx| composer.set_text("Hello", cx));
        chat.on_edited(cx);
        chat.send(cx);
        let refusal = ProviderSignInRequired {
            provider_id: "openai".into(),
            account_id: "account-1".into(),
            provider_label: "OpenAI".into(),
            saved: None,
        };
        chat.on_sent(
            chat.epoch,
            7,
            "Hello".into(),
            vec![],
            Err(ClientError::ProviderSignInRequired(refusal)),
            cx,
        );
        assert!(chat.rows.is_empty());
        assert_eq!(chat.composer.read(cx).text(cx), "Hello");
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("OpenAI is signed out")
        );
    });
}

/// Any other refusal leaves the composer exactly as it was: same text, same Send, no row.
#[gpui::test]
fn a_refused_send_leaves_the_composer_as_it_was(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.chat_id = Some(7);
        chat.runtime = Some(choice());
        chat.drafts.insert(
            7,
            Draft {
                loaded: true,
                ..Default::default()
            },
        );
        chat.composer
            .update(cx, |composer, cx| composer.set_text("Hello\nthere", cx));
        chat.on_edited(cx);
        chat.sync_composer(cx);
        let could_send = chat.composer.read(cx).can_send(cx);
        let blocked = chat.send_blocked();
        chat.send(cx);
        assert_eq!(chat.composer.read(cx).text(cx), "Hello\nthere");
        chat.on_sent(
            chat.epoch,
            7,
            "Hello\nthere".into(),
            vec![],
            Err(ClientError::Offline),
            cx,
        );
        assert!(chat.rows.is_empty());
        assert_eq!(chat.composer.read(cx).text(cx), "Hello\nthere");
        assert_eq!(chat.drafts[&7].text, "Hello\nthere");
        assert_eq!(chat.composer.read(cx).can_send(cx), could_send);
        assert_eq!(chat.send_blocked(), blocked);
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't send the message.")
        );
    });
}

/// An accepted send clears the composer and shows the message in the same update, keeping
/// anything typed after Enter.
#[gpui::test]
fn an_accepted_send_shows_the_message_as_the_composer_clears(cx: &mut TestAppContext) {
    use kanto_contracts::runs::submissions::*;
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.chat_id = Some(7);
        chat.runtime = Some(choice());
        chat.drafts.insert(
            7,
            Draft {
                loaded: true,
                ..Default::default()
            },
        );
        chat.composer
            .update(cx, |composer, cx| composer.set_text("Hello", cx));
        chat.on_edited(cx);
        chat.send(cx);
        chat.composer
            .update(cx, |composer, cx| composer.set_text("Hello\nmore", cx));
        chat.on_edited(cx);
        chat.on_sent(
            chat.epoch,
            7,
            "Hello".into(),
            vec![],
            Ok(ComposerSubmissionReceipt {
                reference: ComposerSubmissionReference {
                    runtime_id: chat.session.runtime_id.clone(),
                    nonce: "accepted-send-test".into(),
                },
                run: kanto_contracts::runs::StartedAgentRun {
                    chat_id: 7,
                    run_id: "run-1".into(),
                    title: "Hello".into(),
                },
                user_message_id: 1,
                accepted_at: 1,
                draft: ComposerDraftDisposition::Consumed {
                    chat_id: 7,
                    submitted_revision: 1,
                    resulting_revision: 2,
                },
            }),
            cx,
        );
        assert!(matches!(&chat.rows[..], [Row::User { text, .. }] if text == "Hello"));
        assert_eq!(chat.composer.read(cx).text(cx), "more");
        assert!(chat.run.is_some());
    });
}

#[gpui::test]
fn a_queued_send_keeps_its_chat_access_and_worktree(cx: &mut TestAppContext) {
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        use kanto_contracts::runs::access::AccessScope;

        chat.chat_id = Some(7);
        chat.runtime = Some(choice());
        chat.access = AccessScope::ReadOnly;
        chat.project_folder = Some(("directory".into(), "/project".into()));
        chat.worktree = Some("one".into());
        chat.drafts.insert(
            7,
            Draft {
                loaded: true,
                saving: true,
                ..Default::default()
            },
        );
        chat.composer
            .update(cx, |composer, cx| composer.set_text("Hello", cx));
        chat.send(cx);

        chat.chat_id = Some(8);
        chat.access = AccessScope::FullAccess;
        chat.worktree = Some("two".into());
        let intent = &chat.drafts[&7].pending_send.as_ref().unwrap().intent;
        assert_eq!(intent.chat_id, 7);
        assert_eq!(intent.access_scope, AccessScope::ReadOnly);
        assert_eq!(intent.worktree.as_deref(), Some("one"));
    });
}

#[gpui::test]
fn a_late_save_reply_cannot_roll_the_draft_back(cx: &mut TestAppContext) {
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.drafts.insert(
            7,
            Draft {
                text: "newer".to_owned(),
                revision: 5,
                loaded: true,
                saving: true,
                ..Default::default()
            },
        );
        let saved = ComposerDraft {
            chat_id: 7,
            revision: 4,
            text: "older".to_owned(),
        };
        chat.on_draft_saved(7, Ok(("older".to_owned(), saved)), cx);
    });
    chat.read_with(cx, |chat, _| {
        let draft = &chat.drafts[&7];
        assert_eq!(draft.revision, 5);
        assert_eq!(draft.text, "newer");
    });
}

#[test]
fn advanced_settings_need_exactly_one_ready_account() {
    let account = |id: &str, enabled: bool, claim_required: bool| ProviderAccountView {
        region: String::new(),
        connection_message: None,
        method: String::new(),
        revision: None,
        operation_id: None,
        claim_required,
        id: id.to_owned(),
        provider_id: "openai".to_owned(),
        label: id.to_owned(),
        enabled,
        credential_present: true,
        signed_in_as: None,
        plan: None,
    };
    let picked = |accounts: &[ProviderAccountView]| {
        ready_account(accounts).map(|account| account.id.clone())
    };
    assert_eq!(picked(&[account("a", true, false)]), Some("a".to_owned()));
    assert!(picked(&[account("a", true, false), account("b", true, false)]).is_none());
    assert!(picked(&[account("a", true, true)]).is_none());
    assert!(picked(&[account("a", false, false)]).is_none());
    assert!(picked(&[]).is_none());
}

fn plan_row(plan: &str) -> Row {
    Row::Tool(ToolCall {
        id: "plan".into(),
        name: "propose_plan".into(),
        title: "Plan".into(),
        target: None,
        presentation_json: None,
        arguments_json: serde_json::json!({ "plan": plan }).to_string(),
        details: String::new(),
        status: ToolStatus::Succeeded,
        duration_ms: None,
    })
}

#[gpui::test]
fn a_proposed_plan_waits_for_execute_until_a_message_follows(cx: &mut TestAppContext) {
    network(cx);
    let (chat, cx) = cx.add_window_view(|_, cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.chat_id = Some(7);
        chat.rows = vec![
            Row::User {
                text: "/plan Tidy the module".into(),
                files: vec![],
                bot: None,
            },
            plan_row("1. Split the file"),
        ];
        chat.relayout_folds();
        assert_eq!(chat.plan_awaiting(), Some(1));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("plan-document").is_some());
    chat.update(cx, |chat, _| {
        chat.rows.push(Row::User {
            text: "Not yet".into(),
            files: vec![],
            bot: None,
        });
        // A later message closes the approval; the plan stays as a saved one.
        assert_eq!(chat.plan_awaiting(), None);
    });
}

#[gpui::test]
fn an_empty_chat_centres_the_composer_under_its_question(cx: &mut TestAppContext) {
    network(cx);
    let (chat, cx) = cx.add_window_view(|_, cx| ChatView::new(session(), cx));
    cx.run_until_parked();
    let view = cx.debug_bounds("chat-view").expect("the chat is drawn");
    let composer = cx
        .debug_bounds("chat-empty-composer")
        .expect("an empty chat shows its composer in the middle");
    // The question sits 32px above the composer, as the mock's.
    let heading = cx
        .debug_bounds("chat-empty-heading")
        .expect("the question is shown");
    assert_eq!(heading.bottom() + gpui::px(32.), composer.top());
    let middle = |bounds: gpui::Bounds<gpui::Pixels>| bounds.top() + bounds.size.height / 2.;
    assert!((f32::from(middle(composer)) - f32::from(middle(view))).abs() < 1.);
    // Without a model there is nothing to send with; the reason waits for a draft.
    chat.update(cx, |chat, _| {
        assert_eq!(
            chat.send_blocked().as_deref(),
            Some("Connect a provider to send")
        );
    });
    assert!(cx.debug_bounds("composer-blocked").is_none());
}

#[gpui::test]
fn latest_is_hidden_while_following(cx: &mut TestAppContext) {
    cx.new(|cx| {
        let mut chat = ChatView::new(session(), cx);
        chat.rows.push(Row::User {
            text: "Hello".into(),
            files: vec![],
            bot: None,
        });
        chat.list_bottom = true;
        chat.list = super::new_transcript_list(cx, true, 1);
        assert!(!chat.latest_shown());
        chat
    });
}

#[gpui::test]
fn latest_shows_only_with_messages_scrolled_up(cx: &mut TestAppContext) {
    cx.new(|cx| {
        let mut chat = ChatView::new(session(), cx);
        chat.rows.push(Row::User {
            text: "Hello".into(),
            files: vec![],
            bot: None,
        });
        chat.list_bottom = true;
        chat.list = super::new_transcript_list(cx, true, 1);
        chat.list.scroll_to(gpui::ListOffset::default());
        assert!(chat.latest_shown());
        chat.rows.clear();
        assert!(!chat.latest_shown());
        chat
    });
}

#[gpui::test]
fn latest_click_resumes_following_and_hides_the_pill(cx: &mut TestAppContext) {
    cx.new(|cx| {
        let mut chat = ChatView::new(session(), cx);
        chat.rows.push(Row::User {
            text: "Hello".into(),
            files: vec![],
            bot: None,
        });
        chat.list_bottom = true;
        chat.list = super::new_transcript_list(cx, true, 1);
        chat.list.scroll_to(gpui::ListOffset::default());
        chat.jump_latest(cx);
        assert!(!chat.latest_shown());
        chat.list.splice(1..1, 1);
        assert_eq!(chat.list.logical_scroll_top().item_ix, 2);
        chat
    });
}

#[gpui::test]
fn show_and_clear_before_first_message_need_no_model_or_run(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        for command in ["/goal", "/goal --clear"] {
            chat.composer
                .update(cx, |composer, cx| composer.set_text(command, cx));
            chat.on_edited(cx);
            chat.sync_composer(cx);
            assert!(chat.composer.read(cx).can_send(cx));
            chat.send(cx);
            assert_eq!(crate::toast::shown(cx).as_deref(), Some("No goal is set."));
            assert!(chat.chat_id.is_none() && chat.run.is_none() && chat.rows.is_empty());
            assert_eq!(chat.composer.read(cx).text(cx), "");
        }
    });
}

#[gpui::test]
fn setting_a_goal_waits_for_save_then_dispatches_one_plan(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.runtime = Some(choice());
        chat.composer.update(cx, |composer, cx| composer.set_text("/goal Inspect the project", cx));
        chat.on_edited(cx);
        chat.send(cx);
        chat.send(cx); // A second submit while creating/saving must not dispatch.
        chat.on_goal_created(chat.epoch, Ok(7), cx);
        assert!(chat.rows.is_empty() && chat.run.is_none());
        chat.composer.update(cx, |composer, cx| composer.set_text("next draft", cx));
        chat.on_edited(cx);
        chat.runtime = None; // The plan keeps the submitted runtime, not today's picker.
        let saved = kanto_contracts::conversations::ChatGoal { chat_id: 7, revision: 1, value: Some("Inspect the project".into()) };
        chat.on_goal_saved(chat.epoch, Ok(saved.clone()), cx);
        chat.on_goal_saved(chat.epoch, Ok(saved), cx);
        assert!(matches!(&chat.rows[..], [Row::User { text, .. }] if text == "/plan Inspect the project"));
        assert!(chat.drafts[&7].sending);
        assert_eq!(chat.composer.read(cx).text(cx), "next draft");
        chat.drafts.get_mut(&7).unwrap().dirty = false; // Earlier autosave acknowledged this edit.
        chat.on_sent(chat.epoch, 7, "/plan Inspect the project".into(), vec![], Err(ClientError::InvalidRequest), cx);
        assert_eq!(chat.composer.read(cx).text(cx), "next draft");
        assert!(chat.drafts[&7].dirty); // Restore it over the plan text saved for admission.
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't send the message.")
        );
    });
}

#[gpui::test]
fn a_committed_goal_starts_its_plan_even_after_switching(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.chat_id = Some(7);
        chat.drafts.insert(
            7,
            Draft {
                loaded: true,
                ..Default::default()
            },
        );
        chat.runtime = Some(choice());
        for stale in [false, true] {
            crate::toast::dismiss(cx);
            chat.composer
                .update(cx, |composer, cx| composer.set_text("/goal Keep this", cx));
            chat.on_edited(cx);
            chat.send(cx);
            let epoch = chat.epoch;
            let result = if stale {
                chat.epoch += 1;
                Ok(kanto_contracts::conversations::ChatGoal {
                    chat_id: 7,
                    revision: 1,
                    value: Some("Keep this".into()),
                })
            } else {
                Err("conflict".into())
            };
            chat.on_goal_saved(epoch, result, cx);
            if !stale {
                assert_eq!(
                    crate::toast::shown(cx).as_deref(),
                    Some("Couldn't save the goal.")
                );
            } else {
                assert!(crate::toast::shown(cx).is_none());
            }
            assert_eq!(chat.composer.read(cx).text(cx), "/goal Keep this");
            assert!(chat.rows.is_empty() && chat.run.is_none());
            assert_eq!(chat.drafts[&7].sending, stale);
        }
    });
}

#[gpui::test]
fn failed_autosave_keeps_dirty_multiline_draft_without_notice(cx: &mut TestAppContext) {
    network(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.drafts.insert(
            7,
            Draft {
                text: "first\n日本語\n".into(),
                revision: 5,
                loaded: true,
                dirty: true,
                saving: true,
                ..Default::default()
            },
        );
        chat.on_draft_saved(7, Err(kanto_client::connection::ClientError::Offline), cx);
        let draft = &chat.drafts[&7];
        assert_eq!(draft.text, "first\n日本語\n");
        assert_eq!(draft.revision, 5);
        assert!(draft.dirty && !draft.saving && draft.timer.is_some());
        assert!(crate::toast::shown(cx).is_none());
    });
}

#[gpui::test]
fn dropped_feed_keeps_run_and_replays_without_another_send(cx: &mut TestAppContext) {
    let chat = following_a_run(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_events(
            0,
            vec![event(1, AgentEvent::AssistantDelta { text: "Hel".into() })],
            cx,
        );
        for result in [Err(ClientError::Offline), Ok(())] {
            chat.on_stream_closed(0, result, cx);
            let run = chat.run.as_ref().unwrap();
            assert_eq!((&*run.run_id, run.after), ("run-1", 1));
            assert!(!run.cancel_requested && chat.tasks.stream.is_some());
            assert!(crate::toast::shown(cx).is_none() && !chat.creating && !chat.sending());
        }
        chat.apply_events(
            0,
            vec![
                event(1, AgentEvent::AssistantDelta { text: "Hel".into() }),
                event(2, AgentEvent::AssistantDelta { text: "lo".into() }),
            ],
            cx,
        );
        assert!(matches!(&chat.rows[..], [Row::Assistant { text, .. }] if text == "Hello"));
        assert_eq!(chat.run.as_ref().unwrap().after, 2);
        chat.apply_events(0, vec![event(3, AgentEvent::RunCompleted)], cx);
        assert!(chat.run.is_none() && crate::toast::shown(cx).is_none());
    });
}

#[gpui::test]
fn fork_failure_has_one_plain_notice(cx: &mut TestAppContext) {
    toasts(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        chat.forking = true;
        chat.on_forked(Err("raw fork failure".into()), cx);
        assert!(!chat.forking);
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't fork the chat.")
        );
    });
}

#[gpui::test]
fn rejected_tool_call_preference_names_the_setting(cx: &mut TestAppContext) {
    toasts(cx);
    cx.update(|cx| {
        super::tool_view_saved(Ok(()), cx);
        assert!(crate::toast::shown(cx).is_none());
        super::tool_view_saved(Err(crate::settings::prefs::SaveError::Storage), cx);
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't save the Tool calls setting.")
        );
    });
}

#[gpui::test]
fn rejected_preferences_keep_exact_selection_and_one_picker_line(cx: &mut TestAppContext) {
    use kanto_contracts::providers::{catalog::ModelProtocol, pools::ModelSelection};
    toasts(cx);
    let chat = cx.new(|cx| ChatView::new(session(), cx));
    chat.update(cx, |chat, cx| {
        let mut selected = choice();
        selected.model_selection = Some(ModelSelection::Direct {
            provider_id: selected.provider_id.clone(),
            account_id: "chosen-account".into(),
            model_id: selected.model_id.clone(),
            protocol: ModelProtocol::OpenAiResponses,
        });
        chat.runtime = Some(selected.clone());
        chat.access = super::AccessScope::ReadOnly;
        for access_picker in [false, true] {
            chat.on_preference_saved(
                Err("raw save failure".into()),
                Some((Some(choice()), None)),
                access_picker,
                cx,
            );
            let kept = chat.runtime.as_ref().unwrap();
            assert!(kept == &selected);
            assert_eq!(chat.access, super::AccessScope::ReadOnly);
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some(if access_picker {
                    "Couldn't change access."
                } else {
                    "Couldn't save the agent or model settings."
                })
            );
            crate::toast::dismiss(cx);
            let mut saved = selected.clone();
            saved.model_label = saved.model_id.clone();
            chat.on_preference_saved(
                Err("lost reply".into()),
                Some((Some(saved), Some(chat.access))),
                access_picker,
                cx,
            );
            assert!(crate::toast::shown(cx).is_none());
        }
    });
}
