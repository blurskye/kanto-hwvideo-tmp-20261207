use super::*;
use crossterm::event::{KeyEvent, KeyEventKind};
use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget};
use ratatui::{backend::TestBackend, Terminal};
use std::{cell::RefCell, future::Future};

#[derive(Default)]
struct Backend {
    calls: RefCell<Vec<&'static str>>,
    result: RefCell<Option<LanguageResult>>,
}
impl LanguageConnection for Backend {
    async fn trusted_language_servers(&self) -> Result<Vec<TrustedServerView>, ClientError> {
        panic!("backend resolves server")
    }
    async fn known_language_servers(
        &self,
    ) -> Result<Vec<kanto_contracts::lsp::KnownLspServer>, ClientError> {
        panic!("backend resolves server")
    }
    async fn register_language_server(
        &self,
        _server: kanto_contracts::lsp::LspServerConfig,
    ) -> Result<(), ClientError> {
        Err(ClientError::Incompatible)
    }
    async fn open_language_document(&self, r: OpenDocument) -> Result<DocumentOpened, ClientError> {
        self.calls.borrow_mut().push("open");
        Ok(DocumentOpened {
            document: DocumentVersion {
                scope: r.scope,
                document_id: r.path,
                revision: r.revision,
            },
            syntax: SyntaxSupport::TreeSitter,
        })
    }
    async fn change_language_document(
        &self,
        r: ChangeDocument,
    ) -> Result<DocumentVersion, ClientError> {
        self.calls.borrow_mut().push("change");
        Ok(DocumentVersion {
            revision: r.next_revision,
            ..r.document
        })
    }
    async fn project_syntax(&self, r: SyntaxRequest) -> Result<SyntaxView, ClientError> {
        self.calls.borrow_mut().push("syntax");
        Ok(SyntaxView {
            document: r.document,
            queried_range: r.range,
            support: SyntaxSupport::TreeSitter,
            highlights: vec![],
            folds: vec![],
        })
    }
    async fn project_language_operation(
        &self,
        r: OperationRequest,
    ) -> Result<OperationReply, ClientError> {
        self.calls.borrow_mut().push("lsp");
        assert!(r.server_id.is_empty());
        Ok(OperationReply {
            document: r.document,
            request_id: r.request_id,
            result: self.result.borrow_mut().take().expect("scripted result"),
        })
    }
    async fn validate_language_edits(
        &self,
        r: ValidateEdits,
    ) -> Result<Vec<BufferEditProposal>, ClientError> {
        self.calls.borrow_mut().push("validate");
        Ok(r.proposals)
    }
    async fn close_language_document(&self, _: DocumentVersion) -> Result<(), ClientError> {
        self.calls.borrow_mut().push("close");
        Ok(())
    }
    async fn cancel_language_request(&self, _: CancelLanguageRequest) -> Result<(), ClientError> {
        panic!("dismissal is not claimed cancellation")
    }
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(value) => value,
        _ => panic!("fixture must be ready"),
    }
}
fn buffer(source: &str) -> Buffer {
    Buffer::open(FileSnapshot {
        target: FileTarget {
            project_directory_id: "project".into(),
            path: "src/猫.py".into(),
        },
        revision: FileRevision("ab".repeat(32)),
        content: source.into(),
    })
    .unwrap()
}
fn scope() -> LanguageScope {
    LanguageScope {
        runtime_id: "runtime".into(),
        project_directory_id: "project".into(),
        client_epoch: "principal-session:7".into(),
        chat_id: Some(7),
    }
}
fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}
fn paint(
    state: &LanguageState,
    buffer: &Buffer,
    width: u16,
    height: u16,
) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            draw_language(frame, area, state, buffer, true);
        })
        .unwrap();
    terminal.backend().buffer().clone()
}
fn text(state: &LanguageState, buffer: &Buffer) -> String {
    paint(state, buffer, 100, 18)
        .content
        .iter()
        .map(|c| c.symbol())
        .collect()
}
fn enter(state: &mut LanguageState, buffer: &mut Buffer) {
    paint(state, buffer, 100, 18);
    assert!(state.handle_input(&key(KeyCode::Enter), buffer).0);
}
fn accept(state: &mut LanguageState, buffer: &mut Buffer) -> Option<&'static str> {
    paint(state, buffer, 100, 18);
    let (handled, notice) = state.handle_input(&key(KeyCode::Char('a')), buffer);
    assert!(handled);
    notice
}
fn menu(state: &mut LanguageState, buffer: &mut Buffer, index: usize) {
    assert!(state.handle_input(&key(KeyCode::F(9)), buffer).0);
    for _ in 0..index {
        state.handle_input(&key(KeyCode::Down), buffer);
    }
    enter(state, buffer);
}
fn tick(state: &mut LanguageState, buffer: &Buffer, backend: &Backend) {
    let request = state
        .poll(1, scope(), buffer, buffer.selections()[0].head)
        .expect("planned request");
    state
        .apply(ready(execute(backend, request)), buffer)
        .unwrap();
}
fn synced(source: &str) -> (LanguageState, Buffer, Backend) {
    let mut state = LanguageState::default();
    let buffer = buffer(source);
    let backend = Backend::default();
    tick(&mut state, &buffer, &backend);
    tick(&mut state, &buffer, &backend);
    (state, buffer, backend)
}
fn proposal(state: &LanguageState, buffer: &Buffer, edits: Vec<TextEdit>) -> BufferEditProposal {
    BufferEditProposal {
        document: state.current(buffer).unwrap().clone(),
        path: buffer.target.path.clone(),
        edits,
    }
}
fn edit(start: u32, end: u32, text: &str) -> TextEdit {
    TextEdit {
        range: ByteRange { start, end },
        text: text.into(),
    }
}

