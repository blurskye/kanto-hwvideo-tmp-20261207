mod opencode_flow;
mod presentation;
mod tool_cards;

#[test]
fn saved_todos_are_pinned_without_old_history_and_current_writes_replace_them() {
    let mut t = transcript(false);
    let saved = serde_json::json!({"todos":[{"content":"Still open before the tail page", "status":"pending"}]});
    t.load_todos(kanto_contracts::todos::parse(&saved).unwrap());
    for id in 21..=40 {
        t.upsert_entry(entry(id, "assistant", "Later message"))
            .unwrap();
    }
    assert_eq!(t.todos()[0].content, "Still open before the tail page");
    let old = serde_json::json!({"todos":[{"content":"Obsolete", "status":"pending"}]}).to_string();
    let mut history = entry(1, "tool", "Todo list saved");
    history.message.tool_name = Some("todo_write".into());
    history.message.tool_success = Some(true);
    history.message.tool_presentation_json = Some(serde_json::json!({"version":1,"arguments":serde_json::from_str::<serde_json::Value>(&old).unwrap()}).to_string());
    t.upsert_entry(history).unwrap();
    assert_eq!(t.todos()[0].content, "Still open before the tail page");
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::ToolStarted {
            call_id: "todos".into(),
            name: "todo_write".into(),
            target: None,
            presentation_json: None,
        },
    );
    let expanded = "[secret TOKEN]".repeat(40);
    let list = serde_json::json!([{"content":expanded,"status":"pending"}]);
    apply(
        &mut t,
        2,
        AgentEvent::ToolArgumentsDelta {
            call_id: "todos".into(),
            delta: serde_json::json!({"todos":list}).to_string(),
        },
    );
    let saved = |id: &str, output: &str| {
        let mut event = result(id, output, true);
        if let AgentEvent::ToolResult { name, .. } = &mut event {
            *name = "todo_write".into();
        }
        event
    };
    apply(&mut t, 3, saved("todos", &list.to_string()));
    assert_eq!(t.todos().len(), 1);
    assert_eq!(t.todos()[0].content, expanded);
    apply(&mut t, 4, saved("clear-todos", "[]"));
    assert!(t.todos().is_empty());
}

use super::*;
use crate::connection::Session;
use kanto_client::{
    connection::{ClientError, ResourceContext},
    http::HttpConnection,
};
use kanto_contracts::conversations::{captured_syntax::*, transcript::TranscriptMessage};
use kanto_contracts::projects::language::{ByteRange, SyntaxSpan, SyntaxSupport};

impl Transcript {
    pub(in crate::tui) fn open_all_activity(&mut self) {
        let targets = self.reading_targets(false);
        for target in targets {
            if !self.index.contains_key(&target) && self.tool_calls != ToolCallView::Full {
                self.toggle_activity(target, false);
            }
        }
        self.focus_activity(None);
    }

    /// Show every folded run call by call, like a reader who clicked each header.
    pub(in crate::tui) fn open_runs(&mut self) {
        self.open_all_activity();
        let heads = self
            .blocks
            .iter()
            .filter(|b| matches!(b.fold, Fold::Head { .. }))
            .map(|b| b.id)
            .collect::<Vec<_>>();
        self.opened_runs.extend(heads);
        self.refold();
    }
}

