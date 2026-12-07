use super::*;
use crate::tui::{events::TabId, settings::SettingsOwner, Completion, TuiApp, TuiState};
use crossterm::event::KeyEvent;
use kanto_client::{connection::ResourceContext, http::HttpConnection};
use kanto_contracts::{
    memory::{MemoryScope, MemorySettings},
    providers::catalog::ModelProtocol,
};
use ratatui::{backend::TestBackend, Terminal};

const CHAT: i64 = 7;

fn session() -> Session {
    Session::new(
        HttpConnection::new("http://127.0.0.1:1", "disposable-fixture")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        },
    )
}
fn request(session: &Session, generation: u64) -> RequestOwner {
    RequestOwner::capture(TabId(1), session, 1, generation, CHAT)
}
fn snapshot(mode: MemoryLayers, revision: i64) -> MemorySettingsSnapshot {
    MemorySettingsSnapshot {
        revision,
        settings: MemorySettings {
            layers: mode,
            ..Default::default()
        },
    }
}
fn memory(id: &str, version: u64) -> StoredMemory {
    StoredMemory {
        id: id.into(),
        version,
        scope: MemoryScope::User,
        scope_id: 0,
        owner_id: "owner".into(),
        title: "Coffee".into(),
        folder: "personal".into(),
        kind: MemoryKind::Preference,
        when: None,
        content: "Black".into(),
        pinned: false,
        lifecycle: MemoryLifecycle::Active,
        provenance: "explicit".into(),
        sources: vec![],
        desired_embedding_space: None,
        updated_at: "now".into(),
    }
}
fn memories(records: Vec<StoredMemory>, more: bool) -> Content {
    Content::Memories {
        query: String::new(),
        append: false,
        page: Ok(MemoryPage { records, more }),
    }
}
fn reply(job: Job, result: Result<Data, ClientError>) -> Outcome {
    Outcome {
        owner: job.owner,
        result,
    }
}
/// A panel that has read the settings and what the saved mode shows.
fn open(mode: MemoryLayers, content: Content) -> (Owner, Session) {
    let session = session();
    let mut owner = Owner::default();
    let job = owner.open(request(&session, 1)).unwrap();
    let loaded = Data::Loaded {
        snapshot: snapshot(mode, 3),
        content,
    };
    assert!(owner.accept(reply(job, Ok(loaded))).is_none());
    (owner, session)
}
fn key(owner: &mut Owner, code: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
    owner.input(&Event::Key(KeyEvent::new(code, modifiers)), None)
}
fn press(owner: &mut Owner, code: KeyCode) -> Option<Action> {
    key(owner, code, KeyModifiers::NONE)
}
fn ctrl(owner: &mut Owner, c: char) -> Option<Action> {
    key(owner, KeyCode::Char(c), KeyModifiers::CONTROL)
}
fn type_text(owner: &mut Owner, text: &str) {
    for c in text.chars() {
        press(owner, KeyCode::Char(c));
    }
}
fn down(owner: &mut Owner, times: usize) {
    for _ in 0..times {
        press(owner, KeyCode::Down);
    }
}
fn request_of(action: Option<Action>) -> Operation {
    match action {
        Some(Action::Request(operation)) => operation,
        _ => panic!("the panel asked for nothing"),
    }
}
fn write(action: Option<Action>) -> SubmitMemoryOperation {
    match request_of(action) {
        Operation::Submit(sent) => sent,
        _ => panic!("the panel asked for something other than a write"),
    }
}
/// Starts `operation` the way the app does.
fn start(owner: &mut Owner, session: &Session, generation: u64, operation: Operation) -> Job {
    owner
        .begin(request(session, generation), operation)
        .unwrap()
}
/// The machine's answer to `sent`.
fn answer(
    sent: &SubmitMemoryOperation,
    outcome: MemoryOperationOutcome,
) -> Result<Data, ClientError> {
    Ok(Data::Status(MemoryOperationStatus {
        reference: sent.reference.clone(),
        expected_revision: Some(sent.intent.expected_revision()),
        outcome,
    }))
}
/// What the machine saves for a settings write: the same settings, one revision on.
fn confirmed_settings(sent: &SubmitMemoryOperation) -> MemoryOperationOutcome {
    let MemoryOperationIntent::Settings(save) = &sent.intent else {
        panic!("not a settings write")
    };
    MemoryOperationOutcome::ConfirmedSettings(MemorySettingsSnapshot {
        revision: save.value.revision + 1,
        settings: save.value.settings.clone(),
    })
}
fn draw_text(terminal: &mut Terminal<TestBackend>) -> String {
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}
fn rendered(owner: &Owner) -> String {
    let mut terminal = Terminal::new(TestBackend::new(100, 32)).unwrap();
    terminal
        .draw(|frame| {
            draw(
                frame,
                frame.area(),
                ratatui::layout::Rect::ZERO,
                owner,
                true,
            )
        })
        .unwrap();
    draw_text(&mut terminal)
}
/// A panel whose layers write was sent and never answered.
fn unconfirmed() -> (Owner, Session, SubmitMemoryOperation) {
    let (mut owner, session) = open(MemoryLayers::FOLDER, Content::Nothing);
    press(&mut owner, KeyCode::Right);
    let sent = write(ctrl(&mut owner, 's'));
    let job = start(&mut owner, &session, 2, Operation::Submit(sent.clone()));
    assert!(owner.blockers().pending_effect);
    assert!(
        matches!(owner.accept(reply(job, Err(ClientError::Offline))), Some(Operation::Check(check)) if check.reference == sent.reference)
    );
    assert!(owner.status.is_empty());
    (owner, session, sent)
}

