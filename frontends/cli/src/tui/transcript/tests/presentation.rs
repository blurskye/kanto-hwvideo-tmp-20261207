use super::*;
use crate::tui::views::shell::{transcript_viewport, wrap_source_lines};

/// The backend's presentation of a read call, with an optional target.
fn read_presentation(target: Option<&str>) -> String {
    serde_json::to_string(&kanto_contracts::tools::ToolPresentation {
        kind: kanto_contracts::tools::ToolPresentationKind::Read,
        title: "Read".into(),
        target: target.map(str::to_owned),
        ..Default::default()
    })
    .unwrap()
}

/// A read result carrying a Read presentation.
fn read_result(call_id: &str, output: &str, ok: bool) -> AgentEvent {
    AgentEvent::ToolResult {
        call_id: call_id.into(),
        name: "file_read".into(),
        target: None,
        presentation_json: Some(read_presentation(None)),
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

#[test]
fn user_timestamp_shows_local_twelve_hour_time() {
    let sent: jiff::Zoned = "2026-11-18T14:41:00+05:45[+05:45]".parse().unwrap();
    assert_eq!(format_user_time(sent), "2:41 pm");
}

#[test]
fn visible_markdown_is_rendered_but_copy_remains_exact_raw() {
    let source = "## Result\nUse **strong** and *emphasis* with `café_文`.\n[Guide](https://example.test/guide)\n```rust\nlet x = \"*literal*\";\n```\n";
    let mut t = transcript(false);
    let user = t
        .upsert_entry(entry(1, "user", "Please read this."))
        .unwrap();
    let id = t.upsert_entry(entry(2, "assistant", source)).unwrap();
    let rendered = t
        .lines()
        .iter()
        .filter(|l| l.anchor.block == id.0)
        .map(text)
        .collect::<Vec<_>>();
    assert_eq!(
        rendered[..6],
        [
            "Result",
            "Use strong and emphasis with café_文.",
            "Guide (https://example.test/guide)",
            "rust",
            "let x = \"*literal*\";",
            ""
        ]
    );
    assert!(!rendered.iter().any(|line| line.contains("```")));
    assert_eq!(copy(&t, id), source);
    assert_eq!(copy(&t, user), "Please read this.");
    assert_eq!(
        t.fenced_source(SourceAnchor {
            block: id.0,
            line: 3,
            byte: 0
        }),
        Some("let x = \"*literal*\";\n"),
    );
    assert!(t
        .lines()
        .iter()
        .filter(|l| l.anchor.block == user.0 && !text(l).is_empty())
        .all(|l| matches!(
            l.layout,
            SourceLayout::UserText { .. } | SourceLayout::UserHeader { .. }
        )));
    assert_eq!(
        t.lines()
            .iter()
            .find(|l| l.anchor.block == id.0 && l.anchor.line == 4)
            .unwrap()
            .line
            .style
            .bg,
        None
    );
    let body = t
        .lines()
        .iter()
        .find(|l| l.anchor.block == id.0 && l.anchor.line == 1)
        .unwrap();
    assert!(body
        .line
        .spans
        .iter()
        .filter(|s| s.content.contains("Use "))
        .all(|s| s.style.fg == Some(TEXT)));
}

#[test]
fn user_message_header_does_not_displace_source_anchors() {
    let source = "Review the greeting function.\nKeep café and 界 unchanged.";
    for no_color in [false, true] {
        let mut t = transcript(no_color);
        let user = t.upsert_entry(entry(1, "user", source)).unwrap();
        let frame = t.lines();
        assert_eq!(text(&frame[0]), "You");
        assert!(matches!(frame[0].layout, SourceLayout::UserHeader { .. }));
        let lines = &frame[1..];
        assert_eq!(
            lines.iter().map(text).collect::<Vec<_>>(),
            [
                "Review the greeting function.",
                "Keep café and 界 unchanged.",
                ""
            ]
        );
        assert_eq!(
            lines[0].anchor,
            SourceAnchor {
                block: user.0,
                line: 0,
                byte: 0
            }
        );
        assert_eq!(
            lines[1].anchor,
            SourceAnchor {
                block: user.0,
                line: 1,
                byte: 0
            }
        );
        assert!(
            !lines.iter().any(|line| line.anchor.line == usize::MAX),
            "no synthetic author header"
        );
        assert!(matches!(
            lines[0].layout,
            SourceLayout::UserText {
                first: false,
                last: false
            }
        ));
        assert!(matches!(
            lines[1].layout,
            SourceLayout::UserText {
                first: false,
                last: true
            }
        ));
        assert_eq!(
            lines[0].line.style.bg, None,
            "the view paints the typed user surface, not a guessed role color"
        );
        assert_eq!(copy(&t, user), source);
        for width in [1, 7, 31, 80, 178] {
            let rows = wrap_source_lines(frame, width);
            assert!(rows
                .iter()
                .all(|row| row.line.width() <= usize::from(width)));
            assert!(rows
                .iter()
                .filter(|row| row.source.line < 2)
                .all(|row| row.source.block == user.0));
            let panel = rows.iter().filter(|row| row.user_inset).collect::<Vec<_>>();
            assert_eq!(
                panel.iter().filter(|row| row.padding).count(),
                1,
                "only the non-source author header, with no synthetic padding"
            );
            assert!(panel.first().unwrap().padding && !panel.last().unwrap().padding);
            assert_eq!(panel[1].source, lines[0].anchor);
            let (at, _) = transcript_viewport(
                &rows,
                1,
                ReadingPosition::Anchored {
                    source: lines[0].anchor,
                    viewport_row: 0,
                },
                0,
            );
            assert!(
                !rows[at].padding,
                "an exact source anchor must resolve to message text, not its padding"
            );
        }
    }
}

#[test]
fn partial_user_content_stays_quiet_and_preserves_exact_copy() {
    let source = "Review café\nKeep 界 unchanged.";
    let mut t = transcript(false);
    let mut input = entry(1, "user", "Review café");
    input.content_chars = source.chars().count() as u64;
    let user = t.upsert_entry(input).unwrap();
    let anchor = t.lines()[1].anchor;
    assert_eq!(text(&t.lines()[1]), "Review café");
    assert!(!t
        .lines()
        .iter()
        .any(|line| text(line).contains("Not fully loaded:")));
    assert!(t
        .action(TranscriptAction::CopyBlock(t.block_target(user).unwrap()))
        .is_err());
    let answer = t
        .upsert_entry(entry(2, "assistant", "The input stays unchanged."))
        .unwrap();
    let request = t.next_content_request(user).unwrap();
    t.append_content(
        &request,
        ContentPage {
            text: "\nKeep 界 unchanged.".into(),
            total_chars: source.chars().count() as u64,
        },
    )
    .unwrap();
    assert_eq!(t.lines()[1].anchor, anchor);
    assert_eq!(
        t.lines()
            .iter()
            .filter(|line| line.anchor.block == user.0)
            .map(text)
            .collect::<Vec<_>>(),
        ["You", "Review café", "Keep 界 unchanged.", ""]
    );
    assert_eq!(copy(&t, user), source);
    assert_eq!(copy(&t, answer), "The input stays unchanged.");
    assert!(t.next_content_request(user).is_none());
}

#[test]
fn paged_user_surface_preserves_source_rows_and_rejects_stale_copy() {
    let prefix = "界 café e\u{301} 👩‍💻 ".repeat(30);
    let suffix = "\n\nKeep the final newline.\n";
    let source = format!("{prefix}{suffix}");
    for no_color in [false, true] {
        let mut t = transcript(no_color);
        let mut input = entry(20, "user", &prefix);
        input.content_chars = source.chars().count() as u64;
        let user = t.upsert_entry(input).unwrap();
        let old_copy = t.block_target(user).unwrap();
        let answer = t
            .upsert_entry(entry(21, "assistant", "Following answer remains retained."))
            .unwrap();
        let rows = wrap_source_lines(t.lines(), 17);
        let middle = rows
            .iter()
            .find(|row| row.user_inset && !row.padding && row.source.byte > 40)
            .unwrap()
            .source;
        let reading = ReadingPosition::Anchored {
            source: middle,
            viewport_row: 0,
        };
        t.set_reading(reading);
        let request = t.next_content_request(user).unwrap();
        t.append_content(
            &request,
            ContentPage {
                text: suffix.into(),
                total_chars: source.chars().count() as u64,
            },
        )
        .unwrap();
        t.upsert_entry(entry(1, "user", "Older retained message"))
            .unwrap();
        assert!(t.action(TranscriptAction::CopyBlock(old_copy)).is_err());
        assert_eq!(copy(&t, user), source);
        assert_eq!(copy(&t, answer), "Following answer remains retained.");
        assert_eq!(t.reading(), reading);
        let lines = t
            .lines()
            .iter()
            .filter(|line| line.anchor.block == user.0)
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            lines
                .iter()
                .filter(|line| matches!(line.layout, SourceLayout::UserHeader { .. }))
                .count(),
            1
        );
        assert_eq!(
            lines
                .iter()
                .filter(|line| matches!(line.layout, SourceLayout::UserText { last: true, .. }))
                .count(),
            1
        );
        assert!(matches!(
            lines[4].layout,
            SourceLayout::UserText {
                first: false,
                last: true
            }
        ));
        assert_eq!(text(&lines[2]), "");
        assert_eq!(
            text(&lines[4]),
            "",
            "source's final newline remains a source row"
        );
        for width in [7, 17, 40, 100] {
            let rows = wrap_source_lines(t.lines(), width);
            let user_rows = rows
                .iter()
                .filter(|row| row.source.block == user.0 && row.user_inset)
                .collect::<Vec<_>>();
            assert_eq!(user_rows.iter().filter(|row| row.padding).count(), 1);
            assert!(user_rows.first().unwrap().padding, "only the author header");
            let last = user_rows.last().unwrap();
            assert!(!last.padding);
            assert_eq!(last.source, lines[4].anchor);
            assert_eq!(last.line.width(), 0);
            let (at, _) = transcript_viewport(&rows, 1, reading, 0);
            assert_eq!(rows[at].source.block, user.0);
            assert_eq!(rows[at].source.line, middle.line);
            assert!(rows[at].source.byte <= middle.byte && !rows[at].padding);
        }
    }
}

#[test]
fn thinking_expands_without_changing_its_source_or_requiring_color() {
    for no_color in [false, true] {
        let mut t = transcript(no_color);
        t.bind_run(ticket(0)).unwrap();
        let reasoning = "Inspect café and 界 without changing them.\n".repeat(120);
        apply(
            &mut t,
            1,
            AgentEvent::ThinkingDelta {
                text: reasoning.clone(),
            },
        );
        let id = latest(&t, Kind::Reasoning);
        let body = &t.lines()[1];
        assert_eq!(text(body), "Inspect café and 界 without changing them.");
        assert_eq!(
            body.anchor,
            SourceAnchor {
                block: id.0,
                line: 0,
                byte: 0
            }
        );
        assert!(body.line.spans.iter().all(|span| !span
            .style
            .add_modifier
            .contains(Modifier::BOLD)
            && span.style.fg == if no_color { None } else { Some(theme::MUTED) }));
        assert!(text(&t.lines()[0]).contains("✻ Thinking…"));
        assert_eq!(copy(&t, id), reasoning);
        apply(&mut t, 2, AgentEvent::ThinkingCompleted);
        assert!(
            t.lines().iter().any(|line| line.anchor.block == id.0),
            "finished reasoning stays shown"
        );
        assert!(t.set_block_expanded(id, Some(false)));
        assert!(
            !t.lines()
                .iter()
                .any(|line| line.anchor.block == id.0 && line.anchor.line == 0),
            "collapsed reasoning keeps the marker, not its body"
        );
        assert_eq!(copy(&t, id), reasoning);
        assert!(t.set_block_expanded(id, Some(true)));
        let rows = wrap_source_lines(t.lines(), 17);
        assert!(rows.iter().filter(|row| row.source.block == id.0).count() > 120);
        if no_color {
            assert!(rows.iter().all(|row| row.line.style.fg.is_none()
                && row.line.style.bg.is_none()
                && row
                    .line
                    .spans
                    .iter()
                    .all(|span| span.style.fg.is_none() && span.style.bg.is_none())));
        }
    }
}

#[test]
fn reasoning_keeps_incremental_tails_and_collapsed_interleaved_sources() {
    let consistent = |t: &Transcript| {
        let full = t
            .blocks
            .iter()
            .flat_map(|block| t.render_block(block))
            .map(|line| (line.anchor, line.line))
            .collect::<Vec<_>>();
        let cached = t
            .lines()
            .iter()
            .map(|line| (line.anchor, line.line.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            cached, full,
            "incremental rows must match a fresh block projection"
        );
    };
    for no_color in [false, true] {
        let mut t = transcript(no_color);
        let older = t
            .upsert_entry(entry(1, "assistant", "Retained answer"))
            .unwrap();
        let prefix = t.lines().to_vec();
        t.bind_run(ticket(0)).unwrap();
        let mut source = String::new();
        for (sequence, chunk) in [
            (1, "First café\n"),
            (2, "界 e\u{301}"),
            (3, "\r\n▎ ▾ Thinking"),
        ] {
            source.push_str(chunk);
            apply(
                &mut t,
                sequence,
                AgentEvent::ThinkingDelta { text: chunk.into() },
            );
            consistent(&t);
        }
        let id = latest(&t, Kind::Reasoning);
        let first = t
            .lines()
            .iter()
            .find(|line| line.anchor.block == id.0 && line.anchor.line == 0)
            .unwrap();
        assert_eq!(first.anchor.line, 0);
        assert_eq!(text(first), "First café");
        assert!(
            t.lines().iter().any(|line| text(line) == "▎ ▾ Thinking"),
            "literal received content is not filtered"
        );
        assert!(t
            .lines()
            .iter()
            .any(|line| line.anchor.block == id.0 && line.anchor.line == usize::MAX));
        let parsed = t.block(id).unwrap().markdown.parsed_lines;
        assert_eq!(t.toggle_reasoning(), Some(false));
        assert!(!t
            .lines()
            .iter()
            .any(|line| line.anchor.block == id.0 && line.anchor.line == 0));
        apply(
            &mut t,
            4,
            AgentEvent::ThinkingDelta {
                text: "\nHidden tail".into(),
            },
        );
        source.push_str("\nHidden tail");
        assert_eq!(t.block(id).unwrap().markdown.parsed_lines - parsed, 2);
        assert_eq!(copy(&t, id), source);
        assert!(!t
            .lines()
            .iter()
            .any(|line| line.anchor.block == id.0 && line.anchor.line == 0));
        consistent(&t);
        assert_eq!(t.toggle_reasoning(), Some(true));
        consistent(&t);
        apply(
            &mut t,
            5,
            AgentEvent::ThinkingDelta {
                text: " finished\n".into(),
            },
        );
        source.push_str(" finished\n");
        consistent(&t);
        apply(
            &mut t,
            6,
            AgentEvent::ToolStarted {
                call_id: "read".into(),
                name: "file_read".into(),
                target: Some("fixture.rs".into()),
                presentation_json: None,
            },
        );
        apply(
            &mut t,
            7,
            AgentEvent::ThinkingDelta {
                text: "After the tool".into(),
            },
        );
        let later = latest(&t, Kind::Reasoning);
        assert_eq!(later, id);
        source.push_str("After the tool");
        consistent(&t);
        apply(
            &mut t,
            8,
            AgentEvent::RunFailed {
                message: "Unconfirmed tool effect".into(),
                stop: None,
                user_started: false,
            },
        );
        consistent(&t);
        assert_eq!(copy(&t, id), source);
        assert_eq!(copy(&t, later), source);
        // Interleaving retains the same row and its explicit expansion choice.
        assert!(t.lines().iter().any(|line| line.anchor.block == later.0));
        assert_eq!(t.toggle_reasoning(), Some(false));
        assert!(!t
            .lines()
            .iter()
            .any(|line| line.anchor.block == later.0 && line.anchor.line == 0));
        assert_eq!(copy(&t, later), source);
        assert_eq!(
            t.run_projection().unwrap().terminal_message.as_deref(),
            Some("Couldn't finish the reply.")
        );
        assert_eq!(
            t.run_projection().unwrap().ending,
            Some(kanto_frontend_shared::conversations::ending::RunEnding::Failed)
        );
        assert_eq!(copy(&t, older), "Retained answer");
        assert!(prefix
            .iter()
            .zip(t.lines())
            .all(|(before, after)| before.anchor == after.anchor && before.line == after.line));
    }
}

#[test]
fn partial_saved_reasoning_stays_quiet_until_exact_copy_is_ready() {
    let source = "First café\r\n界 ▎ final tail\n";
    let mut t = transcript(false);
    let mut input = entry(10, "thinking", "First café");
    input.content_chars = source.chars().count() as u64;
    let id = t.upsert_entry(input).unwrap();
    assert!(t.lines().iter().any(|line| text(line) == "First café"));
    assert!(!t
        .lines()
        .iter()
        .any(|line| text(line).contains("Not fully loaded")));
    assert!(t
        .action(TranscriptAction::CopyBlock(t.block_target(id).unwrap()))
        .is_err());
    let request = t.next_content_request(id).unwrap();
    t.append_content(
        &request,
        ContentPage {
            text: "\r\n界 ▎ final tail\n".into(),
            total_chars: source.chars().count() as u64,
        },
    )
    .unwrap();
    assert_eq!(copy(&t, id), source);
}

#[test]
fn live_run_failure_renders_once_without_the_provider_diagnostic() {
    let mut t = transcript(false);
    let answer = t
        .upsert_entry(entry(1, "assistant", "Retained answer"))
        .unwrap();
    t.bind_run(ticket(0)).unwrap();
    let secret = "HTTP 503 secret-live";
    apply(
        &mut t,
        1,
        AgentEvent::Error {
            message: secret.into(),
        },
    );
    assert!(!t.lines().iter().any(|line| text(line).contains(secret)));
    apply(
        &mut t,
        2,
        AgentEvent::RunFailed {
            message: secret.into(),
            stop: None,
            user_started: true,
        },
    );
    let shown = t.lines().iter().map(text).collect::<Vec<_>>().join("\n");
    assert_eq!(shown.matches("Couldn't finish.").count(), 1);
    assert!(!shown.contains(secret) && !shown.contains("Agent request failed"));
    assert_eq!(copy(&t, answer), "Retained answer");
    assert_eq!(
        t.run_projection().unwrap().ending,
        Some(kanto_frontend_shared::conversations::ending::RunEnding::Failed)
    );
}

#[test]
fn saved_error_role_renders_safe_copy_without_scrubbing_authored_answers() {
    let mut t = transcript(false);
    t.upsert_entry(entry(1, "error", "HTTP 401 secret-saved"))
        .unwrap();
    t.upsert_entry(entry(
        2,
        "assistant",
        "HTTP 401 is an authorization response.",
    ))
    .unwrap();
    let shown = t.lines().iter().map(text).collect::<Vec<_>>().join("\n");
    assert_eq!(shown.matches("Couldn't finish.").count(), 1);
    assert!(shown.contains("HTTP 401 is an authorization response."));
    assert!(!shown.contains("secret-saved"));
}

#[test]
fn rendered_unicode_anchors_survive_tail_tokens_prepend_and_resize() {
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    let first = format!(
        "**{}** [guide](https://example.test)\n",
        "界 café 👩‍💻 e\u{301} ".repeat(300).trim_end()
    );
    apply(
        &mut t,
        1,
        AgentEvent::AssistantDelta {
            text: format!("{first}# Open"),
        },
    );
    let id = latest(&t, Kind::Answer);
    let rows = wrap_source_lines(t.lines(), 31);
    let sealed = rows
        .iter()
        .filter(|r| r.source.block == id.0 && r.source.line == 0)
        .collect::<Vec<_>>();
    let source = sealed[sealed.len() / 2].source;
    let presentation = text(
        t.lines()
            .iter()
            .find(|l| l.anchor.block == id.0 && l.anchor.line == 0)
            .unwrap(),
    );
    assert!(presentation.is_char_boundary(source.byte));
    assert_ne!(
        presentation,
        first.trim_end(),
        "anchor bytes are presentation bytes, not raw Markdown offsets"
    );
    let position = ReadingPosition::Anchored {
        source,
        viewport_row: 2,
    };
    t.set_reading(position);
    let parsed = t.block(id).unwrap().markdown.parsed_lines;
    apply(
        &mut t,
        2,
        AgentEvent::AssistantDelta {
            text: " heading\n```ru".into(),
        },
    );
    assert_eq!(t.block(id).unwrap().markdown.parsed_lines - parsed, 2);
    assert!(t.lines().iter().any(|l| text(l) == "```ru"));
    apply(
        &mut t,
        3,
        AgentEvent::AssistantDelta {
            text: "st\nlet 文 = 1;\n```".into(),
        },
    );
    apply(&mut t, 4, AgentEvent::AssistantMessageCompleted);
    assert!(!t.lines().iter().any(|l| text(l).starts_with("```")));
    let grown = wrap_source_lines(t.lines(), 31);
    for before in sealed {
        let after = grown.iter().find(|r| r.source == before.source).unwrap();
        assert_eq!(before.line, after.line);
    }
    assert_eq!(transcript_viewport(&grown, 5, position, 0).1, position);
    t.upsert_entry(entry(1, "user", "A preceding message"))
        .unwrap();
    for width in [17, 31, 80] {
        let rows = wrap_source_lines(t.lines(), width);
        assert_eq!(transcript_viewport(&rows, 5, position, 0).1, position);
        let containing = rows
            .iter()
            .rev()
            .find(|r| {
                r.source.block == source.block
                    && r.source.line == source.line
                    && r.source.byte <= source.byte
            })
            .unwrap();
        assert!(presentation.is_char_boundary(containing.source.byte));
    }
    assert_eq!(t.reading(), position);
    assert_eq!(
        copy(&t, id),
        format!("{first}# Open heading\n```rust\nlet 文 = 1;\n```")
    );
}

#[test]
fn compact_read_is_one_action_row_with_exact_output_available_on_demand() {
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::ToolStarted {
            call_id: "read".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: Some(read_presentation(None)),
        },
    );
    apply(
        &mut t,
        2,
        AgentEvent::ToolArgumentsDelta {
            call_id: "read".into(),
            delta: "{\"path\":\"src/café.rs\"}".into(),
        },
    );
    let output = "Read file, lines 100–103:\n100: pub fn café() {}\n101: second captured line\n102: third captured line\n103: \tTAIL\r\n";
    apply(&mut t, 3, read_result("read", output, true));
    let id = t.calls[&("run-A".into(), "read".into())];
    let target = t.tool_target(id).unwrap();
    let visible = t.lines().iter().map(text).collect::<Vec<_>>().join("\n");
    assert_eq!(visible.trim(), "✓ Read src/café.rs");
    assert!(
        !visible.contains("Done"),
        "successful exploration has no status dashboard"
    );
    assert!(!visible.contains("pub fn café() {}"));
    assert!(!visible.contains("third captured line"));
    assert!(
        !visible.contains("file_read") && !visible.contains("duration") && !visible.contains("0ms")
    );
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target: target.clone(), source: ToolSource::Output }).unwrap(),
        ActionResult::Copy(ref raw) if raw == output)
    );
    assert!(
        matches!(t.action(TranscriptAction::InspectTool(target.clone())).unwrap(),
        ActionResult::Inspect(ref view) if view.output == output && view.arguments == "{\"path\":\"src/café.rs\"}" && view.state == ToolState::Succeeded)
    );
    t.set_tool_expanded(&target, Some(true));
    let expanded = t.lines().iter().map(text).collect::<Vec<_>>().join("\n");
    assert!(expanded.contains("100: pub fn café() {}"));
    assert!(expanded
        .lines()
        .any(|line| line.trim() == "Read file, lines 100–103:"));
    assert!(expanded
        .lines()
        .any(|line| line.trim() == "102: third captured line"));
    t.set_tool_expanded(&target, None);
    assert!(!t.lines().iter().any(|l| text(l).contains("captured line")));
}