fn ticket(floor: i64) -> RunTicket {
    RunTicket {
        run_id: "run-A".into(),
        chat_id: 8,
        accepted_sequence: floor,
    }
}
fn event(sequence: i64, event: AgentEvent) -> SequencedAgentEvent {
    SequencedAgentEvent { sequence, event }
}
fn apply(t: &mut Transcript, sequence: i64, fact: AgentEvent) {
    assert_eq!(
        t.apply(
            &ticket(t.run.as_ref().unwrap().accepted_sequence),
            &event(sequence, fact)
        ),
        ApplyResult::Applied
    );
}
fn text(line: &SourceLine) -> String {
    let mut text: String = line.line.spans.iter().map(|s| s.content.as_ref()).collect();
    if let SourceLayout::ToolHeader { trailing, .. } = &line.layout {
        text.push_str("  ");
        text.extend(trailing.spans.iter().map(|s| s.content.as_ref()));
    }
    text
}
fn entry(id: i64, role: &str, content: &str) -> TranscriptEntry {
    TranscriptEntry {
        signed_out: None,
        message: TranscriptMessage {
            created_at: None,
            reminder_prompt_names: Vec::new(),
            sender: None,
            steered: false,
            bot_id: None,
            id,
            chat_id: 8,
            role: role.into(),
            content: content.into(),
            attachments: Vec::new(),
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
#[test]
fn saved_failure_hint_follows_retry_eligibility() {
    use kanto_contracts::conversations::transcript::FailedRunNotice;
    let mut transcript = transcript(true);
    let mut failure = entry(9, "error", "Couldn't finish.");
    failure.failed_run = Some(FailedRunNotice {
        run_id: "saved-run".into(),
        retry_allowed: true,
        reason: "Couldn't finish.".into(),
    });
    transcript.upsert_entry(failure.clone()).unwrap();
    assert_eq!(
        transcript.retry_target().unwrap().hint(),
        "  Alt+T Try again"
    );
    failure.failed_run.as_mut().unwrap().retry_allowed = false;
    transcript.upsert_entry(failure).unwrap();
    assert!(transcript.retry_target().is_none());
}

fn latest(t: &Transcript, kind: Kind) -> BlockId {
    t.blocks
        .iter()
        .rev()
        .find(|block| block.kind == kind)
        .unwrap()
        .id
}
fn copy(t: &Transcript, id: BlockId) -> String {
    match t
        .action(TranscriptAction::CopyBlock(t.block_target(id).unwrap()))
        .unwrap()
    {
        ActionResult::Copy(source) => source,
        _ => panic!("expected exact source"),
    }
}
fn result(call_id: &str, output: &str, ok: bool) -> AgentEvent {
    AgentEvent::ToolResult {
        call_id: call_id.into(),
        name: "file_read".into(),
        target: None,
        presentation_json: None,
        output: output.into(),
        ok,
        outcome: Some(if ok {
            kanto_contracts::runs::ToolOutcome::Success
        } else {
            kanto_contracts::runs::ToolOutcome::Failure
        }),
        duration_ms: None,
    }
}
fn session() -> Session {
    // Construction only, no provider/canonical access or host PTY.
    Session::new(
        HttpConnection::new("http://127.0.0.1:8192", "fixture-token")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "runtime-A".into(),
            principal_id: "principal-A".into(),
            project_directory_id: Some("project-A".into()),
        },
    )
}

fn transcript(no_color: bool) -> Transcript {
    let mut t = Transcript::new(no_color);
    t.bind_origin(&session()).unwrap();
    t
}

#[test]
fn retry_targets_only_a_live_failed_turn_not_saved_history_or_replay() {
    let failure = || AgentEvent::RunFailed {
        message: "Provider request failed".into(),
        stop: None,
        user_started: true,
    };
    let mut saved = transcript(false);
    saved.bind_run(ticket(1)).unwrap();
    saved
        .upsert_entry(entry(1, "error", "Provider request failed"))
        .unwrap();
    assert!(saved.retry_target().is_none());
    apply(&mut saved, 1, failure());
    assert!(saved.retry_target().is_none());
    assert!(saved
        .lines()
        .iter()
        .any(|line| text(line).contains(TURN_FAILED)));
    assert!(!saved
        .lines()
        .iter()
        .any(|line| text(line).contains("Try again")));

    let mut live = transcript(false);
    live.bind_run(ticket(0)).unwrap();
    apply(&mut live, 1, failure());
    assert!(live.retry_target().is_some());
    live.upsert_entry(entry(1, "error", "Provider request failed"))
        .unwrap();
    assert_eq!(
        live.lines()
            .iter()
            .filter(|line| text(line).contains("Alt+T Try again"))
            .count(),
        1,
    );
}

#[test]
fn a_collapsed_thinking_block_becomes_a_visible_answer() {
    let mut t = transcript(true);
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::ThinkingDelta {
            text: "Visible final answer".into(),
        },
    );
    let id = latest(&t, Kind::Reasoning);
    let index = t.index[&id];
    t.blocks[index].expanded = Some(false);
    t.refresh(index);
    assert!(!t
        .lines()
        .iter()
        .map(text)
        .collect::<String>()
        .contains("Visible final answer"));
    apply(&mut t, 2, AgentEvent::ThinkingPromotedToAnswer);
    apply(&mut t, 3, AgentEvent::AssistantMessageCompleted);
    apply(
        &mut t,
        4,
        AgentEvent::AssistantDelta {
            text: " and more".into(),
        },
    );
    assert!(t.blocks[index].kind == Kind::Answer);
    assert_eq!(t.blocks[index].expanded, None);
    let painted = t.lines().iter().map(text).collect::<String>();
    assert!(painted.contains("Visible final answer"));
    assert!(painted.contains("and more"));
}

#[test]
fn terminal_blocks_follow_shared_text_tool_delegation_and_ending_changes() {
    use kanto_frontend_shared::conversations::run_projection::RunProjection;
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    let mut expected = RunProjection::new(8);
    let events = [
        AgentEvent::ThinkingDelta {
            text: "中文 café🙂\n".repeat(5_000),
        },
        AgentEvent::ThinkingPromotedToAnswer,
        AgentEvent::AssistantDelta {
            text: "answer 尾".into(),
        },
        AgentEvent::AssistantMessageCompleted,
        AgentEvent::ToolStarted {
            call_id: "delegate".into(),
            name: "subagent_start".into(),
            target: Some("reviewer".into()),
            presentation_json: None,
        },
        AgentEvent::ToolArgumentsDelta {
            call_id: "delegate".into(),
            delta: "{\"agent\":\"reviewer\"}".into(),
        },
        AgentEvent::ChildRunStarted {
            run_id: "child".into(),
            agent_id: "reviewer".into(),
            agent_name: "Vega".into(),
            task: "Check the sources".into(),
            depth: 1,
        },
        AgentEvent::ChildRunProgress {
            run_id: "child".into(),
            agent_id: "reviewer".into(),
            status: "working".into(),
            detail: "checking 尾".into(),
        },
        AgentEvent::ChildRunCompleted {
            run_id: "child".into(),
            agent_id: "reviewer".into(),
            ok: false,
            summary: "needs work".into(),
        },
        AgentEvent::ToolResult {
            call_id: "delegate".into(),
            name: "subagent_start".into(),
            target: None,
            presentation_json: None,
            output: "unobserved".into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Unknown),
            duration_ms: Some(20),
        },
        AgentEvent::ContextCompaction { completed: false },
        AgentEvent::ContextCompaction { completed: true },
        AgentEvent::AssistantDelta {
            text: "partial".into(),
        },
        AgentEvent::RunCancelled {
            message: "Cancelled".into(),
        },
    ];
    for (sequence, event) in events.into_iter().enumerate() {
        expected.apply(&event);
        apply(&mut t, sequence as i64 + 1, event);
        for (index, message) in expected.messages.iter().enumerate() {
            let Some(block) = t.projected.get(&index).and_then(|id| t.block(*id)) else {
                assert_eq!(
                    expected.ending,
                    Some(kanto_frontend_shared::conversations::ending::RunEnding::Cancelled)
                );
                assert_eq!(message.content, "Cancelled");
                assert!(!t
                    .lines()
                    .iter()
                    .any(|line| text(line).contains("Cancelled")));
                continue;
            };
            if let Some(tool) = &message.tool {
                let display = block.tool.as_ref().unwrap();
                assert_eq!(display.state, ToolState::from(tool.status));
                assert_eq!(display.arguments(), tool.arguments_json);
                assert_eq!(display.output, tool.details);
            } else {
                assert_eq!(block.source(), message.content);
                assert_eq!(copy(&t, block.id), message.content);
            }
            assert_eq!(block.completed, message.persisted);
        }
    }
    assert_eq!(t.run_projection().unwrap().ending, expected.ending);
    assert_eq!(t.run_projection().unwrap().compaction, Some(true));
}

