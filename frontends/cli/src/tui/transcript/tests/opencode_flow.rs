//! Behavior for the live-reference flow. These replace only obsolete card
//! geometry; immutable exact-source, outcome and epoch checks remain intact.
use super::*;
use crate::tui::views::shell::{transcript_viewport, wrap_source_lines, VisualRow};
use kanto_contracts::device_preferences::ToolCallView;
use kanto_contracts::tools::project::{
    CommandOutcome, CommandStatus, FileChange, ProjectToolDetails,
};
use kanto_contracts::tools::{
    ToolPresentation, ToolPresentationKind as K, ToolSource as ReturnedSource, ToolSources,
};

/// A stored call as the chat shows it, with folded runs left closed.
fn stored_folded(
    t: &mut Transcript,
    id: i64,
    p: ToolPresentation,
    output: &str,
    success: Option<bool>,
) -> ToolTarget {
    let mut input = entry(id, "tool", output);
    input.tool_call_id = Some(format!("call-{id}"));
    input.message.tool_name = Some(
        if p.kind == K::Command {
            "command_run"
        } else {
            "fixture"
        }
        .into(),
    );
    input.message.tool_success = success;
    input.message.tool_presentation_json = Some(serde_json::to_string(&p).unwrap());
    let id = t.upsert_entry(input).unwrap();
    t.tool_target(id).unwrap()
}
/// A stored call whose folded run, if any, is open so every call can be read.
fn stored(
    t: &mut Transcript,
    id: i64,
    p: ToolPresentation,
    output: &str,
    success: Option<bool>,
) -> ToolTarget {
    let target = stored_folded(t, id, p, output, success);
    t.open_runs();
    target
}
fn shown(t: &Transcript) -> String {
    t.lines().iter().map(text).collect::<Vec<_>>().join("\n")
}
fn row_text(row: &VisualRow) -> String {
    row.line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}
fn command(status: CommandStatus, code: Option<i32>) -> CommandOutcome {
    CommandOutcome {
        scope: "captured-scope".into(),
        status,
        exit_code: code,
        signal: None,
        stdout_bytes: 0,
        stderr_bytes: 0,
        output_lossy: false,
        output_truncated: false,
        cleanup_confirmed: true,
    }
}
fn expanded(t: &Transcript, target: &ToolTarget) -> bool {
    t.lines().iter().any(|line| {
        line.anchor.block == target.block.0
            && matches!(
                line.layout,
                SourceLayout::CodeRow { .. }
                    | SourceLayout::ToolBody { .. }
                    | SourceLayout::DiffBlock { .. }
            )
    })
}

