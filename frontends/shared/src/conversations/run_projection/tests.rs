use super::*;

fn started(call: &str, name: &str, presentation: Option<&str>) -> AgentEvent {
    AgentEvent::ToolStarted {
        call_id: call.into(),
        name: name.into(),
        target: Some("original".into()),
        presentation_json: presentation.map(str::to_owned),
    }
}
fn result(
    call: &str,
    name: &str,
    output: &str,
    ok: bool,
    outcome: Option<ToolOutcome>,
) -> AgentEvent {
    AgentEvent::ToolResult {
        call_id: call.into(),
        name: name.into(),
        target: None,
        presentation_json: None,
        output: output.into(),
        ok,
        outcome,
        duration_ms: Some(20),
    }
}
fn tool<'a>(run: &'a RunProjection, call: &str) -> &'a ToolCall {
    run.messages[run.calls[call]].tool.as_ref().unwrap()
}

#[test]
fn text_completion_and_promotion_preserve_the_full_received_source() {
    let mut run = RunProjection::new(7);
    let source = format!("{}\n尾", "café 中文🙂\n".repeat(10_000));
    let empty = run.apply(&AgentEvent::ThinkingDelta {
        text: String::new(),
    });
    assert!(empty.messages.is_empty());
    assert!(run.thinking.is_none());
    for text in [source.as_str(), " tail"] {
        let update = run.apply(&AgentEvent::ThinkingDelta { text: text.into() });
        let MessageChange::Appended { index, offset } = update.messages.last().unwrap() else {
            panic!("text update")
        };
        assert_eq!(&run.messages[*index].content[*offset..], text);
    }
    let reasoning = run.thinking.unwrap();
    run.apply(&AgentEvent::AssistantDelta {
        text: "discarded by promotion".into(),
    });
    assert!(!run.messages[reasoning].persisted);
    run.apply(&AgentEvent::ThinkingPromotedToAnswer);
    assert_eq!(run.answer, Some(reasoning));
    assert_eq!(run.messages[reasoning].role, MessageRole::Assistant);
    run.apply(&AgentEvent::AssistantDelta {
        text: " answer".into(),
    });
    run.apply(&AgentEvent::AssistantMessageCompleted);
    assert_eq!(run.latest_answer(), format!("{source} tail answer"));
    assert_eq!(run.messages.len(), 2);
    assert!(run.answer.is_none());
    assert!(run.thinking.is_none());
}

#[test]
fn retained_thinking_pauses_for_answers_but_waits_for_completion() {
    let mut run = RunProjection::new(7);
    run.apply(&AgentEvent::ThinkingDelta {
        text: "reason\n".repeat(10_000),
    });
    let index = run.thinking.unwrap();
    let answer = AgentEvent::AssistantDelta { text: "x".into() };
    let update = run.apply(&answer);
    assert!(update.messages.contains(&MessageChange::Paused(index)));
    assert!(!run.messages[index].persisted);
    assert!(!run.messages[index].streaming);
    for _ in 0..100 {
        assert!(!run
            .apply(&answer)
            .messages
            .contains(&MessageChange::Paused(index)));
    }
    assert_eq!(run.thinking, Some(index));
    run.apply(&AgentEvent::ThinkingDelta { text: "c".into() });
    assert!(run.messages[index].streaming);
    assert!(run
        .apply(&answer)
        .messages
        .contains(&MessageChange::Paused(index)));
    assert!(!run
        .apply(&answer)
        .messages
        .contains(&MessageChange::Paused(index)));
    assert!(!run.messages[index].persisted);
    let completed = run.apply(&AgentEvent::ThinkingCompleted);
    assert!(completed
        .messages
        .contains(&MessageChange::Completed(index)));
    assert!(run.messages[index].persisted);
    assert_eq!(run.messages[index].role, MessageRole::Thinking);
    assert!(run.thinking.is_none());
}

