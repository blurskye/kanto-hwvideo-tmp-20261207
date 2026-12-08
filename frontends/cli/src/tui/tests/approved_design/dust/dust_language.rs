//! Full mounted public-DTO progression, not direct injection into language state.
use super::*;

pub(super) fn confirm(app: &mut TuiApp) {
    painted(app, 186, 46); // confirmation authority belongs to a painted fresh key
    key(app, KeyCode::Enter, KeyModifiers::NONE);
}
pub(super) fn action(app: &mut TuiApp, index: usize, expected: &str) {
    key(app, KeyCode::F(9), KeyModifiers::NONE);
    for _ in 0..index {
        key(app, KeyCode::Down, KeyModifiers::NONE);
    }
    confirm(app);
    await_text(app, expected); // drives open/change -> syntax -> LSP poll boundaries
}
fn operations(daemon: &Loopback) -> Vec<LanguageRequest> {
    requests(daemon, LSP)
}
fn assert_order(daemon: &Loopback) {
    let requests = daemon.requests.lock().unwrap();
    let open = requests
        .iter()
        .position(|(p, _)| p == LANGUAGE_OPEN)
        .unwrap();
    let syntax = requests.iter().position(|(p, _)| p == SYNTAX).unwrap();
    let operation = requests.iter().position(|(p, _)| p == LSP).unwrap();
    assert!(open < syntax && syntax < operation);
}

#[test]
fn mounted_dust_syntax_hover_and_diagnostics_have_exact_document_custody() {
    let daemon = daemon(Fault::None);
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, PATH);
    let revision = file(&app).revision();
    action(&mut app, 0, "Returns a greeting");
    let hover = operations(&daemon).pop().unwrap();
    assert!(matches!(
        hover.operation,
        LanguageOperation::Hover { offset: 0 }
    ));
    assert!(hover.server_id.is_empty());
    assert_eq!(hover.document.revision, revision + 1);
    assert_eq!(hover.document.document_id, format!("synthetic:{PATH}"));
    assert_eq!(hover.document.scope.runtime_id, Loopback::RUNTIME_ID);
    assert_eq!(hover.document.scope.project_directory_id, "fixture-project");
    assert_eq!(hover.document.scope.chat_id, Some(7));
    assert!(!hover.document.scope.client_epoch.is_empty());
    assert_order(&daemon);
    assert_eq!(file(&app).source(), SOURCE);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    let frame = painted(&mut app, 186, 46);
    // Fixture supplies keyword bytes 0..3. Inspect u/b rather than the p caret.
    assert!(frame.content.windows(3).any(|c| c[0].symbol() == "p"
        && c[1].symbol() == "u"
        && c[2].symbol() == "b"
        && c[1].fg == theme::SYNTAX_KEYWORD
        && c[2].fg == theme::SYNTAX_KEYWORD));
    action(&mut app, 4, "Add a test for an empty name.");
    let diagnostics = operations(&daemon).pop().unwrap();
    assert!(matches!(
        diagnostics.operation,
        LanguageOperation::Diagnostics
    ));
    assert_eq!(diagnostics.document, hover.document);
    assert_ne!(diagnostics.request_id, hover.request_id);
    confirm(&mut app); // deliberate jump to diagnostic's exact byte range
    assert_eq!(
        file(&app).slice(file(&app).selections()[0].range()),
        "greeting"
    );
    assert_eq!(file(&app).revision(), revision);
    assert!(!file(&app).dirty());
    assert_eq!(daemon.count(VALIDATE), 0);
    assert_eq!(daemon.count(START), 0);
    no_effects(&daemon);
}

