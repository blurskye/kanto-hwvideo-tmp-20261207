use super::*;
use crate::tui::events::TabId;
use kanto_client::{connection::ResourceContext, http::HttpConnection};
use ratatui::layout::Rect;

fn session() -> crate::connection::Session {
    crate::connection::Session::new(
        HttpConnection::new("http://127.0.0.1:1", "fixture-only")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "fixture-owner".into(),
            project_directory_id: None,
        },
    )
}
fn ticket(session: &crate::connection::Session, generation: u64) -> RequestOwner {
    RequestOwner::capture(TabId(1), session, 1, generation, 7)
}
fn config(policy: Option<OrdinaryChatBudget>) -> Configuration {
    let mut value = Configuration {
        revision: 9,
        machine_name: Some("Fixture machine".into()),
        ..Default::default()
    };
    value.set_primary_agent_prompt_text("disabled/retained 原文 e\u{301}\r\n\r👩‍💻\n".into());
    value.preferences.subagents_enabled = false;
    value.preferences.chat_budget = policy;
    value
}
fn loaded(policy: Option<OrdinaryChatBudget>) -> (Owner, crate::connection::Session) {
    let session = session();
    let mut owner = Owner::default();
    let job = owner.begin(ticket(&session, 1)).unwrap();
    assert!(owner.accept(Outcome {
        ticket: job.ticket,
        saving: false,
        result: Ok(config(policy))
    }));
    (owner, session)
}
fn raw(owner: &mut Owner, enabled: bool, values: [&str; 3]) {
    let form = owner.form.as_mut().unwrap();
    form.enabled = enabled;
    form.selected = 1;
    for (field, text) in form.fields.iter_mut().zip(values) {
        field.set(text);
    }
}
fn key(owner: &mut Owner, code: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
    owner.input(&Event::Key(crossterm::event::KeyEvent::new(
        code, modifiers,
    )))
}
pub(in crate::tui) fn dump_context_scene(dir: &std::path::Path, app: &mut crate::tui::TuiApp) {
    let (mut owner, _) = loaded(None);
    let form = owner.form.as_mut().unwrap();
    form.instructions.clear();
    form.baseline.instructions.clear();
    app.selected_mut().transcript.settings.context = owner;
    crate::tui::test_support::dump_scene(dir, "settings-context-clean", app);
    key(
        &mut app.selected_mut().transcript.settings.context,
        KeyCode::Char('b'),
        KeyModifiers::CONTROL,
    );
    crate::tui::test_support::dump_scene(dir, "settings-context-defaults", app);

    let (mut owner, _) = loaded(Some(OrdinaryChatBudget::UNLIMITED));
    let form = owner.form.as_mut().unwrap();
    form.instructions = "Keep the original wording in quoted text.".into();
    form.baseline.instructions = form.instructions.clone();
    app.selected_mut().transcript.settings.context = owner;
    crate::tui::test_support::dump_scene(dir, "settings-context-no-limit", app);

    let (mut owner, session) = loaded(None);
    raw(&mut owner, true, ["2", "0", "60"]);
    owner.form.as_mut().unwrap().instructions = "Use short paragraphs.".into();
    let review = owner.review(ticket(&session, 2)).unwrap();
    let mut saved = Configuration {
        revision: 10,
        ..config(Some(OrdinaryChatBudget {
            model_attempts: 3,
            tool_calls: 10,
            elapsed_seconds: 120,
        }))
    };
    saved.preferences.model_rules.all.codemode = Some(Codemode::Only);
    assert!(owner.accept(Outcome {
        ticket: review.ticket,
        saving: false,
        result: Ok(saved.clone())
    }));
    app.selected_mut().transcript.settings.context = owner;
    crate::tui::test_support::dump_scene(dir, "settings-context", app);
    let owner = &mut app.selected_mut().transcript.settings.context;
    owner.form.as_mut().unwrap().selected = 0;
    key(owner, KeyCode::Enter, KeyModifiers::NONE);
    crate::tui::test_support::dump_scene(dir, "settings-context-dialog", app);
    let owner = &mut app.selected_mut().transcript.settings.context;
    key(owner, KeyCode::BackTab, KeyModifiers::SHIFT);
    crate::tui::test_support::dump_scene(dir, "settings-context-dialog-save", app);

    let (mut owner, session) = loaded(None);
    raw(&mut owner, true, ["2", "0", "60"]);
    owner.form.as_mut().unwrap().instructions = "Use short paragraphs.".into();
    let write = owner.save(ticket(&session, 2)).unwrap();
    assert!(!owner.accept(Outcome {
        ticket: write.ticket,
        saving: true,
        result: Err(ClientError::Rejected(500)),
    }));
    let review = owner.review(ticket(&session, 3)).unwrap();
    assert!(owner.accept(Outcome {
        ticket: review.ticket,
        saving: false,
        result: Ok(saved),
    }));
    app.selected_mut().transcript.settings.context = owner;
    crate::tui::test_support::dump_scene(dir, "settings-context-unconfirmed-save", app);
}

