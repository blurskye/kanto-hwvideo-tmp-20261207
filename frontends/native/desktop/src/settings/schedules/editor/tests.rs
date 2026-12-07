use super::form::{day_label, days_ahead, minutes, same_model, zone_label, BOT_MODEL};
use super::*;
use gpui::{AppContext, TestAppContext};

fn editor(cx: &mut TestAppContext, saved: Option<ScheduleView>) -> Entity<ScheduleEditor> {
    crate::settings::tests::runtime(cx);
    let session = crate::settings::tests::session();
    cx.new(|cx| ScheduleEditor::new(session, saved, false, false, cx))
}

fn saved(definition: ScheduleDefinition) -> ScheduleView {
    ScheduleView {
        id: "schedule-id".into(),
        revision: 8,
        definition,
        retired: false,
        next_at: None,
        last: None,
        support_reason: None,
    }
}

fn complete() -> ScheduleDefinition {
    ScheduleDefinition {
        name: "Morning review".into(),
        prompt: "Read the inbox".into(),
        selection: ScheduleSelection::Pool {
            pool_id: "pool".into(),
            alias_id: "alias".into(),
            revision: 17,
        },
        ..new_definition()
    }
}

#[test]
fn the_time_popover_lists_every_five_minutes_and_keeps_an_odd_one() {
    assert_eq!(minutes(10).len(), 12);
    let odd = minutes(7);
    assert_eq!(odd.len(), 13);
    assert_eq!(&odd[..3], &[0, 5, 7]);
    assert_eq!(zone_label("America/Argentina/Buenos_Aires"), "Buenos Aires");
}

#[test]
fn a_once_day_is_today_tomorrow_or_its_date() {
    let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
    let days = days_ahead(today);
    assert_eq!(days.len(), 91);
    assert_eq!(days[0], ("2026-11-30".into(), "Today".into()));
    assert_eq!(days[1].1, "Tomorrow");
    assert_eq!(days[2], ("2026-12-02".into(), "Wed, Dec 2".into()));
    let earlier = chrono::NaiveDate::from_ymd_opt(2026, 11, 3).unwrap();
    assert_eq!(day_label(earlier, today), "Tue, Nov 3");
}

#[test]
fn a_pool_stays_chosen_across_its_revisions() {
    let pool = |revision| ScheduleSelection::Pool {
        pool_id: "pool".into(),
        alias_id: "alias".into(),
        revision,
    };
    assert!(same_model(&pool(1), &pool(2)));
    let direct = ScheduleSelection::Direct {
        provider_id: "openai".into(),
        account_id: "main".into(),
        model_id: "gpt".into(),
    };
    assert!(!same_model(&pool(1), &direct));
    assert!(same_model(&direct, &direct.clone()));
}

#[gpui::test]
fn create_shows_each_missing_field_and_sends_nothing(cx: &mut TestAppContext) {
    editor(cx, None).update(cx, |editor, cx| {
        assert!(editor.modal);
        editor.create(cx);
        assert!(editor.attempted);
        assert!(!editor.busy);
        let problems = editor.problems(&editor.savable(cx));
        assert_eq!(problems.name, Some("Enter a name."));
        assert_eq!(problems.prompt, Some("Enter a prompt."));
        assert_eq!(problems.model, Some("Choose a model."));
        assert_eq!(problems.day, None);
    });
}

#[gpui::test]
fn repeat_keeps_the_clock_and_some_days_keeps_one_day_on(cx: &mut TestAppContext) {
    editor(cx, None).update(cx, |editor, cx| {
        editor.set_time(7, 45, cx);
        editor.set_repeat(Repeat::Weekdays, cx);
        let ScheduleTiming::Weekly {
            days, hour, minute, ..
        } = editor.definition.timing.clone()
        else {
            panic!("a weekly timing");
        };
        assert!(is_weekdays(&days));
        assert_eq!((hour, minute), (7, 45));
        editor.set_repeat(Repeat::SomeDays, cx);
        let ScheduleTiming::Weekly { days, .. } = editor.definition.timing.clone() else {
            panic!("a weekly timing");
        };
        assert_eq!(days.len(), 1);
        editor.toggle_day(days[0], cx);
        let ScheduleTiming::Weekly { days: kept, .. } = &editor.definition.timing else {
            panic!("a weekly timing");
        };
        assert_eq!(kept, &days);
        editor.set_repeat(Repeat::Once, cx);
        assert_eq!(repeat_of(&editor.definition.timing), Some(Repeat::Once));
        let problems = editor.problems(&editor.savable(cx));
        assert_eq!(problems.day, Some("Choose a valid day and time."));
    });
}

#[gpui::test]
fn a_new_schedule_starts_on_and_runs_by_itself_in_a_new_chat(cx: &mut TestAppContext) {
    editor(cx, None).update(cx, |editor, _| {
        let definition = &editor.definition;
        assert!(!definition.paused);
        assert_eq!(definition.approval, ScheduleApproval::RunByItself);
        assert_eq!(definition.access_scope, AccessScope::AutoReview);
        assert_eq!(definition.target_chat_id, None);
        assert_eq!(definition.overlap, OverlapPolicy::SkipWhileActive);
        assert_eq!(definition.missed, MissedPolicy::CatchUp);
    });
}

