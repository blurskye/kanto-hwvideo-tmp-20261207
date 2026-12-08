use super::super::{
    buffer::{Buffer, Selection},
    projection,
    store::EditorScope,
};
use super::{
    presentation::{decorate, syntax_window},
    state::*,
};
use crate::{features::draft::Edit, models::AppState};
use kanto_contracts::{
    identity::SessionBinding,
    projects::{
        editor::{FileRevision, FileSnapshot, FileTarget},
        language::*,
    },
};
use kanto_frontend_shared::editor::{incremental_edit, language_id};

fn scope() -> EditorScope {
    let mut state = AppState::default();
    state.auth.binding = Some(SessionBinding {
        runtime_id: "ab".repeat(16),
        principal_id: "owner".into(),
        session_id: "cd".repeat(32),
    });
    state.projects.selected_id = Some("grant".into());
    state.chat.selected_chat = 1;
    EditorScope::capture(&state).unwrap()
}
fn buffer(text: &str, path: &str) -> Buffer {
    Buffer::open(FileSnapshot {
        target: FileTarget {
            project_directory_id: "grant".into(),
            path: path.into(),
        },
        revision: FileRevision("ab".repeat(32)),
        content: text.into(),
    })
    .unwrap()
}
fn opened(state: &mut LanguageState, buffer: &Buffer) -> DocumentVersion {
    let SyncRequest::Open(request) = state.plan(buffer, syntax_window(buffer)).unwrap() else {
        panic!("open expected")
    };
    let document = DocumentVersion {
        scope: request.scope.clone(),
        document_id: "opaque-document".into(),
        revision: request.revision,
    };
    assert!(state.opened(
        &request,
        DocumentOpened {
            document: document.clone(),
            syntax: SyntaxSupport::TreeSitter
        }
    ));
    document
}
#[test]
fn retained_dirty_text_is_the_open_source_and_changes_have_one_acknowledged_base() {
    let mut b = buffer("saved 日本🙂\n", "main.rs");
    b.insert(0, "unsaved ").unwrap();
    let mut state = LanguageState::default();
    state.activate(&scope());
    let doc = opened(&mut state, &b);
    assert_eq!(state.acknowledged.as_ref().unwrap().text, b.source());
    b.insert(b.revision(), "α").unwrap();
    let SyncRequest::Change(change, text) = state.plan(&b, syntax_window(&b)).unwrap() else {
        panic!("change expected")
    };
    assert_eq!(change.document, doc);
    assert_eq!(change.edits.len(), 1);
    assert!(change.edits[0].text.len() < text.len());
    b.insert(b.revision(), "β").unwrap(); // input does not wait for the network
    let ack = DocumentVersion {
        revision: change.next_revision,
        ..doc.clone()
    };
    assert!(state.changed(&change, text, ack.clone()));
    let SyncRequest::Change(next, _) = state.plan(&b, syntax_window(&b)).unwrap() else {
        panic!("next known change expected")
    };
    assert_eq!(
        next.document, ack,
        "never speculate against unacknowledged revision"
    );
    assert!(b.dirty());
    assert_eq!(b.source_revision, FileRevision("ab".repeat(32)));
}
#[test]
fn minimal_edit_is_exact_for_unicode_equal_source_and_coalesced_undo() {
    for (before, after) in [
        ("a🙂日本z", "a😄日本z"),
        ("é", "ê"),
        ("same", "same"),
        ("", "🙂"),
        ("🙂", ""),
        ("ab\r\n", "ab\n"),
    ] {
        let edit = incremental_edit(before, after);
        assert!(valid_range(before, edit.range));
        let mut actual = before.to_string();
        actual.replace_range(
            edit.range.start as usize..edit.range.end as usize,
            &edit.text,
        );
        assert_eq!(actual, after);
    }
}
#[test]
fn syntax_wrong_document_revision_or_utf8_span_cannot_paint_or_change_dirty_source() {
    let mut b = buffer("日本🙂 fn main() {}", "a.rs");
    b.insert(0, "// dirty\n").unwrap();
    let retained = b.source();
    let revision = b.revision();
    let disk = b.source_revision.clone();
    let mut state = LanguageState::default();
    state.activate(&scope());
    let document = opened(&mut state, &b);
    let request = SyntaxRequest {
        document: document.clone(),
        range: syntax_window(&b),
    };
    let good = SyntaxView {
        document,
        queried_range: request.range,
        support: SyntaxSupport::TreeSitter,
        highlights: vec![],
        folds: vec![],
    };
    let mut bad = good.clone();
    bad.document.document_id = "other".into();
    assert!(!state.parsed(&request, bad, &b));
    let mut bad = good.clone();
    bad.document.revision += 1;
    assert!(!state.parsed(&request, bad, &b));
    let mut bad = good.clone();
    bad.highlights.push(SyntaxSpan {
        range: ByteRange { start: 10, end: 11 },
        capture: "keyword".into(),
    });
    assert!(
        !state.parsed(&request, bad, &b),
        "split Japanese scalar rejected"
    );
    assert!(state.parsed(&request, good, &b));
    assert!(state.visible_syntax(&b).is_some());
    assert_eq!(b.source(), retained);
    assert_eq!(b.revision(), revision);
    assert_eq!(b.source_revision, disk);
    b.insert(revision, "next ").unwrap();
    assert!(
        state.visible_syntax(&b).is_none(),
        "no tail-highlight repaint after input"
    );
    b.undo(b.revision()).unwrap();
    assert_eq!(b.source(), retained);
}
#[test]
fn parser_expiry_reopens_from_latest_retained_text_not_original_saved_file() {
    let mut b = buffer("saved", "a.rs");
    let mut state = LanguageState::default();
    state.activate(&scope());
    opened(&mut state, &b);
    b.insert(0, "dirty ").unwrap();
    // Unknown change outcome/expired cache invalidation cannot reset the buffer.
    state.acknowledged = None;
    state.syntax = None;
    let SyncRequest::Open(request) = state.plan(&b, syntax_window(&b)).unwrap() else {
        panic!()
    };
    assert_eq!(request.content, "dirty saved");
    assert_eq!(request.revision, b.revision());
    assert!(b.can_undo());
    assert!(b.dirty());
}
#[test]
fn unknown_language_is_explicit_plain_text_without_invented_spans() {
    let b = buffer("not_a_grammar(日本)", "a.unknown");
    assert_eq!(language_id("a.unknown"), "plaintext");
    let mut state = LanguageState::default();
    state.activate(&scope());
    let SyncRequest::Open(request) = state.plan(&b, syntax_window(&b)).unwrap() else {
        panic!()
    };
    let document = DocumentVersion {
        scope: request.scope.clone(),
        document_id: "plain".into(),
        revision: 0,
    };
    assert!(state.opened(
        &request,
        DocumentOpened {
            document: document.clone(),
            syntax: SyntaxSupport::PlainText
        }
    ));
    let query = SyntaxRequest {
        document: document.clone(),
        range: syntax_window(&b),
    };
    let reply = SyntaxView {
        document,
        queried_range: query.range,
        support: SyntaxSupport::PlainText,
        highlights: vec![],
        folds: vec![],
    };
    assert!(state.parsed(&query, reply.clone(), &b));
    let mut invented = reply;
    invented.highlights.push(SyntaxSpan {
        range: ByteRange { start: 0, end: 3 },
        capture: "keyword".into(),
    });
    assert!(!state.parsed(&query, invented, &b));
}
#[test]
fn exact_spans_preserve_unicode_horizontal_projection_selection_and_caret() {
    let mut b = buffer("\tα日本🙂 fn named() {}  ", "a.rs");
    b.view.left_column = 2;
    b.select(vec![Selection {
        anchor: 3,
        head: 13,
    }])
    .unwrap();
    let projection = projection::project(&b);
    let runs = projection.lines[0].runs.clone();
    let before: String = runs.iter().map(|r| r.text.as_str()).collect();
    let syntax = SyntaxView {
        document: DocumentVersion {
            scope: LanguageState {
                scope: Some(scope()),
                ..Default::default()
            }
            .protocol_scope()
            .unwrap(),
            document_id: "a".into(),
            revision: 0,
        },
        queried_range: ByteRange {
            start: 3,
            end: b.len() as u32,
        },
        support: SyntaxSupport::TreeSitter,
        highlights: vec![
            SyntaxSpan {
                range: ByteRange { start: 3, end: 13 },
                capture: "string".into(),
            },
            SyntaxSpan {
                range: ByteRange { start: 9, end: 13 },
                capture: "constant".into(),
            },
        ],
        folds: vec![],
    };
    let styled = decorate(runs.clone(), Some(&syntax), &[]);
    assert_eq!(
        styled
            .iter()
            .map(|r| r.run.text.as_str())
            .collect::<String>(),
        before
    );
    assert_eq!(
        styled
            .iter()
            .filter(|r| r.run.caret)
            .map(|r| r.run.start)
            .collect::<Vec<_>>(),
        runs.iter()
            .filter(|r| r.caret)
            .map(|r| r.start)
            .collect::<Vec<_>>()
    );
    assert!(styled
        .iter()
        .any(|r| r.token == "constant" && r.run.text == "🙂"));
    assert!(styled
        .iter()
        .filter(|r| (3..13).contains(&r.run.start))
        .all(|r| r.run.selected));
    assert_eq!(b.source(), "\tα日本🙂 fn named() {}  ");
}
#[test]
fn syntax_window_is_scalar_aligned_and_capped_even_across_long_lines() {
    let mut b = buffer(
        &format!("{}\n{}", "🙂".repeat(20_000), "日本\n".repeat(100)),
        "a.rs",
    );
    b.view.visible_lines = 160;
    b.view.left_column = 3;
    let range = syntax_window(&b);
    assert!(valid_range(&b.source(), range));
    assert!(range.end - range.start <= 64 * 1024);
    assert_eq!(range.start, 12);
    assert!(range.end < b.len() as u32);
}
fn opt_in(state: &mut LanguageState) {
    state.servers.push(TrustedServerView {
        id: "registered".into(),
        language_id: "rust".into(),
        command: "/fixture/server".into(),
        file_extensions: vec!["rs".into()],
        configured_arguments: false,
        configured_environment: false,
    });
    state.selected_server = Some("registered".into());
}
fn request_for(
    state: &mut LanguageState,
    b: &Buffer,
    operation: LanguageOperation,
) -> LanguageRequest {
    let request = LanguageRequest {
        document: state.current_document(b).unwrap(),
        server_id: "registered".into(),
        request_id: "request-1".into(),
        operation,
    };
    state.lsp = Some(request.clone());
    request
}
#[test]
fn multi_language_registrations_enable_the_same_files_as_the_server_list() {
    for (language, extensions, paths) in [
        (
            "typescript",
            vec!["ts", "tsx", "js", "jsx"],
            vec!["a.js", "a.jsx", "a.ts", "a.tsx"],
        ),
        (
            "cpp",
            vec!["c", "cpp", "h", "hpp", "C"],
            vec!["a.c", "a.cpp", "a.h", "a.hpp", "a.C"],
        ),
    ] {
        for path in paths {
            let b = buffer("text", path);
            let mut state = LanguageState::default();
            state.activate(&scope());
            opened(&mut state, &b);
            opt_in(&mut state);
            state.servers[0].language_id = language.into();
            state.servers[0].file_extensions = extensions.iter().map(|s| (*s).into()).collect();
            assert!(kanto_contracts::projects::language::server_compatible(
                language,
                &state.servers[0].file_extensions,
                kanto_frontend_shared::editor::language_id(path),
                path
            ));
            assert!(state.can_request(&b), "{path}");
            state.servers[0].file_extensions = vec!["unrelated".into()];
            assert!(!state.can_request(&b));
        }
    }
}