#[test]
fn a_run_of_calls_folds_to_one_summary_that_opens_and_counts_failures() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    let mut first = None;
    for (id, ok) in [(1, true), (2, true), (3, false)] {
        let p = ToolPresentation {
            kind: K::Read,
            target: Some(format!("file-{id}.rs")),
            ..Default::default()
        };
        let target = stored_folded(&mut t, id, p, "contents", Some(ok));
        first.get_or_insert(target);
    }
    let first = first.unwrap();
    assert!(shown(&t).contains("3 tools"), "{}", shown(&t));
    assert!(!shown(&t).contains("file-1.rs") && !shown(&t).contains("file-2.rs"));
    assert!(t.toggle_tool_expanded(&first));
    let open = shown(&t);
    assert!(open.contains("3 tools"), "{open}");
    assert!(
        open.contains("file-1.rs") && open.contains("file-3.rs"),
        "{open}"
    );
    t.set_tool_calls(ToolCallView::Full);
    let full = shown(&t);
    assert!(
        full.contains("3 tools") && full.contains("file-2.rs"),
        "{full}"
    );
}
#[test]
fn saved_assistant_rows_without_text_do_not_split_a_run() {
    // A model turn that only called tools is saved as an empty assistant row.
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    for (id, name) in [(1, "a.rs"), (3, "b.rs"), (5, "c.rs")] {
        let p = ToolPresentation {
            kind: K::Read,
            target: Some(name.into()),
            ..Default::default()
        };
        stored_folded(&mut t, id, p, "contents", Some(true));
        t.upsert_entry(entry(id + 1, "assistant", "")).unwrap();
    }
    let folded = shown(&t);
    assert!(folded.contains("3 tools"), "{folded}");
    assert!(
        !folded.contains("a.rs") && !folded.contains("c.rs"),
        "{folded}"
    );
}
#[test]
fn compact_exploration_is_quiet_per_call_and_explicit_expansion_retains_full_results() {
    let mut t = transcript(false);
    for (index, kind) in [
        K::Read,
        K::Search,
        K::List,
        K::Fetch,
        K::Delegate,
        K::Todo,
        K::Other,
    ]
    .into_iter()
    .enumerate()
    {
        let output = if kind == K::Read {
            "first captured line\nlast captured line\n"
        } else {
            "{\"summary\":\"full returned result\"}"
        };
        let target = stored(
            &mut t,
            index as i64 + 1,
            ToolPresentation {
                kind,
                target: Some(format!("target-{index}")),
                ..Default::default()
            },
            output,
            Some(true),
        );
        // Todo controls stay open even in Minimal; their disclosure still works.
        if kind == K::Todo {
            assert!(expanded(&t, &target));
            assert!(t.toggle_tool_expanded(&target));
        }
        let rows = t
            .lines()
            .iter()
            .filter(|line| line.anchor.block == target.block.0 && !text(line).trim().is_empty())
            .collect::<Vec<_>>();
        assert_eq!(
            rows.iter()
                .filter(|line| matches!(line.layout, SourceLayout::ToolHeader { .. }))
                .count(),
            1
        );
        assert!(!expanded(&t, &target));
        assert!(
            !text(rows[0]).contains("Done")
                && !text(rows[0]).contains("c copy")
                && !text(rows[0]).contains("▸")
        );
        assert!(
            matches!(t.action(TranscriptAction::InspectTool(target.clone())).unwrap(), ActionResult::Inspect(view) if view.output == output)
        );
        assert!(t.toggle_tool_expanded(&target));
        assert!(expanded(&t, &target));
        assert!(t
            .lines()
            .iter()
            .any(|line| line.anchor.block == target.block.0
                && text(line).contains(if kind == K::Read {
                    "last captured line"
                } else if kind == K::Delegate {
                    "full returned result"
                } else {
                    "i show full output"
                })));
        assert!(t.toggle_tool_expanded(&target));
        assert!(!expanded(&t, &target));
        assert!(
            matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::Output }).unwrap(), ActionResult::Copy(raw) if raw == output)
        );
    }
}

#[test]
fn sources_collapse_in_compact_and_expansion_keeps_every_link_excerpt_and_omission() {
    let mut t = transcript(false);
    let links = (0..7)
        .map(|index| ReturnedSource {
            title: format!("source-{index}"),
            url: format!("https://example.test/{index}"),
            excerpt: Some(format!("{} LAST EXCERPT {index}", "文".repeat(200))),
        })
        .collect();
    let target = stored(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Fetch,
            target: Some("captured URL".into()),
            sources: Some(ToolSources { links, more: true }),
            ..Default::default()
        },
        "original wire result",
        Some(true),
    );
    assert!(!shown(&t).contains("https://example.test"));
    assert!(!shown(&t).contains("source details incomplete"));
    t.focus_tool(Some(&target));
    t.toggle_tool_expanded(&target);
    for index in 0..7 {
        assert!(shown(&t).contains(&format!("LAST EXCERPT {index}")));
    }
    assert!(shown(&t).contains("Search results") && shown(&t).contains("i show full output"));
    assert_eq!(shown(&t).matches("c copy…").count(), 1);
}

#[test]
fn compressed_write_edit_shell_expand_by_default_and_enter_uses_the_same_default() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    let write = stored(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Write,
            target: Some("captured.json".into()),
            before: Some("old".into()),
            after: Some("{\"actual\":true}\n".into()),
            ..Default::default()
        },
        "write receipt",
        Some(true),
    );
    let edit = stored(
        &mut t,
        2,
        ToolPresentation {
            kind: K::Edit,
            target: Some("captured.rs".into()),
            before: Some("old\n".into()),
            after: Some("new\n".into()),
            ..Default::default()
        },
        "edit receipt",
        Some(true),
    );
    let shell = stored(
        &mut t,
        3,
        ToolPresentation {
            kind: K::Command,
            arguments: serde_json::json!({"command":"printf 'captured'"}),
            project_details: Some(ProjectToolDetails::Command(command(
                CommandStatus::Exited,
                Some(0),
            ))),
            ..Default::default()
        },
        "captured shell output",
        Some(true),
    );
    assert!(shown(&t).contains("{\"actual\":true}") && shown(&t).contains("captured shell output"));
    assert!(t
        .lines()
        .iter()
        .any(|line| line.anchor.block == write.block.0
            && matches!(line.layout, SourceLayout::CodeRow { number: 1, .. })));
    assert!(!t
        .lines()
        .iter()
        .any(|line| line.anchor.block == write.block.0
            && matches!(line.layout, SourceLayout::DiffBlock { .. })));
    for target in [&write, &edit, &shell] {
        assert!(expanded(&t, target));
        t.toggle_tool_expanded(target);
        assert!(!expanded(&t, target));
        t.toggle_tool_expanded(target);
        assert!(expanded(&t, target));
    }
    // Folding the chat drops per-call choices, and these calls still open by default.
    t.set_tool_calls(ToolCallView::Compressed);
    t.open_runs();
    for target in [&write, &edit, &shell] {
        assert!(expanded(&t, target));
    }
}

