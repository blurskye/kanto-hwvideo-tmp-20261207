use super::*;
use kanto_contracts::device_preferences::ToolCallView;
use kanto_contracts::tools::project::{
    CommandOutcome, CommandStatus, FileChange, ProjectToolDetails,
};
use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind as K};

pub(super) fn tool(
    t: &mut Transcript,
    id: i64,
    presentation: ToolPresentation,
    output: &str,
    ok: bool,
) -> ToolTarget {
    let mut input = entry(id, "tool", output);
    input.message.tool_name = Some(format!("fixture-{id}"));
    input.message.tool_success = Some(ok);
    input.message.tool_presentation_json = Some(serde_json::to_string(&presentation).unwrap());
    input.tool_call_id = Some(format!("call-{id}"));
    let block = t.upsert_entry(input).unwrap();
    t.tool_target(block).unwrap()
}
fn visible(t: &Transcript) -> String {
    t.lines().iter().map(text).collect::<Vec<_>>().join("\n")
}
#[test]
fn completed_rows_show_done_outside_minimal_and_keep_failures_visible() {
    let mut t = transcript(true);
    let good = tool(&mut t, 1, ToolPresentation::default(), "saved", true);
    let bad = tool(&mut t, 2, ToolPresentation::default(), "denied", false);
    for view in [
        ToolCallView::Full,
        ToolCallView::Minimal,
        ToolCallView::Compressed,
    ] {
        t.set_tool_calls(view);
        t.open_runs();
        let header = |target: &ToolTarget| {
            text(
                t.lines()
                    .iter()
                    .filter(|line| {
                        line.anchor.block == target.block.0
                            && matches!(line.layout, SourceLayout::ToolHeader { .. })
                    })
                    .last()
                    .unwrap(),
            )
        };
        assert_eq!(header(&good).starts_with("✓ "), true,);
        assert!(header(&bad).starts_with("✗ "));
    }
}

#[test]
fn deleting_an_empty_file_is_not_rendered_as_no_changes() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Full);
    tool(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Edit,
            project_details: Some(ProjectToolDetails::FileEdits {
                files: vec![FileChange {
                    path: ".nojekyll".into(),
                    kind: kanto_contracts::tools::project::FileChangeKind::Deleted,
                    before: String::new(),
                    after: String::new(),
                }],
                omitted_files: 0,
            }),
            ..Default::default()
        },
        "Deleted .nojekyll",
        true,
    );
    let rendered = visible(&t);
    assert!(rendered.contains("Deleted .nojekyll"));
    assert!(!rendered.contains("No changes"));
}
#[test]
fn argument_copy_keeps_long_received_source_after_summary_metadata() {
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::ToolStarted {
            call_id: "long".into(),
            name: "write_file".into(),
            target: None,
            presentation_json: None,
        },
    );
    let source =
        serde_json::json!({"path":"file", "content":format!("{}尾", "日本🙂".repeat(10_000))})
            .to_string();
    apply(
        &mut t,
        2,
        AgentEvent::ToolArgumentsDelta {
            call_id: "long".into(),
            delta: source.clone(),
        },
    );
    let summary = serde_json::json!({"version":1,"kind":"write","title":"Write file","arguments":{"path":"file","content_bytes":source.len()}}).to_string();
    apply(
        &mut t,
        3,
        AgentEvent::ToolStarted {
            call_id: "long".into(),
            name: "write_file".into(),
            target: None,
            presentation_json: Some(summary.clone()),
        },
    );
    apply(
        &mut t,
        4,
        AgentEvent::ToolResult {
            call_id: "long".into(),
            name: "write_file".into(),
            target: None,
            presentation_json: Some(summary),
            output: "written".into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: None,
        },
    );
    let target = t.tool_target(latest(&t, Kind::Tool)).unwrap();
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source:ToolSource::Arguments }).unwrap(), ActionResult::Copy(copied) if copied == source)
    );
}

#[test]
fn summary_only_arguments_cannot_be_copied_as_full_source() {
    let mut t = transcript(false);
    let target = tool(
        &mut t,
        1,
        ToolPresentation {
            arguments: serde_json::json!({"content_bytes":20000}),
            ..ToolPresentation::default()
        },
        "written",
        true,
    );
    assert!(t
        .action(TranscriptAction::CopyTool {
            target,
            source: ToolSource::Arguments
        })
        .is_err());
}

