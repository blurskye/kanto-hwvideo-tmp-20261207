use super::fixture_context::provide_row_context;
use super::*;

fn render_user_text(content: &str, plan_request: bool) -> String {
    let mut dom = VirtualDom::new_with_props(
        |(content, plan_request): (String, bool)| rsx! { UserText { content, plan_request } },
        (content.into(), plan_request),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn sent_chips_keep_mentions_inline_and_quotes_above_the_message() {
    let html = render_user_text(
        "> **Quote** — Still true?\n> One line\n> and another.\n\nRead [`src/main.rs`#L2-4] with **`@Reviewer`**.",
        false,
    );
    let (context, body) = html.split_once("<p class=\"sent-text\"").unwrap();
    assert!(
        context.contains("“")
            && context.contains("One line and another.")
            && context.contains("”")
            && context.contains("Still true?"),
        "{html}"
    );
    assert_eq!(
        body.matches("<mark class=\"sent-mark\"").count(),
        2,
        "{html}"
    );
    assert!(
        body.contains("src/main.rs · L2–4") && body.contains("Reviewer"),
        "{html}"
    );
    assert!(body.contains("</mark>.</span>"), "{html}");
}

#[test]
fn plain_sent_text_keeps_its_whitespace_and_literal_markdown() {
    let html = render_user_text("Keep  spaces.\n**This stays as typed.**", true);
    assert!(!html.contains("sent-bubble"), "{html}");
    assert!(
        html.contains("/plan ") && html.contains("Keep  spaces.\n**This stays as typed.**"),
        "{html}"
    );
}

#[test]
fn completed_file_tool_has_one_semantic_header_and_exact_source_copy_action() {
    let mut dom = VirtualDom::new(|| {
        use_context_provider(crate::platform::clipboard::Clipboard::default);
        use_context_provider(|| {
            let mut state = AppState::default();
            state.chat.tool_calls = ToolCallView::Full;
            Signal::new(state)
        });
        rsx! { ToolMessage { tool: ToolCallDisplay {
            id: "actual-call".into(), name: "write_file".into(), title: "Write file".into(), target: Some("src/answer.ts".into()),
            presentation_json: Some(serde_json::to_string(&ToolPresentation {
                kind: ToolPresentationKind::Write, target: Some("src/answer.ts".into()),
                after: Some("const value: string = '中文🙂';\n".into()),
                preview_omitted: Some("Before state unavailable".into()), ..Default::default()
            }).unwrap()), arguments_json: String::new(), details: "Written".into(),
            status: ToolStatus::Succeeded, duration_ms: Some(11),
        } } }
    });
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert_eq!(
        html.matches("<header").count(),
        0,
        "embedded evidence adds no second filename header: {html}"
    );
    assert!(html.contains("Wrote src/answer.ts"), "{html}");
    assert_eq!(
        html.matches("aria-label=\"Copy written file\"").count(),
        1,
        "{html}"
    );
    assert!(
        html.contains("const value: string") && html.contains("中文🙂"),
        "{html}"
    );
    assert!(html.contains("Before state unavailable"), "{html}");
    assert!(
        !html.contains("File additions"),
        "unknown before is not an empty file: {html}"
    );
}

#[test]
fn ordinary_and_goal_chat_responses_never_infer_goal_achievement() {
    for has_goal in [false, true] {
        let mut dom = VirtualDom::new_with_props(
            |has_goal: bool| {
                use_context_provider(crate::platform::clipboard::Clipboard::default);
                let app = use_context_provider(|| {
                    let mut state = AppState::default();
                    state.chat.selected_chat = 7;
                    state.chat.goal = Some(kanto_contracts::conversations::ChatGoal {
                        chat_id: 7,
                        revision: 1,
                        value: has_goal.then(|| "An unverified goal".into()),
                    });
                    state.chat.last_run_ending = Some((
                        7,
                        crate::features::conversations::state::RunEnding::Completed,
                    ));
                    Signal::new(state)
                });
                provide_row_context(app);
                rsx! {
                    for id in [2, 4] {
                        Message {
                            app, message: ChatMessage { plan_request: false,
                                attachments: Vec::new(), id, role: MessageRole::Assistant,
                                content: format!("Ordinary response {id}"), tool: None, persisted: true,
                                reminder_names: Vec::new(),
                            },
                            show_actions: true, plan_document: false, plan_actionable: false,
                            history_epoch: 0, selected_chat: 7, fork_pending: false,
                            thinking: ThinkingView::Compact, run_active: false, page: None, page_offset: 0,
                        }
                    }
                }
            },
            has_goal,
        );
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains("Ordinary response 2") && html.contains("Ordinary response 4"),
            "{html}"
        );
        assert_eq!(
            html.matches("aria-label=\"Copy response\"").count(),
            2,
            "{html}"
        );
        assert!(!html.contains("Goal achieved"), "{html}");
    }
}

#[test]
fn full_and_folded_apply_to_new_rows_without_waiting_for_a_toggle_effect() {
    for folded in [false, true] {
        let mut dom = VirtualDom::new_with_props(
            |folded: bool| {
                use_context_provider(crate::platform::clipboard::Clipboard::default);
                use_context_provider(|| {
                    let mut state = AppState::default();
                    state.chat.tool_calls = if folded {
                        ToolCallView::Minimal
                    } else {
                        ToolCallView::Full
                    };
                    Signal::new(state)
                });
                rsx! { ToolMessage { tool: ToolCallDisplay {
                    id: "call".into(), name: "file_read".into(), title: "Read file".into(), target: Some("fixture.txt".into()),
                    presentation_json: None, arguments_json: String::new(),
                    details: (0..12).map(|n| format!("output-line-{n:02}\n")).collect::<String>(),
                    status: ToolStatus::Succeeded, duration_ms: Some(10),
                } } }
            },
            folded,
        );
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.contains("<pre"), !folded, "folded {folded}: {html}");
        assert_eq!(
            html.contains("output-line-11"),
            !folded,
            "folded {folded}: {html}"
        );
        assert!(html.contains("<svg"));
        assert_eq!(html.contains("Copy tool content"), !folded);
    }
}