#[test]
fn rows_follow_the_apps_page_for_each_mode() {
    let rows = |mode, content| open(mode, content).0.rows();
    assert!(rows(MemoryLayers::OFF, Content::Nothing) == [Row::Mode]);
    assert!(rows(MemoryLayers::FOLDER, Content::Nothing) == [Row::Mode]);
    assert!(
        rows(
            MemoryLayers::LEARNER,
            memories(vec![memory("a", 1), memory("b", 1)], true)
        ) == [
            Row::Mode,
            Row::AgentModel,
            Row::Search,
            Row::Memory(0),
            Row::Memory(1),
            Row::More
        ]
    );
    assert!(
        rows(MemoryLayers::LEARNER, memories(vec![], false))
            == [Row::Mode, Row::AgentModel, Row::Search]
    );
}

#[test]
fn memories_need_a_saved_chat() {
    let session = session();
    let mut owner = Owner::default();
    let job = owner
        .open(RequestOwner::capture(TabId(1), &session, 1, 1, 0))
        .unwrap();
    let loaded = Data::Loaded {
        snapshot: snapshot(MemoryLayers::LEARNER, 3),
        content: Content::Nothing,
    };
    owner.accept(reply(job, Ok(loaded)));
    assert!(owner.rows() == [Row::Mode, Row::AgentModel]);
    assert!(rendered(&owner).contains("No saved memories yet."));
}

#[test]
fn the_panel_uses_the_labels_of_the_apps_page() {
    let (owner, _) = open(MemoryLayers::LEARNER, memories(vec![memory("a", 1)], false));
    let text = rendered(&owner);
    for label in [
        "Dedicated memory agent",
        "Agent model",
        "DeepSeek V4.1 Flash",
        "Saved memories",
        "Search memories",
        "Coffee",
        "Preference · All my chats",
    ] {
        assert!(text.contains(label), "{label}");
    }
    let (off, _) = open(MemoryLayers::OFF, Content::Nothing);
    let text = rendered(&off);
    assert!(text.contains(" Off  ▾ "));
    assert!(!text.contains("[ ] Off"));
    assert!(!text.contains("Memory size"));
}