#[test]
fn expanded_read_is_a_full_inline_inset_without_clipped_output() {
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    let output = (0..50)
        .map(|n| format!("captured line {n}\n"))
        .collect::<String>();
    apply(
        &mut t,
        1,
        AgentEvent::ToolStarted {
            call_id: "read".into(),
            name: "file_read".into(),
            target: Some("src/main.rs".into()),
            presentation_json: Some(read_presentation(Some("src/main.rs"))),
        },
    );
    apply(&mut t, 2, read_result("read", &output, true));
    let target = t
        .tool_target(t.calls[&("run-A".into(), "read".into())])
        .unwrap();
    t.focus_tool(Some(&target));
    assert!(t.toggle_tool_expanded(&target));
    let visible = t.lines().iter().map(text).collect::<Vec<_>>().join("\n");
    assert!(visible.contains("✓ Read src/main.rs"));
    assert!(visible.contains("captured line 9") && visible.contains("captured line 49"));
    assert!(!visible.contains("Output preview") && !visible.contains("more output lines"));
    assert!(matches!(
        t.lines()[0].layout,
        SourceLayout::ToolHeader { inset: true, .. }
    ));
    assert_eq!(
        visible.matches("src/main.rs").count(),
        1,
        "no repeated source header"
    );
    assert!(matches!(
        t.lines()
            .iter()
            .find(|l| text(l) == "captured line 49")
            .unwrap()
            .layout,
        SourceLayout::ToolBody { .. }
    ));
    for width in [1, 7, 16, 40, 80, 178] {
        let rows = crate::tui::views::shell::wrap_source_lines(t.lines(), width);
        assert!(
            rows.iter()
                .all(|row| row.line.width() <= usize::from(width)),
            "width {width}"
        );
    }
    let header = &t.lines()[0].line;
    assert!(
        header.style.bg.is_none() && header.spans.iter().all(|s| s.style.bg.is_none()),
        "focus cannot paint a full-width selection bar"
    );
    assert!(
        matches!(t.action(TranscriptAction::CopyTool { target: target.clone(), source: ToolSource::Output }).unwrap(), ActionResult::Copy(raw) if raw == output)
    );
    assert!(
        matches!(t.action(TranscriptAction::InspectTool(target.clone())).unwrap(), ActionResult::Inspect(view) if view.output == output)
    );
    assert!(t.toggle_tool_expanded(&target));
    assert_eq!(
        t.lines()
            .iter()
            .map(text)
            .collect::<Vec<_>>()
            .join("\n")
            .trim(),
        "✓ Read src/main.rs  Enter open · i inspect · c copy…"
    );
}