#[test]
fn already_mounted_tool_rows_follow_each_global_change() {
    type Control = std::rc::Rc<std::cell::RefCell<Option<(Signal<AppState>, ScopeId)>>>;
    let control: Control = Default::default();
    let mut dom = VirtualDom::new_with_props(
        |control: Control| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            let app = use_context_provider(|| Signal::new(AppState::default()));
            use_hook(|| *control.borrow_mut() = Some((app, dioxus::core::current_scope_id())));
            rsx! { ToolMessage { tool: ToolCallDisplay {
                id: "existing".into(), name: "file_read".into(), title: "Read file".into(), target: None,
                presentation_json: None, arguments_json: String::new(),
                details: (0..12).map(|n| format!("output-line-{n:02}\n")).collect::<String>(),
                status: ToolStatus::Succeeded, duration_ms: None,
            } } }
        },
        control.clone(),
    );
    dom.rebuild_in_place();
    let (mut app, owner) = control.borrow().unwrap();
    for folded in [false, true, false] {
        dom.in_scope(owner, || {
            app.with_mut(|state| {
                state.chat.tool_calls = if folded {
                    ToolCallView::Minimal
                } else {
                    ToolCallView::Full
                };
                state.chat.tool_toggle_epoch += 1;
            })
        });
        dom.render_immediate_to_vec();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.contains("<pre"), !folded, "folded {folded}: {html}");
        assert_eq!(
            html.contains("output-line-11"),
            !folded,
            "folded {folded}: {html}"
        );
    }
}

#[test]
fn a_call_opened_by_the_reader_stays_open_when_it_is_mounted_again() {
    // The choice lives in chat state, not in the row, so closing and reopening a group keeps it.
    for (epoch, opened) in [(0, true), (1, false)] {
        let mut dom = VirtualDom::new_with_props(
            |epoch: u64| {
                use_context_provider(crate::platform::clipboard::Clipboard::default);
                use_context_provider(|| {
                    let mut state = AppState::default();
                    state.chat.tool_calls = ToolCallView::Minimal;
                    state.chat.tool_toggle_epoch = epoch;
                    state.chat.tool_overrides.insert(7, (0, true));
                    Signal::new(state)
                });
                rsx! { ToolMessage { row_id: Some(7), tool: ToolCallDisplay {
                    id: "call".into(), name: "file_read".into(), title: "Read file".into(), target: Some("fixture.txt".into()),
                    presentation_json: None, arguments_json: String::new(),
                    details: (0..12).map(|n| format!("output-line-{n:02}\n")).collect::<String>(),
                    status: ToolStatus::Succeeded, duration_ms: Some(10),
                } } }
            },
            epoch,
        );
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(
            html.contains("output-line-11"),
            opened,
            "epoch {epoch}: {html}"
        );
    }
}

fn render_file(before: &str, after: &str) -> String {
    render_file_at_width(before, after, 1024.0)
}

fn render_file_at_width(before: &str, after: &str, width: f64) -> String {
    let before = before.to_owned();
    let after = after.to_owned();
    let mut dom = VirtualDom::new_with_props(
        move |(before, after): (String, String)| {
            let size = use_signal(|| (1440.0, 844.0));
            use_context_provider(|| crate::Viewport(size.into()));
            let split = use_signal(|| width > TranscriptDiffLayout::SPLIT_BREAKPOINT);
            use_context_provider(|| TranscriptDiffLayout(split.into()));
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            use_context_provider(|| Signal::new(AppState::default()));
            rsx! { FileWriteMessage { presentation: ToolPresentation { kind: ToolPresentationKind::Write, target: Some("src/example.rs".into()), before: Some(before), after: Some(after), ..Default::default() } } }
        },
        (before, after),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn actionable_plan_renders_as_a_complete_document_with_one_execution_control() {
    let mut dom = VirtualDom::new(|| {
        use_context_provider(crate::platform::clipboard::Clipboard::default);
        let app = use_context_provider(|| Signal::new(AppState::default()));
        rsx! {
            PlanDocument {
                app,
                content: "# Plan\n\nComplete body",
                copy_content: "# Plan\n\nComplete body",
                drafting: false,
                actionable: true,
            }
        }
    });
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("data-plan-document=\"true\""));
    assert!(html.contains("Complete body"));
    assert_eq!(html.matches("data-plan-execute=\"true\"").count(), 1);
    assert!(html.contains("Execute plan"));
}

#[test]
fn plan_documents_follow_explicit_plan_requests_and_only_latest_is_actionable() {
    let message = |id, role, content: &str| ChatMessage {
        plan_request: false,
        attachments: Vec::new(),
        id,
        role,
        content: content.into(),
        persisted: true,
        tool: None,
        reminder_names: Vec::new(),
    };
    let plan_tool = |id, body: &str| ChatMessage {
        plan_request: false,
        attachments: Vec::new(),
        id,
        role: MessageRole::Tool,
        content: "Plan presented for review".into(),
        persisted: true,
        tool: Some(ToolCallDisplay {
            id: format!("call-{id}"),
            name: "propose_plan".into(),
            title: "Plan".into(),
            target: None,
            presentation_json: Some(
                serde_json::json!({"arguments": {"plan": body}, "after": body}).to_string(),
            ),
            arguments_json: String::new(),
            details: String::new(),
            status: ToolStatus::Succeeded,
            duration_ms: None,
        }),
        reminder_names: Vec::new(),
    };
    let messages = vec![
        message(1, MessageRole::User, "/plan first change"),
        plan_tool(2, "First plan"),
        message(3, MessageRole::User, "Thanks"),
        message(4, MessageRole::Assistant, "You are welcome"),
        message(5, MessageRole::User, "/plan second change"),
        message(6, MessageRole::Assistant, "Inspecting"),
        plan_tool(7, "Second plan"),
    ];
    let (documents, actionable) = classify_plan_documents(&messages);
    assert_eq!(documents, HashSet::from([2, 7]));
    assert_eq!(actionable, Some(7));
    for status in [
        ToolStatus::Failed,
        ToolStatus::Interrupted,
        ToolStatus::Cancelled,
        ToolStatus::Unknown,
        ToolStatus::Running,
    ] {
        let mut failed = plan_tool(8, "This proposal did not save");
        failed.tool.as_mut().unwrap().status = status;
        failed.content = "Could not save plan todos".into();
        assert!(plan_tool_content(&failed).is_none());
        let (documents, actionable) = classify_plan_documents(&[failed]);
        assert!(documents.is_empty());
        assert_eq!(actionable, None);
    }
}

#[test]
fn additions_and_deletions_do_not_render_an_empty_second_pane() {
    for (before, after, label) in [
        ("", "new\n", "File additions"),
        ("old\n", "", "File deletions"),
        ("one\n", "one\ntwo\n", "File additions"),
    ] {
        let html = render_file(before, after);
        assert!(html.contains(label));
        assert!(!html.contains("Side-by-side file diff"));
        assert!(html.contains("<svg"));
    }
    let html = render_file("old\n", "new\n");
    assert!(html.contains("Side-by-side file diff"));
    assert!(!html.contains("Unified file diff"));
    let html = render_file_at_width("old\n", "new\n", 640.0);
    assert!(!html.contains("Side-by-side file diff"));
    assert!(html.contains("Unified file diff"));
}

#[test]
fn unchanged_writes_show_the_file_and_empty_turns_do_not_render() {
    let html = render_file("visible unchanged content\n", "visible unchanged content\n");
    assert!(html.contains("visible unchanged content"));
    assert!(html.contains("written file"));
    assert!(!html.contains("Full file"));
    assert!(!html.contains("Side-by-side file diff"));
    for width in [640.0, 1024.0] {
        let html = render_file_at_width("", "", width);
        assert!(html.contains("Empty file · no content changes"));
        assert!(!html.contains("Side-by-side file diff"));
        assert!(!html.contains("Unified file diff"));
    }
    let messages = vec![
        ChatMessage {
            plan_request: false,
            attachments: Vec::new(),
            id: 1,
            role: MessageRole::Assistant,
            content: String::new(),
            persisted: true,
            tool: None,
            reminder_names: Vec::new(),
        },
        ChatMessage {
            plan_request: false,
            attachments: Vec::new(),
            id: 2,
            role: MessageRole::Assistant,
            content: " \n".into(),
            persisted: false,
            tool: None,
            reminder_names: Vec::new(),
        },
        ChatMessage {
            plan_request: false,
            attachments: Vec::new(),
            id: 3,
            role: MessageRole::Thinking,
            content: String::new(),
            persisted: true,
            tool: None,
            reminder_names: Vec::new(),
        },
        ChatMessage {
            plan_request: false,
            attachments: Vec::new(),
            id: 4,
            role: MessageRole::Assistant,
            content: "Done".into(),
            persisted: true,
            tool: None,
            reminder_names: Vec::new(),
        },
    ];
    let visible = visible_messages(messages);
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].content, "Done");
}