#[test]
fn retry_and_retirement_close_the_acknowledged_document() {
    let (mut state, buffer, backend) = synced("unsaved");
    let document = state.current(&buffer).unwrap().clone();
    state.retry();
    assert!(state.synced.is_none());
    let retired = state.take_retired();
    assert_eq!(retired, vec![document]);
    for document in retired {
        let reply = ready(execute(&backend, LanguageRequest::close(document, 0)));
        assert!(reply.closed().unwrap().2.is_ok());
    }
    assert_eq!(*backend.calls.borrow(), vec!["open", "syntax", "close"]);
    assert_eq!(buffer.source(), "unsaved");
}

#[test]
fn syntax_failure_keeps_independent_language_actions_available() {
    let mut state = LanguageState::default();
    let mut buffer = buffer("[1,2,3]");
    let backend = Backend::default();
    tick(&mut state, &buffer, &backend);
    let request = state.poll(1, scope(), &buffer, 0).unwrap();
    assert!(matches!(request.action, LanguageAction::Syntax(_)));
    state
        .apply(
            LanguageReply {
                request,
                result: LanguageResultValue::Syntax(Err(ClientError::Refused {
                    status: 422,
                    message: "Syntax capture limit exceeded".into(),
                })),
            },
            &buffer,
        )
        .unwrap();
    assert!(!state.failed);
    assert!(state.current(&buffer).is_some());
    assert!(!text(&state, &buffer).contains("capture limit"));
    assert!(state.poll(1, scope(), &buffer, 0).is_none());
    menu(&mut state, &mut buffer, 0);
    *backend.result.borrow_mut() = Some(LanguageResult::Hover {
        contents: vec!["hover works".into()],
        range: None,
    });
    tick(&mut state, &buffer, &backend);
    assert_eq!(*backend.calls.borrow(), vec!["open", "lsp"]);
    assert!(text(&state, &buffer).contains("hover works"));
    buffer.insert(0, " ").unwrap();
    assert!(buffer.dirty());
}