#[test]
fn copy_inspection_and_origin_binding_reject_same_labels_in_a_new_epoch() {
    let mut first = transcript(false);
    let target = captured(&mut first);
    let text_id = first
        .upsert_entry(entry(99, "assistant", "private A text"))
        .unwrap();
    let text_target = first.block_target(text_id).unwrap();
    let mut again = transcript(false);
    captured(&mut again);
    again
        .upsert_entry(entry(99, "assistant", "private new A text"))
        .unwrap();
    assert!(again
        .action(TranscriptAction::InspectTool(target.clone()))
        .is_err());
    assert!(again
        .action(TranscriptAction::CopyTool {
            target,
            source: ToolSource::After
        })
        .is_err());
    assert!(again
        .action(TranscriptAction::CopyBlock(text_target))
        .is_err());
    assert!(first.bind_origin(again.origin.as_ref().unwrap()).is_err());
}

#[test]
fn partial_tokens_keep_identity_and_parse_only_changed_tail() {
    let mut t = transcript(false);
    let older = t
        .upsert_entry(entry(10, "assistant", "# Older\n```unknown\n  原文\n```\n"))
        .unwrap();
    let parses = t.block(older).unwrap().markdown.parsed_lines;
    let prefix = t.lines().to_vec();
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::AssistantDelta {
            text: "# Result\n- café `co".into(),
        },
    );
    let id = latest(&t, Kind::Answer);
    let count = t.block(id).unwrap().markdown.parsed_lines;
    let stable_line = t
        .lines()
        .iter()
        .find(|l| l.anchor.block == id.0 && l.anchor.line == 0)
        .unwrap()
        .clone();
    apply(
        &mut t,
        2,
        AgentEvent::AssistantDelta {
            text: "de` [文](https://example.test)\n".into(),
        },
    );
    assert_eq!(id, latest(&t, Kind::Answer));
    assert_eq!(t.block(older).unwrap().markdown.parsed_lines, parses);
    assert_eq!(t.block(id).unwrap().markdown.parsed_lines - count, 2);
    assert!(t
        .lines()
        .iter()
        .any(|l| l.anchor == stable_line.anchor && l.line == stable_line.line));
    assert!(prefix
        .iter()
        .zip(t.lines())
        .all(|(a, b)| a.anchor == b.anchor && a.line == b.line));
    assert_eq!(
        copy(&t, id),
        "# Result\n- café `code` [文](https://example.test)\n"
    );
}