#[test]
fn unknown_before_state_still_renders_written_content_without_inventing_a_diff() {
    fn fixture() -> Element {
        use_context_provider(crate::platform::clipboard::Clipboard::default);
        use_context_provider(|| Signal::new(AppState::default()));
        rsx! { FileWriteMessage { presentation: ToolPresentation { kind:ToolPresentationKind::Write,after:Some("written text".into()),preview_omitted:Some("Before state unavailable".into()),..Default::default() } } }
    }
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("written text"));
    assert!(html.contains("Before state unavailable"));
    assert!(!html.contains("File additions"));
}

#[test]
fn every_tool_category_has_a_vector_icon() {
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
        let html = dioxus::ssr::render_element(rsx! { ToolIcon { kind } });
        assert!(html.contains("<svg") && html.contains("<path"));
        assert!(!html.contains("<script"));
    }
}

fn render_markdown(content: &str) -> String {
    dioxus::ssr::render_element(crate::components::shared::markdown::render(content))
}

#[test]
fn markdown_renders_structure_instead_of_literal_markers() {
    let html = render_markdown("## Heading\n\n**bold**\n\n- one\n- two");
    assert!(html.contains("<h2>Heading</h2>"));
    assert!(html.contains("<strong>bold</strong>"));
    assert!(html.contains("<ul>"));
}

#[test]
fn markdown_does_not_execute_raw_html_or_unsafe_links() {
    let html = render_markdown("<script>alert(1)</script> [bad](javascript:alert(1))");
    assert!(!html.contains("<script>"), "{html}");
    assert!(!html.contains("href=\"javascript:"), "{html}");
}

#[test]
fn markdown_restores_readable_whitespace_and_list_markers() {
    assert!(MARKDOWN_TW.contains("whitespace-normal"));
    assert!(MARKDOWN_TW.contains("[&_ul]:list-disc"));
    assert!(MARKDOWN_TW.contains("[&_ol]:list-decimal"));
}

/// Multi-byte reasoning past two 4096-character chunks with markers at the
/// first, middle (beyond the preview) and final positions.
fn reasoning_body() -> String {
    let mut body = String::from("THINK-FIRST ");
    body.push_str(&"思考🙂é ".repeat(1200));
    body.push_str("THINK-MIDDLE ");
    body.push_str(&"x".repeat(3000));
    body.push_str(" THINK-FINAL ");
    body.push_str(&"尾部🙂".repeat(800));
    body
}

fn render_thinking(
    content: String,
    total: u64,
    offset: u32,
    persisted: bool,
    expanded: bool,
) -> String {
    render_thought(true, content, total, offset, persisted, expanded)
}