#[test]
fn expired_language_action_reopens_retained_text_on_f9_retry() {
    let (mut state, mut buffer, backend) = synced("original");
    buffer.insert(0, "unsaved ").unwrap();
    tick(&mut state, &buffer, &backend);
    tick(&mut state, &buffer, &backend);
    menu(&mut state, &mut buffer, 0);
    let request = state.poll(1, scope(), &buffer, 0).unwrap();
    state
        .apply(
            LanguageReply {
                request,
                result: LanguageResultValue::Operation(Err(ClientError::Refused {
                    status: 410,
                    message: "Language document expired; reopen from retained unsaved buffer."
                        .into(),
                })),
            },
            &buffer,
        )
        .unwrap();
    assert!(state.synced.is_none());
    menu(&mut state, &mut buffer, 0);
    *backend.result.borrow_mut() = Some(LanguageResult::Hover {
        contents: vec!["reopened".into()],
        range: None,
    });
    assert!(!text(&state, &buffer).contains("expired"));
    state.retry_after = Some(std::time::Instant::now());
    let open = state.poll(1, scope(), &buffer, 0).unwrap();
    let LanguageAction::Open(request) = &open.action else {
        panic!("must reopen")
    };
    assert_eq!(request.content, "unsaved original");
    state
        .apply(ready(execute(&backend, open)), &buffer)
        .unwrap();
    tick(&mut state, &buffer, &backend);
    tick(&mut state, &buffer, &backend);
    assert!(text(&state, &buffer).contains("reopened"));
    assert_eq!(buffer.source(), "unsaved original");
    buffer.undo(buffer.revision()).unwrap();
    assert_eq!(buffer.source(), "original");
}

#[test]
fn backend_open_change_syntax_then_explicit_lsp_order() {
    let mut state = LanguageState::default();
    let mut buffer = buffer("é\r\n猫");
    let backend = Backend::default();
    let opening = state.poll(1, scope(), &buffer, 0).unwrap();
    buffer.insert(0, "x").unwrap();
    state
        .apply(ready(execute(&backend, opening)), &buffer)
        .unwrap();
    menu(&mut state, &mut buffer, 0);
    *backend.result.borrow_mut() = Some(LanguageResult::Hover {
        contents: vec!["actual hover".into()],
        range: None,
    });
    tick(&mut state, &buffer, &backend);
    tick(&mut state, &buffer, &backend);
    tick(&mut state, &buffer, &backend);
    assert_eq!(
        *backend.calls.borrow(),
        vec!["open", "change", "syntax", "lsp"]
    );
    assert!(text(&state, &buffer).contains("actual hover"));
    assert_eq!(buffer.source(), "xé\r\n猫");
}
#[test]
fn missing_ambiguous_and_backend_failures_are_visible_not_fake_results() {
    for (reason, notice) in [
        (
            "No compatible trusted LSP server is registered for this document; \
             configure an installed server on the backend.",
            "No compatible language server is registered.",
        ),
        (
            "Multiple compatible trusted LSP servers are registered; choose an explicit server ID.",
            "Choose a language server in Settings.",
        ),
        (
            "Requested trusted LSP server is not registered.",
            "Choose a registered language server in Settings.",
        ),
        (
            "Requested trusted LSP server is incompatible with the captured document language or extension.",
            "Choose a compatible language server in Settings.",
        ),
        (
            "Server does not advertise hoverProvider.",
            "The language server doesn't support this action.",
        ),
    ] {
        let (mut state, mut buffer, backend) = synced("x");
        menu(&mut state, &mut buffer, 0);
        *backend.result.borrow_mut() = Some(LanguageResult::Unavailable {
            reason: reason.into(),
        });
        tick(&mut state, &buffer, &backend);
        let shown = text(&state, &buffer);
        assert!(shown.contains(notice));
        assert!(!shown.contains(reason));
        assert!(!buffer.dirty());
    }
    let (mut state, mut buffer, _) = synced("x");
    menu(&mut state, &mut buffer, 0);
    let request = state.poll(1, scope(), &buffer, 0).unwrap();
    state
        .apply(
            LanguageReply {
                request,
                result: LanguageResultValue::Operation(Err(ClientError::Forbidden)),
            },
            &buffer,
        )
        .unwrap();
    assert!(text(&state, &buffer).contains(panel::SUGGESTIONS_FAILED));
    assert!(!state.failed);
}
#[test]
fn background_language_failure_does_not_open_suggestions() {
    let (mut state, mut buffer, _) = synced("before");
    buffer.insert(buffer.revision(), "x").unwrap();
    let request = state.poll(1, scope(), &buffer, 0).unwrap();
    assert!(matches!(request.action, LanguageAction::Change(..)));
    state
        .apply(
            LanguageReply {
                request,
                result: LanguageResultValue::Change(Err(ClientError::Forbidden)),
            },
            &buffer,
        )
        .unwrap();
    assert!(!state.is_modal());
}