#[test]
fn completed_thinking_is_not_promoted_and_interleaving_keeps_the_graphical_row() {
    let mut run = RunProjection::new(7);
    run.apply(&AgentEvent::ThinkingDelta {
        text: "reason".into(),
    });
    run.apply(&AgentEvent::ThinkingCompleted);
    run.apply(&AgentEvent::ThinkingPromotedToAnswer);
    assert!(run.answer.is_none());
    run.apply(&AgentEvent::AssistantDelta {
        text: "before".into(),
    });
    let answer = run.answer;
    run.apply(&started("read", "file_read", None));
    run.apply(&AgentEvent::AssistantDelta {
        text: " after".into(),
    });
    assert_eq!(run.answer, answer);
    run.apply(&AgentEvent::AssistantMessageCompleted);
    assert_eq!(run.latest_answer(), "before after");
    run.apply(&AgentEvent::AssistantDelta {
        text: "latest".into(),
    });
    run.apply(&AgentEvent::AssistantMessageCompleted);
    assert_eq!(run.latest_answer(), "latest");
}

#[test]
fn retiring_canonical_text_keeps_later_deltas_out_of_the_saved_block() {
    let mut run = RunProjection::new(7);
    run.apply(&AgentEvent::ThinkingDelta {
        text: "saved reasoning".into(),
    });
    let saved = run.thinking.unwrap();
    run.apply(&AgentEvent::AssistantDelta {
        text: "saved answer".into(),
    });
    let answer = run.answer.unwrap();
    run.apply(&AgentEvent::AssistantMessageCompleted);
    run.retire_text(saved);
    run.retire_text(answer);
    run.apply(&AgentEvent::ThinkingDelta {
        text: "new thought".into(),
    });
    assert_ne!(run.thinking, Some(saved));
    assert_eq!(run.messages[saved].content, "saved reasoning");
    assert_eq!(run.messages[answer].content, "saved answer");
    assert_eq!(run.messages[run.thinking.unwrap()].content, "new thought");
}

#[test]
fn tools_merge_metadata_without_replacing_received_unicode_arguments() {
    let mut run = RunProjection::new(7);
    assert!(run
        .apply(&AgentEvent::ToolArgumentsDelta {
            call_id: "missing".into(),
            delta: "ignored".into()
        })
        .messages
        .is_empty());
    let initial = r#"{"version":1,"kind":"read","title":"Read source","arguments":{"path":"old"},"duration_ms":8}"#;
    run.apply(&started("call", "file_read", Some(initial)));
    assert_eq!(tool(&run, "call").status, ToolStatus::Pending);
    let source = serde_json::json!({"code":format!("{}尾", "界🙂".repeat(20_000))}).to_string();
    for delta in source.chars().collect::<Vec<_>>().chunks(333) {
        run.apply(&AgentEvent::ToolArgumentsDelta {
            call_id: "call".into(),
            delta: delta.iter().collect(),
        });
    }
    assert_eq!(tool(&run, "call").arguments_json, source);
    assert_eq!(tool(&run, "call").status, ToolStatus::Running);
    run.apply(&AgentEvent::ToolStarted {
        call_id: "call".into(),
        name: "file_read".into(),
        target: None,
        presentation_json: None,
    });
    assert_eq!(tool(&run, "call").target.as_deref(), Some("original"));
    assert_eq!(
        tool(&run, "call").presentation_json.as_deref(),
        Some(initial)
    );
    assert_eq!(tool(&run, "call").title, "Read source");
    let output = "received 尾🙂".repeat(20_000);
    let event = result(
        "call",
        "file_read",
        &output,
        true,
        Some(ToolOutcome::Success),
    );
    run.apply(&event);
    run.apply(&event);
    assert_eq!(run.messages.len(), 1);
    assert_eq!(tool(&run, "call").details, output);
    assert_eq!(tool(&run, "call").duration_ms, Some(8));
    assert!(run.messages[0].persisted);
    assert_eq!(run.messages[0].content, output);
    assert_eq!(tool(&run, "call").arguments_json, source);
    let mut event = event;
    if let AgentEvent::ToolResult {
        presentation_json, ..
    } = &mut event
    {
        *presentation_json = Some(initial.into());
    }
    run.apply(&event);
    assert_eq!(tool(&run, "call").duration_ms, Some(8));
    assert_eq!(tool(&run, "call").arguments_json, source);
}