#[test]
fn the_memory_agent_can_use_the_chats_model_as_a_direct_account_model() {
    let (mut owner, _) = open(MemoryLayers::LEARNER, memories(vec![], false));
    let pin = ModelPin {
        provider_id: "openai".into(),
        account_id: "work".into(),
        model_id: "gpt-x".into(),
        catalog_revision: 1,
        protocol: ModelProtocol::OpenAiResponses,
    };
    let direct = Some(ModelSelection::Direct {
        provider_id: "openai".into(),
        account_id: "work".into(),
        model_id: "gpt-x".into(),
        protocol: ModelProtocol::OpenAiResponses,
    });
    let right = Event::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    down(&mut owner, 1);
    owner.input(&right, Some(&pin));
    assert!(owner.agent_model == direct);
    assert_eq!(owner.agent_model_label(), "gpt-x");
    let sent = write(ctrl(&mut owner, 's'));
    let MemoryOperationIntent::Settings(save) = &sent.intent else {
        panic!("expected a settings write")
    };
    assert!(save.value.settings.agent_model == direct);
    owner.input(&right, Some(&pin));
    assert!(owner.agent_model.is_none());
    assert_eq!(owner.agent_model_label(), "DeepSeek V4.1 Flash");
}

#[test]
fn a_write_without_a_reply_is_checked_and_never_sent_again() {
    let (mut owner, session, sent) = unconfirmed();
    assert!(owner.lost.is_some());
    assert!(owner.blockers().pending_effect && owner.blockers().dirty);
    assert!(ctrl(&mut owner, 's').is_none());
    assert_eq!(owner.status, "Couldn't confirm the save.");
    let Operation::Check(checked) = request_of(press(&mut owner, KeyCode::F(5))) else {
        panic!("F5 should check the write")
    };
    assert!(checked.reference == sent.reference);
    let job = start(&mut owner, &session, 3, Operation::Check(checked));
    owner.accept(reply(job, answer(&sent, confirmed_settings(&sent))));
    assert!(owner.lost.is_none());
    let saved = owner.saved.as_ref().unwrap();
    assert_eq!(
        (saved.revision, saved.settings.layers),
        (4, MemoryLayers::LEARNER)
    );
    assert!(!owner.blockers().dirty && !owner.blockers().pending_effect);
}

#[test]
fn a_check_that_finds_nothing_lets_the_user_save_again() {
    let (mut owner, session, sent) = unconfirmed();
    let job = start(&mut owner, &session, 3, Operation::Check(sent.clone()));
    owner.accept(reply(
        job,
        answer(&sent, MemoryOperationOutcome::NotObserved),
    ));
    assert!(owner.lost.is_none() && owner.settings_dirty());
    assert!(owner.status.is_empty());
    assert!(write(ctrl(&mut owner, 's')).reference != sent.reference);
}

#[test]
fn a_refused_write_keeps_the_edit() {
    let (mut owner, session) = open(MemoryLayers::FOLDER, Content::Nothing);
    press(&mut owner, KeyCode::Right);
    let sent = write(ctrl(&mut owner, 's'));
    let job = start(&mut owner, &session, 2, Operation::Submit(sent));
    owner.accept(reply(job, Err(ClientError::Forbidden)));
    assert!(owner.lost.is_none() && owner.settings_dirty());
    assert!(owner.status == "Couldn't save.");
    let sent = write(ctrl(&mut owner, 's'));
    let job = start(&mut owner, &session, 3, Operation::Submit(sent.clone()));
    let refusal = MemoryOperationOutcome::Refused(MemoryOperationRefusal::VersionConflict);
    owner.accept(reply(job, answer(&sent, refusal)));
    assert!(owner.lost.is_none() && owner.settings_dirty());
    assert!(owner.status == MEMORY_CHANGED);
}