#[test]
fn command_has_one_recorded_header_and_arbitrary_json_stdout_is_exact_display_content() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    let outcome = command(CommandStatus::Exited, Some(1));
    let stdout = "{\"Command\":\"user stdout, not an envelope\",\"status\":\"success\"}\n[1,2,3]\n{\n  \"actual\": true\n}\n";
    let raw = format!("{}\n{stdout}", serde_json::to_string(&outcome).unwrap());
    let target = stored(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Command,
            target: Some("descriptive label must not replace command".into()),
            arguments: serde_json::json!({"command":"recorded command"}),
            project_details: Some(ProjectToolDetails::Command(outcome.clone())),
            ..Default::default()
        },
        &raw,
        Some(false),
    );
    assert_eq!(shown(&t).matches("Ran recorded command").count(), 1);
    for line in stdout.split('\n').filter(|line| !line.is_empty()) {
        assert!(shown(&t).contains(line), "{line}");
    }
    assert!(shown(&t).contains("Exited with code 1"));
    assert!(!shown(&t).contains("\"scope\"") && !shown(&t).contains("descriptive label"));
    assert!(!t
        .lines()
        .iter()
        .any(|line| matches!(line.layout, SourceLayout::CodeHeader)));
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::Output }).unwrap(), ActionResult::Copy(copy) if copy == raw)
    );
    // JSON resembling a different CommandOutcome is actual stdout, not a
    // verified duplicate. Its keys/format must not be stripped or prettified.
    let mut different = outcome.clone();
    different.scope = "actual stdout scope".into();
    let stdout = serde_json::to_string(&different).unwrap();
    stored(
        &mut t,
        2,
        ToolPresentation {
            kind: K::Command,
            project_details: Some(ProjectToolDetails::Command(outcome.clone())),
            ..Default::default()
        },
        &stdout,
        Some(false),
    );
    assert!(shown(&t).contains(&stdout));
    let single_json = serde_json::to_string(&outcome).unwrap();
    stored(
        &mut t,
        3,
        ToolPresentation {
            kind: K::Command,
            project_details: Some(ProjectToolDetails::Command(outcome)),
            ..Default::default()
        },
        &single_json,
        Some(false),
    );
    assert!(
        shown(&t).contains(&single_json),
        "a whole stdout JSON object is not the backend's multiline envelope"
    );
}

#[test]
fn failures_unknown_cleanup_and_partial_published_changes_remain_visible_without_claimed_effects() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Full);
    stored(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Write,
            after: Some("REQUESTED NOT APPLIED".into()),
            ..Default::default()
        },
        "permission denied",
        Some(false),
    );
    stored(
        &mut t,
        2,
        ToolPresentation {
            kind: K::Edit,
            after: Some("UNCONFIRMED AFTER".into()),
            ..Default::default()
        },
        "unobserved effect",
        None,
    );
    let partial = stored(
        &mut t,
        3,
        ToolPresentation {
            kind: K::Edit,
            project_details: Some(ProjectToolDetails::FileEdits {
                files: vec![FileChange {
                    kind: kanto_contracts::tools::project::FileChangeKind::Modified,
                    path: "published.rs".into(),
                    before: "before\n".into(),
                    after: "confirmed after\n".into(),
                }],
                omitted_files: 2,
            }),
            ..Default::default()
        },
        "second file failed",
        Some(false),
    );
    let mut outcome = command(CommandStatus::TimedOut, None);
    outcome.cleanup_confirmed = false;
    outcome.output_truncated = true;
    outcome.output_lossy = true;
    stored(
        &mut t,
        4,
        ToolPresentation {
            kind: K::Command,
            project_details: Some(ProjectToolDetails::Command(outcome)),
            ..Default::default()
        },
        "partial stdout",
        Some(false),
    );
    stored(
        &mut t,
        5,
        ToolPresentation {
            kind: K::Command,
            project_details: Some(ProjectToolDetails::Command(command(
                CommandStatus::Cancelled,
                None,
            ))),
            ..Default::default()
        },
        "",
        Some(false),
    );
    let display = shown(&t);
    for fact in [
        "✗",
        "? ",
        "permission denied",
        "Some changes were made",
        "confirmed after",
        "second file failed",
        "Timed out",
        "Cancelled",
        "(no output)",
    ] {
        assert!(display.contains(fact), "{fact}");
    }
    assert!(!display.contains("Output was cut off") && !display.contains("2 more changed files"));
    assert!(!display.contains("REQUESTED NOT APPLIED") && !display.contains("UNCONFIRMED AFTER"));
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target: partial, source: ToolSource::FileAfter(0) }).unwrap(), ActionResult::Copy(copy) if copy == "confirmed after\n")
    );
}