#[test]
fn resumed_reasoning_refreshes_all_rows_and_keeps_the_answer() {
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::ThinkingDelta {
            text: "a\nb".into(),
        },
    );
    let reasoning = latest(&t, Kind::Reasoning);
    apply(&mut t, 2, AgentEvent::AssistantDelta { text: "x".into() });
    let answer = latest(&t, Kind::Answer);
    // The thought stays shown once the answer starts.
    assert_eq!(t.block(reasoning).unwrap().len, 4);
    apply(&mut t, 3, AgentEvent::ThinkingDelta { text: "c".into() });
    assert_eq!(latest(&t, Kind::Reasoning), reasoning);
    assert_eq!(copy(&t, reasoning), "a\nbc");
    assert_eq!(copy(&t, answer), "x");
    let rows = t
        .lines()
        .iter()
        .filter(|line| line.anchor.block == reasoning.0)
        .map(text)
        .collect::<Vec<_>>();
    assert!(rows[0].starts_with("✻ "));
    assert_eq!(&rows[1..], ["a", "bc", ""]);
    assert_eq!(t.block(reasoning).unwrap().len, rows.len());
    assert_eq!(t.block(answer).unwrap().start, rows.len());
    assert!(t
        .lines()
        .iter()
        .any(|line| line.anchor.block == answer.0 && text(line) == "x"));
}

#[test]
fn historical_tool_results_match_live_classification() {
    for (output, ok, expected) in [
        ("Cancelled by user", false, ToolState::Failed),
        ("Interrupted after restart", false, ToolState::Failed),
        ("denied", false, ToolState::Failed),
        ("done", true, ToolState::Succeeded),
    ] {
        let mut live = transcript(false);
        live.bind_run(ticket(0)).unwrap();
        apply(&mut live, 1, result("call", output, ok));
        let mut historical = transcript(false);
        let mut stored = entry(1, "tool", output);
        stored.tool_call_id = Some("call".into());
        stored.message.tool_name = Some("file_read".into());
        stored.message.tool_success = Some(ok);
        let id = historical.upsert_entry(stored).unwrap();
        let restored = historical.block(id).unwrap().tool.as_ref().unwrap();
        let projected = live
            .block(latest(&live, Kind::Tool))
            .unwrap()
            .tool
            .as_ref()
            .unwrap();
        assert_eq!(projected.state, expected);
        assert_eq!(restored.state, projected.state);
        assert_eq!(restored.output, projected.output);
    }
    let mut historical = transcript(false);
    let mut stored = entry(1, "tool", "Cancelled by user");
    stored.message.tool_name = Some("file_read".into());
    let id = historical.upsert_entry(stored).unwrap();
    assert_eq!(
        historical.block(id).unwrap().tool.as_ref().unwrap().state,
        ToolState::Unknown
    );
}

#[test]
fn duplicate_sparse_replay_live_gaps_wrong_run_never_change_reading() {
    let mut t = transcript(false);
    t.bind_run(ticket(20)).unwrap();
    let frame = event(
        19,
        AgentEvent::ThinkingDelta {
            text: "unsettled 思考".into(),
        },
    );
    assert_eq!(t.apply(&ticket(20), &frame), ApplyResult::Applied);
    let id = latest(&t, Kind::Reasoning);
    let position = ReadingPosition::Anchored {
        source: SourceAnchor {
            block: id.0,
            line: 0,
            byte: 10,
        },
        viewport_row: 4,
    };
    t.set_reading(position);
    assert_eq!(t.apply(&ticket(20), &frame), ApplyResult::Duplicate);
    assert_eq!(copy(&t, id), "unsettled 思考");
    assert_eq!(
        t.apply(
            &ticket(20),
            &event(22, AgentEvent::AssistantDelta { text: "gap".into() })
        ),
        ApplyResult::Gap {
            expected: 21,
            received: 22
        }
    );
    let mut wrong = ticket(20);
    wrong.run_id = "run-B".into();
    assert_eq!(
        t.apply(&wrong, &event(21, AgentEvent::RunCompleted)),
        ApplyResult::WrongRun
    );
    apply(
        &mut t,
        21,
        AgentEvent::ThinkingDelta {
            text: "\n尾".into(),
        },
    );
    assert_eq!(t.apply(&ticket(20), &frame), ApplyResult::Duplicate);
    assert_eq!(t.reading(), position);
    assert!(!t.lines().iter().any(|l| text(l).contains("gap")));
}

#[test]
fn many_lines_prepend_expand_and_resize_feedback_keep_source_anchor() {
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    let received = format!(
        "```unknown\n{}尾\n```\n",
        "界 café 👩‍💻 e\u{301}\n".repeat(70_000)
    );
    apply(
        &mut t,
        1,
        AgentEvent::ThinkingDelta {
            text: received.clone(),
        },
    );
    let id = latest(&t, Kind::Reasoning);
    let source = SourceAnchor {
        block: id.0,
        line: 68_500,
        byte: "界 ".len(),
    };
    t.set_reading(ReadingPosition::Anchored {
        source,
        viewport_row: 5,
    });
    assert!(t.lines().len() > 65_535);
    assert!(t
        .lines()
        .iter()
        .any(|l| l.anchor.block == id.0 && l.anchor.line == source.line));
    let parsed = t.block(id).unwrap().markdown.parsed_lines;
    apply(
        &mut t,
        2,
        AgentEvent::ThinkingDelta {
            text: "追加".into(),
        },
    );
    assert_eq!(t.block(id).unwrap().markdown.parsed_lines - parsed, 1);
    // Real shell returns a different viewport row on resize, never different
    // source. Actual TestBackend wrapping/virtualization tests belong to root.
    for viewport_row in [5, 2, 0] {
        t.set_reading(ReadingPosition::Anchored {
            source,
            viewport_row,
        });
        assert_eq!(
            t.reading(),
            ReadingPosition::Anchored {
                source,
                viewport_row
            }
        );
    }
    apply(&mut t, 3, AgentEvent::ThinkingCompleted);
    assert!(t.set_block_expanded(id, Some(false)));
    assert!(!t
        .lines()
        .iter()
        .any(|l| l.anchor.block == id.0 && l.anchor.line == source.line));
    assert!(t.set_block_expanded(id, Some(true)));
    assert!(t
        .lines()
        .iter()
        .any(|l| l.anchor.block == id.0 && l.anchor.line == source.line));
    t.upsert_entry(entry(1, "user", "earlier canonical source"))
        .unwrap();
    assert_eq!(copy(&t, id), format!("{received}追加"));
    assert_eq!(
        t.reading(),
        ReadingPosition::Anchored {
            source,
            viewport_row: 0
        }
    );
}

