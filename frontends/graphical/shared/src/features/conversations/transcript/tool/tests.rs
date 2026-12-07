use super::*;
use kanto_contracts::tools::ToolSource;

fn render_file_edits(status: ToolStatus, details: &str) -> String {
    use kanto_contracts::tools::project::{FileChange, ProjectToolDetails};
    let presentation = ToolPresentation {
        kind: ToolPresentationKind::Edit,
        title: "Edit files".into(),
        target: Some("1 file".into()),
        project_details: Some(ProjectToolDetails::FileEdits {
            files: vec![FileChange {
                kind: kanto_contracts::tools::project::FileChangeKind::Modified,
                path: "applied.rs".into(),
                before: "old_value\n".into(),
                after: "new_value\n".into(),
            }],
            omitted_files: 0,
        }),
        ..Default::default()
    };
    let mut dom = VirtualDom::new_with_props(
        |(presentation, status, details): (ToolPresentation, ToolStatus, String)| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            use_context_provider(|| {
                let mut state = AppState::default();
                state.chat.tool_calls = ToolCallView::Full;
                Signal::new(state)
            });
            rsx! { ToolMessage { tool: ToolCallDisplay {
                id:"partial".into(), name:"file_patch".into(), title:"Edit files".into(), target:Some("1 file".into()),
                presentation_json:Some(serde_json::to_string(&presentation).unwrap()), arguments_json:String::new(),
                details, status, duration_ms:Some(4),
            } } }
        },
        (presentation, status, details.to_owned()),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn partial_edit_results_render_only_confirmed_diffs_and_keep_the_error() {
    let html = render_file_edits(
        ToolStatus::Failed,
        "second.rs changed externally; remaining files skipped",
    );
    assert!(
        html.contains("applied.rs")
            && html.contains(">old<")
            && html.contains(">new<")
            && html.contains("_value"),
        "{html}"
    );
    assert!(html.contains("second.rs changed externally"));
    assert!(html.contains("text-kanto-danger"));
    assert!(!html.contains(">Failed</span>"));
}

#[test]
fn successful_edits_show_diffs_without_repeating_them_as_text() {
    let html = render_file_edits(ToolStatus::Succeeded, "Updated applied.rs:\n1: new_value");
    assert!(
        html.contains("applied.rs") && html.contains("_value"),
        "{html}"
    );
    assert!(!html.contains("Updated applied.rs:"), "{html}");
    assert!(!html.contains("Applied file changes"), "{html}");
}

#[test]
fn command_status_uses_backend_metadata_not_words_in_output() {
    let metadata = serde_json::json!({"version":1,"kind":"command","title":"Run command","arguments":{},"project_details":{
        "type":"command","scope":"kanto-command-fixture.scope","status":"cancelled","exit_code":null,"signal":9,
        "stdout_bytes":0,"stderr_bytes":0,"output_lossy":false,"output_truncated":false,"cleanup_confirmed":true
    }}).to_string();
    assert_eq!(
        ToolStatus::command_result(false, Some(&metadata)),
        ToolStatus::Cancelled
    );
    assert_eq!(ToolStatus::command_result(false, None), ToolStatus::Failed);
    assert_eq!(
        ToolStatus::command_result(true, None),
        ToolStatus::Succeeded
    );
}

fn raw_body() -> String {
    (0..40).map(|n| format!("raw-line-{n:02}\n")).collect()
}

fn render(
    expanded: bool,
    kind: ToolPresentationKind,
    sources: Option<ToolSources>,
    failed: bool,
    offset: u32,
) -> String {
    let mut dom = VirtualDom::new_with_props(
        |(expanded, kind, sources, failed, offset): (
            bool,
            ToolPresentationKind,
            Option<ToolSources>,
            bool,
            u32,
        )| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            // The phone row: compact summary, error preview and the first links.
            let size = use_signal(|| (390.0, 844.0));
            use_context_provider(|| crate::Viewport(size.into()));
            // A narrow column: diffs stay unified.
            use_context_provider(|| {
                crate::features::conversations::transcript::TranscriptDiffLayout(
                    Signal::new(false).into(),
                )
            });
            let app = use_context_provider(|| {
                let mut state = AppState::default();
                state.chat.tool_calls = if expanded {
                    ToolCallView::Full
                } else {
                    ToolCallView::Minimal
                };
                state.chat.selected_chat = 1;
                state.chat.history.chat = 1;
                state.chat.history.entries.insert(42, (9000, false));
                state.chat.history.content_offsets.insert(42, offset);
                Signal::new(state)
            });
            let (page, page_offset) =
                crate::features::conversations::history::page_metadata(&app.peek(), 42);
            let presentation = ToolPresentation {
                kind,
                title: "Actual tool title".into(),
                target: Some("real-target".into()),
                search_query: (kind == ToolPresentationKind::Search)
                    .then(|| "  full  exact tool-call query  ".into()),
                sources,
                ..Default::default()
            };
            rsx! { ToolMessage { message_id: Some(42), page, page_offset, tool: ToolCallDisplay {
                id: "result".into(), name: "provider__real_tool".into(), title:"Actual tool title".into(), target:Some("real-target".into()),
                presentation_json: Some(serde_json::to_string(&presentation).unwrap()), arguments_json:String::new(),
                details: if failed { "Permission denied by backend".into() } else { raw_body() },
                status:if failed { ToolStatus::Failed } else { ToolStatus::Succeeded }, duration_ms:None,
            } } }
        },
        (expanded, kind, sources, failed, offset),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn every_kind_folds_to_a_summary_and_opens_to_full_details_and_keeps_failures_visible() {
    for kind in [
        ToolPresentationKind::Read,
        ToolPresentationKind::List,
        ToolPresentationKind::Search,
        ToolPresentationKind::Fetch,
        ToolPresentationKind::Command,
        ToolPresentationKind::Delegate,
        ToolPresentationKind::Memory,
        ToolPresentationKind::Todo,
        ToolPresentationKind::Edit,
        ToolPresentationKind::Write,
        ToolPresentationKind::Other,
    ] {
        for expanded in [false, true] {
            let html = render(expanded, kind, None, false, 0);
            assert!(html.contains("<svg"));
            assert_eq!(
                html.contains("Later text"),
                expanded,
                "{kind:?} {expanded}: {html}"
            );
            assert!(!html.contains("lines omitted"));
            if !expanded {
                assert!(!html.contains("<pre"));
                assert!(!html.contains("raw-line-00"));
                assert!(!html.contains("Copy tool content"));
            }
            let failed = render(expanded, kind, None, true, 0);
            assert!(failed.contains("text-kanto-danger"), "{failed}");
            assert!(!failed.contains(">Failed</span>"), "{failed}");
            assert_eq!(
                failed.contains("Permission denied by backend"),
                expanded,
                "{failed}"
            );
        }
    }
}

#[test]
fn compact_search_has_real_links_while_expanded_has_intact_result_records() {
    let sources = ToolSources {
        links: (0..20)
            .map(|n| ToolSource {
                title: format!("Returned title {n:02}"),
                url: format!("https://example.com/returned/{n:02}"),
                excerpt: Some(format!("Actual excerpt {n:02}")),
            })
            .collect(),
        more: false,
    };
    for expanded in [false, true] {
        let html = render(
            expanded,
            ToolPresentationKind::Search,
            Some(sources.clone()),
            false,
            0,
        );
        assert_eq!(
            html.matches("href=\"https://example.com/returned/").count(),
            if expanded { 20 } else { 4 }
        );
        assert_eq!(html.contains("Actual excerpt 19"), expanded);
        assert_eq!(html.contains("+16 returned links"), !expanded);
        assert!(!html.contains("Visited"));
        assert!(!html.contains("Part 1 of"));
        if expanded {
            assert!(
                html.contains("raw-line-39"),
                "No second eight-line clipping inside a text chunk"
            );
            assert!(html.contains("Raw output"));
        }
    }
}

#[test]
fn file_search_shows_its_pattern_instead_of_a_missing_query() {
    let tool = ToolCallDisplay {
        id: "grep".into(),
        name: "grep".into(),
        title: "Search files".into(),
        target: Some("fn main".into()),
        presentation_json: None,
        arguments_json: String::new(),
        details: String::new(),
        status: ToolStatus::Succeeded,
        duration_ms: None,
    };
    let presentation = ToolPresentation {
        kind: ToolPresentationKind::Search,
        title: "Search files".into(),
        target: Some("fn main".into()),
        ..Default::default()
    };
    assert_eq!(
        crate::features::tool_message::tool_summary(
            &tool,
            Some(&presentation),
            ToolPresentationKind::Search
        ),
        "Search “fn main”"
    );
}

#[test]
fn glob_rows_say_how_many_files_they_found() {
    let glob = |details: &str, status: ToolStatus| ToolCallDisplay {
        id: "glob".into(),
        name: "glob".into(),
        title: "List".into(),
        target: Some("**/*.rs".into()),
        presentation_json: None,
        arguments_json: String::new(),
        details: details.into(),
        status,
        duration_ms: None,
    };
    let summary = |tool: &ToolCallDisplay| {
        crate::features::tool_message::tool_summary(tool, None, ToolPresentationKind::List)
    };
    let ok = ToolStatus::Succeeded;
    assert_eq!(
        summary(&glob("src/main.rs\nsrc/lib.rs", ok)),
        "Found 2 files · **/*.rs"
    );
    assert_eq!(summary(&glob("src/main.rs", ok)), "Found 1 file · **/*.rs");
    assert_eq!(
        summary(&glob(
            "a.rs\n[Results truncated; narrow path or pattern.]",
            ok
        )),
        "Found 1+ files · **/*.rs"
    );
    assert_eq!(
        summary(&glob("No files matched \"**/*.rs\" under ..", ok)),
        "Found no files · **/*.rs"
    );
    for (details, offset) in [("src/main.rs\nsrc/partial", 0), ("tail.rs\nother.rs", 4096)] {
        assert_eq!(
            paged_summary(
                &glob(details, ok),
                None,
                ToolPresentationKind::List,
                Some((9000, true)),
                offset
            ),
            "Found **/*.rs"
        );
    }
    assert_eq!(summary(&glob("", ToolStatus::Running)), "Finding **/*.rs");
    assert_eq!(summary(&glob("denied", ToolStatus::Failed)), "List **/*.rs");
}

#[test]
fn search_keeps_the_full_query_and_compact_unicode_snippets_expand() {
    let html = render(false, ToolPresentationKind::Search, None, false, 0);
    assert!(
        html.contains("Search “  full  exact tool-call query  ”"),
        "{html}"
    );
    assert!(html.contains("whitespace-pre-wrap"));
    let excerpt = "界".repeat(150);
    assert_eq!(compact_excerpt(&excerpt), format!("{}…", "界".repeat(120)));
    let sources = Some(ToolSources {
        links: vec![ToolSource {
            title: "Result".into(),
            url: "https://example.com/result".into(),
            excerpt: Some(excerpt.clone()),
        }],
        more: false,
    });
    let compact = render(
        false,
        ToolPresentationKind::Search,
        sources.clone(),
        false,
        0,
    );
    assert!(compact.contains(&compact_excerpt(&excerpt)));
    assert!(!compact.contains(&excerpt));
    assert!(render(true, ToolPresentationKind::Search, sources, false, 0).contains(&excerpt));
}

#[test]
fn remounted_raw_pager_labels_the_content_offset_not_part_one() {
    let html = render(true, ToolPresentationKind::Read, None, false, 4096);
    assert!(
        html.contains(&format!(
            "Characters 4097–{} of 9000",
            4096 + raw_body().chars().count()
        )),
        "{html}"
    );
    assert!(html.contains("Copy copies the displayed text"));
    assert!(!html.contains("Characters 1–"));
}

#[test]
fn links_are_inert_for_unsafe_schemes_and_escape_returned_markup() {
    for bad in [
        "javascript:alert(1)",
        "data:text/html,hi",
        "https://user:secret@example.com",
        "https://",
        "https://example.com\n",
        "https://example.com\\@evil.example",
    ] {
        assert!(!safe_source(bad));
    }
    let sources = ToolSources {
        links: vec![ToolSource {
            title: "<script>not executable</script>".into(),
            url: "javascript:alert(1)".into(),
            excerpt: None,
        }],
        more: false,
    };
    let html = render(true, ToolPresentationKind::Search, Some(sources), false, 0);
    assert!(!html.contains("href=\"javascript:"));
    assert!(!html.contains("<script>"));
    assert!(
        html.contains("&#60;script&#62;not executable&#60;/script&#62;"),
        "{html}"
    );
}

#[test]
fn stored_files_show_as_attachment_tiles() {
    use kanto_contracts::{attachments::StoredAttachment, tools::project::ProjectToolDetails};
    let render = |expanded: bool| {
        let presentation = ToolPresentation {
            kind: ToolPresentationKind::Other,
            title: "Generate media".into(),
            project_details: Some(ProjectToolDetails::Attachments {
                files: vec![StoredAttachment {
                    id: "generated-1".into(),
                    name: "generated-image.png".into(),
                    content_type: "image/png".into(),
                    size: 1234,
                }],
            }),
            ..Default::default()
        };
        let mut dom = VirtualDom::new_with_props(
            |(expanded, presentation): (bool, ToolPresentation)| {
                use_context_provider(crate::platform::clipboard::Clipboard::default);
                use_context_provider(|| {
                    let mut state = AppState::default();
                    state.chat.tool_calls = if expanded {
                        ToolCallView::Full
                    } else {
                        ToolCallView::Minimal
                    };
                    Signal::new(state)
                });
                rsx! { ToolMessage { message_id: Some(42), tool: ToolCallDisplay {
                    id:"media".into(), name:"generate_media".into(), title:"Generate media".into(), target:None,
                    presentation_json:Some(serde_json::to_string(&presentation).unwrap()), arguments_json:String::new(),
                    details:r#"{"attachment_id":"generated-1","kind":"image","model":"abc"}"#.into(),
                    status:ToolStatus::Succeeded, duration_ms:None,
                } } }
            },
            (expanded, presentation),
        );
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    };
    for expanded in [false, true] {
        let html = render(expanded);
        assert!(html.contains("message-attachment-strip"), "{html}");
        assert!(html.contains("generated-image.png"), "{html}");
    }
}

fn render_stored(name: &str, presentation: &ToolPresentation, status: ToolStatus) -> String {
    let mut dom = VirtualDom::new_with_props(
        |(name, json, status): (String, String, ToolStatus)| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            // The phone row, in a narrow column: diffs stay unified.
            let size = use_signal(|| (390.0, 844.0));
            use_context_provider(|| crate::Viewport(size.into()));
            use_context_provider(|| {
                crate::features::conversations::transcript::TranscriptDiffLayout(
                    Signal::new(false).into(),
                )
            });
            use_context_provider(|| Signal::new(AppState::default()));
            rsx! { ToolMessage { tool: ToolCallDisplay {
                id:"call".into(), name:name.clone(), title:"Show".into(), target:None,
                presentation_json:Some(json), arguments_json:String::new(),
                details:if status == ToolStatus::Interrupted { "Daemon interrupted while waiting".into() } else { String::new() }, status, duration_ms:None,
            } } }
        },
        (
            name.to_owned(),
            serde_json::to_string(presentation).unwrap(),
            status,
        ),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn a_stored_display_piece_redraws_as_a_card_not_a_tool_row() {
    let presentation: ToolPresentation = serde_json::from_value(serde_json::json!({
        "version":1,"kind":"other","title":"Table","arguments":{},
        "piece":{"kind":"table","columns":["Name","Qty"],"rows":[["Apple","3"]]}
    }))
    .unwrap();
    let html = render_stored("show", &presentation, ToolStatus::Succeeded);
    assert!(html.contains("<table") && html.contains("Apple"), "{html}");
    assert!(!html.contains("tool-disclosure"), "{html}");
}

#[test]
fn a_refused_display_piece_keeps_its_failed_tool_row() {
    let presentation: ToolPresentation = serde_json::from_value(serde_json::json!({
        "version":1,"kind":"other","title":"Table","arguments":{},
        "piece":{"kind":"table","columns":["Name"],"rows":[["Apple"]]}
    }))
    .unwrap();
    let html = render_stored("show", &presentation, ToolStatus::Failed);
    assert!(
        html.contains("tool-disclosure") && !html.contains("<table"),
        "{html}"
    );
}

#[test]
fn an_answered_form_redraws_with_its_title_and_answers() {
    let presentation: ToolPresentation = serde_json::from_value(serde_json::json!({
        "version":1,"kind":"other","title":"Form","arguments":{},
        "piece":{"kind":"form","title":"Sign up","fields":[{"label":"Name","type":"text"}]},
        "question":{"id":"q","run_id":"r","chat_id":1,"tool_call_id":"call","created_at":1,
            "status":"answered","answers":[["Ada"]],"questions":[{"question":"Name","kind":"text"}]}
    }))
    .unwrap();
    let html = render_stored("show", &presentation, ToolStatus::Succeeded);
    assert!(
        html.contains("Sign up") && html.contains("Name") && html.contains("Ada"),
        "{html}"
    );
    assert!(!html.contains("<input"), "{html}");
    let mut closed = presentation;
    closed.question.as_mut().unwrap().status =
        kanto_contracts::runs::questions::QuestionStatus::Cancelled;
    let interrupted = render_stored("show", &closed, ToolStatus::Interrupted);
    assert!(interrupted.contains("Question closed."), "{interrupted}");
    assert!(
        interrupted.contains("Daemon interrupted while waiting"),
        "{interrupted}"
    );
    assert!(!interrupted.contains("user stopped"), "{interrupted}");
}

/// One read call in the wide layout under the given tool view.
fn render_wide(view: ToolCallView, status: ToolStatus, opened: Option<bool>) -> String {
    let mut dom = VirtualDom::new_with_props(
        |(view, status, opened): (ToolCallView, ToolStatus, Option<bool>)| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            use_context_provider(|| {
                let mut state = AppState::default();
                state.chat.tool_calls = view;
                if let Some(open) = opened {
                    state
                        .chat
                        .tool_overrides
                        .insert(7, (state.chat.tool_toggle_epoch, open));
                }
                Signal::new(state)
            });
            let presentation = ToolPresentation {
                kind: ToolPresentationKind::Read,
                title: "Read".into(),
                target: Some("src/lib.rs".into()),
                ..Default::default()
            };
            rsx! { ToolMessage { row_id: Some(7), tool: ToolCallDisplay {
                id: "read".into(), name: "file_read".into(), title: "Read".into(), target: Some("src/lib.rs".into()),
                presentation_json: Some(serde_json::to_string(&presentation).unwrap()), arguments_json: String::new(),
                details: if status == ToolStatus::Failed { "No such file\nsecond line".into() } else { raw_body() },
                status, duration_ms: Some(1400),
            } } }
        },
        (view, status, opened),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn wide_tool_calls_show_full_minimal_or_compressed() {
    // Full: header with status and chevron, and the body open.
    let full = render_wide(ToolCallView::Full, ToolStatus::Succeeded, None);
    assert!(full.contains("class=\"tool transcript-tool\""), "{full}");
    assert!(
        full.contains("Read <span class=\"tool-target\">src/lib.rs</span>"),
        "{full}"
    );
    assert!(
        full.contains("<span class=\"tool-status\">Done</span>"),
        "{full}"
    );
    assert!(!full.contains("tool-duration"), "{full}");
    assert!(
        full.contains("tool-body") && full.contains("raw-line-39"),
        "{full}"
    );
    assert!(!full.contains("tool-disclosure"), "{full}");
    // Minimal and Compressed: one header row of icon and summary; the body stays closed.
    for view in [ToolCallView::Minimal, ToolCallView::Compressed] {
        let row = render_wide(view, ToolStatus::Succeeded, None);
        assert!(
            row.contains("class=\"tool transcript-tool minimal\""),
            "{row}"
        );
        assert!(row.contains("tool-target"), "{row}");
        assert!(
            !row.contains("tool-status") && !row.contains("tool-duration"),
            "{row}"
        );
        assert!(
            !row.contains("raw-line-00") && !row.contains("tool-body"),
            "{row}"
        );
        assert!(row.contains("aria-expanded=false"), "{row}");
        // A failure only marks the row; the error appears after opening.
        let failed = render_wide(view, ToolStatus::Failed, None);
        assert!(!failed.contains("<span class=\"tool-status"), "{failed}");
        assert!(failed.contains("tool-icon tool-failed"), "{failed}");
        assert!(!failed.contains("No such file"), "{failed}");
        // A click opens that one call in full.
        let opened = render_wide(view, ToolStatus::Succeeded, Some(true));
        assert!(
            opened.contains("class=\"tool transcript-tool\""),
            "{opened}"
        );
        assert!(
            opened.contains("raw-line-39") && !opened.contains("tool-duration"),
            "{opened}"
        );
    }
    // In Full, a click folds that one call back to a header row.
    let folded = render_wide(ToolCallView::Full, ToolStatus::Succeeded, Some(false));
    assert!(
        folded.contains("transcript-tool minimal") && !folded.contains("raw-line-00"),
        "{folded}"
    );
    // A running call spins instead of showing its kind.
    let running = render_wide(ToolCallView::Minimal, ToolStatus::Running, None);
    assert!(
        running.contains("tool-icon tool-spinner") && running.contains("Reading"),
        "{running}"
    );
}

/// One wide row in Full view.
fn render_wide_full(tool: ToolCallDisplay) -> String {
    let mut dom = VirtualDom::new_with_props(
        |tool: ToolCallDisplay| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            use_context_provider(|| {
                let mut state = AppState::default();
                state.chat.tool_calls = ToolCallView::Full;
                Signal::new(state)
            });
            rsx! { ToolMessage { tool } }
        },
        tool,
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

fn presented_call(name: &str, presentation: &ToolPresentation, details: String) -> ToolCallDisplay {
    ToolCallDisplay {
        id: format!("{name}-1"),
        name: name.into(),
        title: presentation.title.clone(),
        target: presentation.target.clone(),
        presentation_json: Some(serde_json::to_string(presentation).unwrap()),
        arguments_json: String::new(),
        details,
        status: ToolStatus::Succeeded,
        duration_ms: Some(120),
    }
}

#[test]
fn full_command_view_shows_what_the_command_printed() {
    use kanto_contracts::tools::project::{CommandOutcome, CommandStatus, ProjectToolDetails};
    let stdout = "a1b2c3 Add the guard\nd4e5f6 Test it\n";
    let outcome = CommandOutcome {
        scope: "kanto-command-fixture.scope".into(),
        status: CommandStatus::Exited,
        exit_code: Some(0),
        signal: None,
        stdout_bytes: stdout.len() as u64,
        stderr_bytes: 0,
        output_lossy: false,
        output_truncated: false,
        cleanup_confirmed: true,
    };
    let details = format!(
        "{}\n{}\nstdout:\n{stdout}\nstderr:\n",
        serde_json::to_string(&outcome).unwrap(),
        kanto_frontend_shared::presentation::tool_output::SETTLED_NOTE
    );
    let presentation = ToolPresentation {
        kind: ToolPresentationKind::Command,
        title: "Run command".into(),
        target: Some("git log --oneline -2".into()),
        project_details: Some(ProjectToolDetails::Command(outcome)),
        ..Default::default()
    };
    let html = render_wide_full(presented_call("command_run", &presentation, details));
    assert!(
        html.contains("a1b2c3 Add the guard") && html.contains("d4e5f6 Test it"),
        "{html}"
    );
    assert!(!html.contains("kanto-command-fixture"), "{html}");
    assert!(!html.contains("cleanup_confirmed"), "{html}");
    assert!(!html.contains("Process tree settled"), "{html}");
    assert!(!html.contains("stdout:"), "{html}");
}

#[test]
fn full_read_view_is_a_file_card_with_line_numbers() {
    let presentation = ToolPresentation {
        kind: ToolPresentationKind::Read,
        title: "Read file".into(),
        target: Some("docs/notes.md".into()),
        ..Default::default()
    };
    let html = render_wide_full(presented_call(
        "file_read",
        &presentation,
        "Read file, lines 1-3. EOF.\n1: # Notes\n2: \n3: last line".into(),
    ));
    assert!(!html.contains("Read file, lines"), "{html}");
    assert!(
        html.contains(
            "<span class=\"transcript-read-name\" title=\"docs/notes.md\">notes.md</span>"
        ),
        "{html}"
    );
    assert!(html.contains("Copy exact source"), "{html}");
    for line in 1..=3 {
        assert!(
            html.contains(&format!("aria-hidden=true>{line}</span>"))
                || html.contains(&format!("aria-hidden=\"true\">{line}</span>")),
            "{line}: {html}"
        );
    }
    assert!(
        html.contains("<code># Notes</code>") && html.contains("<code>last line</code>"),
        "{html}"
    );
}

#[test]
fn attachment_text_that_looks_like_a_file_read_stays_raw() {
    let presentation = ToolPresentation {
        kind: ToolPresentationKind::Read,
        title: "Read attachment".into(),
        target: Some("notes.txt".into()),
        ..Default::default()
    };
    let output = "Read file, lines 1-2. EOF.\n1: first\n2: last";
    use crate::platform::clipboard::Clipboard;
    use dioxus::core::Mutation;
    use dioxus::html::{PlatformEventData, SerializedMouseData};
    use std::{cell::RefCell, rc::Rc};

    let tool = presented_call("read_attachment", &presentation, output.into());
    let html = render_wide_full(tool.clone());
    assert!(html.contains(output), "{html}");
    assert!(html.contains("Copy tool content"), "{html}");
    assert!(!html.contains("Copy exact source"), "{html}");

    let copied = Rc::new(RefCell::new(Vec::new()));
    let mut dom = VirtualDom::new_with_props(
        |(tool, clipboard): (ToolCallDisplay, Clipboard)| {
            use_context_provider(|| clipboard);
            rsx! { ToolOutput { tool } }
        },
        (tool, Clipboard::recording(copied.clone())),
    );
    let initial = dom.rebuild_to_vec();
    let button = initial
        .edits
        .iter()
        .find_map(|edit| match edit {
            Mutation::NewEventListener { name, id } if name == "click" => Some(*id),
            _ => None,
        })
        .expect("raw output exposes a copy action");
    let _converter =
        crate::install_test_event_converter(dioxus::html::SerializedHtmlEventConverter);
    let event: Rc<dyn std::any::Any> = Rc::new(PlatformEventData::new(Box::new(
        SerializedMouseData::default(),
    )));
    dom.runtime()
        .handle_event("click", Event::new(event, true), button);
    dom.render_immediate_to_vec();
    assert_eq!(copied.borrow().as_slice(), [output]);
}

#[test]
fn spawned_agent_rows_hide_unknown_agent_ids_and_open_in_the_panel() {
    let presentation = ToolPresentation {
        kind: ToolPresentationKind::Delegate,
        title: "Start subagent".into(),
        target: Some("atlas-internal".into()),
        arguments: serde_json::json!({
            "agent_id": "atlas-internal",
            "task": "Compare the source evidence\nThen report back.",
            "background": true,
        }),
        project_details: Some(
            kanto_contracts::tools::project::ProjectToolDetails::StartedWorker {
                run_id: "run-7".into(),
            },
        ),
        ..Default::default()
    };
    let details = serde_json::json!({"run_id": "run-7", "agent_id": "atlas-internal", "status": "running", "delivery": "notify"})
        .to_string();
    let html = render_wide_full(presented_call("subagent_start", &presentation, details));
    assert!(html.contains("agent-lead"), "{html}");
    assert!(html.contains("agent-transcript-role"), "{html}");
    assert!(html.contains(" · Compare the source evidence"), "{html}");
    assert!(!html.contains("Spawned agent"), "{html}");
    assert!(
        !html.contains("Then report back") && !html.contains("atlas-internal"),
        "{html}"
    );
    assert!(html.contains("tool-open"), "{html}");
    assert!(!html.contains("Delegat"), "{html}");
    let mut failed = presented_call(
        "subagent_start",
        &presentation,
        "Worker failed; inspect retained results.".into(),
    );
    failed.status = ToolStatus::Failed;
    let html = render_wide_full(failed);
    assert!(html.contains("tool-open"), "{html}");
    assert!(
        html.contains("Worker failed; inspect retained results."),
        "{html}"
    );

    // A refusal before admission has no worker to open.
    let mut refused = presented_call(
        "subagent_start",
        &ToolPresentation {
            project_details: None,
            ..presentation
        },
        "Unknown agent Atlas".into(),
    );
    refused.status = ToolStatus::Failed;
    let html = render_wide_full(refused);
    assert!(
        !html.contains("tool-open") && !html.contains("work-note"),
        "{html}"
    );
    assert!(html.contains("Unknown agent Atlas"), "{html}");
}