#[test]
fn pin_and_delete_use_the_version_that_is_listed() {
    let (mut owner, session) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    down(&mut owner, 3);
    assert!(owner.row() == Some(Row::Memory(0)));
    let sent = write(press(&mut owner, KeyCode::Char('p')));
    let MemoryOperationIntent::Correct(request) = &sent.intent else {
        panic!("expected a correction")
    };
    assert!(request.pinned && request.id == "coffee");
    assert_eq!((request.expected_version, request.chat_id), (7, CHAT));
    let job = start(&mut owner, &session, 2, Operation::Submit(sent.clone()));
    let pinned = StoredMemory {
        pinned: true,
        ..memory("coffee", 8)
    };
    owner.accept(reply(
        job,
        answer(&sent, MemoryOperationOutcome::ConfirmedMemory(pinned)),
    ));
    assert!(owner.records[0].pinned && owner.records[0].version == 8);
    let text = rendered(&owner);
    assert!(text.contains("Coffee") && text.contains("Preference") && text.contains("Pinned"));

    press(&mut owner, KeyCode::Char('d'));
    assert!(rendered(&owner).contains("Delete this memory?"));
    assert!(press(&mut owner, KeyCode::Char('n')).is_none());
    assert!(owner.confirm_delete.is_none());
    press(&mut owner, KeyCode::Char('d'));
    let sent = write(press(&mut owner, KeyCode::Char('y')));
    let MemoryOperationIntent::Delete(delete) = &sent.intent else {
        panic!("expected a delete")
    };
    assert!(delete.confirmed && delete.expected_version == 8);
    let job = start(&mut owner, &session, 3, Operation::Submit(sent.clone()));
    let gone = StoredMemory {
        lifecycle: MemoryLifecycle::Deleted,
        content: String::new(),
        ..memory("coffee", 9)
    };
    owner.accept(reply(
        job,
        answer(&sent, MemoryOperationOutcome::ConfirmedMemory(gone)),
    ));
    assert!(owner.records.is_empty());
}

#[test]
fn a_refresh_replaces_the_text_of_an_open_record() {
    let (mut owner, _) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    down(&mut owner, 3);
    press(&mut owner, KeyCode::Enter);
    assert!(owner.screen == Screen::Record);
    let newer = StoredMemory {
        title: "Tea".into(),
        ..memory("coffee", 8)
    };
    owner.show(memories(vec![newer], false), false);
    assert!(owner.screen == Screen::Record);
    assert_eq!(owner.edit.as_ref().unwrap().base.version, 8);
    assert!(rendered(&owner).contains("Tea"));
    assert!(!rendered(&owner).contains("Coffee"));
    owner.show(memories(vec![], false), false);
    assert!(owner.edit.is_none() && owner.screen == Screen::Rows);
}

#[test]
fn a_dirty_memory_missing_after_refresh_can_be_reopened_and_discarded() {
    let (mut owner, _) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    down(&mut owner, 3);
    press(&mut owner, KeyCode::Enter);
    type_text(&mut owner, " unsaved");
    let text = owner.edit.as_ref().unwrap().title.text().to_owned();
    assert!(owner.record_unsaved());
    owner.show(memories(vec![], false), false);
    press(&mut owner, KeyCode::Esc);
    let rows = owner.rows();
    owner.selected = rows.iter().position(|row| *row == Row::Draft).unwrap();
    assert!(rendered(&owner).contains("Unsaved memory"));
    press(&mut owner, KeyCode::Enter);
    assert!(owner.screen == Screen::Record);
    assert_eq!(owner.edit.as_ref().unwrap().title.text(), text);
    ctrl(&mut owner, 'd');
    assert!(!owner.record_unsaved());
    press(&mut owner, KeyCode::Esc);
    assert!(owner.edit.is_none());
    assert!(!owner.rows().contains(&Row::Draft));
}

#[test]
fn a_pin_keeps_unsaved_text_on_the_version_it_was_typed_against() {
    let (mut owner, session) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    down(&mut owner, 3);
    press(&mut owner, KeyCode::Enter);
    type_text(&mut owner, "!");
    press(&mut owner, KeyCode::Esc);
    assert!(owner.edit.as_ref().unwrap().dirty());
    let sent = write(press(&mut owner, KeyCode::Char('p')));
    let job = start(&mut owner, &session, 2, Operation::Submit(sent.clone()));
    let pinned = StoredMemory {
        pinned: true,
        ..memory("coffee", 8)
    };
    owner.accept(reply(
        job,
        answer(&sent, MemoryOperationOutcome::ConfirmedMemory(pinned)),
    ));
    let edit = owner.edit.as_ref().unwrap();
    assert_eq!(edit.base.version, 7);
    assert!(edit.dirty());
}