#[test]
fn paged_history_appends_continuously_and_incomplete_copy_fails() {
    let mut t = transcript(false);
    let mut input = entry(40, "assistant", "  café\r\n");
    input.content_chars += 4;
    let id = t.upsert_entry(input.clone()).unwrap();
    assert!(t
        .action(TranscriptAction::CopyBlock(t.block_target(id).unwrap()))
        .is_err());
    let request = t.next_content_request(id).unwrap();
    let bad = ContentPage {
        text: "文".into(),
        total_chars: input.content_chars,
    };
    assert!(t.append_content(&request, bad).is_err());
    t.append_content(
        &request,
        ContentPage {
            text: "文🙂\t\n".into(),
            total_chars: input.content_chars,
        },
    )
    .unwrap();
    assert_eq!(copy(&t, id), "  café\r\n文🙂\t\n");
    assert!(t.next_content_request(id).is_none());
    let revision = t.revision(id).unwrap();
    t.upsert_entry(input).unwrap(); // duplicate original prefix page cannot clip loaded tail
    assert_eq!(t.revision(id), Some(revision));
    assert_eq!(copy(&t, id), "  café\r\n文🙂\t\n");
    assert!(t
        .append_content(
            &request,
            ContentPage {
                text: "文🙂\t\n".into(),
                total_chars: 12
            }
        )
        .is_err());
}

#[test]
fn late_arguments_keep_the_received_failure_output_and_never_imply_success() {
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::ToolStarted {
            call_id: "original".into(),
            name: "file_read".into(),
            target: Some("captured.rs".into()),
            presentation_json: None,
        },
    );
    apply(
        &mut t,
        2,
        AgentEvent::ToolArgumentsDelta {
            call_id: "original".into(),
            delta: "{\"path\": \"not-executed\"}".into(),
        },
    );
    let output = format!(
        "permission denied; cancellation is prose\n{}\tTAIL\r\n",
        "中文🙂".repeat(30_000)
    );
    apply(&mut t, 3, result("original", &output, false));
    let id = t.calls[&("run-A".into(), "original".into())];
    let target = t.tool_target(id).unwrap();
    assert!(t.set_tool_expanded(&target, Some(true)));
    assert!(t.lines().iter().any(|l| text(l).contains("TAIL")));
    assert_eq!(
        t.block(id).unwrap().tool.as_ref().unwrap().state,
        ToolState::Failed
    );
    let source = t
        .action(TranscriptAction::CopyTool {
            target: target.clone(),
            source: ToolSource::Output,
        })
        .unwrap();
    assert!(matches!(source, ActionResult::Copy(ref text) if text == &output));
    apply(
        &mut t,
        4,
        AgentEvent::ToolArgumentsDelta {
            call_id: "original".into(),
            delta: "late-success".into(),
        },
    );
    assert_eq!(
        t.block(id).unwrap().tool.as_ref().unwrap().state,
        ToolState::Running
    );
    assert_ne!(t.tool_target(id), Some(target.clone()));
    assert!(t
        .action(TranscriptAction::CopyTool {
            target,
            source: ToolSource::Output
        })
        .is_err());
    let current = t.tool_target(id).unwrap();
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target: current, source: ToolSource::Output }).unwrap(), ActionResult::Copy(ref text) if text == &output)
    );
    assert!(
        t.lines().iter().any(|l| text(l).contains("TAIL")),
        "per-call expansion beats the folded default"
    );
    assert!(t.set_tool_expanded(&t.tool_target(id).unwrap(), None));
    assert!(!t.lines().iter().any(|l| text(l).contains("TAIL")));
}