#[test]
fn context_heading_stays_pinned_with_the_tabs_as_limits_scroll() {
    use super::super::hub::Section;
    use crate::tui::{test_support::screen_rows, tests::app};

    for (width, height) in [(60, 20), (80, 24), (120, 40)] {
        for no_color in [false, true] {
            let mut app = app();
            app.state.no_color = no_color;
            app.open_settings_hub(Section::Context).unwrap();
            let (mut owner, _) = loaded(None);
            owner.form.as_mut().unwrap().instructions.clear();
            app.selected_mut().transcript.settings.context = owner;

            let row = |rows: &[String], label: &str| {
                rows.iter()
                    .position(|line| line.contains(label))
                    .unwrap_or_else(|| {
                        panic!("{label} missing at {width}x{height}:\n{}", rows.join("\n"))
                    })
            };
            let initial = screen_rows(&mut app, width, height);
            let tabs = row(&initial, "[Context] · Memory");
            let heading = row(&initial, "Context & memory ─");
            assert_eq!(heading, tabs + 2, "keep a blank line below the tabs");
            let instructions = row(&initial, "▌ Instructions for every agent");
            assert!(instructions > heading);

            for (code, modifiers, selected) in [
                (
                    KeyCode::Char('b'),
                    KeyModifiers::CONTROL,
                    "▌ Model attempts",
                ),
                (KeyCode::Down, KeyModifiers::NONE, "▌ Tool calls"),
                (KeyCode::Down, KeyModifiers::NONE, "▌ Seconds"),
            ] {
                key(
                    &mut app.selected_mut().transcript.settings.context,
                    code,
                    modifiers,
                );
                let shown = screen_rows(&mut app, width, height);
                assert_eq!(row(&shown, "[Context] · Memory"), tabs);
                assert_eq!(row(&shown, "Context & memory ─"), heading);
                assert!(row(&shown, selected) > heading);
                if height == 20 && selected == "▌ Seconds" {
                    assert!(!shown
                        .iter()
                        .any(|line| line.contains("Instructions for every agent")));
                }
            }
        }
    }
}