#[test]
fn a_second_pin_does_not_rebase_an_unsaved_draft() {
    let (mut owner, session) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    down(&mut owner, 3);
    press(&mut owner, KeyCode::Enter);
    type_text(&mut owner, "!");
    press(&mut owner, KeyCode::Esc);
    for (generation, version, pinned) in [(2, 8, true), (3, 9, false)] {
        let sent = write(press(&mut owner, KeyCode::Char('p')));
        let job = start(
            &mut owner,
            &session,
            generation,
            Operation::Submit(sent.clone()),
        );
        let acknowledged = StoredMemory {
            pinned,
            ..memory("coffee", version)
        };
        owner.accept(reply(
            job,
            answer(&sent, MemoryOperationOutcome::ConfirmedMemory(acknowledged)),
        ));
    }
    let edit = owner.edit.as_ref().unwrap();
    assert_eq!(edit.base.version, 7);
    assert!(edit.dirty());
}

#[test]
fn a_saved_draft_is_clean_after_its_acknowledgement() {
    let (mut owner, session) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    down(&mut owner, 3);
    press(&mut owner, KeyCode::Enter);
    type_text(&mut owner, "!");
    let sent = write(ctrl(&mut owner, 's'));
    let job = start(&mut owner, &session, 2, Operation::Submit(sent.clone()));
    let saved = StoredMemory {
        title: "Coffee!".into(),
        ..memory("coffee", 8)
    };
    owner.accept(reply(
        job,
        answer(&sent, MemoryOperationOutcome::ConfirmedMemory(saved)),
    ));
    let edit = owner.edit.as_ref().unwrap();
    assert_eq!(edit.base.version, 8);
    assert!(!edit.dirty());
}

#[test]
fn an_edited_memory_is_sent_whole_and_a_blank_title_is_not() {
    let (mut owner, _) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    down(&mut owner, 3);
    press(&mut owner, KeyCode::Enter);
    assert!(owner.screen == Screen::Record);
    ctrl(&mut owner, 'u');
    assert!(ctrl(&mut owner, 's').is_none());
    assert_eq!(owner.status, "Add a title.");
    type_text(&mut owner, "Tea");
    let sent = write(ctrl(&mut owner, 's'));
    let MemoryOperationIntent::Correct(request) = &sent.intent else {
        panic!("expected a correction")
    };
    let kept = (request.folder.as_str(), request.content.as_str());
    assert_eq!(
        (request.title.as_str(), kept),
        ("Tea", ("personal", "Black"))
    );
    assert_eq!((request.expected_version, request.chat_id), (7, CHAT));
}

fn app() -> TuiApp {
    TuiApp::new(TuiState {
        connection: session(),
        runtime: None,
        no_color: false,
        access: None,
        codemode: kanto_contracts::configuration::Codemode::Only,
    })
}
fn app_key(app: &mut TuiApp, code: KeyCode, modifiers: KeyModifiers) {
    app.handle_event(Event::Key(KeyEvent::new(code, modifiers)))
        .unwrap();
}

#[test]
fn the_memory_command_opens_the_panel_and_a_write_needs_the_runtime() {
    let mut app = app();
    app.handle_command("/memory").unwrap();
    assert!(app.selected().transcript.settings.memory.visible);
    let owner = app
        .selected()
        .transcript
        .settings
        .memory
        .pending
        .as_ref()
        .unwrap()
        .owner
        .clone();
    let loaded = Data::Loaded {
        snapshot: snapshot(MemoryLayers::FOLDER, 3),
        content: Content::Nothing,
    };
    app.apply_completion(Completion::MemorySettings(Outcome {
        owner,
        result: Ok(loaded),
    }))
    .unwrap();
    let mut terminal = Terminal::new(TestBackend::new(100, 32)).unwrap();
    crate::tui::terminal::draw(&mut terminal, &mut app).unwrap();
    let text = draw_text(&mut terminal);
    assert!(text.contains("Memory file only"));

    app_key(&mut app, KeyCode::Right, KeyModifiers::NONE);
    app_key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    let panel = &app.selected().transcript.settings.memory;
    assert!(panel.pending.is_none() && panel.settings_dirty());
    assert!(panel.status == "Couldn't save.");

    // Esc returns from the embedded screen to the window's section list; the
    // unsaved draft stays held.
    app_key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.selected().transcript.settings.hub.in_rows());
    assert!(app.selected().transcript.settings.blockers().dirty);
}