#[test]
fn writes_and_multifile_edits_have_scoped_panels_and_no_argument_or_result_json() {
    let mut t = transcript(false);
    let write = tool(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Write,
            target: Some("one/config.json".into()),
            arguments: serde_json::json!({"path":"one/config.json","content":"REQUEST ARGUMENT MUST NOT LEAK"}),
            before: Some("".into()),
            after: Some("{\"enabled\":true}\n".into()),
            ..Default::default()
        },
        "{\"written\":true}",
        true,
    );
    let edit = tool(
        &mut t,
        2,
        ToolPresentation {
            kind: K::Edit,
            target: Some("2 files".into()),
            project_details: Some(ProjectToolDetails::FileEdits {
                files: vec![
                    FileChange {
                        kind: kanto_contracts::tools::project::FileChangeKind::Modified,
                        path: "one/name.rs".into(),
                        before: "old\n".into(),
                        after: "new\n".into(),
                    },
                    FileChange {
                        kind: kanto_contracts::tools::project::FileChangeKind::Modified,
                        path: "two/name.rs".into(),
                        before: "before\n".into(),
                        after: "after\n".into(),
                    },
                ],
                omitted_files: 1,
            }),
            ..Default::default()
        },
        "{\"files_changed\":3}",
        true,
    );
    assert!(!visible(&t).contains("written") && !visible(&t).contains("files_changed"));
    t.set_tool_calls(ToolCallView::Full);
    t.focus_tool(Some(&edit));
    let rendered = visible(&t);
    assert!(rendered.contains("one/config.json") && rendered.contains("two/name.rs"));
    assert!(
        rendered.contains("{\"enabled\":true}"),
        "JSON file CONTENT remains code, not a reinterpreted tool envelope"
    );
    assert!(
        t.lines().iter().any(
            |line| matches!(line.layout, SourceLayout::CodeRow { number: 1, .. })
                && text(line) == "{\"enabled\":true}"
        ),
        "writes show numbered captured source, not an edit diff"
    );
    assert!(
        rendered.contains("- old") && rendered.contains("+ new") && rendered.contains("+ after")
    );
    assert!(rendered.contains("File previews not captured: 1"));
    assert!(
        !rendered.contains("REQUEST ARGUMENT")
            && !rendered.contains("files_changed")
            && !rendered.contains("written")
    );
    assert_eq!(rendered.matches("c copy…").count(), 1);
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target: write, source: ToolSource::After }).unwrap(), ActionResult::Copy(raw) if raw == "{\"enabled\":true}\n")
    );
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target: edit, source: ToolSource::FileAfter(1) }).unwrap(), ActionResult::Copy(raw) if raw == "after\n")
    );
    for width in [1, 7, 16, 40, 80, 178] {
        assert!(
            crate::tui::views::shell::wrap_source_lines(t.lines(), width)
                .iter()
                .all(|row| row.line.width() <= usize::from(width))
        );
    }
}
#[test]
fn failed_writes_never_render_requested_content_as_applied_changes() {
    let mut t = transcript(true);
    t.set_tool_calls(ToolCallView::Compressed);
    tool(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Write,
            after: Some("NOT APPLIED".into()),
            ..Default::default()
        },
        "{\"error\":\"Permission denied\"}",
        false,
    );
    let rendered = visible(&t);
    assert!(rendered.contains("✗"));
    assert!(!rendered.contains("Outcome unknown") && !rendered.contains("Permission denied"));
    assert!(!rendered.contains("NOT APPLIED") && !rendered.contains("{\"error\""));
    t.set_tool_calls(ToolCallView::Full);
    assert!(visible(&t).contains("Output"));
}
#[test]
fn command_supervisor_facts_and_structured_outputs_are_human_readable_without_fake_success() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Full);
    let outcome = CommandOutcome {
        scope: "fixture-scope".into(),
        status: CommandStatus::TimedOut,
        exit_code: None,
        signal: Some(15),
        stdout_bytes: 12,
        stderr_bytes: 0,
        output_lossy: true,
        output_truncated: true,
        cleanup_confirmed: false,
    };
    let raw = format!(
        "{}\nPartial output retained.\nstdout:\nstarted test\nstderr:\n",
        serde_json::to_string(&outcome).unwrap()
    );
    let target = tool(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Command,
            arguments: serde_json::json!({"command":"cargo test","cwd":"src"}),
            project_details: Some(ProjectToolDetails::Command(outcome)),
            ..Default::default()
        },
        &raw,
        false,
    );
    let shown = visible(&t);
    for required in [
        "Ran cargo test",
        "Directory  src",
        "Timed out",
        "signal 15",
        "started test",
    ] {
        assert!(shown.contains(required), "{required}");
    }
    assert!(!shown.contains("stdout_bytes") && !shown.contains("{\"scope\""));
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::Output }).unwrap(), ActionResult::Copy(copy) if copy == raw)
    );
    tool(
        &mut t,
        2,
        ToolPresentation {
            kind: K::Search,
            ..Default::default()
        },
        r#"{"matches":[{"path":"src/main.rs","line":7,"text":"fn greeting()"}],"truncated":false}"#,
        true,
    );
    tool(
        &mut t,
        3,
        ToolPresentation {
            kind: K::Delegate,
            ..Default::default()
        },
        r#"{"run_id":"worker-1","status":"running","summary":"Checking tests"}"#,
        true,
    );
    tool(
        &mut t,
        4,
        ToolPresentation {
            kind: K::List,
            ..Default::default()
        },
        r#"{"entries":["src","Cargo.toml"]}"#,
        true,
    );
    let shown = visible(&t);
    assert!(
        shown.contains("src/main.rs:7  fn greeting()")
            && shown.contains("Checking tests")
            && !shown.contains("worker-1")
            && shown.contains("Cargo.toml")
    );
    assert!(
        !shown.contains("\"matches\":")
            && !shown.contains("\"run_id\":")
            && !shown.contains("\"entries\":")
    );
}
#[test]
fn unknown_structured_output_stays_out_of_inline_rows_but_copies_exactly() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Full);
    let raw = r#"{"metadata":"private","revision":"17","error":"HTTP 503 secret"}
{"matches": [ {"path": "src/main.rs""#;
    let target = tool(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Search,
            ..Default::default()
        },
        raw,
        true,
    );
    let shown = visible(&t);
    assert!(shown.contains("i show full output"));
    assert!(
        !shown.contains("could not be parsed")
            && !shown.contains("Metadata")
            && !shown.contains("Revision")
            && !shown.contains("secret")
    );
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::Output }).unwrap(), ActionResult::Copy(copy) if copy == raw)
    );
}
#[test]
fn bounded_structured_projection_preserves_original_copy_and_sanitizes_controls() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Full);
    let raw = serde_json::to_string(&serde_json::json!({"entries":(0..700).map(|n| format!("item-{n}\u{1b}]52;c;bad\u{7}")).collect::<Vec<_>>()})).unwrap();
    let target = tool(
        &mut t,
        1,
        ToolPresentation {
            kind: K::List,
            ..Default::default()
        },
        &raw,
        true,
    );
    let shown = visible(&t);
    assert!(shown.contains("i show full output") && !shown.contains('\u{1b}'));
    assert!(t.lines().len() < 530);
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::Output }).unwrap(), ActionResult::Copy(copy) if copy == raw)
    );
}
#[test]
fn memory_results_show_rendered_text_without_ids() {
    let mut t = transcript(false);
    let memory = tool(
        &mut t,
        9,
        ToolPresentation {
            kind: K::Memory,
            title: "Memory".into(),
            ..Default::default()
        },
        "mem_ab12 v1 · Preference · All my chats · top level · not pinned\n  Favourite colour\n  The user's favourite colour is **teal**.",
        true,
    );
    t.toggle_tool_expanded(&memory);
    t.focus_tool(Some(&memory));
    let rendered = visible(&t);
    assert!(rendered.contains("teal") && rendered.contains("Favourite colour"));
    assert!(!rendered.contains("**") && !rendered.contains("mem_ab12"));
}

