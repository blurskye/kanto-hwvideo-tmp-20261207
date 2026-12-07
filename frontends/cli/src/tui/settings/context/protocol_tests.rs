use super::*;
use crate::tui::{
    settings::root_tests::{pump, Loopback},
    TuiApp,
};

fn key(app: &mut TuiApp, code: KeyCode, modifiers: KeyModifiers) {
    app.handle_key(crossterm::event::KeyEvent::new(code, modifiers))
        .unwrap();
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}
fn baseline() -> Configuration {
    let mut value = Configuration {
        revision: 7,
        machine_name: Some("Fixture".into()),
        ..Default::default()
    };
    value.set_primary_agent_prompt_text("原文\r\n👩‍💻 e\u{301}\n".into());
    value.preferences.subagents_enabled = false;
    value
}
fn edit(app: &mut TuiApp) {
    key(app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    for (i, value) in ["0002", "0", "60"].into_iter().enumerate() {
        if i > 0 {
            key(app, KeyCode::Tab, KeyModifiers::NONE);
        }
        key(app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        app.handle_paste(value.into()).unwrap();
    }
}
#[test]
fn actual_context_command_keyboard_policy_cas_preserves_composer_undo_and_unrelated_document() {
    let daemon = Loopback::new(|path, body| match path {
        "/api/app/configuration/load" => (200, serde_json::to_vec(&baseline()).unwrap()),
        "/api/app/configuration/save" => {
            let request: Configuration =
                serde_json::from_value(body["configuration"].clone()).unwrap();
            let mut expected = baseline();
            expected.preferences.chat_budget = Some(OrdinaryChatBudget {
                model_attempts: 2,
                tool_calls: 0,
                elapsed_seconds: 60,
            });
            assert_eq!(
                request, expected,
                "all unrelated settings/disabled profiles remain actual observed bytes"
            );
            expected.revision += 1;
            (200, serde_json::to_vec(&expected).unwrap())
        }
        _ => panic!("unexpected route {path}"),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.handle_paste("原文 composer\r\n".into()).unwrap();
    app.handle_paste("new edit".into()).unwrap();
    let address = &app.selected().editor as *const _;
    let revision = app.selected().editor.revision();
    assert!(app.handle_command("/context-settings").unwrap());
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .settings
            .context
            .form
            .as_ref()
            .unwrap()
            .base
            .is_some()
    });
    assert!(
        app.selected().transcript.model_pin.is_none(),
        "policy does not require guessed model/account"
    );
    edit(&mut app);
    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .settings
            .context
            .form
            .as_ref()
            .unwrap()
            .base
            .as_ref()
            .is_some_and(|base| base.revision == 8)
    });
    assert_eq!(daemon.requests.lock().unwrap().len(), 2);
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.revision(), revision);
    app.selected_mut().editor.undo();
    assert_eq!(app.selected().editor.text(), "原文 composer\r\n");
    assert_eq!(
        app.selected()
            .transcript
            .settings
            .context
            .form
            .as_ref()
            .unwrap()
            .fields[0]
            .text(),
        "0002"
    );
    let field = &app
        .selected()
        .transcript
        .settings
        .context
        .form
        .as_ref()
        .unwrap()
        .fields[0] as *const Editor;
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    app.open_settings_hub(crate::tui::settings::hub::Section::Context)
        .unwrap();
    assert_eq!(
        &app.selected()
            .transcript
            .settings
            .context
            .form
            .as_ref()
            .unwrap()
            .fields[0] as *const Editor,
        field
    );
    app.selected_mut()
        .transcript
        .settings
        .context
        .form
        .as_mut()
        .unwrap()
        .fields[0]
        .undo();
    assert!(app
        .selected()
        .transcript
        .settings
        .context
        .form
        .as_ref()
        .unwrap()
        .fields[0]
        .is_empty());
    assert_eq!(
        daemon.requests.lock().unwrap().len(),
        2,
        "reopen never reloads/resaves a retained editor"
    );
}
#[test]
fn lost_actual_configuration_ack_retains_custody_and_never_replays_on_save_hide_or_reopen() {
    let daemon = Loopback::new(|path, _| match path {
        "/api/app/configuration/load" => (200, serde_json::to_vec(&baseline()).unwrap()),
        "/api/app/configuration/save" => (0, vec![]),
        _ => panic!("unexpected route {path}"),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.open_settings_hub(crate::tui::settings::hub::Section::Context)
        .unwrap();
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .settings
            .context
            .form
            .as_ref()
            .unwrap()
            .base
            .is_some()
    });
    edit(&mut app);
    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    pump(&mut app, |app| {
        let form = app
            .selected()
            .transcript
            .settings
            .context
            .form
            .as_ref()
            .unwrap();
        // Let the quiet check finish before tearing down the HTTP fixture.
        form.reviewed.is_some() && form.pending.as_ref().is_some_and(|pending| pending.unknown)
    });
    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('h'), KeyModifiers::NONE);
    app.open_settings_hub(crate::tui::settings::hub::Section::Context)
        .unwrap();
    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    app.drain_runtime_events().unwrap();
    assert_eq!(
        daemon
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.ends_with("/save"))
            .count(),
        1
    );
    assert!(app.selected().transcript.settings.blockers().pending_effect);
    assert!(!app.guarded_quit());
}

#[test]
fn context_and_editor_saves_reuse_each_returned_revision() {
    let current = std::sync::Arc::new(std::sync::Mutex::new(baseline()));
    let server = current.clone();
    use kanto_contracts::configuration::operations::{
        ConfigurationOperationReceipt, ConfigurationOperationStatus, SubmitConfigurationOperation,
        SUBMIT,
    };
    let daemon = Loopback::new(move |path, body| {
        let mut config = server.lock().unwrap();
        let response = match path {
            "/api/app/configuration/save" => {
                let request: Configuration =
                    serde_json::from_value(body["configuration"].clone()).unwrap();
                assert_eq!(request.revision, config.revision);
                *config = request;
                config.revision += 1;
                serde_json::to_vec(&*config).unwrap()
            }
            SUBMIT => {
                let request: SubmitConfigurationOperation =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                let expected_revision = config.revision;
                assert_eq!(request.configuration.revision, expected_revision);
                *config = request.configuration;
                config.revision += 1;
                serde_json::to_vec(&ConfigurationOperationStatus::Accepted(
                    ConfigurationOperationReceipt {
                        reference: request.reference,
                        expected_revision,
                        configuration: config.clone(),
                    },
                ))
                .unwrap()
            }
            "/api/app/configuration/load" => serde_json::to_vec(&*config).unwrap(),
            _ => panic!("unexpected route {path}"),
        };
        (200, response)
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.handle_command("/context-settings").unwrap();
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .settings
            .context
            .config()
            .is_some()
    });
    key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .settings
            .context
            .config()
            .unwrap()
            .revision
            == 8
    });
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    app.open_settings_hub(crate::tui::settings::hub::Section::Editor)
        .unwrap();
    pump(&mut app, |app| {
        app.selected().transcript.settings.hub.config().is_some()
    });
    key(&mut app, KeyCode::Right, KeyModifiers::NONE);
    key(&mut app, KeyCode::Down, KeyModifiers::NONE); // Editor choice precedes Vim keys.
    key(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .settings
            .hub
            .config()
            .unwrap()
            .revision
            == 9
    });
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    app.handle_command("/context-settings").unwrap();
    key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .settings
            .context
            .config()
            .unwrap()
            .revision
            == 10
    });
    assert!(current.lock().unwrap().preferences.editor.vim_mode);
}