#[test]
fn limits_use_small_defaults_when_first_enabled() {
    let (mut owner, session) = loaded(None);
    assert_eq!(
        owner.form.as_ref().unwrap().raw(),
        RawPolicy::saved(&config(None))
    );
    assert!(!owner.blockers().dirty);
    assert!(owner.save(ticket(&session, 2)).is_err());
    key(&mut owner, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let save = owner.save(ticket(&session, 3)).unwrap();
    assert_eq!(
        save.request.unwrap().preferences.chat_budget,
        Some(OrdinaryChatBudget {
            model_attempts: 2,
            tool_calls: 0,
            elapsed_seconds: 60,
        })
    );
}

#[test]
fn saved_unlimited_values_are_shown_as_no_limit() {
    let saved = OrdinaryChatBudget::UNLIMITED;
    let (owner, _) = loaded(Some(saved));
    let draft = owner.form.as_ref().unwrap().raw();
    assert_eq!(draft.values.each_ref().map(String::as_str), ["No limit"; 3]);
    assert_eq!(draft.policy().unwrap(), Some(saved));
}

#[test]
fn strict_bounded_policy_preserves_raw_invalid_unicode_and_zero_tools() {
    let (mut owner, _) = loaded(None);
    for values in [
        ["0", "0", "1"],
        ["1", "0", "0"],
        [" 1", "0", "1"],
        ["１", "0", "1"],
        ["+1", "0", "1"],
        ["4294967296", "0", "1"],
        ["1\r\n", "0", "1"],
    ] {
        raw(&mut owner, true, values);
        assert!(owner.form.as_ref().unwrap().raw().policy().is_err());
        assert_eq!(owner.form.as_ref().unwrap().fields[0].text(), values[0]);
    }
    raw(&mut owner, true, ["0002", "0", "00060"]);
    assert_eq!(
        owner.form.as_ref().unwrap().raw().policy().unwrap(),
        Some(OrdinaryChatBudget {
            model_attempts: 2,
            tool_calls: 0,
            elapsed_seconds: 60
        })
    );
}
#[test]
fn full_document_cas_changes_only_explicit_policy_and_ack_keeps_leading_zero_undo() {
    let (mut owner, session) = loaded(None);
    let before = owner.form.as_ref().unwrap().base.clone().unwrap();
    raw(&mut owner, true, ["0002", "0", "60"]);
    let job = owner.save(ticket(&session, 2)).unwrap();
    let request = job.request.as_ref().unwrap();
    let mut expected = before;
    expected.preferences.chat_budget = Some(OrdinaryChatBudget {
        model_attempts: 2,
        tool_calls: 0,
        elapsed_seconds: 60,
    });
    assert_eq!(
        request, &expected,
        "disabled profiles/instructions/defaults and unrelated bytes untouched"
    );
    expected.revision += 1;
    assert!(owner.accept(Outcome {
        ticket: job.ticket,
        saving: true,
        result: Ok(expected)
    }));
    assert_eq!(owner.form.as_ref().unwrap().fields[0].text(), "0002");
    assert!(!owner.blockers().dirty);
    key(&mut owner, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(
        owner.form.as_ref().unwrap().fields[0].is_empty(),
        "ACK did not remount/erase Undo"
    );
}
#[test]
fn edits_and_undo_survive_a_save_ack() {
    let (mut owner, session) = loaded(None);
    raw(&mut owner, true, ["2", "0", "60"]);
    let job = owner.save(ticket(&session, 2)).unwrap();
    key(&mut owner, KeyCode::Char('3'), KeyModifiers::NONE);
    let mut saved = job.request.clone().unwrap();
    saved.revision += 1;
    assert!(owner.accept(Outcome {
        ticket: job.ticket,
        saving: true,
        result: Ok(saved)
    }));
    assert_eq!(owner.form.as_ref().unwrap().fields[0].text(), "23");
    assert!(owner.blockers().dirty);
    key(&mut owner, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(owner.form.as_ref().unwrap().fields[0].text(), "2");
    assert!(!owner.blockers().dirty, "Undo returns to the saved values");
    key(&mut owner, KeyCode::Char('y'), KeyModifiers::CONTROL);
    assert_eq!(owner.form.as_ref().unwrap().fields[0].text(), "23");
}
#[test]
fn unknown_save_not_observed_revision_cannot_authorize_retry_or_discard() {
    let (mut owner, session) = loaded(None);
    raw(&mut owner, true, ["2", "0", "60"]);
    let job = owner.save(ticket(&session, 2)).unwrap();
    assert!(!owner.accept(Outcome {
        ticket: job.ticket,
        saving: true,
        result: Err(ClientError::Rejected(500))
    }));
    assert!(owner.save(ticket(&session, 3)).is_err());
    let review = owner.review(ticket(&session, 4)).unwrap();
    owner.accept(Outcome {
        ticket: review.ticket,
        saving: false,
        result: Ok(config(None)),
    });
    assert!(key(&mut owner, KeyCode::Char('k'), KeyModifiers::CONTROL).is_none());
    key(&mut owner, KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert!(owner.blockers().pending_effect);
    let form = owner.form.as_ref().unwrap();
    assert_eq!(form.status, "Couldn't confirm the save.");
    assert_eq!(form.fields[0].text(), "2");

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| draw(frame, frame.area(), Rect::ZERO, &owner, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let cells = buffer
        .content
        .windows(form.status.len())
        .find(|cells| cells.iter().map(|cell| cell.symbol()).collect::<String>() == form.status)
        .expect("painted unconfirmed save");
    assert!(cells.iter().all(|cell| cell.fg == crate::tui::theme::RED));
}
#[test]
fn stale_review_is_quiet_and_the_next_read_keeps_draft_and_undo() {
    let (mut owner, session) = loaded(None);
    raw(&mut owner, true, ["2", "0", "60"]);
    key(&mut owner, KeyCode::Char('3'), KeyModifiers::NONE);
    let stale = Configuration {
        revision: 8,
        ..config(None)
    };
    let read = owner.review(ticket(&session, 2)).unwrap();
    assert!(owner.accept(Outcome {
        ticket: read.ticket,
        saving: false,
        result: Ok(stale)
    }));
    let form = owner.form.as_ref().unwrap();
    assert!(form.retry_read && form.status.is_empty());
    assert_eq!(form.base.as_ref().unwrap().revision, 9);

    let mut saved = Configuration {
        revision: 10,
        ..config(None)
    };
    saved.preferences.model_rules.all.codemode = Some(Codemode::Only);
    let read = owner.review(ticket(&session, 3)).unwrap();
    assert!(owner.accept(Outcome {
        ticket: read.ticket,
        saving: false,
        result: Ok(saved)
    }));
    let form = owner.form.as_ref().unwrap();
    assert!(!form.retry_read && form.status.is_empty());
    assert_eq!(form.reviewed.as_ref().unwrap().revision, 10);
    assert_eq!(form.fields[0].text(), "23");
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| draw(frame, frame.area(), Rect::ZERO, &owner, true))
        .unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(screen.contains("Chat limits"));
    for label in ["Model attempts", "Tool calls", "Seconds"] {
        assert_eq!(screen.matches(label).count(), 1);
    }
    assert!(
        !screen.contains("Saved settings")
            && !screen.contains("revision")
            && !screen.contains("raw edits")
            && !screen.contains("Saved codemode")
    );
    key(&mut owner, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(owner.form.as_ref().unwrap().fields[0].text(), "2");
}

#[test]
fn a_rejected_save_leaves_edits_and_shows_one_retry_line() {
    let (mut owner, session) = loaded(None);
    raw(&mut owner, true, ["2", "0", "60"]);
    let write = owner.save(ticket(&session, 2)).unwrap();
    assert!(owner.accept(Outcome {
        ticket: write.ticket,
        saving: true,
        result: Err(ClientError::Forbidden)
    }));
    let form = owner.form.as_ref().unwrap();
    assert_eq!(form.status, "Couldn't save.");
    assert!(form.pending.is_none() && form.dirty());
    assert_eq!(form.fields[0].text(), "2");
    owner.save(ticket(&session, 3)).unwrap();
    assert!(owner.form.as_ref().unwrap().status.is_empty());
}

#[test]
fn conflict_review_keeps_raw_edits_and_adopts_all_actual_unrelated_latest_settings() {
    let original_budget = OrdinaryChatBudget {
        model_attempts: 1,
        tool_calls: 0,
        elapsed_seconds: 60,
    };
    let updated_budget = OrdinaryChatBudget {
        model_attempts: 3,
        tool_calls: 5,
        elapsed_seconds: 90,
    };
    for (latest_budget, discard, reenable) in [
        (Some(updated_budget), false, false),
        (None, false, false),
        (None, true, false),
        (None, false, true),
    ] {
        let (mut owner, session) = loaded(Some(original_budget));
        raw(&mut owner, true, ["0002", "0", "60"]);
        let job = owner.save(ticket(&session, 2)).unwrap();
        assert!(owner.accept(Outcome {
            ticket: job.ticket,
            saving: true,
            result: Err(ClientError::Conflict)
        }));
        let review = owner.review(ticket(&session, 3)).unwrap();
        let mut latest = config(latest_budget);
        latest.revision = 11;
        latest.preferences.model_rules.all.codemode = Some(Codemode::On);
        latest.set_primary_agent_prompt_text({
            let mut text = latest.primary_agent_prompt_text().to_owned();
            text.push_str("new unrelated\r\n");
            text
        });
        owner.accept(Outcome {
            ticket: review.ticket,
            saving: false,
            result: Ok(latest.clone()),
        });
        key(&mut owner, KeyCode::Char('k'), KeyModifiers::CONTROL);
        if latest_budget.is_none() {
            assert!(matches!(
                owner.save(ticket(&session, 4)),
                Err(ClientError::Conflict)
            ));
            if discard {
                key(&mut owner, KeyCode::Char('d'), KeyModifiers::CONTROL);
                assert!(!owner.blockers().dirty);
                assert_eq!(owner.config(), Some(&latest));
                continue;
            }
            if reenable {
                assert!(matches!(
                    key(&mut owner, KeyCode::F(5), KeyModifiers::NONE),
                    Some(Action::Review)
                ));
                let review = owner.review(ticket(&session, 5)).unwrap();
                latest.revision += 1;
                latest.preferences.chat_budget = Some(updated_budget);
                assert!(owner.accept(Outcome {
                    ticket: review.ticket,
                    saving: false,
                    result: Ok(latest.clone()),
                }));
                key(&mut owner, KeyCode::Char('k'), KeyModifiers::CONTROL);
            }
            key(&mut owner, KeyCode::Char('b'), KeyModifiers::CONTROL);
        }
        let save = owner.save(ticket(&session, 6)).unwrap();
        let mut expected = latest;
        expected.preferences.chat_budget = Some(OrdinaryChatBudget {
            model_attempts: 2,
            ..expected.preferences.chat_budget.unwrap_or(original_budget)
        });
        assert_eq!(save.request.unwrap(), expected);
        assert_eq!(owner.form.as_ref().unwrap().fields[0].text(), "0002");
    }
}
#[test]
fn runtime_principal_session_aba_and_navigation_reject_stale_reads_and_receipts() {
    let (mut owner, session) = loaded(None);
    raw(&mut owner, true, ["2", "0", "60"]);
    let job = owner.save(ticket(&session, 2)).unwrap();
    let fresh =
        crate::connection::Session::new(session.connection().clone(), session.context().clone());
    let mut wrong = job.ticket.clone();
    wrong.session = fresh.clone();
    let mut saved = job.request.unwrap();
    saved.revision += 1;
    assert!(!owner.accept(Outcome {
        ticket: wrong,
        saving: true,
        result: Ok(saved.clone())
    }));
    assert!(owner.review(ticket(&fresh, 3)).is_err());
    assert!(owner.accept(Outcome {
        ticket: job.ticket,
        saving: true,
        result: Ok(saved)
    }));
    let review = owner.review(ticket(&session, 4)).unwrap();
    owner.invalidate_load(&session, 2); // A -> B -> A must use a newer generation
    assert!(!owner.accept(Outcome {
        ticket: review.ticket,
        saving: false,
        result: Ok(config(None))
    }));
}
#[test]
fn explicit_remove_and_discard_preserve_saved_policy_and_never_write_by_closing() {
    let policy = OrdinaryChatBudget {
        model_attempts: 5,
        tool_calls: 0,
        elapsed_seconds: 100,
    };
    let (mut owner, session) = loaded(Some(policy));
    key(&mut owner, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let job = owner.save(ticket(&session, 2)).unwrap();
    assert!(job
        .request
        .as_ref()
        .unwrap()
        .preferences
        .chat_budget
        .is_none());
    owner.accept(Outcome {
        ticket: job.ticket,
        saving: true,
        result: Err(ClientError::Forbidden),
    });
    key(&mut owner, KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert!(owner.form.as_ref().unwrap().enabled);
    assert_eq!(
        owner.form.as_ref().unwrap().raw().policy().unwrap(),
        Some(policy)
    );
    assert!(!owner.blockers().dirty);
    assert!(matches!(
        key(&mut owner, KeyCode::Esc, KeyModifiers::NONE),
        Some(Action::Closed)
    ));
}
#[test]
fn scripting_mode_cycles_off_on_only_and_saves_with_the_other_settings_untouched() {
    let (mut owner, session) = loaded(None);
    assert_eq!(owner.form.as_ref().unwrap().codemode, Codemode::Only);
    key(&mut owner, KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert_eq!(owner.form.as_ref().unwrap().codemode, Codemode::Off);
    assert!(owner.blockers().dirty);
    let job = owner.save(ticket(&session, 2)).unwrap();
    let mut expected = config(None);
    expected.preferences.model_rules.all.codemode = Some(Codemode::Off);
    assert_eq!(job.request.unwrap(), expected);
    owner.accept(Outcome {
        ticket: job.ticket,
        saving: true,
        result: Err(ClientError::Forbidden),
    });
    key(&mut owner, KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(owner.form.as_ref().unwrap().codemode, Codemode::Only);
    key(&mut owner, KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert_eq!(owner.form.as_ref().unwrap().codemode, Codemode::Off);
    key(&mut owner, KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert_eq!(owner.form.as_ref().unwrap().codemode, Codemode::On);
    key(&mut owner, KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert_eq!(owner.form.as_ref().unwrap().codemode, Codemode::Only);
}

#[test]
fn hub_common_instructions_open_read_and_save_use_the_observed_document() {
    use crate::tui::{
        settings::{
            hub::Section,
            root_tests::{pump, Loopback},
        },
        TuiApp,
    };
    let draft = "  原文 e\u{301}\r\n\r👩‍💻\n\t  ";
    let daemon = Loopback::new(move |path, body| {
        let mut expected = config(None);
        match path {
            "/api/app/configuration/load" => assert_eq!(*body, serde_json::json!({})),
            "/api/app/configuration/save" => {
                expected.set_primary_agent_prompt_text(draft.into());
                let submitted: Configuration =
                    serde_json::from_value(body["configuration"].clone()).unwrap();
                assert_eq!(submitted, expected);
                expected.revision += 1;
            }
            _ => panic!("unexpected route {path}"),
        }
        (200, serde_json::to_vec(&expected).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.handle_paste("composer draft".into()).unwrap();
    app.open_settings_hub(Section::Context).unwrap();
    let form = |app: &TuiApp| app.selected().transcript.settings.context.config().cloned();
    pump(&mut app, |app| form(app).is_some());
    app.handle_key(crossterm::event::KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    ))
    .unwrap();
    assert_eq!(
        app.selected()
            .transcript
            .settings
            .context
            .form
            .as_ref()
            .unwrap()
            .editing
            .as_ref()
            .unwrap()
            .text(),
        config(None).primary_agent_prompt_text()
    );
    app.handle_key(crossterm::event::KeyEvent::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    ))
    .unwrap();
    app.handle_paste(draft.into()).unwrap();
    for code in [KeyCode::Tab, KeyCode::Tab, KeyCode::Enter] {
        app.handle_key(crossterm::event::KeyEvent::new(code, KeyModifiers::NONE))
            .unwrap();
    }
    pump(&mut app, |app| form(app).unwrap().revision == 10);
    assert_eq!(form(&app).unwrap().primary_agent_prompt_text(), draft);
    assert!(!app.selected().transcript.settings.context.blockers().dirty);
    assert_eq!(app.selected().editor.text(), "composer draft");
    assert_eq!(daemon.requests.lock().unwrap().len(), 2);
}

#[test]
fn stale_read_and_cancel_leave_the_common_instructions_draft_and_saved_value_intact() {
    let (mut owner, session) = loaded(None);
    key(&mut owner, KeyCode::Enter, KeyModifiers::NONE);
    owner.input(&Event::Paste(" 追加\r\n".into()));
    let draft = owner
        .form
        .as_ref()
        .unwrap()
        .editing
        .as_ref()
        .unwrap()
        .text()
        .to_owned();
    let review = owner.review(ticket(&session, 2)).unwrap();
    owner.invalidate_load(&session, 2);
    assert!(!owner.accept(Outcome {
        ticket: review.ticket,
        saving: false,
        result: Ok(config(None))
    }));
    assert_eq!(
        owner
            .form
            .as_ref()
            .unwrap()
            .editing
            .as_ref()
            .unwrap()
            .text(),
        draft
    );
    key(&mut owner, KeyCode::Tab, KeyModifiers::NONE);
    assert!(key(&mut owner, KeyCode::Enter, KeyModifiers::NONE).is_none());
    assert_eq!(
        owner.form.as_ref().unwrap().instructions,
        config(None).primary_agent_prompt_text()
    );
    assert!(owner.form.as_ref().unwrap().editing.is_none());
    assert!(!owner.blockers().dirty);
    assert!(owner.save(ticket(&session, 3)).is_err());
}

#[test]
fn common_instructions_rows_and_multiline_editor_render_with_and_without_color() {
    use ratatui::{
        backend::TestBackend,
        style::{Color, Modifier},
        Terminal,
    };
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let (mut owner, _) = loaded(None);
            owner.form.as_mut().unwrap().instructions.clear();
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| draw(frame, frame.area(), Rect::ZERO, &owner, no_color))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
            assert!(text.contains("Instructions for every agent") && text.contains("None"));
            assert!(text.contains("Codemode") && text.contains("Model attempts"));
            assert!(buffer
                .content
                .iter()
                .any(|cell| cell.modifier.contains(Modifier::BOLD)));
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset));
            }
            println!("Context {width}x{height} NO_COLOR={no_color}\n{buffer:?}");
            key(&mut owner, KeyCode::Enter, KeyModifiers::NONE);
            owner.input(&Event::Paste("first\r\n界 e\u{301}\nlast".into()));
            key(&mut owner, KeyCode::Up, KeyModifiers::NONE);
            key(&mut owner, KeyCode::End, KeyModifiers::NONE);
            key(&mut owner, KeyCode::Enter, KeyModifiers::NONE);
            owner.input(&Event::Paste("new line".into()));
            terminal
                .draw(|frame| draw(frame, frame.area(), Rect::ZERO, &owner, no_color))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
            assert!(
                text.contains("Instructions for every agent")
                    && text.contains("Cancel")
                    && text.contains("Save")
            );
            assert!(
                text.contains("first")
                    && text.contains("界")
                    && text.contains("e\u{301}")
                    && text.contains("new line")
                    && text.contains("last")
            );
            println!("Instructions {width}x{height} NO_COLOR={no_color}\n{buffer:?}");
        }
    }
}