pub(in crate::tui::settings) fn dump_scene(dir: &std::path::Path, app: &mut crate::tui::TuiApp) {
    app.selected_mut().transcript.settings.memory = open(
        MemoryLayers::LEARNER,
        memories(
            vec![StoredMemory {
                pinned: true,
                ..memory("coffee", 7)
            }],
            false,
        ),
    )
    .0;
    crate::tui::test_support::dump_scene(dir, "settings-memory", app);
    let panel = &mut app.selected_mut().transcript.settings.memory;
    panel.selected = 4;
    press(panel, KeyCode::Enter);
    crate::tui::test_support::dump_scene(dir, "settings-memory-edit", app);
    let panel = &mut app.selected_mut().transcript.settings.memory;
    panel.screen = Screen::Rows;
    panel.ask_to_delete(0);
    crate::tui::test_support::dump_scene(dir, "settings-memory-delete", app);
    app.selected_mut().transcript.settings.memory =
        open(MemoryLayers::LEARNER, memories(vec![], false)).0;
    crate::tui::test_support::dump_scene(dir, "settings-memory-empty", app);

    let (mut panel, _, _) = unconfirmed();
    // The original check is quiet; trying to save again shows why it is blocked.
    assert!(ctrl(&mut panel, 's').is_none());
    let original = std::mem::replace(&mut app.selected_mut().transcript.settings.memory, panel);
    crate::tui::test_support::dump_scene(dir, "settings-memory-save-unconfirmed", app);
    app.selected_mut().transcript.settings.memory = original;
}

#[test]
fn failed_refresh_leaves_memories_until_a_read_succeeds() {
    let (mut owner, session) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    let read = Operation::Refresh(Read {
        mode: MemoryLayers::LEARNER,
        query: "tea".into(),
        after: None,
    });
    let job = start(&mut owner, &session, 2, read.clone());
    owner.accept(reply(
        job,
        Ok(Data::Refreshed(Content::Memories {
            query: "tea".into(),
            append: false,
            page: Err(ClientError::Offline),
        })),
    ));
    assert_eq!(owner.records[0].id, "coffee");
    assert!(owner.shown_query.is_empty());
    assert_eq!(owner.read_error, read_failure(MemoryLayers::LEARNER, false));
    let job = start(&mut owner, &session, 3, read);
    owner.accept(reply(
        job,
        Ok(Data::Refreshed(memories(vec![memory("tea", 1)], false))),
    ));
    assert_eq!(owner.records[0].id, "tea");
    assert!(owner.read_error.is_empty());
}

#[test]
fn failed_confirmation_read_keeps_the_original_write_without_a_notice() {
    let (mut owner, session, sent) = unconfirmed();
    let job = start(&mut owner, &session, 3, Operation::Check(sent.clone()));
    assert!(owner
        .accept(reply(job, Err(ClientError::Offline)))
        .is_none());
    assert!(owner.status.is_empty() && owner.settings_dirty());
    assert_eq!(owner.lost.as_ref().unwrap().reference, sent.reference);
    let reopened = owner.open(request(&session, 4)).unwrap();
    assert!(
        matches!(reopened.operation, Operation::Check(saved) if saved.reference == sent.reference)
    );
}

#[test]
fn rejected_delete_is_shown_once_and_clears_after_retry() {
    let (mut owner, session) = open(
        MemoryLayers::LEARNER,
        memories(vec![memory("coffee", 7)], false),
    );
    owner.selected = 3;
    let delete = |owner: &mut Owner| {
        owner.ask_to_delete(0);
        write(press(owner, KeyCode::Char('y')))
    };
    let sent = delete(&mut owner);
    let job = start(&mut owner, &session, 2, Operation::Submit(sent));
    owner.accept(reply(job, Err(ClientError::Forbidden)));
    let notice = "Couldn't delete the memory.";
    assert_eq!(rendered(&owner).matches(notice).count(), 1);
    let sent = delete(&mut owner);
    let job = start(&mut owner, &session, 3, Operation::Submit(sent.clone()));
    let gone = StoredMemory {
        lifecycle: MemoryLifecycle::Deleted,
        content: String::new(),
        ..memory("coffee", 8)
    };
    owner.accept(reply(
        job,
        answer(&sent, MemoryOperationOutcome::ConfirmedMemory(gone)),
    ));
    assert!(!rendered(&owner).contains(notice));
    assert!(owner.records.is_empty());
}