#[test]
fn split_wide_unified_narrow_keep_numbered_exact_cells_changed_backgrounds_and_both_anchors() {
    for no_color in [false, true] {
        let mut t = transcript(no_color);
        t.set_tool_calls(ToolCallView::Compressed);
        let before = format!("head\nold 文α\nold 文β\n{}", "tail context\n".repeat(20));
        let after = format!(
            "head\nnew 文α\nnew 文β\nextra 文γ\n{}",
            "tail context\n".repeat(20)
        );
        let target = stored(
            &mut t,
            1,
            ToolPresentation {
                kind: K::Edit,
                target: Some("captured.rs".into()),
                before: Some(before.clone()),
                after: Some(after.clone()),
                ..Default::default()
            },
            "applied",
            Some(true),
        );
        let block = t.lines().iter().find(|line| matches!(&line.layout, SourceLayout::DiffBlock { before, .. } if before.first().is_some_and(|cell| cell.changed))).unwrap();
        let SourceLayout::DiffBlock {
            before: left,
            after: right,
            digits,
        } = &block.layout
        else {
            panic!()
        };
        let digits = *digits;
        assert_eq!(
            left.iter().map(|cell| cell.number).collect::<Vec<_>>(),
            [2, 3]
        );
        assert_eq!(
            right.iter().map(|cell| cell.number).collect::<Vec<_>>(),
            [2, 3, 4]
        );
        assert!(
            block.searchable_text().contains("old 文β")
                && block.searchable_text().contains("extra 文γ")
        );
        let wide = wrap_source_lines(t.lines(), 178);
        let same = wide
            .iter()
            .find(|row| row_text(row).contains("old 文α") && row_text(row).contains("new 文α"))
            .unwrap();
        assert!(row_text(same).contains("2 -") && row_text(same).contains("2 +"));
        if !no_color {
            let backgrounds = same
                .line
                .spans
                .iter()
                .filter_map(|span| span.style.bg)
                .collect::<Vec<_>>();
            assert!(backgrounds.contains(&crate::tui::theme::RED_BG));
            assert!(backgrounds.contains(&crate::tui::theme::GREEN_BG));
        }
        let narrow = wrap_source_lines(t.lines(), 40);
        let removals = narrow
            .iter()
            .position(|row| row_text(row).contains("old 文β"))
            .unwrap();
        let additions = narrow
            .iter()
            .position(|row| row_text(row).contains("new 文α"))
            .unwrap();
        assert!(
            removals < additions,
            "unified retains shared Remove* / Add* order"
        );
        let removed = format!("{:>digits$} {} - old 文α", 2, " ".repeat(digits));
        let added = format!("{} {:>digits$} + new 文α", " ".repeat(digits), 2);
        assert!(
            narrow.iter().any(|row| row_text(row).contains(&removed)),
            "exact old number and blank new gutter"
        );
        assert!(
            narrow.iter().any(|row| row_text(row).contains(&added)),
            "exact new number and blank old gutter"
        );
        let source = right[1].anchor;
        let reading = ReadingPosition::Anchored {
            source,
            viewport_row: 0,
        };
        for rows in [&wide, &narrow] {
            let (start, retained) = transcript_viewport(rows, 3, reading, 0);
            assert_eq!(retained, reading);
            assert!(std::iter::once(rows[start].source)
                .chain(rows[start].aliases.iter().copied())
                .any(|anchor| anchor.line == source.line && anchor.block == source.block));
        }
        if no_color {
            assert!(wide
                .iter()
                .chain(&narrow)
                .all(|row| row.line.style.fg.is_none()
                    && row.line.style.bg.is_none()
                    && row
                        .line
                        .spans
                        .iter()
                        .all(|span| span.style.fg.is_none() && span.style.bg.is_none())));
        }
        assert!(
            matches!(t.action(TranscriptAction::CopyTool { target: target.clone(), source: ToolSource::Before }).unwrap(), ActionResult::Copy(copy) if copy == before)
        );
        assert!(
            matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::After }).unwrap(), ActionResult::Copy(copy) if copy == after)
        );
    }
}