#[test]
fn no_request_goes_out_without_a_server_chosen_in_settings() {
    let b = buffer("fn a() {}", "a.rs");
    let mut state = LanguageState::default();
    state.activate(&scope());
    opened(&mut state, &b);
    assert!(!state.can_request(&b), "nothing is chosen yet");
    opt_in(&mut state);
    assert!(state.can_request(&b));
    state.selected_server = Some("not-registered".into());
    assert!(!state.can_request(&b), "a chosen server must be registered");
    opt_in(&mut state);
    let mut next = scope();
    next.chat_epoch += 1;
    state.activate(&next);
    assert!(
        !state.can_request(&b),
        "a new epoch forgets the chosen server"
    );
}
#[test]
fn a_reply_must_match_its_request_and_its_shape() {
    let b = buffer("fn a() {}", "a.rs");
    let mut state = LanguageState::default();
    state.activate(&scope());
    opened(&mut state, &b);
    opt_in(&mut state);
    let request = request_for(&mut state, &b, LanguageOperation::Hover { offset: 3 });
    let reply = LanguageReply {
        document: request.document.clone(),
        request_id: request.request_id.clone(),
        result: LanguageResult::Hover {
            contents: vec!["fn a()".into()],
            range: None,
        },
    };
    let mut wrong = reply.clone();
    wrong.document.document_id = "another-model".into();
    assert!(!state.accept_lsp(&request, wrong, &b));
    let mut wrong = reply.clone();
    wrong.request_id = "another-request".into();
    assert!(!state.accept_lsp(&request, wrong, &b));
    let mut wrong = reply.clone();
    wrong.result = LanguageResult::Diagnostics {
        items: vec![],
        incomplete: false,
    };
    assert!(!state.accept_lsp(&request, wrong, &b));
    assert!(state.accept_lsp(&request, reply, &b));
    assert_eq!(state.hover.as_ref().map(|h| h.at), Some(3));
    assert_eq!(b.source(), "fn a() {}");
    assert!(!b.dirty());
}
#[test]
fn a_definition_and_diagnostics_never_change_the_text() {
    let mut b = buffer("fn a() {}\nfn b() {}", "a.rs");
    b.insert(0, "// dirty\n").unwrap();
    let source = b.source();
    let rev = b.revision();
    let mut state = LanguageState::default();
    state.activate(&scope());
    opened(&mut state, &b);
    opt_in(&mut state);
    let request = request_for(
        &mut state,
        &b,
        LanguageOperation::Locate {
            target: LocateTarget::Definition,
            offset: 3,
        },
    );
    let places = LanguageReply {
        document: request.document.clone(),
        request_id: request.request_id.clone(),
        result: LanguageResult::Places(vec![Place {
            path: "a.rs".into(),
            line: 2,
            column: Some(1),
            text: "fn b() {}".into(),
        }]),
    };
    assert!(state.accept_lsp(&request, places, &b));
    assert_eq!(b.source(), source);
    assert_eq!(b.revision(), rev);
    assert!(b.dirty());

    let request = request_for(&mut state, &b, LanguageOperation::Diagnostics);
    let reply = LanguageReply {
        document: request.document.clone(),
        request_id: request.request_id.clone(),
        result: LanguageResult::Diagnostics {
            items: vec![LanguageDiagnostic {
                range: ByteRange { start: 0, end: 2 },
                severity: Some(1),
                message: "expected item".into(),
                source: None,
                code: None,
            }],
            incomplete: false,
        },
    };
    assert!(state.accept_lsp(&request, reply, &b));
    assert_eq!(state.diagnostics.len(), 1);
    assert_eq!(b.source(), source);
    assert_eq!(b.revision(), rev);
}
#[test]
fn edit_proposals_and_renames_are_refused_for_this_surface() {
    let b = buffer("fn a() {}", "a.rs");
    let mut state = LanguageState::default();
    state.activate(&scope());
    opened(&mut state, &b);
    opt_in(&mut state);
    let request = request_for(&mut state, &b, LanguageOperation::Symbols);
    let reply = LanguageReply {
        document: request.document.clone(),
        request_id: request.request_id.clone(),
        result: LanguageResult::EditProposal(vec![]),
    };
    assert!(!state.accept_lsp(&request, reply, &b));
    assert_eq!(b.source(), "fn a() {}");
    assert!(!b.dirty());
}
#[test]
fn a_diagnostic_splits_its_text_and_shows_the_most_severe_one() {
    let runs = vec![projection::Run {
        start: 0,
        text: "let x = 1;".into(),
        selected: false,
        caret: false,
    }];
    let diagnostics = vec![
        LanguageDiagnostic {
            range: ByteRange { start: 4, end: 5 },
            severity: Some(2),
            message: "warning".into(),
            source: None,
            code: None,
        },
        LanguageDiagnostic {
            range: ByteRange { start: 4, end: 9 },
            severity: Some(1),
            message: "error".into(),
            source: None,
            code: None,
        },
    ];
    let styled = decorate(runs, None, &diagnostics);
    let severity = |start: usize| {
        styled
            .iter()
            .find(|s| s.run.start == start)
            .unwrap()
            .severity
    };
    assert_eq!(severity(0), None);
    assert_eq!(severity(4), Some("error"));
    assert_eq!(severity(5), Some("error"));
    assert_eq!(severity(9), None);
}
