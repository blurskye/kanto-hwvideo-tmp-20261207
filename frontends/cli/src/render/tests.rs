use super::*;

#[test]
fn compact_search_uses_returned_links_instead_of_raw_output() {
    let links = (0..20).map(|n|serde_json::json!({"title":format!("Result {n}"),"url":format!("https://example.com/{n}"),"excerpt":null})).collect::<Vec<_>>();
    let metadata = serde_json::json!({"version":1,"kind":"search","title":"Search","arguments":{},"sources":{"links":links,"more":false}});
    let mut tool = ToolDisplay::started(
        "call".into(),
        "search".into(),
        None,
        Some(metadata.to_string()),
    );
    tool.finish(
        "search".into(),
        None,
        None,
        "Detailed raw output".into(),
        true,
        None,
    );
    let compact = tool.body(false);
    assert_eq!(compact.len(), 5);
    assert_eq!(compact[0], "https://example.com/0");
    assert_eq!(compact[4], "+16 returned links");
    assert!(!compact.join("\n").contains("Detailed raw output"));
    assert_eq!(tool.body(true), ["Detailed raw output"]);
}

#[test]
fn metadata_drives_titles_and_bounded_previews() {
    let mut tool = ToolDisplay::started(
        "call".into(),
        "unknown_wire_name".into(),
        None,
        Some(r#"{"version":1,"kind":"command","title":"Run","target":"cargo test","arguments":{"command":"cargo test"}}"#.into()),
    );
    tool.finish(
        "unknown_wire_name".into(),
        None,
        None,
        (0..12)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        true,
        Some(1_250),
    );
    assert_eq!(tool.title(), "Run cargo test · done · 1.2 s");
    assert!(
        tool.body(false).is_empty(),
        "Compact is a summary, not clipped command output"
    );
    assert!(tool.body(true).join("\n").contains("line 11"));
}

#[test]
fn file_diff_is_accurate_and_context_bounded() {
    let before = (1..=12)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let after = before.replace("line 6", "line six");
    let diff = unified_diff(&before, &after, false).join("\n");
    assert!(diff.contains("@@ +1 -1 @@"));
    assert!(diff.contains("-    6      line 6"));
    assert!(diff.contains("+         6  line six"));
    assert!(diff.contains("unchanged lines"));
}

#[test]
fn large_diff_fallback_preserves_common_edges() {
    // 2_000 x 2_000 lines stays under the byte gate but exceeds the LCS
    // cell budget, so the shared bounded fallback must keep the common
    // prefix/suffix as context instead of replacing the whole file.
    let before = (0..2_000)
        .map(|line| format!("a{line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let after = before.replace("a1000", "changed");
    let rendered = unified_diff(&before, &after, false).join("\n");
    assert!(!rendered.contains("Diff omitted"), "{rendered}");
    assert!(rendered.contains("- 1001      a1000"), "{rendered}");
    assert!(rendered.contains("changed"), "{rendered}");
    assert!(
        rendered.contains("a997") && rendered.contains("a1003"),
        "context at the change boundaries stays visible: {rendered}"
    );
    assert!(rendered.lines().count() < 20, "{rendered}");
}

#[test]
fn empty_and_unicode_diffs_consume_the_shared_core() {
    let added = unified_diff("", "café\n日本語", false);
    assert!(added.contains(&"@@ +2 -0 @@".to_owned()));
    assert!(added.iter().any(|line| line.contains("café")));
    assert!(added.iter().any(|line| line.contains("日本語")));
    assert!(
        !added.iter().any(|line| line.starts_with("- ")),
        "an unknown before must not fabricate removals: {added:?}"
    );

    let unchanged = unified_diff("café\n日本語", "café\n日本語", true);
    assert!(unchanged.contains(&"@@ +0 -0 @@".to_owned()));
    assert!(unchanged.iter().any(|line| line.contains("café")));
    assert!(unchanged.iter().any(|line| line.contains("日本語")));
    assert!(!unchanged
        .iter()
        .any(|line| line.starts_with("+ ") || line.starts_with("- ")));
}

#[test]
fn huge_and_utf8_diff_previews_stay_bounded() {
    let before = "é".repeat(MAX_DIFF_PREVIEW_BYTES);
    let rendered = unified_diff(&before, "漢字", false).join("\n");
    assert!(rendered.contains("Diff not shown in the terminal"));
    assert!(rendered.len() < 200);
}

#[test]
fn every_semantic_tool_kind_has_a_stable_projection() {
    for kind in [
        "read", "list", "search", "fetch", "command", "delegate", "memory", "todo", "edit",
        "write", "other",
    ] {
        let metadata = serde_json::json!({
            "version": 1,
            "kind": kind,
            "title": format!("{kind} title"),
            "target": "target",
            "arguments": {"query": "café 漢字"},
            "preview_omitted": "Preview intentionally unavailable."
        });
        let mut tool = ToolDisplay::started(
            kind.into(),
            format!("provider__{kind}"),
            None,
            Some(metadata.to_string()),
        );
        tool.finish(
            format!("provider__{kind}"),
            None,
            None,
            "result".into(),
            true,
            Some(7),
        );
        assert!(tool
            .title()
            .contains(&format!("{kind} title target · done")));
        assert!(
            tool.body(false).is_empty(),
            "Compact {kind} does not leak raw output"
        );
        assert!(!tool.body(true).is_empty());
    }
}

#[test]
fn partial_edits_keep_applied_diffs_and_command_output_cannot_forge_cancellation() {
    let metadata = serde_json::json!({"version":1,"kind":"edit","title":"Edit files","arguments":{},"project_details":{
        "type":"file_edits","files":[{"path":"applied.rs","before":"old\n","after":"new\n"}],"omitted_files":1
    }});
    let tool = ToolDisplay::restored(
        "edit".into(),
        "file_patch".into(),
        None,
        Some(metadata.to_string()),
        "next.rs conflict; skipped remainder".into(),
        false,
    );
    let body = tool.body(true).join("\n");
    assert!(body.contains("Applied: applied.rs") && body.contains("old") && body.contains("new"));
    assert!(body.contains("1 more changed files not shown") && body.contains("next.rs conflict"));
    let tool = ToolDisplay::restored(
        "cmd".into(),
        "command_run".into(),
        None,
        None,
        "test_cancel_interrupt failed".into(),
        false,
    );
    assert_eq!(tool.state, ToolState::Failed);
}

#[test]
fn typed_command_facts_report_cancellation_and_unconfirmed_cleanup_honestly() {
    let cancelled = serde_json::json!({"version":1,"kind":"command","title":"Run command","arguments":{},"project_details":{
        "type":"command","scope":"fixture.scope","status":"cancelled","exit_code":null,"signal":9,
        "stdout_bytes":0,"stderr_bytes":0,"output_lossy":false,"output_truncated":false,"cleanup_confirmed":true
    }});
    let tool = ToolDisplay::restored(
        "cmd".into(),
        "command_run".into(),
        None,
        Some(cancelled.to_string()),
        "exit 0".into(),
        false,
    );
    assert_eq!(tool.state, ToolState::Cancelled);

    let unclean = serde_json::json!({"version":1,"kind":"command","title":"Run command","arguments":{},"project_details":{
        "type":"command","scope":"fixture.scope","status":"failed","exit_code":1,"signal":null,
        "stdout_bytes":0,"stderr_bytes":0,"output_lossy":false,"output_truncated":false,"cleanup_confirmed":false
    }});
    let tool = ToolDisplay::restored(
        "cmd2".into(),
        "command_run".into(),
        None,
        Some(unclean.to_string()),
        "no such file".into(),
        false,
    );
    assert_eq!(tool.state, ToolState::Interrupted);
}

#[test]
fn exact_large_sources_unknown_history_and_late_arguments_stay_honest() {
    let output = format!("{}\tTAIL\r\n", "思考🙂".repeat(30_000));
    let mut tool = ToolDisplay::restored_observed(
        "call".into(),
        "file_read".into(),
        None,
        None,
        output.clone(),
        None,
    );
    assert_eq!(tool.state, ToolState::Unknown);
    assert_eq!(tool.output, output);
    for legacy_ok in [true, false] {
        tool.finish_observed(
            "file_read".into(),
            None,
            None,
            output.clone(),
            Some(legacy_ok),
            Some(kanto_contracts::runs::ToolOutcome::Unknown),
            None,
        );
        assert_eq!(
            tool.state,
            ToolState::Unknown,
            "uncertainty wins over legacy booleans"
        );
        assert_eq!(tool.output, output);
    }
    tool.finish_observed(
        "file_read".into(),
        None,
        None,
        output.clone(),
        Some(false),
        Some(kanto_contracts::runs::ToolOutcome::Failure),
        None,
    );
    assert_eq!(tool.state, ToolState::Failed);
    let mut run = kanto_frontend_shared::conversations::run_projection::RunProjection::new(7);
    run.restore_tool(tool.projection(), output.clone(), true);
    run.apply(&kanto_contracts::runs::AgentEvent::ToolArgumentsDelta {
        call_id: "call".into(),
        delta: "arguments are not success evidence".into(),
    });
    let live = ToolDisplay::projected(run.messages[0].tool.as_ref().unwrap());
    assert_eq!(live.state, ToolState::Running);
    assert_ne!(live.state, ToolState::Succeeded);
    assert_eq!(live.output, output);
    assert!(live.body(true).join("\n").contains("TAIL"));
    tool.finish_observed(
        "file_read".into(),
        None,
        None,
        "cancel interruption words".into(),
        Some(false),
        None,
        None,
    );
    assert_eq!(
        tool.state,
        ToolState::Failed,
        "output prose is not a recorded cancellation"
    );
}

#[test]
fn missing_before_is_plain_and_unchanged_write_is_source_not_a_fictional_diff() {
    let metadata = serde_json::json!({"version":1,"kind":"write","title":"Write","arguments":{"content":"not evidence"},"after":"captured\n"});
    let tool = ToolDisplay::restored_observed(
        "call".into(),
        "write_file".into(),
        None,
        Some(metadata.to_string()),
        "unknown result".into(),
        None,
    );
    assert_eq!(tool.state, ToolState::Unknown);
    let body = tool.body(true).join("\n");
    assert!(body.contains("Earlier version unknown"));
    assert!(!body.contains("@@") && !body.contains("+    "));
    let metadata = serde_json::json!({"version":1,"kind":"write","title":"Write","arguments":{},"before":"captured\n","after":"captured\n"});
    let tool = ToolDisplay::restored(
        "call".into(),
        "write_file".into(),
        None,
        Some(metadata.to_string()),
        "written".into(),
        true,
    );
    assert!(tool.body(true)[0].contains("(no changes)"));
}

#[test]
fn result_metadata_preserves_streamed_arguments_and_late_deltas_do_not_imply_success() {
    use kanto_contracts::runs::{AgentEvent, ToolOutcome};
    let mut run = kanto_frontend_shared::conversations::run_projection::RunProjection::new(7);
    run.apply(&AgentEvent::ToolStarted {
        call_id: "call".into(),
        name: "file_read".into(),
        target: None,
        presentation_json: None,
    });
    let original = " { \"path\" : \"原文\" } \n";
    run.apply(&AgentEvent::ToolArgumentsDelta {
        call_id: "call".into(),
        delta: original.into(),
    });
    assert_eq!(
        ToolDisplay::projected(run.messages[0].tool.as_ref().unwrap()).arguments(),
        original
    );
    run.apply(&AgentEvent::ToolResult {
        call_id: "call".into(), name: "file_read".into(), target: None,
        presentation_json: Some(serde_json::json!({"version":1,"kind":"read","title":"Read","arguments":{"path":"原文"}}).to_string()),
        output: "result".into(), ok: false, outcome: Some(ToolOutcome::Unknown), duration_ms: None,
    });
    let tool = ToolDisplay::projected(run.messages[0].tool.as_ref().unwrap());
    assert_eq!(tool.arguments(), original);
    assert_eq!(tool.state, ToolState::Unknown);
    run.apply(&AgentEvent::ToolArgumentsDelta {
        call_id: "call".into(),
        delta: "late".into(),
    });
    let tool = ToolDisplay::projected(run.messages[0].tool.as_ref().unwrap());
    assert_eq!(tool.arguments(), format!("{original}late"));
    assert_eq!(tool.state, ToolState::Running);
    assert_eq!(tool.output, "result");
}

#[test]
fn terminal_controls_are_safe_in_titles_and_bodies_without_changing_copy_source() {
    let source = "\u{1b}]52;c;bad\u{7}\u{85}\u{202e}\t";
    let mut tool = ToolDisplay::started("call".into(), source.into(), Some(source.into()), None);
    tool.finish(
        source.into(),
        Some(source.into()),
        None,
        source.into(),
        false,
        None,
    );
    assert_eq!(tool.output, source);
    assert!(!tool.title().chars().any(char::is_control));
    assert!(tool
        .body(true)
        .iter()
        .all(|line| !line.chars().any(char::is_control)));
    assert_eq!(display_text(source).len(), source.len());
}

#[test]
fn unknown_tools_have_an_honest_fallback() {
    let mut tool = ToolDisplay::started("call".into(), "vendor__mystery".into(), None, None);
    tool.finish(
        "vendor__mystery".into(),
        None,
        None,
        "opaque result".into(),
        false,
        None,
    );
    assert_eq!(tool.title(), "vendor / mystery · failed");
    assert_eq!(tool.body(false), ["opaque result"]);
    assert_eq!(tool.body(true), ["opaque result"]);
}

#[test]
fn an_unknown_presentation_stays_unknown_across_a_projection_round_trip() {
    let tool = ToolCall {
        id: "call".into(),
        name: "propose_plan".into(),
        title: "propose plan".into(),
        target: None,
        presentation_json: None,
        arguments_json: String::new(),
        details: String::new(),
        status: ToolStatus::Succeeded,
        duration_ms: None,
    };
    let display = ToolDisplay::projected(&tool);
    assert!(!display.presentation_known());
    let projected = display.projection();
    assert_eq!(projected.presentation_json, None);
    assert!(!ToolDisplay::projected(&projected).presentation_known());
}