#[test]
fn result_without_start_and_unknown_outcomes_do_not_fabricate_success() {
    let mut run = RunProjection::new(7);
    run.apply(&result(
        "unknown",
        "set_chat_project",
        "unobserved",
        true,
        Some(ToolOutcome::Unknown),
    ));
    assert_eq!(tool(&run, "unknown").status, ToolStatus::Unknown);
    assert!(
        !run.apply(&result(
            "unknown",
            "set_chat_project",
            "unobserved",
            true,
            Some(ToolOutcome::Unknown)
        ))
        .project_changed
    );
    assert!(
        run.apply(&result("set", "set_chat_project", "selected", true, None))
            .project_changed
    );
    for (output, expected) in [
        ("File not found: cancel.rs.", ToolStatus::Failed),
        ("File not found: interrupt.rs.", ToolStatus::Failed),
        ("denied", ToolStatus::Failed),
    ] {
        run.apply(&result(
            "failed",
            "file_read",
            output,
            false,
            Some(ToolOutcome::Failure),
        ));
        assert_eq!(tool(&run, "failed").status, expected);
    }
    // The explicit failure also wins over an inconsistent success boolean.
    run.apply(&result(
        "failed",
        "file_read",
        "ok",
        true,
        Some(ToolOutcome::Failure),
    ));
    assert_eq!(tool(&run, "failed").status, ToolStatus::Failed);
}

#[test]
fn command_supervisor_facts_are_used_instead_of_output_prose() {
    let mut run = RunProjection::new(7);
    let mut event = result("command", "command_run", "cancelled elsewhere", false, None);
    run.apply(&event);
    assert_eq!(tool(&run, "command").status, ToolStatus::Failed);
    if let AgentEvent::ToolResult {
        presentation_json, ..
    } = &mut event
    {
        *presentation_json = Some(serde_json::json!({
            "version":1,"kind":"command","title":"command","arguments":{},
            "project_details":{"type":"command","scope":"scope","status":"cancelled", "exit_code":null,"signal":null,"stdout_bytes":0,"stderr_bytes":0,"output_lossy":false,"output_truncated":false,"cleanup_confirmed":true}
        }).to_string());
    }
    run.apply(&event);
    assert_eq!(tool(&run, "command").status, ToolStatus::Cancelled);
    run.apply(&result(
        "command",
        "command_run",
        "no new metadata",
        false,
        None,
    ));
    assert_eq!(tool(&run, "command").status, ToolStatus::Cancelled);
}

#[test]
fn snapshot_replay_preserves_settled_tools_through_starts_and_arguments() {
    let mut previous = RunProjection::new(7);
    previous.apply(&started("call", "file_read", Some("malformed")));
    previous.apply(&result("call", "file_read", "denied", false, None));
    let message = previous.messages.pop().unwrap();
    let mut run = RunProjection::new(7);
    run.restore_tool(message.tool.unwrap(), message.content, message.persisted);
    let mut replay = super::super::replay::Replay::new(10);
    for (sequence, event) in [
        (1, started("call", "file_read", None)),
        (
            2,
            AgentEvent::ToolArgumentsDelta {
                call_id: "call".into(),
                delta: "late".into(),
            },
        ),
    ] {
        assert!(replay
            .push(kanto_contracts::runs::SequencedAgentEvent { sequence, event })
            .unwrap()
            .is_empty());
    }
    let settled = result("call", "file_read", "denied", false, None);
    let catchup = replay
        .push(kanto_contracts::runs::SequencedAgentEvent {
            sequence: 10,
            event: settled.clone(),
        })
        .unwrap();
    assert_eq!(catchup, [settled]);
    for event in catchup {
        run.apply(&event);
    }
    assert_eq!(tool(&run, "call").status, ToolStatus::Failed);
    assert!(tool(&run, "call").arguments_json.is_empty());
    assert_eq!(tool(&run, "call").details, "denied");
    assert!(run.messages[0].persisted);
    run.apply(&result("call", "file_read", "settled", true, None));
    assert_eq!(run.messages.len(), 1);
}