#[test]
fn unicode_wrapping_tiny_widths_never_clip_source_or_drop_gutters_and_no_tool_frames_remain() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    let source = "a界e\u{301}👩‍💻".repeat(30);
    let target = stored(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Write,
            target: Some("very/long/文/path.rs".into()),
            after: Some(source.clone()),
            ..Default::default()
        },
        "receipt",
        Some(true),
    );
    let code = t
        .lines()
        .iter()
        .find(|line| matches!(line.layout, SourceLayout::CodeRow { .. }))
        .unwrap();
    for width in [1, 2, 3, 7, 12, 16, 40, 80, 178] {
        let rows = wrap_source_lines(t.lines(), width);
        assert!(rows.iter().all(|row| row.line.width() <= width as usize));
        assert!(!rows
            .iter()
            .any(|row| row_text(row).chars().any(|ch| "╭╮╰╯│".contains(ch))));
        let code_rows = wrap_source_lines(std::slice::from_ref(code), width);
        assert!(
            code_rows.iter().any(|row| row_text(row).contains('1')),
            "line gutter survives width {width}"
        );
        assert!(code_rows
            .iter()
            .all(|row| source.is_char_boundary(row.source.byte)));
        if width >= 7 {
            let retained = code_rows
                .iter()
                .flat_map(|row| row.line.spans.iter())
                .filter(|span| span.style.fg == Some(TEXT))
                .map(|span| span.content.as_ref())
                .collect::<String>();
            assert_eq!(
                retained, source,
                "all graphemes survive actual cell wrapping at width {width}"
            );
        }
    }
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::After }).unwrap(), ActionResult::Copy(copy) if copy == source)
    );
    let edit = stored(
        &mut t,
        2,
        ToolPresentation {
            kind: K::Edit,
            before: Some("文\n".into()),
            after: Some("新\n".into()),
            ..Default::default()
        },
        "applied",
        Some(true),
    );
    for width in [1, 2, 7] {
        let rows = wrap_source_lines(
            &t.lines()
                .iter()
                .filter(|line| line.anchor.block == edit.block.0)
                .cloned()
                .collect::<Vec<_>>(),
            width,
        );
        assert!(rows.iter().all(|row| row.line.width() <= width as usize));
        assert!(
            rows.iter().any(|row| row_text(row).contains('-'))
                && rows.iter().any(|row| row_text(row).contains('+'))
        );
    }
}