#[test]
fn mounted_dust_completion_and_format_require_preview_validation_fresh_confirmation_and_undo() {
    use crossterm::event::KeyEventKind;
    for (index, result, replacement) in [
        (
            1,
            "greet_person",
            SOURCE.replacen("greeting", "greet_person", 1),
        ),
        (
            5,
            "Enter: preview edit",
            SOURCE.replacen("  format!", "    format!", 1),
        ),
    ] {
        let daemon = daemon(Fault::None);
        let runtime = runtime();
        let mut app = fixture(&daemon, &runtime);
        open(&mut app, PATH);
        let address = file(&app) as *const _;
        let revision = file(&app).revision();
        action(&mut app, index, result);
        assert_eq!(
            file(&app).source(),
            SOURCE,
            "result arrival never applies edits"
        );
        assert_eq!(daemon.count(VALIDATE), 0);
        confirm(&mut app);
        assert!(screen(&mut app, 186, 46).contains("Preview. Enter checks it"));
        assert_eq!(file(&app).source(), SOURCE);
        assert_eq!(
            daemon.count(VALIDATE),
            0,
            "opening a preview is not validation"
        );
        confirm(&mut app);
        await_text(&mut app, "Press a to apply.");
        assert_eq!(
            file(&app).source(),
            SOURCE,
            "validation response only arms a fresh confirmation"
        );
        assert_eq!(file(&app).revision(), revision);
        let validations: Vec<ValidateEdits> = requests(&daemon, VALIDATE);
        assert_eq!(validations.len(), 1);
        let proposal = &validations[0].proposals[0];
        let operation = operations(&daemon).pop().unwrap();
        assert_eq!(proposal.document, operation.document);
        assert_eq!(validations[0].scope, operation.document.scope);
        assert_eq!(proposal.path, PATH);
        assert_eq!(proposal.document.revision, revision + 1);
        if index == 1 {
            assert!(matches!(
                operation.operation,
                LanguageOperation::Completion { offset: 0 }
            ));
            assert_eq!(
                proposal.edits,
                [TextEdit {
                    range: ByteRange { start: 7, end: 15 },
                    text: "greet_person".into()
                }]
            );
        } else {
            assert!(matches!(
                operation.operation,
                LanguageOperation::Formatting {
                    tab_size: 4,
                    insert_spaces: true
                }
            ));
        }
        terminal::dispatch(
            &mut app,
            Event::Key(KeyEvent::new_with_kind(
                KeyCode::Enter,
                KeyModifiers::NONE,
                KeyEventKind::Repeat,
            )),
        )
        .unwrap();
        assert_eq!(
            file(&app).source(),
            SOURCE,
            "key repeat cannot confirm a language edit"
        );
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE); // not repainted after repeat
        assert_eq!(
            file(&app).source(),
            SOURCE,
            "unpainted preview has no apply authority"
        );
        confirm(&mut app);
        assert_eq!(
            file(&app).source(),
            SOURCE,
            "even a painted Enter cannot apply the validated preview"
        );
        painted(&mut app, 186, 46);
        key(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(file(&app).source(), replacement);
        assert_eq!(
            file(&app).revision(),
            revision + 1,
            "one Buffer transaction"
        );
        assert!(file(&app).dirty() && file(&app).can_undo());
        assert_eq!(file(&app) as *const _, address);
        assert_eq!(file(&app).source_revision, FileRevision("ab".repeat(32)));
        // Poll only now: typing/applying doesn't synchronously refresh syntax.
        action(&mut app, 0, "Returns a greeting");
        assert_eq!(
            operations(&daemon).last().unwrap().document.revision,
            file(&app).revision() + 1
        );
        assert_eq!(daemon.count(LANGUAGE_CHANGE), 1);
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('u'), KeyModifiers::NONE);
        assert_eq!(file(&app).source(), SOURCE);
        assert!(!file(&app).dirty());
        assert!(file(&app).can_redo());
        action(&mut app, 4, "Add a test for an empty name.");
        assert_eq!(
            operations(&daemon).last().unwrap().document.revision,
            file(&app).revision() + 1
        );
        assert_eq!(
            daemon.count(LANGUAGE_CHANGE),
            2,
            "Undo synchronizes its own new source revision"
        );
        assert_eq!(file(&app) as *const _, address);
        assert_eq!(app.selected().editor.text(), "retained composer 界👩‍💻");
        assert_eq!(daemon.count(OPEN), 1);
        assert_eq!(daemon.count(START), 0);
        assert_order(&daemon);
        no_effects(&daemon);
    }
}

#[test]
fn mounted_dust_language_rejects_wrong_id_scope_revision_operation_and_changed_validation() {
    for fault in [
        Fault::RequestId,
        Fault::Scope,
        Fault::Revision,
        Fault::Operation,
        Fault::Validation,
    ] {
        let daemon = daemon(fault);
        let runtime = runtime();
        let mut app = fixture(&daemon, &runtime);
        open(&mut app, PATH);
        let revision = file(&app).revision();
        if matches!(fault, Fault::Validation) {
            action(&mut app, 1, "greet_person");
            confirm(&mut app);
            confirm(&mut app);
            await_text(&mut app, "Couldn't apply the edit.");
            assert_eq!(daemon.count(VALIDATE), 1);
        } else {
            action(&mut app, 0, "Couldn't get suggestions.");
        }
        confirm(&mut app); // a notice must never become a confirmation
        assert_eq!(file(&app).source(), SOURCE);
        assert_eq!(file(&app).revision(), revision);
        assert!(!file(&app).dirty());
        assert!(!screen(&mut app, 186, 46).contains("Returns a greeting"));
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
        paste(&mut app, "// still editable\n");
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('u'), KeyModifiers::NONE);
        assert_eq!(file(&app).source(), SOURCE);
        no_effects(&daemon);
    }
}

#[test]
fn mounted_dust_unavailable_language_and_cancelled_preview_leave_source_and_undo_intact() {
    for fault in [Fault::Unavailable, Fault::None] {
        let daemon = daemon(fault);
        let runtime = runtime();
        let mut app = fixture(&daemon, &runtime);
        open(&mut app, PATH);
        if matches!(fault, Fault::Unavailable) {
            action(&mut app, 0, "No compatible language server is registered.");
            assert!(!screen(&mut app, 186, 46).contains("configure an installed server"));
        } else {
            action(&mut app, 1, "greet_person");
            confirm(&mut app);
            assert!(screen(&mut app, 186, 46).contains("Preview. Enter checks it"));
        }
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(file(&app).source(), SOURCE);
        assert!(!file(&app).dirty());
        assert_eq!(daemon.count(VALIDATE), 0);
        assert_eq!(daemon.count(START), 0);
        assert_eq!(daemon.count("/api/lsp/start"), 0);
        no_effects(&daemon);
    }
}