#[test]
fn child_progress_updates_only_the_latest_running_delegation() {
    let mut run = RunProjection::new(7);
    run.apply(&started("old", "subagent_start", None));
    run.apply(&started("new", "subagent_start", None));
    run.apply(&AgentEvent::ChildRunStarted {
        run_id: "child".into(),
        agent_id: "reviewer".into(),
        agent_name: "Vega".into(),
        task: "Check the sources".into(),
        depth: 1,
    });
    assert_eq!(run.activity.as_deref(), Some("Vega · Check the sources"));
    assert_eq!(tool(&run, "new").details, "Vega is working…");
    assert!(tool(&run, "old").details.is_empty());
    run.apply(&AgentEvent::ChildRunProgress {
        run_id: "child".into(),
        agent_id: "reviewer".into(),
        status: "retrying".into(),
        detail: "再次尝试".into(),
    });
    assert_eq!(run.activity.as_deref(), Some("Vega · retrying"));
    assert_eq!(tool(&run, "new").details, "Vega · 再次尝试");
    run.apply(&AgentEvent::ChildRunCompleted {
        run_id: "child".into(),
        agent_id: "reviewer".into(),
        ok: false,
        summary: "needs changes".into(),
    });
    assert_eq!(run.activity.as_deref(), Some("Resuming"));
    assert_eq!(tool(&run, "new").status, ToolStatus::Running);
    assert_eq!(tool(&run, "new").details, "Vega · needs changes");
    assert_eq!(run.children.len(), 1);
    assert_eq!(run.children[0].status, ChildStatus::Completed { ok: false });
}

#[test]
fn durable_endings_flush_partial_text_without_completing_messages_or_unsettled_tools() {
    for (event, ending, status, notice) in [
        (
            AgentEvent::RunCompleted,
            RunEnding::Completed,
            ToolStatus::Pending,
            None,
        ),
        (
            AgentEvent::RunCancelled {
                message: "stopped".into(),
            },
            RunEnding::Cancelled,
            ToolStatus::Cancelled,
            Some("stopped"),
        ),
        (
            AgentEvent::RunFailed {
                message: "failed".into(),
                stop: None,
                user_started: false,
            },
            RunEnding::Failed,
            ToolStatus::Failed,
            None,
        ),
        (
            AgentEvent::RunInterrupted {
                message: "lost".into(),
            },
            RunEnding::Interrupted,
            ToolStatus::Interrupted,
            None,
        ),
    ] {
        let mut run = RunProjection::new(7);
        run.apply(&AgentEvent::ThinkingDelta {
            text: "received".into(),
        });
        run.apply(&started("pending", "file_read", None));
        run.apply(&result("settled", "file_read", "ok", true, None));
        assert!(run.apply(&AgentEvent::Done).ending.is_none());
        run.apply(&AgentEvent::CancellationRequested);
        assert_eq!(tool(&run, "pending").status, ToolStatus::Pending);
        let update = run.apply(&event);
        assert_eq!(update.ending, Some(ending));
        assert_eq!(update.messages[0], MessageChange::Flush);
        assert!(update.clear_pending);
        assert_eq!(run.messages[0].content, "received");
        assert!(!run.messages[0].persisted);
        assert!(!run.messages[0].streaming);
        assert_eq!(tool(&run, "pending").status, status);
        assert_eq!(tool(&run, "settled").status, ToolStatus::Succeeded);
        if let Some(notice) = notice {
            assert_eq!(run.messages.last().unwrap().content, notice);
        }
        assert!(run.apply(&AgentEvent::RunCompleted).ending.is_none());
        assert_eq!(run.ending, Some(ending));
    }
}

#[test]
fn usage_limit_projects_one_row_only_for_person_started_runs() {
    let stop = RunStop::UsageLimit {
        provider: "openai".into(),
        account_id: "a".into(),
        account_label: "Work".into(),
        model: "gpt-6".into(),
        resets_at: Some(120),
    };
    for user_started in [true, false] {
        let mut run = RunProjection::new(7);
        run.apply(&AgentEvent::RunFailed {
            message: String::new(),
            stop: Some(stop.clone()),
            user_started,
        });
        assert_eq!(
            run.terminal_message.as_deref(),
            user_started.then_some("Usage limit reached.")
        );
        assert_eq!(run.stop, Some(stop.clone()));
        assert_eq!(run.messages.len(), usize::from(user_started));
    }
}