/// One reasoning row, as the phone (`phone`) or the wide layout draws it.
fn render_thought(
    phone: bool,
    content: String,
    total: u64,
    offset: u32,
    persisted: bool,
    expanded: bool,
) -> String {
    let mut dom = VirtualDom::new_with_props(
        move |(phone, content, total, offset, persisted, expanded): (
            bool,
            String,
            u64,
            u32,
            bool,
            bool,
        )| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            if phone {
                // A phone-width viewport: the layout comes from the width.
                let size = use_signal(|| (390.0, 844.0));
                use_context_provider(|| crate::Viewport(size.into()));
                use_context_provider(|| TranscriptDiffLayout(Signal::new(false).into()));
            }
            let app = use_context_provider(|| {
                let mut state = AppState::default();
                state.chat.selected_chat = 7;
                state.chat.history.chat = 7;
                state.chat.history.entries.insert(40, (total, false));
                if offset > 0 {
                    state.chat.history.content_offsets.insert(40, offset);
                }
                state.chat.thinking = view(expanded);
                Signal::new(state)
            });
            provide_row_context(app);
            let (page, page_offset) =
                crate::features::conversations::history::page_metadata(&app.peek(), 40);
            rsx! {
                Message {
                    app,
                    message: ChatMessage { plan_request: false, attachments: Vec::new(), id: 40, role: MessageRole::Thinking, content, tool: None, persisted, reminder_names: Vec::new()  },
                    show_actions: false, plan_document: false, plan_actionable: false,
                    history_epoch: 0, selected_chat: 7, fork_pending: false,
                    thinking: view(expanded), run_active: false, page, page_offset,
                }
            }
        },
        (phone, content, total, offset, persisted, expanded),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn fully_loaded_reasoning_keeps_its_tail_and_shows_no_clipping_pager() {
    let body = reasoning_body();
    let html = render_thinking(body.clone(), body.chars().count() as u64, 0, true, true);
    assert!(html.contains("THINK-FIRST"), "{html}");
    assert!(html.contains("THINK-MIDDLE"), "{html}");
    assert!(html.contains("THINK-FINAL"), "{html}");
    assert!(
        !html.contains("Later text"),
        "a complete body is not pageable: {html}"
    );
    assert!(!html.contains("Characters "), "{html}");
    assert!(html.contains("Copy reasoning"), "{html}");
}

#[test]
fn preview_reasoning_loads_continuously_without_inventing_the_tail() {
    let body = reasoning_body();
    let total = body.chars().count() as u64;
    let preview: String = body.chars().take(4096).collect();
    let html = render_thinking(preview, total, 0, true, true);
    assert!(html.contains("THINK-FIRST"), "{html}");
    assert!(
        !html.contains("THINK-MIDDLE"),
        "preview must not invent the tail: {html}"
    );
    assert!(html.contains("Message continuation"), "{html}");
    assert!(
        !html.contains("Later text") && !html.contains("Characters "),
        "{html}"
    );
}

/// Renders the row exactly as `history::replace` leaves it: no fabricated
/// metadata or message, the refreshed state is the only input.
fn render_state(state: AppState, id: usize, expanded: bool) -> String {
    let mut dom = VirtualDom::new_with_props(
        move |(state, id, expanded): (AppState, usize, bool)| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            let size = use_signal(|| (390.0, 844.0));
            use_context_provider(|| crate::Viewport(size.into()));
            use_context_provider(|| TranscriptDiffLayout(Signal::new(false).into()));
            let app = use_context_provider(|| Signal::new(state));
            provide_row_context(app);
            let (page, page_offset) =
                crate::features::conversations::history::page_metadata(&app.peek(), id);
            let message = app
                .peek()
                .chat
                .messages
                .iter()
                .find(|message| message.id == id)
                .expect("refreshed row")
                .clone();
            rsx! {
                Message {
                    app,
                    message,
                    show_actions: false, plan_document: false, plan_actionable: false,
                    history_epoch: 0, selected_chat: 7, fork_pending: false,
                    thinking: view(expanded), run_active: false, page, page_offset,
                }
            }
        },
        (state, id, expanded),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn a_cold_canonical_preview_exposes_continuation_and_whole_reasoning_copy() {
    use kanto_contracts::conversations::transcript::{TranscriptEntry, TranscriptPage};
    let body = reasoning_body();
    let total = body.chars().count() as u64;
    let preview: String = body.chars().take(4096).collect();
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    state.chat.thinking = ThinkingView::Full;
    crate::features::conversations::history::replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![TranscriptEntry {
                signed_out: None,
                message: kanto_contracts::conversations::transcript::TranscriptMessage {
                    created_at: None,
                    reminder_prompt_names: Vec::new(),
                    sender: None,
                    steered: false,
                    bot_id: None,
                    attachments: Vec::new(),
                    id: 41,
                    chat_id: 7,
                    role: "thinking".into(),
                    content: preview.clone(),
                    tool_name: None,
                    tool_title: None,
                    tool_target: None,
                    tool_success: None,
                    tool_presentation_json: None,
                },
                content_chars: total,
                tool_call_id: None,
                presentation_deferred: false,
                usage_limit: None,
                failed_run: None,
            }],
            next_before: None,
        },
        i64::MAX,
    );
    let html = render_state(state, 41, true);
    assert!(html.contains("THINK-FIRST"), "{html}");
    assert!(
        !html.contains("THINK-MIDDLE"),
        "the preview must not invent the tail: {html}"
    );
    assert!(!html.contains("THINK-FINAL"), "{html}");
    assert!(html.contains("Message continuation"), "{html}");
    assert!(
        !html.contains("Later text") && !html.contains("Characters "),
        "{html}"
    );
    assert!(html.contains("Copy reasoning"), "{html}");
    assert!(!html.contains("Copy copies the displayed text"), "{html}");
}

fn view(expanded: bool) -> ThinkingView {
    if expanded {
        ThinkingView::Full
    } else {
        ThinkingView::Compact
    }
}

#[test]
fn reasoning_auto_disclosure_tracks_only_the_active_block_and_honors_manual_override() {
    use ThinkingView::{Compact, Compressed, Full};
    assert!(reasoning_open((Compact, None), Compact, true));
    assert!(!reasoning_open((Compact, None), Compact, false));
    assert!(!reasoning_open((Compact, Some(false)), Compact, true));
    assert!(reasoning_open((Compact, Some(true)), Compact, false));
    assert!(reasoning_open((Full, None), Full, false));
    assert!(!reasoning_open((Compressed, None), Compressed, true));
    // Shortcut change overrides existing local state; subsequent clicks
    // capture that new global value without affecting another block.
    assert!(reasoning_open((Compact, Some(false)), Full, false));
    assert!(!reasoning_open((Full, Some(true)), Compressed, true));
}

#[test]
fn collapsed_and_reopened_reasoning_keep_the_same_loaded_range() {
    let body = reasoning_body();
    let total = body.chars().count() as u64;
    let preview: String = body.chars().take(4096).collect();
    let collapsed = render_thinking(preview.clone(), total, 0, true, false);
    let expanded = render_thinking(preview, total, 0, true, true);
    assert!(
        !collapsed.contains("THINK-FIRST"),
        "closed reasoning is not mounted: {collapsed}"
    );
    assert!(expanded.contains("THINK-FIRST"), "{expanded}");
    assert!(expanded.contains("Message continuation"), "{expanded}");
    assert!(!expanded.contains("Characters "), "{expanded}");
    assert!(collapsed.contains("aria-expanded"), "{collapsed}");
    assert_ne!(
        collapsed, expanded,
        "opening the disclosure must change its rendered state"
    );
}

/// A tool row as the backend sends it. Folding reads the kind from the presentation.
fn presented_row(id: usize, name: &str, status: ToolStatus) -> (ChatMessage, bool) {
    let mut row = tool_row(id, name, status);
    let kind = match name {
        "file_read" => ToolPresentationKind::Read,
        "command_run" => ToolPresentationKind::Command,
        _ => ToolPresentationKind::Other,
    };
    if let Some(tool) = row.0.tool.as_mut() {
        tool.presentation_json = Some(
            serde_json::to_string(&ToolPresentation {
                kind,
                ..Default::default()
            })
            .unwrap(),
        );
    }
    row
}