#[test]
fn unknown_history_missing_before_and_terminal_without_tool_result_are_honest() {
    let mut t = transcript(false);
    let mut input = entry(22, "tool", "legacy output");
    input.tool_call_id = Some("stored-call".into());
    input.message.tool_name = Some("write_file".into());
    input.message.tool_presentation_json = Some(serde_json::json!({"version":1,"kind":"write","title":"Write","arguments":{"content":"not evidence"},"after":"captured\n"}).to_string());
    let id = t.upsert_entry(input).unwrap();
    let target = t.tool_target(id).unwrap();
    assert_eq!(
        t.block(id).unwrap().tool.as_ref().unwrap().state,
        ToolState::Unknown
    );
    assert!(t
        .action(TranscriptAction::CopyTool {
            target: target.clone(),
            source: ToolSource::Before
        })
        .is_err());
    t.set_tool_expanded(&target, Some(true));
    let display = t.lines().iter().map(text).collect::<Vec<_>>().join("\n");
    assert!(!display.contains("Earlier version unknown"));
    assert!(!display.contains("@@ +"));
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::ToolStarted {
            call_id: "pending".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
        },
    );
    apply(&mut t, 2, AgentEvent::CancellationRequested);
    let pending = t.calls[&("run-A".into(), "pending".into())];
    assert_eq!(
        t.block(pending).unwrap().tool.as_ref().unwrap().state,
        ToolState::Running
    );
    apply(
        &mut t,
        3,
        AgentEvent::RunCancelled {
            message: "Cancelled".into(),
        },
    );
    assert_eq!(
        t.block(pending).unwrap().tool.as_ref().unwrap().state,
        ToolState::Cancelled
    );
    assert_eq!(
        t.block(id).unwrap().tool.as_ref().unwrap().state,
        ToolState::Unknown
    );
}

#[test]
fn replay_correlates_only_exact_unambiguous_call_and_preserves_canonical_id() {
    let mut t = transcript(false);
    let mut input = entry(5, "tool", "result");
    input.tool_call_id = Some("call".into());
    let id = t.upsert_entry(input).unwrap();
    t.bind_run(ticket(10)).unwrap();
    apply(&mut t, 9, result("call", "result", true));
    assert_eq!(t.calls[&("run-A".into(), "call".into())], id);
    assert_eq!(t.tool_target(id).unwrap().message_id, Some(5));
    let mut next = ticket(0);
    next.run_id = "run-B".into();
    t.bind_run(next.clone()).unwrap();
    assert_eq!(
        t.apply(&next, &event(1, result("call", "different run", false))),
        ApplyResult::Applied
    );
    assert_ne!(t.calls[&("run-B".into(), "call".into())], id);
    assert_eq!(copy(&t, id), "result");
}

#[test]
fn no_color_diff_and_per_call_focus_keep_semantic_markers() {
    let mut t = transcript(true);
    t.bind_run(ticket(0)).unwrap();
    let p = serde_json::json!({"version":1,"kind":"edit","title":"Edit","arguments":{},"before":"old\n","after":"new\n"});
    apply(
        &mut t,
        1,
        AgentEvent::ToolResult {
            call_id: "edit".into(),
            name: "edit_file".into(),
            target: None,
            presentation_json: Some(p.to_string()),
            output: "applied".into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: None,
        },
    );
    let id = t.calls[&("run-A".into(), "edit".into())];
    let target = t.tool_target(id).unwrap();
    t.set_tool_expanded(&target, Some(true));
    t.focus_tool(Some(&target));
    assert!(t.lines().iter().any(|l| text(l).starts_with("✓ Edit")
        && l.searchable_text().contains("Enter collapse · i inspect")));
    assert!(
        t.lines()[0].line.spans.iter().any(|span| span
            .style
            .add_modifier
            .contains(ratatui::style::Modifier::UNDERLINED)),
        "monochrome focus remains visible without a selection bar"
    );
    assert!(t
        .lines()
        .iter()
        .any(|l| text(l).starts_with("- ") && text(l).contains("old")));
    assert!(
        t.lines().iter().any(|l| text(l).contains("\n+ new")),
        "paired typed cells retain both unified search sides"
    );
    assert!(t
        .lines()
        .iter()
        .all(|l| l.line.style.fg.is_none() && l.line.style.bg.is_none()));
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::After }).unwrap(), ActionResult::Copy(ref text) if text == "new\n")
    );
}

fn captured(t: &mut Transcript) -> ToolTarget {
    captured_source(t, "let 文 = \"é\";\n")
}
fn captured_source(t: &mut Transcript, source: &str) -> ToolTarget {
    let mut input = entry(50, "tool", "captured output");
    input.tool_call_id = Some("syntax-call".into());
    input.message.tool_success = Some(true);
    let evidence = CapturedEvidence {
        chat_id: 8,
        message_id: 50,
        file: EvidenceFile::Presentation,
        side: EvidenceSide::After,
        presentation_revision: "a".repeat(64),
        source_digest: kanto_client::captured_syntax::source_digest(source),
        source_bytes: source.len() as u32,
    };
    input.message.tool_presentation_json = Some(serde_json::json!({"version":1,"kind":"write","title":"Write","arguments":{},"after":source,"captured_evidence":[evidence]}).to_string());
    let id = t.upsert_entry(input).unwrap();
    t.tool_target(id).unwrap()
}
fn syntax_view(ticket: &SyntaxTicket) -> CapturedSyntaxView {
    CapturedSyntaxView {
        request: ticket.request.clone(),
        language: "rust".into(),
        support: SyntaxSupport::TreeSitter,
        queried_text: "let 文 = \"é\";\n".into(),
        highlights: vec![SyntaxSpan {
            range: ByteRange { start: 0, end: 3 },
            capture: "keyword".into(),
        }],
    }
}