fn bot(model: Option<serde_json::Value>) -> Bot {
    serde_json::from_value::<Bot>(serde_json::json!({
        "id": "bot", "name": "Bot", "icon": "agent", "instructions": "", "agent_id": "",
        "provider": "", "model": "", "thinking_variant": "", "created_at": 0,
        "model_selection": model, "projects": [{"projectId": "dir-2"}, {"projectId": "dir-1"}]
    }))
    .unwrap()
}

fn direct() -> serde_json::Value {
    serde_json::json!({
        "kind": "direct", "provider_id": "openai", "account_id": "work", "model_id": "gpt",
        "protocol": "OpenAiResponses"
    })
}

#[gpui::test]
fn a_bots_schedule_points_at_its_page_for_a_missing_model(cx: &mut TestAppContext) {
    editor(cx, None).update(cx, |editor, cx| {
        editor.options.bots = vec![bot(Some(direct()))];
        editor.definition.bot_id = Some("bot".into());
        assert_eq!(editor.problems(&editor.savable(cx)).model, Some(BOT_MODEL));
    });
}

#[gpui::test]
fn a_bot_on_its_agents_default_model_picks_one_in_the_form(cx: &mut TestAppContext) {
    editor(cx, None).update(cx, |editor, cx| {
        editor.options.bots = vec![bot(None)];
        editor.definition.bot_id = Some("bot".into());
        assert!(!editor.own_model());
        assert_eq!(
            editor.problems(&editor.savable(cx)).model,
            Some("Choose a model.")
        );
    });
}

#[gpui::test]
fn a_schedule_from_a_bots_page_runs_as_it_in_its_first_project(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let session = crate::settings::tests::session();
    let bot = bot(Some(direct()));
    let view = cx.new(|cx| ScheduleEditor::for_bot(session, &bot, cx));
    view.update(cx, |editor, cx| {
        assert!(editor.modal);
        assert_eq!(editor.definition.bot_id.as_deref(), Some("bot"));
        assert_eq!(
            editor.definition.project_directory_id.as_deref(),
            Some("dir-2")
        );
        assert_eq!(
            editor.definition.selection,
            ScheduleSelection::Direct {
                provider_id: "openai".into(),
                account_id: "work".into(),
                model_id: "gpt".into(),
            }
        );
        // Nothing typed yet: Cancel closes without asking.
        assert!(!editor.dirty(cx));
    });
}

#[gpui::test]
fn a_saved_schedule_keeps_its_name_while_the_field_is_blank(cx: &mut TestAppContext) {
    editor(cx, Some(saved(complete()))).update(cx, |editor, cx| {
        assert!(!editor.modal);
        editor.name.update(cx, |input, cx| input.set_text("", cx));
        assert_eq!(editor.savable(cx).name, "Morning review");
        assert!(!editor.dirty(cx));
        assert!(!editor.problems(&editor.savable(cx)).any());
    });
}

#[gpui::test]
fn a_new_schedule_closes_once_its_save_lands(cx: &mut TestAppContext) {
    let view = editor(cx, None);
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = events.clone();
    let _events = cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &EditorEvent, _| {
            seen.borrow_mut().push(match event {
                EditorEvent::Close => "close",
                EditorEvent::Changed => "changed",
                EditorEvent::Run(_) => "run",
                EditorEvent::OpenChat(_) => "chat",
            });
        })
    });
    view.update(cx, |editor, cx| {
        let definition = complete();
        editor
            .name
            .update(cx, |input, cx| input.set_text(&definition.name, cx));
        editor
            .prompt
            .update(cx, |input, cx| input.set_text(&definition.prompt, cx));
        editor.definition.selection = definition.selection.clone();
        let request = SaveSchedule {
            id: "schedule-id".into(),
            expected_revision: 0,
            definition: editor.savable(cx),
        };
        editor.saved(request.clone(), Ok(saved(request.definition.clone())), cx);
        assert!(editor.pending.is_none());
    });
    assert_eq!(*events.borrow(), vec!["changed", "close"]);
}

#[gpui::test]
fn an_unclear_save_is_kept_to_check_and_a_conflict_is_stale(cx: &mut TestAppContext) {
    editor(cx, Some(saved(complete()))).update(cx, |editor, cx| {
        let request = SaveSchedule {
            id: "schedule-id".into(),
            expected_revision: 8,
            definition: complete(),
        };
        editor.saved(request.clone(), Err(ClientError::Offline), cx);
        assert_eq!(editor.pending.as_ref(), Some(&request));
        assert_eq!(editor.error, Some(SAVE_FAILED));
        editor.saved(request, Err(ClientError::Conflict), cx);
        assert!(editor.pending.is_none());
        assert!(editor.conflict);
        assert_eq!(editor.error, Some(STALE));
    });
}

#[test]
fn the_time_wheels_open_with_the_chosen_value_in_the_middle() {
    // Five rows show; scrolling two past the value brings it to the middle.
    assert_eq!(wheel_rows(9, 30), [11, 8]);
    // Near the top nothing needs to move far; near the end the last row is the limit.
    assert_eq!(wheel_rows(0, 0), [2, 2]);
    assert_eq!(wheel_rows(23, 55), [23, 11]);
    // A minute off the five-minute steps is its own row.
    assert_eq!(wheel_rows(9, 7), [11, 4]);
}