#[test]
fn compact_read_failure_and_unknown_outcomes_are_never_silent_success_rows() {
    let mut t = transcript(false);
    t.set_tool_calls(kanto_contracts::device_preferences::ToolCallView::Compressed);
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::ToolStarted {
            call_id: "read".into(),
            name: "file_read".into(),
            target: Some("private.rs".into()),
            presentation_json: Some(read_presentation(Some("private.rs"))),
        },
    );
    assert!(text(&t.lines()[0]).contains("Reading private.rs"));
    apply(&mut t, 2, read_result("read", "permission denied", false));
    let visible = t.lines().iter().map(text).collect::<Vec<_>>().join("\n");
    assert!(visible.contains("✗ Read private.rs"));
    assert!(visible.contains("permission denied"));
    let mut input = entry(90, "tool", "uncertain output");
    input.message.tool_name = Some("file_read".into());
    input.message.tool_success = None;
    input.message.tool_presentation_json = Some(read_presentation(None));
    t.upsert_entry(input).unwrap();
    t.open_runs();
    assert!(t
        .lines()
        .iter()
        .any(|line| text(line).contains("? Read file")));
}

#[test]
fn interleaved_answer_uses_the_graphical_message_boundary_and_preserves_anchors() {
    let mut t = transcript(false);
    t.bind_run(ticket(0)).unwrap();
    apply(
        &mut t,
        1,
        AgentEvent::AssistantDelta {
            text: "## Before\n".into(),
        },
    );
    let before = latest(&t, Kind::Answer);
    let anchor = t.lines()[0].anchor;
    apply(
        &mut t,
        2,
        AgentEvent::ToolStarted {
            call_id: "read".into(),
            name: "file_read".into(),
            target: Some("captured.rs".into()),
            presentation_json: None,
        },
    );
    apply(&mut t, 3, result("read", "received file text", true));
    let tool = t.calls[&("run-A".into(), "read".into())];
    apply(
        &mut t,
        4,
        AgentEvent::AssistantDelta {
            text: "## After".into(),
        },
    );
    let after = latest(&t, Kind::Answer);
    apply(&mut t, 5, AgentEvent::AssistantMessageCompleted);
    assert_eq!(before, after);
    assert_eq!(copy(&t, before), "## Before\n## After");
    let before_row = t.lines().iter().position(|l| l.anchor == anchor).unwrap();
    let tool_row = t
        .lines()
        .iter()
        .position(|l| l.anchor.block == tool.0)
        .unwrap();
    let after_row = t
        .lines()
        .iter()
        .position(|line| line.anchor.block == after.0 && text(line) == "After")
        .unwrap();
    assert!(before_row < after_row && after_row < tool_row);
    assert_eq!(text(&t.lines()[before_row]), "Before");
    assert_eq!(text(&t.lines()[after_row]), "After");
}