fn tool_row(id: usize, name: &str, status: ToolStatus) -> (ChatMessage, bool) {
    (
        ChatMessage {
            plan_request: false,
            attachments: Vec::new(),
            id,
            role: MessageRole::Tool,
            content: String::new(),
            tool: Some(ToolCallDisplay {
                id: format!("call-{id}"),
                name: name.into(),
                title: name.into(),
                target: None,
                presentation_json: None,
                arguments_json: "{}".into(),
                details: String::new(),
                status,
                duration_ms: None,
            }),
            persisted: true,
            reminder_names: Vec::new(),
        },
        false,
    )
}

#[test]
fn runs_of_tool_calls_fold_and_a_clicked_run_opens() {
    let mut rows = vec![
        presented_row(1, "file_read", ToolStatus::Succeeded),
        presented_row(2, "file_read", ToolStatus::Succeeded),
        presented_row(3, "command_run", ToolStatus::Failed),
        presented_row(4, "file_read", ToolStatus::Succeeded),
    ];
    rows[3].0.role = MessageRole::Assistant;
    let mut opened = std::collections::BTreeSet::new();

    assert!(
        tool_runs(&rows, false, &opened).is_empty(),
        "full shows every call"
    );

    let folded = tool_runs(&rows, true, &opened);
    assert_eq!(
        folded[&1],
        ToolRun::Head {
            summary: "Read 2 files · ran 1 command · 1 failed".into(),
            failed: 1,
            open: false,
            running: false,
        }
    );
    assert_eq!(folded[&2], ToolRun::Member { open: false });
    assert_eq!(folded[&3], ToolRun::Member { open: false });
    assert!(!folded.contains_key(&4));

    opened.insert(1);
    let opened_run = tool_runs(&rows, true, &opened);
    assert_eq!(opened_run[&3], ToolRun::Member { open: true });
}

#[test]
fn folded_header_shows_the_summary_and_never_hides_failures() {
    let mut dom = VirtualDom::new(|| {
        let app = use_context_provider(|| Signal::new(AppState::default()));
        rsx! { ToolRunHeader { app, first_message: 1, summary: "Read 2 files · 1 failed".to_owned(), failed: 1, open: false } }
    });
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("Read 2 files"), "{html}");
    assert!(html.contains("1 failed"), "{html}");
    assert!(html.contains("aria-expanded=false"), "{html}");
}

#[test]
fn file_diff_has_real_hunks_counts_and_context_elision() {
    let before = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\neleven";
    let after = "one\nTWO\nthree\nfour\nfive\nsix\nseven\neight\nnine\nTEN\neleven";
    let rows = build_diff_rows(before, after);
    assert_eq!(
        rows.iter()
            .filter(|row| row
                .old
                .as_ref()
                .is_some_and(|cell| cell.kind == DiffKind::Remove))
            .count(),
        2
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row
                .new
                .as_ref()
                .is_some_and(|cell| cell.kind == DiffKind::Add))
            .count(),
        2
    );
    assert!(visible_diff_rows(&rows, false)
        .iter()
        .any(|row| row.skipped.is_some()));
    assert_eq!(visible_diff_rows(&rows, true), rows);
}

#[test]
fn final_newline_change_is_not_reported_as_no_change() {
    assert_eq!(build_diff_rows("line", "line\n").len(), 1);
    assert_ne!("line".ends_with('\n'), "line\n".ends_with('\n'));
}

#[test]
fn intraline_diff_preserves_unchanged_edges() {
    assert_eq!(
        intra_line_parts("let answer = 41;", Some("let answer = 42;")),
        ("let answer = 4".into(), "1".into(), ";".into())
    );
}

#[test]
fn running_tools_use_incremental_language() {
    let tool = ToolCallDisplay {
        id: "call".into(),
        name: "file_read".into(),
        title: "Read file".into(),
        target: Some("src/lib.rs".into()),
        presentation_json: None,
        arguments_json: "{\"path\":\"src/lib.rs\"".into(),
        details: String::new(),
        status: ToolStatus::Running,
        duration_ms: None,
    };
    assert_eq!(
        tool_summary(&tool, None, ToolPresentationKind::Read),
        "Reading src/lib.rs"
    );
    assert_eq!(tool_status_label(tool.status), "Running");
}

#[test]
fn durable_tool_metadata_replays_without_name_heuristics() {
    let raw = serde_json::json!({
        "version": 1,
        "kind": "fetch",
        "title": "Provider page fetch",
        "target": "https://example.com",
        "arguments": {"url":"https://example.com"},
        "duration_ms": 240
    })
    .to_string();
    let tool = ToolCallDisplay {
        id: "call".into(),
        name: "provider__opaque".into(),
        title: "opaque".into(),
        target: None,
        presentation_json: Some(raw),
        arguments_json: String::new(),
        details: "content".into(),
        status: ToolStatus::Succeeded,
        duration_ms: None,
    };
    let presentation = parse_tool_presentation(&tool).unwrap();
    assert_eq!(presentation.kind, ToolPresentationKind::Fetch);
    assert_eq!(presentation.duration_ms, Some(240));
    assert_eq!(
        tool_summary(&tool, Some(&presentation), presentation.kind),
        "Fetched https://example.com"
    );
    assert_eq!(ToolPresentationKind::Other, ToolPresentationKind::Other);
}

#[test]
fn live_assistant_prose_does_not_become_an_error() {
    let message = ChatMessage {
        plan_request: false,
        attachments: Vec::new(),
        id: 1,
        role: MessageRole::Assistant,
        content: "Agent request failed: provider unavailable".to_owned(),
        tool: None,
        persisted: false,
        reminder_names: Vec::new(),
    };
    assert!(!assistant_message_is_error(&message));
}

#[test]
fn saved_run_failures_stay_errors_after_reload() {
    let stored = kanto_contracts::conversations::transcript::TranscriptMessage {
        created_at: None,
        reminder_prompt_names: Vec::new(),
        sender: None,
        steered: false,
        bot_id: None,
        id: 9,
        chat_id: 1,
        role: "error".into(),
        content: "No route satisfies the required semantics and current capacity.".into(),
        attachments: Vec::new(),
        tool_name: None,
        tool_title: None,
        tool_target: None,
        tool_success: None,
        tool_presentation_json: None,
    };
    let message = crate::features::conversations::state::chat_message_from_store(stored, None);
    assert_eq!(message.role, MessageRole::Error);
    assert!(message.persisted && assistant_message_is_error(&message));
    let saved_reply = ChatMessage {
        plan_request: false,
        role: MessageRole::Assistant,
        ..message
    };
    assert!(!assistant_message_is_error(&saved_reply));
}