#[test]
fn unicode_diff_wrap_retains_each_side_byte_boundary_content_and_right_alias() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    let before = format!("old {}", "界 e\u{301} 👩‍💻 ".repeat(30));
    let after = format!("new {}", "文 e\u{301} 👩‍💻 ".repeat(40));
    let target = stored(
        &mut t,
        1,
        ToolPresentation {
            kind: K::Edit,
            before: Some(before.clone()),
            after: Some(after.clone()),
            ..Default::default()
        },
        "applied",
        Some(true),
    );
    let diff = t
        .lines()
        .iter()
        .find(|line| matches!(line.layout, SourceLayout::DiffBlock { .. }))
        .unwrap();
    let SourceLayout::DiffBlock {
        before: left,
        after: right,
        ..
    } = &diff.layout
    else {
        panic!()
    };
    for width in [1, 7, 40, 88, 178] {
        let rows = wrap_source_lines(std::slice::from_ref(diff), width);
        assert!(rows.iter().all(|row| row.line.width() <= width as usize));
        for anchor in rows
            .iter()
            .flat_map(|row| std::iter::once(&row.source).chain(&row.aliases))
        {
            let source = if anchor.line == left[0].anchor.line {
                &before
            } else {
                &after
            };
            assert!(source.is_char_boundary(anchor.byte));
        }
        if width >= 7 {
            for (color, expected) in [
                (crate::tui::theme::RED_BG, &before),
                (crate::tui::theme::GREEN_BG, &after),
            ] {
                let painted = rows
                    .iter()
                    .flat_map(|row| &row.line.spans)
                    .filter(|span| span.style.bg == Some(color) && span.style.fg == Some(TEXT))
                    .map(|span| span.content.as_ref())
                    .collect::<String>();
                assert_eq!(
                    &painted, expected,
                    "exact side content survives width {width}"
                );
            }
        }
        if width >= 88 {
            assert!(rows
                .iter()
                .flat_map(|row| &row.aliases)
                .any(|anchor| anchor.line == right[0].anchor.line));
        }
    }
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::After }).unwrap(), ActionResult::Copy(copy) if copy == after)
    );
}
#[test]
fn empty_unchanged_missing_before_and_shared_large_fallback_are_not_invented_diffs() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    for (id, before, after, required) in [
        (1, None, "captured after", "captured after"),
        (2, Some("same"), "same", "No changes"),
        (3, Some(""), "", "Empty file"),
    ] {
        let target = stored(
            &mut t,
            id,
            ToolPresentation {
                kind: K::Edit,
                before: before.map(str::to_owned),
                after: Some(after.into()),
                ..Default::default()
            },
            "receipt",
            Some(true),
        );
        assert!(!t
            .lines()
            .iter()
            .any(|line| line.anchor.block == target.block.0
                && matches!(line.layout, SourceLayout::DiffBlock { .. })));
        assert!(shown(&t).contains(required));
    }
    let before = format!("prefix\n{}suffix\n", "old\n".repeat(1100));
    let after = format!("prefix\n{}suffix\n", "new\n".repeat(1100));
    let target = stored(
        &mut t,
        4,
        ToolPresentation {
            kind: K::Edit,
            before: Some(before),
            after: Some(after),
            ..Default::default()
        },
        "receipt",
        Some(true),
    );
    let mut context = 0;
    let mut removed = 0;
    let mut added = 0;
    for line in t
        .lines()
        .iter()
        .filter(|line| line.anchor.block == target.block.0)
    {
        if let SourceLayout::DiffBlock { before, after, .. } = &line.layout {
            context += before.iter().filter(|cell| !cell.changed).count();
            removed += before.iter().filter(|cell| cell.changed).count();
            added += after.iter().filter(|cell| cell.changed).count();
        }
    }
    assert_eq!((context, removed, added), (2, 1100, 1100));
}

#[test]
fn inline_diff_consumes_authorized_captured_syntax_without_losing_exact_sources() {
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    let initial = captured(&mut t);
    let mut input = t.block(initial.block).unwrap().snapshot.clone().unwrap();
    let mut p: serde_json::Value =
        serde_json::from_str(input.message.tool_presentation_json.as_deref().unwrap()).unwrap();
    p["kind"] = "edit".into();
    p["before"] = "let 文 = \"old\";\n".into();
    input.message.tool_presentation_json = Some(p.to_string());
    t.upsert_entry(input).unwrap();
    let target = t.tool_target(initial.block).unwrap();
    let origin = t.origin.as_ref().unwrap().clone();
    let ticket = t
        .syntax_ticket(
            &origin,
            &target,
            ToolSource::After,
            ByteRange { start: 0, end: 16 },
            "epoch".into(),
        )
        .unwrap();
    let reading = ReadingPosition::Anchored {
        source: SourceAnchor {
            block: target.block.0,
            line: 1,
            byte: 4,
        },
        viewport_row: 2,
    };
    t.set_reading(reading);
    assert!(t.accept_captured_syntax(&origin, &ticket, origin.reply(Ok(syntax_view(&ticket)))));
    assert_eq!(t.tool_target(target.block), Some(target.clone()));
    assert_eq!(t.reading(), reading);
    assert!(t.lines().iter().any(|line| matches!(&line.layout, SourceLayout::DiffBlock { after, .. }
        if after.iter().any(|cell| cell.line.spans.iter().any(|span| span.content == "let" && span.style.fg == Some(theme::SYNTAX_KEYWORD))))));
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target, source: ToolSource::After }).unwrap(), ActionResult::Copy(copy) if copy == "let 文 = \"é\";\n")
    );
}