#[test]
fn incomplete_history_heading_settles_only_when_original_source_is_fully_received() {
    let mut t = transcript(false);
    let mut input = entry(2, "assistant", "# Hea");
    input.content_chars = 9;
    let id = t.upsert_entry(input).unwrap();
    assert_eq!(text(&t.lines()[0]), "# Hea");
    let request = t.next_content_request(id).unwrap();
    t.append_content(
        &request,
        ContentPage {
            text: "ding".into(),
            total_chars: 9,
        },
    )
    .unwrap();
    assert_eq!(text(&t.lines()[0]), "Heading");
    assert_eq!(copy(&t, id), "# Heading");
}

#[test]
fn thinking_view_decides_whether_a_thought_is_shown() {
    use kanto_contracts::device_preferences::ThinkingView;
    let shown = |view| {
        let mut t = transcript(false);
        t.set_thinking(view);
        let id = t
            .upsert_entry(entry(1, "thinking", "weighing the options"))
            .unwrap();
        let lines = t
            .lines()
            .iter()
            .filter(|line| line.anchor.block == id.0)
            .map(text)
            .collect::<Vec<_>>();
        // The view is also changed after the thought arrived.
        let mut later = transcript(false);
        later
            .upsert_entry(entry(1, "thinking", "weighing the options"))
            .unwrap();
        later.set_thinking(view);
        let after = later.lines().iter().map(text).collect::<Vec<_>>();
        assert_eq!(lines, after);
        lines
    };
    assert!(shown(ThinkingView::Full).contains(&"weighing the options".to_string()));
    assert!(!shown(ThinkingView::Compact)
        .iter()
        .any(|line| line.contains("weighing")));
    let marker = shown(ThinkingView::Compressed);
    assert!(marker.contains(&"✻ Thought".to_string()));
    assert!(!marker.iter().any(|line| line.contains("weighing")));
}