#[test]
fn a_stopped_run_is_a_note_not_an_error() {
    let message = |role: &str| {
        let stored = serde_json::from_value(serde_json::json!({
            "id": 2, "chat_id": 7, "role": role, "content": "Run cancelled."
        }))
        .unwrap();
        crate::features::conversations::state::chat_message_from_store(stored, None)
    };
    let stopped = message("error");
    assert_eq!(stopped.role, MessageRole::Stopped);
    assert!(super::stopped_note(&stopped));
    assert!(!assistant_message_is_error(&stopped));
    assert_eq!(super::stop_detail(&stopped.content), "");
    assert_eq!(
        super::stop_detail("Run cancelled.\nCheckout retained on review."),
        "Checkout retained on review."
    );
    let reply = message("assistant");
    assert_eq!(reply.role, MessageRole::Assistant);
    assert_eq!(reply.content, "Run cancelled.");
    assert!(!super::stopped_note(&reply));
}

#[test]
fn actions_only_appear_on_a_finished_final_response() {
    let message = |id, role| ChatMessage {
        plan_request: false,
        attachments: Vec::new(),
        id,
        role,
        content: "content".to_owned(),
        tool: None,
        persisted: true,
        reminder_names: Vec::new(),
    };
    let messages = vec![
        message(1, MessageRole::Assistant),
        message(2, MessageRole::Tool),
        message(3, MessageRole::Assistant),
    ];

    assert!(!show_assistant_actions(&messages, 0, false, None));
    assert!(!show_assistant_actions(&messages, 2, true, None));
    assert!(show_assistant_actions(&messages, 2, false, None));
    let history = vec![
        message(1, MessageRole::User),
        message(2, MessageRole::Assistant),
        message(3, MessageRole::User),
        message(4, MessageRole::Assistant),
    ];
    assert!(
        show_assistant_actions(&history, 1, true, Some(2)),
        "historical action rows stay mounted during the next turn"
    );
    assert!(!show_assistant_actions(&history, 3, true, Some(2)));
    let mut partial = history;
    partial[1].persisted = false;
    assert!(
        !show_assistant_actions(&partial, 1, true, Some(2)),
        "an interrupted/live fragment is not a finished historical response"
    );
}

#[test]
fn memory_results_render_as_text_without_internal_ids() {
    let mut dom = VirtualDom::new(|| {
        use_context_provider(crate::platform::clipboard::Clipboard::default);
        use_context_provider(|| {
            let mut state = AppState::default();
            state.chat.tool_calls = ToolCallView::Full;
            Signal::new(state)
        });
        rsx! { ToolMessage { tool: ToolCallDisplay {
            id: "memory-call".into(), name: "memory".into(), title: "Memory".into(), target: None,
            presentation_json: Some(serde_json::to_string(&ToolPresentation {
                kind: ToolPresentationKind::Memory, title: "Memory".into(), ..Default::default()
            }).unwrap()), arguments_json: String::new(),
            details: "mem_ab12 v1 · Preference · All my chats · top level · not pinned\n  Favourite colour\n  The user's favourite colour is **teal**.".into(),
            status: ToolStatus::Succeeded, duration_ms: Some(5),
        } } }
    });
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(
        html.contains("Favourite colour") && html.contains("<strong>teal</strong>"),
        "{html}"
    );
    assert!(!html.contains("mem_ab12"), "{html}");
}