#[test]
fn captured_syntax_accepts_coincident_and_nested_captures_without_losing_source() {
    for (source, language, highlights) in [
        (
            "function foo() { return 1; }",
            "javascript",
            vec![
                SyntaxSpan {
                    range: ByteRange { start: 9, end: 12 },
                    capture: "variable".into(),
                },
                SyntaxSpan {
                    range: ByteRange { start: 9, end: 12 },
                    capture: "function".into(),
                },
            ],
        ),
        (
            "let x = \"a\\n\";",
            "rust",
            vec![
                SyntaxSpan {
                    range: ByteRange { start: 8, end: 13 },
                    capture: "string".into(),
                },
                SyntaxSpan {
                    range: ByteRange { start: 10, end: 12 },
                    capture: "string.escape".into(),
                },
            ],
        ),
    ] {
        let mut t = transcript(false);
        let target = captured_source(&mut t, source);
        let origin = t.origin.as_ref().unwrap().clone();
        let ticket = t
            .syntax_ticket(
                &origin,
                &target,
                ToolSource::After,
                ByteRange {
                    start: 0,
                    end: source.len() as u32,
                },
                "overlap".into(),
            )
            .unwrap();
        let view = CapturedSyntaxView {
            request: ticket.request.clone(),
            language: language.into(),
            support: SyntaxSupport::TreeSitter,
            queried_text: source.into(),
            highlights,
        };
        assert!(t.accept_captured_syntax(&origin, &ticket, origin.reply(Ok(view))));
        let lines = t.tool_source_lines(&target, ToolSource::After).unwrap();
        let text: String = lines[0]
            .line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(text, source);
        assert!(lines[0].line.spans.iter().any(|s| s.style.fg
            == Some(if language == "javascript" {
                theme::SYNTAX_FUNCTION
            } else {
                theme::SYNTAX_STRING
            })));
    }
}

#[test]
fn captured_syntax_rejects_a_b_a_origin_changed_source_and_unknown_support() {
    let mut t = transcript(false);
    let target = captured(&mut t);
    let first = t.origin.as_ref().unwrap().clone();
    let ticket = t
        .syntax_ticket(
            &first,
            &target,
            ToolSource::After,
            ByteRange { start: 0, end: 16 },
            "epoch-A".into(),
        )
        .unwrap();
    let view = syntax_view(&ticket);
    assert!(view.valid_for(&ticket.request));
    let returned_a = session(); // same labels, different actual session identity
    let reading = ReadingPosition::Anchored {
        source: SourceAnchor {
            block: target.block.0,
            line: 0,
            byte: 4,
        },
        viewport_row: 2,
    };
    t.set_reading(reading);
    assert!(!t.accept_captured_syntax(&returned_a, &ticket, first.reply(Ok(view.clone()))));
    assert!(!t.accept_captured_syntax(
        &returned_a,
        &ticket,
        first.reply(Err(ClientError::Offline))
    ));
    let mut wrong_text = view.clone();
    wrong_text.queried_text = "let X = \"é\";\n".into();
    assert!(!t.accept_captured_syntax(&first, &ticket, first.reply(Ok(wrong_text))));
    assert!(t.accept_captured_syntax(&first.clone(), &ticket, first.reply(Ok(view.clone()))));
    let lines = t.tool_source_lines(&target, ToolSource::After).unwrap();
    assert_eq!(lines[0].line.spans[0].style.fg, Some(theme::SYNTAX_KEYWORD));
    assert_eq!(t.reading(), reading);
    let mut plain = view;
    plain.support = SyntaxSupport::PlainText;
    plain.highlights.clear();
    assert!(t.accept_captured_syntax(&first, &ticket, first.reply(Ok(plain))));
    let lines = t.tool_source_lines(&target, ToolSource::After).unwrap();
    assert!(lines[0].line.spans.iter().all(|s| s.style.fg == Some(TEXT)));
    assert!(t
        .syntax_ticket(
            &first,
            &target,
            ToolSource::Output,
            ByteRange { start: 0, end: 5 },
            "epoch-A".into()
        )
        .is_err());
}

