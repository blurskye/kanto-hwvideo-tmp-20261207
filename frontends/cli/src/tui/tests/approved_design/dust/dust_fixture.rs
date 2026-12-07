//! Synthetic public DTO service. No parser, language server, shell or filesystem.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
pub(super) enum Fault {
    #[default]
    None,
    RequestId,
    Scope,
    Revision,
    Operation,
    Unavailable,
    Validation,
    DirectoryScope,
    SaveRejected,
}
struct Document {
    version: DocumentVersion,
    path: String,
    source: String,
}
fn scope(scope: &LanguageScope) {
    assert_eq!(scope.runtime_id, Loopback::RUNTIME_ID);
    assert_eq!(scope.project_directory_id, "fixture-project");
    assert_eq!(scope.chat_id, Some(7));
    assert!(!scope.client_epoch.is_empty());
}
fn current<'a>(
    documents: &'a BTreeMap<String, Document>,
    version: &DocumentVersion,
) -> &'a Document {
    scope(&version.scope);
    let document = &documents[&version.document_id];
    assert_eq!(
        &document.version, version,
        "request must address exact retained revision"
    );
    document
}
pub(super) fn daemon(fault: Fault) -> Loopback {
    let mut documents = BTreeMap::<String, Document>::new();
    let mut terminal: Option<TerminalSnapshot> = None;
    Loopback::new(move |route, body| match route {
        OPEN => {
            let target: FileTarget = serde_json::from_value(body["target"].clone()).unwrap();
            assert_eq!(target.project_directory_id, "fixture-project");
            assert!(matches!(
                target.path.as_str(),
                PATH | "src/tests/unicode.rs"
            ));
            typed(FileSnapshot {
                target,
                content: SOURCE.into(),
                revision: FileRevision("ab".repeat(32)),
            })
        }
        "/api/projects/editor/save" if matches!(fault, Fault::SaveRejected) => (403, vec![], false),
        LIST => {
            use kanto_contracts::projects::file_tree::*;
            let request: ListDirectory = serde_json::from_value(body["request"].clone()).unwrap();
            assert!(request.valid());
            assert_eq!(request.target.project_directory_id, "fixture-project");
            assert!(request.cursor.is_none());
            let entries = match request.target.path.as_str() {
                "" => serde_json::json!([
                    {"name":"Cargo.toml","kind":"file"}, {"name":"README.md","kind":"file"},
                    {"name":"docs","kind":"directory"}, {"name":"src","kind":"directory"}, {"name":"tests","kind":"directory"}]),
                "src" => {
                    serde_json::json!([{"name":"greeting.rs","kind":"file"}, {"name":"tests","kind":"directory"}])
                }
                "src/tests" => serde_json::json!([{"name":"unicode.rs","kind":"file"}]),
                "docs" => serde_json::json!([{"name":"usage.md","kind":"file"}]),
                "tests" => serde_json::json!([{"name":"greeting.rs","kind":"file"}]),
                other => panic!("no ambient directory access: {other}"),
            };
            let mut target = request.target;
            if matches!(fault, Fault::DirectoryScope) {
                target.project_directory_id = "other-project".into();
            }
            json(serde_json::json!({"outcome":"page","page":{
                "target":target,"revision":"11".repeat(32),"entries":entries,
                "next_cursor":null,"scan_truncated":false,"skipped_non_utf8":0,"skipped_unsafe_names":0
            }}))
        }
        "/api/conversations/transcript" => json(serde_json::json!({
            "entries":[],"next_before":null,
            "project":{"record":null,"directory":{"id":"fixture-project","label":"Greeting project","path":"/projects/greeting","record_id":null}}
        })),
        LANGUAGE_OPEN => {
            let request: OpenDocument = serde_json::from_value(body["request"].clone()).unwrap();
            scope(&request.scope);
            assert_eq!(request.language, "rust");
            assert!(matches!(
                request.path.as_str(),
                PATH | "src/tests/unicode.rs"
            ));
            let version = DocumentVersion {
                scope: request.scope,
                document_id: format!("synthetic:{}", request.path),
                revision: request.revision,
            };
            documents.insert(
                version.document_id.clone(),
                Document {
                    version: version.clone(),
                    path: request.path,
                    source: request.content,
                },
            );
            typed(DocumentOpened {
                document: version,
                syntax: SyntaxSupport::TreeSitter,
            })
        }
        LANGUAGE_CHANGE => {
            let request: ChangeDocument = serde_json::from_value(body["request"].clone()).unwrap();
            current(&documents, &request.document);
            assert!(request.next_revision > request.document.revision);
            let document = documents.get_mut(&request.document.document_id).unwrap();
            for edit in request.edits {
                let range = edit.range.start as usize..edit.range.end as usize;
                assert!(range.start <= range.end && range.end <= document.source.len());
                assert!(
                    document.source.is_char_boundary(range.start)
                        && document.source.is_char_boundary(range.end)
                );
                document.source.replace_range(range, &edit.text);
            }
            document.version.revision = request.next_revision;
            typed(document.version.clone())
        }
        SYNTAX => {
            let request: SyntaxRequest = serde_json::from_value(body["request"].clone()).unwrap();
            let document = current(&documents, &request.document);
            assert!(
                request.range.start <= request.range.end
                    && request.range.end as usize <= document.source.len()
            );
            // Fixed fixture spans, NOT a parser. Edited variants omit this span.
            let highlights = if document.source.starts_with("pub")
                && request.range.start == 0
                && request.range.end >= 3
            {
                vec![SyntaxSpan {
                    range: ByteRange { start: 0, end: 3 },
                    capture: "keyword".into(),
                }]
            } else {
                vec![]
            };
            typed(SyntaxView {
                document: request.document,
                queried_range: request.range,
                support: SyntaxSupport::TreeSitter,
                highlights,
                folds: vec![],
            })
        }
        LSP => {
            let request: LanguageRequest = serde_json::from_value(body["request"].clone()).unwrap();
            let document = current(&documents, &request.document);
            assert!(
                request.server_id.is_empty(),
                "only backend resolves a trusted server"
            );
            assert!(!request.request_id.is_empty());
            let result = match request.operation {
                LanguageOperation::Hover { offset } => {
                    assert!(document.source.is_char_boundary(offset as usize));
                    LanguageResult::Hover {
                        contents: vec![
                            "Returns a greeting without changing the name.".into(),
                            "pub fn greeting(name: &str) -> String".into(),
                        ],
                        range: Some(ByteRange { start: 7, end: 15 }),
                    }
                }
                LanguageOperation::Completion { offset } => {
                    assert!(document.source.is_char_boundary(offset as usize));
                    LanguageResult::Completion {
                        items: vec![CompletionItem {
                            label: "greet_person".into(),
                            detail: Some("Rename this greeting".into()),
                            insert_text: None,
                            edit: Some(TextEdit {
                                range: ByteRange { start: 7, end: 15 },
                                text: "greet_person".into(),
                            }),
                        }],
                        incomplete: false,
                    }
                }
                LanguageOperation::Diagnostics => LanguageResult::Diagnostics {
                    items: vec![LanguageDiagnostic {
                        range: ByteRange { start: 7, end: 15 },
                        severity: Some(2),
                        message: "Add a test for an empty name.".into(),
                        source: Some("synthetic-review".into()),
                        code: Some("GREETING001".into()),
                    }],
                    incomplete: false,
                },
                LanguageOperation::Formatting {
                    tab_size,
                    insert_spaces,
                } => {
                    assert_eq!((tab_size, insert_spaces), (4, true));
                    let start = document
                        .source
                        .find("  format!")
                        .expect("fixture formatting line");
                    let end = start + document.source[start..].find('\n').unwrap();
                    LanguageResult::EditProposal(vec![BufferEditProposal {
                        document: request.document.clone(),
                        path: document.path.clone(),
                        edits: vec![TextEdit {
                            range: ByteRange {
                                start: start as u32,
                                end: end as u32,
                            },
                            text: "    format!(\"Hello, {name}!\")".into(),
                        }],
                    }])
                }
                other => panic!("unexpected operation in fixture: {other:?}"),
            };
            let mut reply = LanguageReply {
                document: request.document,
                request_id: request.request_id,
                result,
            };
            match fault {
                Fault::RequestId => reply.request_id.push_str("-other"),
                Fault::Scope => reply.document.scope.client_epoch.push_str("-other"),
                Fault::Revision => reply.document.revision += 1,
                Fault::Operation => reply.result = LanguageResult::Symbols(vec![]),
                Fault::Unavailable => {
                    reply.result = LanguageResult::Unavailable {
                        reason:
                            "No compatible trusted LSP server is registered for this document; \
                                 configure an installed server on the backend."
                                .into(),
                    }
                }
                _ => {}
            }
            typed(reply)
        }
        VALIDATE => {
            let request: ValidateEdits = serde_json::from_value(body["request"].clone()).unwrap();
            scope(&request.scope);
            assert_eq!(request.proposals.len(), 1);
            for proposal in &request.proposals {
                let document = current(&documents, &proposal.document);
                assert_eq!(proposal.document.scope, request.scope);
                assert_eq!(proposal.path, document.path);
                for edit in &proposal.edits {
                    assert!(
                        edit.range.start <= edit.range.end
                            && edit.range.end as usize <= document.source.len()
                    );
                    assert!(
                        document.source.is_char_boundary(edit.range.start as usize)
                            && document.source.is_char_boundary(edit.range.end as usize)
                    );
                }
            }
            let mut proposals = request.proposals;
            if matches!(fault, Fault::Validation) {
                proposals[0].document.revision += 1;
            }
            typed(proposals)
        }
        START => {
            let request: StartTerminal = serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(request.scope.runtime_id, Loopback::RUNTIME_ID);
            assert_eq!(request.scope.project_directory_id, "fixture-project");
            assert_eq!(request.scope.chat_id, 7);
            assert_eq!(
                request.acknowledgement,
                Some(HostAccessAcknowledgement::FullHostAccess)
            );
            assert!(
                terminal.is_none(),
                "dock and standalone view share ONE session"
            );
            terminal = Some(TerminalSnapshot {
                scope: request.scope,
                session_id: "synthetic-dock".into(),
                revision: 1,
                next_sequence: 1,
                status: TerminalStatus {
                    phase: TerminalPhase::Running,
                    exit_code: None,
                    signal: None,
                    cleanup_confirmed: false,
                    output_bytes: 32,
                    detail: None,
                },
                screen: Some(shell_screen(request.size, 0)),
            });
            typed(TerminalResult::Ok(terminal.clone().unwrap()))
        }
        TERMINAL_COMMAND => {
            let request: TerminalCommand = serde_json::from_value(body["request"].clone()).unwrap();
            let snapshot = terminal.as_mut().expect("explicit start");
            assert_eq!(request.scope, snapshot.scope);
            assert_eq!(request.session_id, snapshot.session_id);
            assert_eq!(request.sequence, snapshot.next_sequence);
            let size = match request.action {
                TerminalAction::Resize { size } => size,
                TerminalAction::Input { .. } => snapshot.screen.as_ref().unwrap().size,
                TerminalAction::Close => panic!("hiding a dock must never stop its terminal"),
            };
            snapshot.revision += 1;
            snapshot.next_sequence += 1;
            snapshot.screen = Some(shell_screen(size, 0));
            typed(TerminalResult::Ok(snapshot.clone()))
        }
        "/api/projects/terminal/read" => {
            let request: ReadTerminal = serde_json::from_value(body["request"].clone()).unwrap();
            let snapshot = terminal.as_ref().expect("explicit start");
            assert_eq!(request.scope, snapshot.scope);
            assert_eq!(request.session_id, snapshot.session_id);
            let mut reply = snapshot.clone();
            reply.screen = Some(shell_screen(
                snapshot.screen.as_ref().unwrap().size,
                request.scrollback,
            ));
            typed(TerminalResult::Ok(reply))
        }
        _ => (404, b"null".to_vec(), false),
    })
}
fn shell_screen(size: TerminalSize, scrollback: usize) -> TerminalScreen {
    let mut screen = terminal_screen(size, scrollback, 0);
    let lines = ["$ printf 'greeting ready\\n'", "  greeting ready", "$ "];
    for (row, cells) in screen.rows.iter_mut().enumerate() {
        let text: Vec<_> = lines.get(row).copied().unwrap_or("").chars().collect();
        for (col, cell) in cells.cells.iter_mut().enumerate() {
            cell.text = text.get(col).copied().unwrap_or(' ').to_string();
        }
    }
    if screen.rows.len() > 1 && size.cols >= 2 {
        screen.rows[1].cells[0].text = "界".into();
        screen.rows[1].cells[0].wide = true;
        screen.rows[1].cells[1].text.clear();
        screen.rows[1].cells[1].continuation = true;
    }
    screen.cursor_row = 2.min(size.rows - 1);
    screen.cursor_col = 2.min(size.cols - 1);
    screen
}