#[test]
fn full_tool_view_opens_each_call_and_enter_closes_it() {
    use kanto_contracts::device_preferences::ToolCallView;
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Full);
    let target = super::tool_cards::tool(&mut t, 1, Default::default(), "full body", true);
    assert!(t.lines().iter().any(|line| text(line) == "full body"));
    assert!(t.toggle_tool_expanded(&target));
    assert!(!t.lines().iter().any(|line| text(line) == "full body"));
}

#[test]
fn minimal_tool_view_keeps_each_call_compact_and_enter_opens_it() {
    use kanto_contracts::device_preferences::ToolCallView;
    let mut t = transcript(false);
    assert_eq!(t.tool_calls(), ToolCallView::Minimal);
    let target = super::tool_cards::tool(&mut t, 1, Default::default(), "minimal body", false);
    assert!(t
        .lines()
        .iter()
        .any(|line| text(line).contains("Enter open")
            || line.searchable_text().contains("Enter open")));
    assert!(t.lines().iter().any(|line| text(line).contains("✗")));
    assert!(t.toggle_tool_expanded(&target));
    assert!(t.lines().iter().any(|line| text(line) == "minimal body"));
}

#[test]
fn compressed_tool_view_keeps_failure_counts_and_enter_discloses_calls() {
    use kanto_contracts::device_preferences::ToolCallView;
    let mut t = transcript(false);
    t.set_tool_calls(ToolCallView::Compressed);
    let target = super::tool_cards::tool(&mut t, 1, Default::default(), "first body", false);
    super::tool_cards::tool(&mut t, 2, Default::default(), "second body", true);
    assert!(t
        .lines()
        .iter()
        .any(|line| line.searchable_text().contains("✗ 1")));
    assert!(!t
        .lines()
        .iter()
        .any(|line| line.anchor.block != target.block.0));
    assert!(t.toggle_tool_expanded(&target));
    assert!(t.lines().iter().any(|line| text(line) == "first body"));
    assert!(t
        .lines()
        .iter()
        .any(|line| line.anchor.block != target.block.0));
}

#[test]
fn changing_tool_view_clears_overrides_without_changing_sources_targets_or_reading() {
    use kanto_contracts::device_preferences::ToolCallView;
    let mut t = transcript(false);
    let target = super::tool_cards::tool(&mut t, 1, Default::default(), "exact source\n", true);
    let anchor = t.lines()[0].anchor;
    let reading = ReadingPosition::Anchored {
        source: anchor,
        viewport_row: 2,
    };
    t.set_reading(reading);
    for mode in [
        ToolCallView::Full,
        ToolCallView::Minimal,
        ToolCallView::Compressed,
    ] {
        t.set_tool_expanded(&target, Some(false));
        t.set_tool_calls(mode);
        assert_eq!(t.block(target.block).unwrap().expanded, None);
        assert_eq!(t.tool_target(target.block).unwrap(), target);
        assert_eq!(t.lines()[0].anchor, anchor);
        assert_eq!(t.reading(), reading);
        assert!(matches!(t.action(TranscriptAction::CopyTool {
            target: target.clone(), source: ToolSource::Output
        }).unwrap(), ActionResult::Copy(raw) if raw == "exact source\n"));
    }
}