#[test]
fn captured_syntax_walks_many_highlights_and_trailing_blank_lines() {
    let mut t = transcript(false);
    let target = captured(&mut t);
    let origin = t.origin.as_ref().unwrap().clone();
    let mut input = t.block(target.block).unwrap().snapshot.clone().unwrap();
    let source = format!("{}{}", "let\n".repeat(4096), "\n".repeat(50_000));
    let mut presentation: serde_json::Value =
        serde_json::from_str(input.message.tool_presentation_json.as_ref().unwrap()).unwrap();
    presentation["after"] = source.clone().into();
    presentation["captured_evidence"][0]["source_digest"] =
        kanto_client::captured_syntax::source_digest(&source).into();
    presentation["captured_evidence"][0]["source_bytes"] = source.len().into();
    input.message.tool_presentation_json = None;
    input.presentation_deferred = true;
    t.upsert_entry(input).unwrap();
    let target = t.tool_target(target.block).unwrap();
    t.apply_presentation(&target, presentation.to_string())
        .unwrap();
    let target = t.tool_target(target.block).unwrap();
    let ticket = t
        .syntax_ticket(
            &origin,
            &target,
            ToolSource::After,
            ByteRange {
                start: 0,
                end: 16384,
            },
            "large".into(),
        )
        .unwrap();
    let view = CapturedSyntaxView {
        request: ticket.request.clone(),
        language: "rust".into(),
        support: SyntaxSupport::TreeSitter,
        queried_text: source[..16384].into(),
        highlights: (0..4096)
            .map(|i| SyntaxSpan {
                range: ByteRange {
                    start: i * 4,
                    end: i * 4 + 3,
                },
                capture: "keyword".into(),
            })
            .collect(),
    };
    assert!(t.accept_captured_syntax(&origin, &ticket, origin.reply(Ok(view))));
    let lines = t.tool_source_lines(&target, ToolSource::After).unwrap();
    assert_eq!(lines.len(), 54097);
    for line in &lines[..4096] {
        assert_eq!(line.line.to_string(), "let");
        assert_eq!(line.line.spans[0].style.fg, Some(theme::SYNTAX_KEYWORD));
    }
    assert!(lines[4096..]
        .iter()
        .all(|line| line.line.to_string().is_empty()));
    assert_eq!(
        lines
            .iter()
            .map(|line| line.line.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
        source
    );
}

#[test]
fn failed_write_arguments_are_not_highlighted_as_captured_applied_source() {
    let mut t = transcript(false);
    let target = captured(&mut t);
    let mut input = t.block(target.block).unwrap().snapshot.clone().unwrap();
    input.message.tool_success = Some(false);
    t.upsert_entry(input).unwrap();
    let target = t.tool_target(target.block).unwrap();
    let origin = t.origin.as_ref().unwrap().clone();
    assert!(t
        .syntax_ticket(
            &origin,
            &target,
            ToolSource::After,
            ByteRange { start: 0, end: 16 },
            "epoch".into()
        )
        .is_err());
    assert_eq!(
        t.block(target.block).unwrap().tool.as_ref().unwrap().state,
        ToolState::Failed
    );
    let lines = t.tool_source_lines(&target, ToolSource::After).unwrap();
    assert!(lines[0].line.spans.iter().all(|s| s.style.fg == Some(TEXT)));
}

#[test]
fn untrusted_terminal_controls_never_escape_display_and_exact_copy_is_preserved() {
    let source = "\u{1b}]52;c;malicious\u{7}\r\t café \u{85}\u{202e}text\n";
    let mut t = transcript(false);
    let id = t.upsert_entry(entry(88, "assistant", source)).unwrap();
    for line in t.lines() {
        assert!(!text(line)
            .chars()
            .any(|c| c.is_control() || c == '\u{202e}'));
    }
    assert_eq!(copy(&t, id), source);
    let sanitized = crate::render::display_text(source);
    assert_eq!(
        sanitized.len(),
        source.len(),
        "sanitization must preserve UTF-8 source byte anchors"
    );
}

#[test]
fn deferred_presentation_inspection_is_not_fake_empty_and_stale_ticket_cannot_apply() {
    let mut t = transcript(false);
    let prefix = "界".repeat(4096);
    let tail = "尾".repeat(4096);
    let mut input = entry(9, "tool", &prefix);
    input.content_chars = 8192;
    input.tool_call_id = Some("call".into());
    input.presentation_deferred = true;
    let id = t.upsert_entry(input.clone()).unwrap();
    let request = t.next_content_request(id).unwrap();
    t.append_content(
        &request,
        ContentPage {
            text: tail.clone(),
            total_chars: 8192,
        },
    )
    .unwrap();
    let old = t.tool_target(id).unwrap();
    assert!(t
        .action(TranscriptAction::CopyTool {
            target: old.clone(),
            source: ToolSource::Arguments
        })
        .is_err());
    let raw = serde_json::json!({"version":1,"kind":"read","title":"Read","arguments":{"path":"captured.rs"}}).to_string();
    t.apply_presentation(&old, raw.clone()).unwrap();
    input.message.bot_id = Some("worker".into());
    t.upsert_entry(input).unwrap();
    assert_eq!(
        t.block(id)
            .unwrap()
            .snapshot
            .as_ref()
            .unwrap()
            .message
            .bot_id
            .as_deref(),
        Some("worker")
    );
    assert!(t.block(id).unwrap().presentation_loaded);
    assert_eq!(
        t.block(id).unwrap().tool.as_ref().unwrap().output,
        format!("{prefix}{tail}")
    );
    assert!(t.apply_presentation(&old, raw).is_err());
    assert!(t.action(TranscriptAction::InspectTool(old)).is_err());
    let target = t.tool_target(id).unwrap();
    assert!(
        matches!(t.action(TranscriptAction::InspectTool(target)).unwrap(), ActionResult::Inspect(ref view)
        if !view.presentation_deferred && view.state == ToolState::Unknown && view.arguments.contains("captured.rs"))
    );
}