/// A wide reasoning row under `view`, while streaming, paused or settled.
fn render_wide_thought(view: ThinkingView, run_active: bool, streaming: bool) -> String {
    let mut dom = VirtualDom::new_with_props(
        |(view, run_active, streaming): (ThinkingView, bool, bool)| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            let app = use_context_provider(|| {
                let mut state = AppState::default();
                state.chat.thinking = view;
                Signal::new(state)
            });
            provide_row_context(app);
            rsx! {
                Message {
                    app,
                    message: ChatMessage { plan_request: false, attachments: Vec::new(), id: 40, role: MessageRole::Thinking, content: "Weighing the *window* size".into(), tool: None, persisted: !run_active, reminder_names: Vec::new()  },
                    show_actions: false, plan_document: false, plan_actionable: false,
                    history_epoch: 0, selected_chat: 7, fork_pending: false,
                    thinking: view, thinking_streaming: streaming, run_active, page: None, page_offset: 0,
                }
            }
        },
        (view, run_active, streaming),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn wide_thinking_is_a_marker_and_quiet_text_by_view() {
    use ThinkingView::{Compact, Compressed, Full};
    for (view, run_active, streaming, shown) in [
        (Compressed, true, true, false),
        (Compressed, false, false, false),
        (Compact, true, true, true),
        // Answer started; the reasoning is not durable yet, but folds anyway.
        (Compact, true, false, false),
        (Compact, false, false, false),
        (Full, true, true, true),
        (Full, false, false, true),
    ] {
        let html = render_wide_thought(view, run_active, streaming);
        let label = format!("{view:?} run active {run_active} streaming {streaming}: {html}");
        assert!(html.contains("thought-marker"), "{label}");
        assert_eq!(html.contains("Thinking…"), streaming, "{label}");
        assert_eq!(html.contains(">Thought<"), !streaming, "{label}");
        assert_eq!(
            html.contains("transcript-thinking-label active"),
            streaming,
            "{label}"
        );
        assert_eq!(html.contains("thought-text"), shown, "{label}");
        assert_eq!(html.contains("thought shown"), shown, "{label}");
        assert_eq!(html.contains("aria-expanded=true"), shown, "{label}");
        // No box, no rule, no copy or action row.
        assert!(
            !html.contains("<details") && !html.contains("transcript-thinking-body"),
            "{label}"
        );
        assert!(
            !html.contains("Copy reasoning") && !html.contains("Reasoning actions"),
            "{label}"
        );
    }
    let full = render_wide_thought(Full, false, false);
    assert!(full.contains("<em>window</em>"), "{full}");
}

#[test]
fn wide_settled_long_reasoning_keeps_its_continuation() {
    let body = reasoning_body();
    let total = body.chars().count() as u64;
    let preview: String = body.chars().take(4096).collect();
    let html = render_thought(false, preview, total, 0, true, true);
    assert!(
        html.contains("thought-text") && html.contains("THINK-FIRST"),
        "{html}"
    );
    assert!(html.contains("Message continuation"), "{html}");
    assert!(!html.contains("Copy reasoning"), "{html}");
}

/// A call the script made, linked to its exec by the presentation.
fn script_row(
    id: usize,
    index: u32,
    kind: ToolPresentationKind,
    target: &str,
    status: ToolStatus,
    details: &str,
) -> (ChatMessage, bool) {
    let (mut message, show) = tool_row(id, "file_read", status);
    let tool = message.tool.as_mut().unwrap();
    tool.id = format!("exec-1:js:{index}");
    tool.name = match kind {
        ToolPresentationKind::Command => "command_run".into(),
        _ => "file_read".into(),
    };
    tool.target = Some(target.into());
    tool.details = details.into();
    tool.duration_ms = Some(100 * u64::from(index));
    tool.presentation_json = Some(
        serde_json::to_string(&ToolPresentation {
            kind,
            target: Some(target.into()),
            parent_call_id: Some("exec-1".into()),
            script_method: Some(
                match kind {
                    ToolPresentationKind::Command => "shell.execute",
                    _ => "file.read",
                }
                .into(),
            ),
            ..Default::default()
        })
        .unwrap(),
    );
    (message, show)
}

fn exec_row(id: usize, output: &str) -> (ChatMessage, bool) {
    let (mut message, show) = tool_row(id, "exec", ToolStatus::Succeeded);
    let tool = message.tool.as_mut().unwrap();
    tool.id = "exec-1".into();
    tool.duration_ms = Some(1800);
    tool.presentation_json = Some(
        serde_json::to_string(&ToolPresentation {
            kind: ToolPresentationKind::Command,
            title: "Run code".into(),
            ..Default::default()
        })
        .unwrap(),
    );
    tool.details = serde_json::json!({
        "version": 1,
        "code": "// check\nconst source = await file.read(\"a.py\");\nreturn run(\"bun test\");",
        "timeout_seconds": 1200,
        "model": { "text": output, "host_calls": 2, "failed_calls": 1 },
        "calls": [],
    })
    .to_string();
    (message, show)
}

#[test]
fn codemode_rows_follow_the_tools_or_script_view() {
    use kanto_contracts::device_preferences::CodemodeCallView;
    let rows = vec![
        script_row(
            1,
            2,
            ToolPresentationKind::Command,
            "bun test",
            ToolStatus::Failed,
            "error: boom\nat line 2",
        ),
        script_row(
            2,
            1,
            ToolPresentationKind::Read,
            "a.py",
            ToolStatus::Succeeded,
            "x",
        ),
        exec_row(3, "done"),
        tool_row(4, "exec", ToolStatus::Failed),
    ];
    let (kept, scripts) = codemode::arrange(rows.clone(), CodemodeCallView::Script);
    assert_eq!(kept.iter().map(|(m, _)| m.id).collect::<Vec<_>>(), [3, 4]);
    // Calls are listed in the order the script made them.
    assert_eq!(
        scripts[&3]
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        ["exec-1:js:1", "exec-1:js:2"]
    );
    assert!(scripts[&4].is_empty());
    let (kept, scripts) = codemode::arrange(rows, CodemodeCallView::Tools);
    // The script's own row gives way to its calls; a script that called nothing stays.
    assert_eq!(
        kept.iter().map(|(m, _)| m.id).collect::<Vec<_>>(),
        [1, 2, 4]
    );
    assert!(scripts.is_empty());
}

fn render_script(output: &str, calls: Vec<ToolCallDisplay>) -> String {
    let mut dom = VirtualDom::new_with_props(
        |(tool, calls): (ToolCallDisplay, Vec<ToolCallDisplay>)| {
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            use_context_provider(|| {
                let mut state = AppState::default();
                state.chat.tool_calls = ToolCallView::Full;
                Signal::new(state)
            });
            rsx! { codemode::CodemodeCall { tool, calls } }
        },
        (exec_row(3, output).0.tool.unwrap(), calls),
    );
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn script_view_lists_its_calls_marks_the_failed_one_and_folds_long_output() {
    let output = (1..=10)
        .map(|n| format!("out-{n:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let calls = vec![
        script_row(
            2,
            1,
            ToolPresentationKind::Read,
            "a.py",
            ToolStatus::Succeeded,
            "x",
        )
        .0
        .tool
        .unwrap(),
        script_row(
            1,
            2,
            ToolPresentationKind::Command,
            "bun test",
            ToolStatus::Failed,
            "\nerror: boom\nat line 2",
        )
        .0
        .tool
        .unwrap(),
    ];
    let html = render_script(&output, calls);
    assert!(
        html.contains("Ran a script</span><span class=\"codemode-count\">2 calls</span>"),
        "{html}"
    );
    assert!(
        html.contains("<span class=\"tool-status tool-failed\">1 failed</span>"),
        "{html}"
    );
    assert!(
        html.contains("<span class=\"tool-duration\">1.8 s</span>"),
        "{html}"
    );
    assert!(!html.contains("codemode-ok"), "{html}");
    // The script, coloured, with a copy button.
    assert!(
        html.contains("Copy script")
            && html.contains("<span class=\"syntax-keyword\">const</span>"),
        "{html}"
    );
    assert!(
        html.contains("<span class=\"syntax-comment\">// check</span>"),
        "{html}"
    );
    // Each call: mark, name, target, time, and the first line of its error.
    assert!(html.contains("<span class=\"codemode-fn\">file.read</span><span class=\"codemode-args\">a.py</span><span class=\"codemode-time\">100 ms</span>"), "{html}");
    assert!(html.contains("<li class=\"failed\">"), "{html}");
    assert!(
        html.contains("<span class=\"codemode-fn\">shell.execute</span>"),
        "{html}"
    );
    assert!(
        !html.contains(">file_read<") && !html.contains(">command_run<"),
        "{html}"
    );
    assert!(html.contains("aria-label=\"Failed\""), "{html}");
    assert!(
        html.contains("<p class=\"codemode-error\">error: boom</p>"),
        "{html}"
    );
    assert!(!html.contains("at line 2"), "{html}");
    // Output past eight lines folds.
    assert!(
        html.contains("out-08") && !html.contains("out-09"),
        "{html}"
    );
    assert!(html.contains("Show all 10 lines"), "{html}");
    // Short output shows whole, and a clean run gets the check.
    let clean = render_script(
        "4 pass, 0 fail",
        vec![script_row(
            2,
            1,
            ToolPresentationKind::Read,
            "a.py",
            ToolStatus::Succeeded,
            "x",
        )
        .0
        .tool
        .unwrap()],
    );
    assert!(
        clean.contains(">1 call<") && clean.contains("codemode-ok"),
        "{clean}"
    );
    assert!(!clean.contains("Show all"), "{clean}");
    // Without loaded call rows the audit's own list stands in (empty here).
    let fallback = render_script("ok", Vec::new());
    assert!(
        !fallback.contains("0 calls") && !fallback.contains("codemode-calls"),
        "{fallback}"
    );
}

#[test]
fn compressed_runs_cover_each_stretch_of_calls_and_count_script_calls() {
    let mut thinking = tool_row(2, "x", ToolStatus::Succeeded);
    thinking.0.role = MessageRole::Thinking;
    thinking.0.tool = None;
    let mut answer = tool_row(5, "x", ToolStatus::Succeeded);
    answer.0.role = MessageRole::Assistant;
    answer.0.tool = None;
    let rows = vec![
        presented_row(1, "file_read", ToolStatus::Succeeded),
        thinking,
        presented_row(3, "file_read", ToolStatus::Succeeded),
        presented_row(4, "command_run", ToolStatus::Failed),
        answer,
        exec_row(6, "done"),
    ];
    let mut scripts = HashMap::new();
    scripts.insert(
        6,
        vec![
            script_row(
                7,
                1,
                ToolPresentationKind::Read,
                "a.py",
                ToolStatus::Succeeded,
                "",
            )
            .0
            .tool
            .unwrap(),
            script_row(
                8,
                2,
                ToolPresentationKind::Read,
                "b.py",
                ToolStatus::Succeeded,
                "",
            )
            .0
            .tool
            .unwrap(),
        ],
    );
    let mut opened = std::collections::BTreeSet::new();
    let runs = compressed_runs(&rows, &opened, &scripts, false);
    assert_eq!(
        runs[&1],
        ToolRun::Head {
            summary: "Read 2 files, ran 1 shell command".into(),
            failed: 1,
            open: false,
            running: false
        }
    );
    assert!(
        !runs.contains_key(&2),
        "thinking stays on screen and does not end the run"
    );
    assert_eq!(runs[&3], ToolRun::Member { open: false });
    assert_eq!(runs[&4], ToolRun::Member { open: false });
    assert!(!runs.contains_key(&5));
    // A lone call is a run too; a script counts as the calls it made.
    assert_eq!(
        runs[&6],
        ToolRun::Head {
            summary: "Read 2 files".into(),
            failed: 0,
            open: false,
            running: false
        }
    );
    opened.insert(1);
    assert_eq!(
        compressed_runs(&rows, &opened, &scripts, false)[&4],
        ToolRun::Member { open: true }
    );
}

#[test]
fn wide_compressed_run_header_reads_like_the_mock() {
    let mut dom = VirtualDom::new(|| {
        let app = use_context_provider(|| Signal::new(AppState::default()));
        rsx! { ToolRunHeader { app, first_message: 1, summary: "Read 2 files, used 1 command tool".to_owned(), failed: 1, open: false } }
    });
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(
        html.contains("class=\"tool transcript-tool tool-run\""),
        "{html}"
    );
    assert!(
        html.contains("<span class=\"tool-summary\">Read 2 files, used 1 command tool</span>"),
        "{html}"
    );
    assert!(
        html.contains("<span class=\"tool-status tool-failed\">1 failed</span>"),
        "{html}"
    );
    assert!(html.contains("aria-expanded=false"), "{html}");
}

#[test]
fn script_audit_lists_calls_by_their_script_names() {
    let (mut message, _) = exec_row(3, "done");
    let tool = message.tool.as_mut().unwrap();
    tool.details = serde_json::json!({
        "version": 1,
        "code": "return shell.execute({ command: \"ls\" });",
        "model": { "text": "done" },
        "calls": [
            { "name": "command_run", "method": "shell.execute", "target": "ls", "ok": true, "duration_ms": 40 },
            { "name": "file_read", "target": "a.py", "ok": true },
        ],
    })
    .to_string();
    let script = kanto_frontend_shared::presentation::tool_views::script(tool, &[]);
    assert_eq!(
        script
            .calls
            .iter()
            .map(|call| call.name.as_str())
            .collect::<Vec<_>>(),
        ["shell.execute", "file_read"]
    );
}

/// Two settled thoughts and a live one, as the transcript lays them out.
#[test]
fn compressed_thinking_folds_every_thought() {
    let mut dom = VirtualDom::new(|| {
        use_context_provider(crate::platform::clipboard::Clipboard::default);
        let app = use_context_provider(|| {
            let mut state = AppState::default();
            state.chat.thinking = ThinkingView::Compressed;
            Signal::new(state)
        });
        provide_row_context(app);
        let thought = |id: usize, persisted: bool| ChatMessage {
            plan_request: false,
            attachments: Vec::new(),
            id,
            role: MessageRole::Thinking,
            content: format!("Reasoning block {id}"),
            tool: None,
            persisted,
            reminder_names: Vec::new(),
        };
        let answer = ChatMessage {
            plan_request: false,
            attachments: Vec::new(),
            id: 41,
            role: MessageRole::Assistant,
            content: "Between the thoughts".into(),
            tool: None,
            persisted: true,
            reminder_names: Vec::new(),
        };
        rsx! {
            for (message, live) in [(thought(40, true), false), (answer, false), (thought(42, true), false), (thought(43, false), true)] {
                Message {
                    key: "{message.id}",
                    app,
                    message,
                    show_actions: false, plan_document: false, plan_actionable: false,
                    history_epoch: 0, selected_chat: 7, fork_pending: false,
                    thinking: ThinkingView::Compressed, thinking_streaming: live, run_active: live, page: None, page_offset: 0,
                }
            }
        }
    });
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("thought-marker").count(), 3, "{html}");
    assert!(html.contains("Between the thoughts"), "{html}");
    assert!(!html.contains("thought-text"), "{html}");
    assert!(!html.contains("Reasoning block"), "{html}");
    assert!(!html.contains("aria-expanded=true"), "{html}");
}

#[test]
fn a_reminder_line_names_the_prompts_it_sent() {
    let stored: kanto_contracts::conversations::transcript::TranscriptMessage = serde_json::from_value(serde_json::json!({
        "id": 3, "chat_id": 7, "role": kanto_contracts::conversations::transcript::PROMPT_REMINDER_ROLE,
        "content": "Stay within the budget.", "reminder_prompt_names": ["Stay in budget", "Cite sources"]
    }))
    .unwrap();
    let message = crate::features::conversations::state::chat_message_from_store(stored, None);
    assert_eq!(message.role, MessageRole::Reminder);
    assert_eq!(
        reminded(&message.reminder_names),
        "Reminded: Stay in budget, Cite sources"
    );
    assert_eq!(reminded(&[]), "Reminded");
}