#[test]
fn operation_kind_document_scope_revision_and_request_identity_fail_closed() {
    for mismatch in 0..7 {
        let (mut state, mut buffer, _) = synced("é\r\n猫");
        menu(&mut state, &mut buffer, 0);
        let request = state.poll(1, scope(), &buffer, 0).unwrap();
        let LanguageAction::Operation(r, _) = &request.action else {
            panic!("LSP")
        };
        let mut reply = OperationReply {
            document: r.document.clone(),
            request_id: r.request_id.clone(),
            result: LanguageResult::Hover {
                contents: vec!["must not show".into()],
                range: None,
            },
        };
        match mismatch {
            0 => reply.result = LanguageResult::Symbols(vec![]),
            1 => reply.request_id.push('x'),
            2 => reply.document.scope.runtime_id.push('x'),
            3 => reply.document.scope.client_epoch.push('x'),
            4 => reply.document.scope.chat_id = Some(8),
            5 => reply.document.document_id.push('x'),
            _ => reply.document.revision += 1,
        }
        state
            .apply(
                LanguageReply {
                    request,
                    result: LanguageResultValue::Operation(Ok(reply)),
                },
                &buffer,
            )
            .unwrap();
        let shown = text(&state, &buffer);
        assert!(shown.contains(panel::SUGGESTIONS_FAILED));
        assert!(!shown.contains("must not show"));
    }
}
#[test]
fn edits_and_escape_invalidate_late_results_without_losing_undo() {
    for dismiss in [false, true] {
        let (mut state, mut buffer, backend) = synced("before");
        menu(&mut state, &mut buffer, 0);
        *backend.result.borrow_mut() = Some(LanguageResult::Hover {
            contents: vec!["old hover".into()],
            range: None,
        });
        let request = state.poll(1, scope(), &buffer, 0).unwrap();
        if dismiss {
            state.handle_input(&key(KeyCode::Esc), &mut buffer);
        } else {
            buffer.insert(buffer.revision(), "typed ").unwrap();
        }
        state
            .apply(ready(execute(&backend, request)), &buffer)
            .unwrap();
        assert!(!text(&state, &buffer).contains("old hover"));
        if !dismiss {
            assert!(buffer.undo(buffer.revision()).unwrap());
            assert_eq!(buffer.source(), "before");
        }
    }
}
#[test]
fn formatting_requires_painted_preview_backend_validation_and_new_press_then_one_undo() {
    let (mut state, mut buffer, backend) = synced("é\r\n猫\r\n");
    let expected = proposal(&state, &buffer, vec![edit(0, 2, "è"), edit(4, 7, "犬")]);
    *backend.result.borrow_mut() = Some(LanguageResult::EditProposal(vec![expected]));
    menu(&mut state, &mut buffer, 5);
    tick(&mut state, &buffer, &backend);
    assert!(!buffer.dirty());
    enter(&mut state, &mut buffer); // open preview
    assert!(text(&state, &buffer).contains("Preview. Enter checks it"));
    enter(&mut state, &mut buffer); // queue backend validation
    assert!(!buffer.dirty());
    tick(&mut state, &buffer, &backend);
    assert_eq!(backend.calls.borrow().last(), Some(&"validate"));
    state.handle_input(&key(KeyCode::Char('a')), &mut buffer); // no paint: not acceptance
    assert!(!buffer.dirty());
    paint(&state, &buffer, 100, 18);
    let repeated = Event::Key(KeyEvent::new_with_kind(
        KeyCode::Char('a'),
        KeyModifiers::NONE,
        KeyEventKind::Repeat,
    ));
    state.handle_input(&repeated, &mut buffer);
    assert!(!buffer.dirty());
    enter(&mut state, &mut buffer);
    assert!(
        !buffer.dirty(),
        "held Enter must not become edit acceptance"
    );
    assert_eq!(
        accept(&mut state, &mut buffer),
        Some("Edit applied · Undo reverts it")
    );
    assert_eq!(buffer.source(), "è\r\n犬\r\n");
    assert!(!state.is_modal());
    assert!(buffer.undo(buffer.revision()).unwrap());
    assert_eq!(buffer.source(), "é\r\n猫\r\n");
    assert!(
        !buffer.undo(buffer.revision()).unwrap(),
        "all edits were one ordinary transaction"
    );
}
#[test]
fn validation_response_mutation_and_later_typing_cannot_apply_preview() {
    for stale in [false, true] {
        let (mut state, mut buffer, backend) = synced("abc");
        *backend.result.borrow_mut() = Some(LanguageResult::EditProposal(vec![proposal(
            &state,
            &buffer,
            vec![edit(0, 1, "Z")],
        )]));
        menu(&mut state, &mut buffer, 5);
        tick(&mut state, &buffer, &backend);
        enter(&mut state, &mut buffer);
        enter(&mut state, &mut buffer);
        let request = state.poll(1, scope(), &buffer, 0).unwrap();
        let mut reply = ready(execute(&backend, request));
        if stale {
            buffer.insert(buffer.revision(), "typed ").unwrap();
        } else if let LanguageResultValue::Validate(Ok(proposals)) = &mut reply.result {
            proposals[0].edits[0].text = "forged".into();
        }
        state.apply(reply, &buffer).unwrap();
        assert_eq!(accept(&mut state, &mut buffer), None);
        assert_eq!(buffer.source(), if stale { "typed abc" } else { "abc" });
    }
}
#[test]
fn byte_ranges_edits_literal_insertions_and_result_budgets_are_checked() {
    let (state, buffer, _) = synced("é\r\n猫");
    for edits in [
        vec![edit(1, 2, "x")],
        vec![edit(4, 8, "x")],
        vec![edit(2, 1, "x")],
        vec![edit(0, 2, "x"), edit(0, 0, "y")],
        vec![edit(0, 4, "x"), edit(2, 4, "y")],
        vec![edit(0, 0, &"x".repeat(262145))],
    ] {
        assert!(!validation::proposal(
            &proposal(&state, &buffer, edits),
            &buffer
        ));
    }
    let document = state.current(&buffer).unwrap();
    let unavailable = CompletionItem {
        label: "not an insertion fallback".into(),
        detail: None,
        insert_text: None,
        edit: None,
    };
    assert!(validation::completion(&unavailable, document, &buffer, 0).is_err());
    for insertion in ["${name}", "$0"] {
        let item = CompletionItem {
            insert_text: Some(insertion.into()),
            ..unavailable.clone()
        };
        assert_eq!(
            validation::completion(&item, document, &buffer, 0)
                .unwrap()
                .edits[0]
                .text,
            insertion
        );
    }
    let request = OperationRequest {
        document: document.clone(),
        request_id: "r".into(),
        server_id: "".into(),
        operation: LanguageOperation::Hover { offset: 0 },
    };
    assert!(!validation::result(
        &request,
        &LanguageResult::Hover {
            contents: vec!["x".repeat(1024 * 1024 + 1)],
            range: None
        },
        &buffer
    ));
}
#[test]
fn symbols_definitions_and_diagnostics_jump_exact_unicode_crlf_bytes() {
    for menu_index in [2, 3, 4] {
        let (mut state, mut buffer, backend) = synced("é\r\n猫\n");
        let range = ByteRange { start: 4, end: 7 };
        let result = match menu_index {
            2 => LanguageResult::Definitions(vec![DefinitionLocation {
                document: state.current(&buffer).unwrap().clone(),
                path: buffer.target.path.clone(),
                range,
            }]),
            3 => LanguageResult::Symbols(vec![DocumentSymbol {
                name: "猫".into(),
                kind: 12,
                range,
            }]),
            _ => LanguageResult::Diagnostics {
                items: vec![LanguageDiagnostic {
                    range,
                    severity: Some(2),
                    message: "actual diagnostic".into(),
                    source: Some("server".into()),
                    code: None,
                }],
                incomplete: true,
            },
        };
        *backend.result.borrow_mut() = Some(result);
        menu(&mut state, &mut buffer, menu_index);
        tick(&mut state, &buffer, &backend);
        enter(&mut state, &mut buffer);
        assert_eq!(buffer.selections(), &[Selection { anchor: 4, head: 7 }]);
        assert_eq!(buffer.position(4), (1, 0));
        assert!(!buffer.dirty());
    }
}
#[test]
fn other_retained_definition_targets_are_preview_only() {
    let (mut state, mut buffer, backend) = synced("abc");
    let mut document = state.current(&buffer).unwrap().clone();
    document.document_id = "other".into();
    document.revision = 11;
    *backend.result.borrow_mut() = Some(LanguageResult::Definitions(vec![DefinitionLocation {
        document,
        path: "other.py".into(),
        range: ByteRange { start: 50, end: 60 },
    }]));
    menu(&mut state, &mut buffer, 2);
    tick(&mut state, &buffer, &backend);
    let shown = text(&state, &buffer);
    assert!(shown.contains("other.py"));
    assert!(!shown.contains("revision"));
    enter(&mut state, &mut buffer);
    assert!(state.is_modal());
    assert_eq!(buffer.selections(), &[Selection::caret(0)]);
    assert_eq!(buffer.target.path, "src/猫.py");
}
#[test]
fn file_epoch_isolation_and_late_ack_rejection() {
    let (mut a, mut buffer_a, backend) = synced("file A");
    let (b, buffer_b, _) = synced("file B");
    menu(&mut a, &mut buffer_a, 0);
    *backend.result.borrow_mut() = Some(LanguageResult::Hover {
        contents: vec!["old epoch".into()],
        range: None,
    });
    let request = a.poll(1, scope(), &buffer_a, 0).unwrap();
    let mut changed = scope();
    changed.client_epoch = "new-session".into();
    assert!(a.poll(1, changed, &buffer_a, 0).is_some());
    assert!(matches!(
        a.apply(ready(execute(&backend, request)), &buffer_a),
        Err(ClientError::StaleContext)
    ));
    assert!(!b.is_modal());
    assert_eq!(buffer_b.source(), "file B");
    assert_eq!(buffer_a.source(), "file A");
}
#[test]
fn same_serial_from_another_file_cannot_adopt_results_or_clear_pending() {
    let (mut a, mut buffer_a, backend) = synced("A");
    let mut b = LanguageState::default();
    let mut buffer_b = buffer("B");
    buffer_b.target.path = "b.py".into();
    for _ in 0..2 {
        let request = b.poll(2, scope(), &buffer_b, 0).unwrap();
        b.apply(ready(execute(&backend, request)), &buffer_b)
            .unwrap();
    }
    menu(&mut a, &mut buffer_a, 0);
    menu(&mut b, &mut buffer_b, 0);
    let request_a = a.poll(1, scope(), &buffer_a, 0).unwrap();
    let request_b = b.poll(2, scope(), &buffer_b, 0).unwrap();
    assert_eq!(request_a.token, request_b.token);
    *backend.result.borrow_mut() = Some(LanguageResult::Hover {
        contents: vec!["A result".into()],
        range: None,
    });
    assert!(matches!(
        b.apply(ready(execute(&backend, request_a)), &buffer_b),
        Err(ClientError::StaleContext)
    ));
    assert_eq!(b.pending, Some(request_b.token));
    *backend.result.borrow_mut() = Some(LanguageResult::Hover {
        contents: vec!["B result".into()],
        range: None,
    });
    b.apply(ready(execute(&backend, request_b)), &buffer_b)
        .unwrap();
    assert!(text(&b, &buffer_b).contains("B result"));
    assert!(!text(&a, &buffer_a).contains("B result"));
    assert_eq!(buffer_a.source(), "A");
    assert_eq!(buffer_b.source(), "B");
}
#[test]
fn typing_after_validated_preview_disarms_acceptance() {
    let (mut state, mut buffer, backend) = synced("abc");
    *backend.result.borrow_mut() = Some(LanguageResult::EditProposal(vec![proposal(
        &state,
        &buffer,
        vec![edit(0, 1, "Z")],
    )]));
    menu(&mut state, &mut buffer, 5);
    tick(&mut state, &buffer, &backend);
    enter(&mut state, &mut buffer);
    enter(&mut state, &mut buffer);
    tick(&mut state, &buffer, &backend);
    paint(&state, &buffer, 100, 18);
    buffer.insert(buffer.revision(), "typed ").unwrap();
    state.handle_input(&key(KeyCode::Char('a')), &mut buffer);
    assert_eq!(buffer.source(), "typed abc");
    assert!(text(&state, &buffer).contains("The file changed"));
}
#[test]
fn modal_input_tiny_geometry_no_color_and_terminal_text_are_safe() {
    let (mut state, mut buffer, backend) = synced("source");
    assert!(!state.handle_input(&key(KeyCode::Char('y')), &mut buffer).0); // ordinary Vim register remains external
    menu(&mut state, &mut buffer, 0);
    *backend.result.borrow_mut() = Some(LanguageResult::Hover {
        contents: vec!["safe\u{1b}[31m\r\nsecond".into()],
        range: None,
    });
    tick(&mut state, &buffer, &backend);
    assert!(
        state
            .handle_input(&Event::Paste("must not insert".into()), &mut buffer)
            .0
    );
    assert!(state.handle_input(&key(KeyCode::F(7)), &mut buffer).0);
    assert!(
        !state
            .handle_input(
                &Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
                &mut buffer
            )
            .0
    );
    let painted = paint(&state, &buffer, 60, 12);
    let shown: String = painted.content.iter().map(|c| c.symbol()).collect();
    assert!(!shown.contains('\u{1b}'));
    assert!(shown.contains("second"));
    for cell in &painted.content {
        assert_eq!(cell.fg, ratatui::style::Color::Reset);
        assert_eq!(cell.bg, ratatui::style::Color::Reset);
    }
    for (width, height) in [(1, 1), (2, 2), (10, 3), (40, 4)] {
        paint(&state, &buffer, width, height);
        state.handle_input(&key(KeyCode::Enter), &mut buffer);
    }
    state.handle_input(&key(KeyCode::Esc), &mut buffer);
    assert!(!state.is_modal());
    assert_eq!(buffer.source(), "source");
}
#[test]
fn completion_uses_captured_offset_not_later_caret_and_requires_validation() {
    let (mut state, mut buffer, backend) = synced("é\r\n猫");
    buffer.select(vec![Selection::caret(4)]).unwrap();
    *backend.result.borrow_mut() = Some(LanguageResult::Completion {
        items: vec![CompletionItem {
            label: "completion label".into(),
            detail: Some("plain insertion".into()),
            insert_text: Some("犬".into()),
            edit: None,
        }],
        incomplete: false,
    });
    menu(&mut state, &mut buffer, 1);
    let request = state.poll(1, scope(), &buffer, 4).unwrap();
    buffer.select(vec![Selection::caret(0)]).unwrap(); // caret motion is not source modification
    state
        .apply(ready(execute(&backend, request)), &buffer)
        .unwrap();
    enter(&mut state, &mut buffer);
    enter(&mut state, &mut buffer);
    assert_eq!(buffer.source(), "é\r\n猫");
    tick(&mut state, &buffer, &backend);
    assert_eq!(
        accept(&mut state, &mut buffer),
        Some("Edit applied · Undo reverts it")
    );
    assert_eq!(buffer.source(), "é\r\n犬猫");
    assert!(buffer.undo(buffer.revision()).unwrap());
    assert_eq!(buffer.source(), "é\r\n猫");
}
#[test]
fn result_scroll_reaches_tail_and_hidden_selection_cannot_jump() {
    let (mut state, mut buffer, backend) = synced("abc");
    *backend.result.borrow_mut() = Some(LanguageResult::Hover {
        contents: vec![
            (0..100)
                .map(|i| format!("received row {i}\n"))
                .collect::<String>()
                + "final received row",
        ],
        range: None,
    });
    menu(&mut state, &mut buffer, 0);
    tick(&mut state, &buffer, &backend);
    state.handle_input(&key(KeyCode::End), &mut buffer);
    assert!(text(&state, &buffer).contains("final received row"));
    state.handle_input(&key(KeyCode::Home), &mut buffer);
    assert!(text(&state, &buffer).contains("received row 0"));
    *backend.result.borrow_mut() = Some(LanguageResult::Symbols(
        (0..100)
            .map(|i| DocumentSymbol {
                name: format!("symbol {i}"),
                kind: 1,
                range: ByteRange { start: 1, end: 2 },
            })
            .collect(),
    ));
    menu(&mut state, &mut buffer, 3);
    tick(&mut state, &buffer, &backend);
    state.handle_input(&key(KeyCode::End), &mut buffer);
    enter(&mut state, &mut buffer);
    assert_eq!(
        buffer.selections(),
        &[Selection::caret(0)],
        "offscreen selected item cannot receive Enter"
    );
    state.handle_input(&key(KeyCode::Home), &mut buffer);
    enter(&mut state, &mut buffer);
    assert_eq!(buffer.selections(), &[Selection { anchor: 1, head: 2 }]);
}
#[test]
fn invalid_diagnostics_definition_custody_and_syntax_folds_are_rejected() {
    let (state, buffer, _) = synced("é\r\n猫");
    let document = state.current(&buffer).unwrap().clone();
    let request = OperationRequest {
        document: document.clone(),
        server_id: "".into(),
        request_id: "r".into(),
        operation: LanguageOperation::Diagnostics,
    };
    let invalid = LanguageResult::Diagnostics {
        items: vec![LanguageDiagnostic {
            range: ByteRange { start: 1, end: 2 },
            severity: Some(1),
            message: "bad byte".into(),
            source: None,
            code: None,
        }],
        incomplete: false,
    };
    assert!(!validation::result(&request, &invalid, &buffer));
    let request = OperationRequest {
        operation: LanguageOperation::Definitions { offset: 0 },
        ..request
    };
    let mut foreign = document.clone();
    foreign.scope.project_directory_id = "other".into();
    for location in [
        DefinitionLocation {
            document: foreign,
            path: "other.py".into(),
            range: ByteRange { start: 0, end: 1 },
        },
        DefinitionLocation {
            document: document.clone(),
            path: "other.py".into(),
            range: ByteRange { start: 0, end: 1 },
        },
    ] {
        assert!(!validation::result(
            &request,
            &LanguageResult::Definitions(vec![location]),
            &buffer
        ));
    }
    let view = SyntaxView {
        document,
        queried_range: ByteRange { start: 0, end: 7 },
        support: SyntaxSupport::TreeSitter,
        highlights: vec![],
        folds: vec![ByteRange { start: 1, end: 3 }],
    };
    assert!(!validation::syntax(&view, &buffer));
}
#[test]
fn noop_formatting_does_not_fabricate_an_undo_transaction() {
    let (state, mut buffer, _) = synced("abc");
    let p = proposal(&state, &buffer, vec![edit(0, 1, "a")]);
    assert!(!validation::apply(&p, &mut buffer).unwrap());
    assert!(!buffer.can_undo());
    assert!(!buffer.dirty());
}