#[test]
fn errors_are_visible_but_not_durable_endings_and_keep_delegation_details() {
    let mut run = RunProjection::new(7);
    run.apply(&started("delegate", "subagent_start", None));
    run.apply(&AgentEvent::ChildRunStarted {
        run_id: "child".into(),
        agent_id: "reviewer".into(),
        agent_name: "Vega".into(),
        task: "Check the sources".into(),
        depth: 1,
    });
    run.apply(&result(
        "unconfirmed",
        "subagent_start",
        "Result unknown",
        false,
        Some(ToolOutcome::Unknown),
    ));
    let update = run.apply(&AgentEvent::Error {
        message: "Cancelled upstream".into(),
    });
    assert!(!update.clear_pending);
    assert!(update.messages.is_empty());
    assert!(run.ending.is_none());
    assert_eq!(run.error.as_deref(), Some("Cancelled upstream"));
    assert_eq!(tool(&run, "delegate").status, ToolStatus::Running);
    assert_eq!(tool(&run, "delegate").details, "Vega is working…");
    assert_eq!(tool(&run, "unconfirmed").status, ToolStatus::Unknown);
    run.apply(&AgentEvent::RunFailed {
        message: "Failed upstream".into(),
        stop: None,
        user_started: true,
    });
    assert_eq!(tool(&run, "delegate").status, ToolStatus::Failed);
    assert_eq!(tool(&run, "unconfirmed").status, ToolStatus::Unknown);
}

#[test]
fn activity_compaction_chat_usage_and_inspection_are_plain_state() {
    let mut run = RunProjection::new(7);
    assert!(run
        .apply(&AgentEvent::ChatCreated {
            chat_id: 8,
            title: "wrong".into()
        })
        .chat_created
        .is_none());
    assert_eq!(
        run.apply(&AgentEvent::ChatCreated {
            chat_id: 7,
            title: "current".into()
        })
        .chat_created,
        Some((7, "current".into()))
    );
    assert!(
        run.apply(&AgentEvent::TurnStarted {
            turn: 1,
            attempt: 1
        })
        .inspection_changed
    );
    assert!(
        !run.apply(&AgentEvent::ThinkingDelta { text: "".into() })
            .activity_changed
    );
    run.apply(&AgentEvent::ContextCompaction { completed: false });
    assert_eq!(run.compaction, Some(false));
    assert_eq!(run.activity.as_deref(), Some("Compacting context"));
    run.apply(&AgentEvent::ContextCompaction { completed: true });
    assert_eq!(run.compaction, Some(true));
    assert_eq!(run.activity.as_deref(), Some("Thinking"));
    let update = run.apply(&AgentEvent::ContextUsage {
        provider_id: "provider".into(),
        model_id: "model".into(),
        input_tokens: 20,
        output_tokens: 3,
        cache_read_tokens: Some(2),
        cache_write_tokens: None,
        context_window: Some(100),
        input_cost: Some(0.1),
        output_cost: Some(0.2),
        cache_read_cost: None,
        cache_write_cost: None,
    });
    assert!(update.context_usage_changed);
    let usage = run.context_usage.as_ref().unwrap();
    assert_eq!(usage.chat_id, 7);
    assert_eq!(usage.input_tokens, 20);
    assert_eq!(usage.output_tokens, 3);
    assert_eq!(usage.input_cost, Some(0.1));
}

#[test]
fn only_interactive_rate_limit_retries_show_activity() {
    let mut run = RunProjection::new(7);
    let retry = |reason, user_started| AgentEvent::RetryScheduled {
        turn: 1,
        attempt: 2,
        max: 2,
        delay_ms: 6250,
        reason,
        user_started,
    };
    assert!(run
        .apply(&retry(ProviderFailureReason::RateLimit, false))
        .progress
        .is_none());
    assert!(run.activity.is_none());
    let update = run.apply(&retry(ProviderFailureReason::RateLimit, true));
    let label = "Rate limited · retrying in 7s (2/2)";
    assert_eq!(run.activity.as_deref(), Some(label));
    assert_eq!(update.progress, Some(RunProgress::Retry(label.into())));
    assert!(run
        .apply(&retry(ProviderFailureReason::Overloaded, true))
        .progress
        .is_none());
    assert_eq!(run.activity.as_deref(), Some("Thinking"));
}