#[test]
fn a_call_with_no_target_shows_its_title_and_its_arguments_when_expanded() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    let code = "const files = ['a', 'b'];\nreturn files.length;";
    let mut input = entry(1, "tool", "2");
    input.message.tool_name = Some("fixture-run".into());
    input.message.tool_success = Some(true);
    input.message.tool_presentation_json = Some(
        serde_json::to_string(&ToolPresentation {
            kind: K::Command,
            title: "Run code".into(),
            arguments: serde_json::json!({ "code": code }),
            ..Default::default()
        })
        .unwrap(),
    );
    input.tool_call_id = Some("call-1".into());
    t.upsert_entry(input).unwrap();
    let folded = visible(&t);
    assert!(folded.contains("Run code"), "{folded}");
    // Command rows open by default, so their arguments show even when folded.
    assert!(folded.contains("  return files.length;"), "{folded}");
    t.set_tool_calls(ToolCallView::Full);
    let open = visible(&t);
    assert!(open.contains("Input"), "{open}");
    assert!(open.contains("code:"), "{open}");
    assert!(open.contains("  return files.length;"), "{open}");
}

#[test]
fn a_call_whose_presentation_is_deferred_never_folds_into_a_summary() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    // A presentation over the transcript limit is deferred, so no kind is held for it.
    let mut deferred = entry(1, "tool", "saved plan");
    deferred.message.tool_name = Some("fixture-deferred".into());
    deferred.message.tool_success = Some(true);
    deferred.tool_call_id = Some("call-1".into());
    deferred.presentation_deferred = true;
    let deferred_block = t.upsert_entry(deferred).unwrap();
    let known = tool(
        &mut t,
        2,
        ToolPresentation {
            kind: K::Read,
            target: Some("a.rs".into()),
            ..Default::default()
        },
        "contents",
        true,
    );
    for block in [deferred_block, known.block] {
        assert!(matches!(t.block(block).unwrap().fold, Fold::None));
        assert!(t.lines().iter().any(|line| {
            line.anchor.block == block.0 && matches!(line.layout, SourceLayout::ToolHeader { .. })
        }));
    }
    let next = tool(
        &mut t,
        3,
        ToolPresentation {
            kind: K::Read,
            target: Some("b.rs".into()),
            ..Default::default()
        },
        "contents",
        true,
    );
    assert!(matches!(t.block(deferred_block).unwrap().fold, Fold::None));
    assert!(matches!(
        t.block(known.block).unwrap().fold,
        Fold::Head { .. }
    ));
    assert!(matches!(
        t.block(next.block).unwrap().fold,
        Fold::Member { .. }
    ));
}

#[test]
fn script_joins_only_recorded_children_with_method_status_and_time() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Full);
    t.set_codemode_calls(CodemodeCallView::Script);
    let mut parent = entry(2, "tool", "result");
    parent.tool_call_id = Some("script".into());
    parent.message.tool_name = Some("exec".into());
    parent.message.tool_success = Some(true);
    parent.message.tool_presentation_json = Some(
        serde_json::to_string(&ToolPresentation {
            arguments: serde_json::json!({"code":"return tools.read();"}),
            ..Default::default()
        })
        .unwrap(),
    );
    let child = tool(
        &mut t,
        1,
        ToolPresentation {
            parent_call_id: Some("script".into()),
            script_method: Some("file.read".into()),
            target: Some("src/lib.rs".into()),
            duration_ms: Some(24),
            ..Default::default()
        },
        "result",
        false,
    );
    assert!(t
        .lines()
        .iter()
        .any(|line| line.anchor.block == child.block.0));
    t.upsert_entry(parent).unwrap();
    assert!(!t
        .lines()
        .iter()
        .any(|line| line.anchor.block == child.block.0));
    tool(
        &mut t,
        3,
        ToolPresentation {
            parent_call_id: Some("other".into()),
            script_method: Some("not.joined".into()),
            ..Default::default()
        },
        "separate",
        true,
    );
    let shown = visible(&t);
    assert!(shown.contains("Ran a script · 1 tool"), "{shown}");
    assert!(
        shown.contains("return tools.read();")
            && shown.contains("Failed  file.read  src/lib.rs  24 ms"),
        "{shown}"
    );
    assert!(!shown.contains("not.joined") && shown.contains("separate"));
}

#[test]
fn script_output_disclosure_keeps_exact_source_and_survives_reload() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Full);
    t.set_codemode_calls(CodemodeCallView::Script);
    let output = (1..=10).map(|n| format!("line {n}\n")).collect::<String>();
    let mut input = entry(1, "tool", &output);
    input.message.tool_name = Some("exec".into());
    let id = t.upsert_entry(input.clone()).unwrap();
    let target = t.tool_target(id).unwrap();
    assert!(visible(&t).contains("Show all 10 lines") && !visible(&t).contains("line 9"));
    assert!(t.toggle_script_output(&target));
    t.upsert_entry(input).unwrap();
    assert!(visible(&t).contains("line 10") && visible(&t).contains("Show less"));
    assert!(
        matches!(t.action(TranscriptAction::CopyBlock(t.block_target(id).unwrap())).unwrap(), ActionResult::Copy(text) if text == output)
    );
    assert!(t.toggle_script_output(&t.tool_target(id).unwrap()));
    assert!(!visible(&t).contains("line 9"));
}
