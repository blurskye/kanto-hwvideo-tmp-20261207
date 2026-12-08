//! Mounted editor with typed saves and field-level CAS resolution.
use super::picker_row::PickerRow;
use super::runs_with::{PoolChoice, RunsWith};
use super::state::{display_text, Conflict, Draft};
use super::*;
use crate::{
    components::shared::dropdown::{Dropdown, DropdownOption},
    features::settings::kit::{
        ActionsMenu, DetailAction, DetailPage, PhoneDetailPage, SkIcon, SkSeg,
    },
    primitives::controls::{Fieldset, Input, Textarea},
};
use kanto_client::providers::pools::PoolsConnection;

fn occurrence_notice(view: &OccurrenceView) -> String {
    let label = view.label();
    match view.reason.as_deref() {
        Some(reason) => format!("{label}: {reason}"),
        None => format!("{label}."),
    }
}

#[component]
pub(super) fn ScheduleEditor(
    app: Signal<AppState>,
    editor: Rc<OpenEditor>,
    choices: Rc<Choices>,
    active: bool,
    #[props(default)] desktop: bool,
    /// Scheduled opens a saved schedule as its own page; elsewhere it is a modal.
    #[props(default)]
    page: bool,
    on_back: EventHandler<()>,
    on_clean: EventHandler<()>,
    on_saved: EventHandler<ScheduleView>,
    on_revalidated: EventHandler<run_view::Source>,
) -> Element {
    let initial = editor.clone();
    let mut draft = use_signal(move || match (&initial.view, &initial.seed) {
        (None, Some(seed)) => Draft::seeded(initial.id.clone(), seed.clone()),
        _ => Draft::new(initial.id.clone(), initial.view.clone()),
    });
    let captured = editor.source.clone();
    let mut owner_scope = use_signal(move || ScheduleScope {
        source: captured,
        generation: Default::default(),
    });
    let mut revalidating = use_signal(|| false);
    let mut confirm_discard = use_signal(|| false);
    // The saved schedule's page: 0 History, 1 Settings.
    let mut tab = use_signal(|| 0_usize);
    let mut open_run = use_signal(|| None::<OccurrenceView>);
    let runs = use_signal(|| None::<OccurrencePage>);
    let navigator = use_navigator();
    let mut time_open = use_signal(|| false);
    // The time picker's time zone list.
    let mut zone_open = use_signal(|| false);
    // A one-time schedule's day list.
    let mut day_open = use_signal(|| false);
    // A one-time schedule's day and time ("2026-12-03T09:00") while its instant is looked up.
    let mut once_local = use_signal(String::new);
    // Time lookups in flight.
    let mut converting = use_signal(|| 0_u32);
    let mut pool_choices = use_signal(Vec::<PoolChoice>::new);
    let mut pool_after = use_signal(|| None::<String>);
    let mut pool_source = use_signal(|| None::<run_view::Source>);
    let mut pool_loading = use_signal(|| false);
    let mut pool_read_scope = use_signal(|| None::<run_view::Source>);
    use_effect(move || {
        let s = app.read();
        let _ = (s.auth.owner_identity(), &s.chat_sessions.authority);
        if pool_loading()
            && pool_read_scope
                .peek()
                .as_ref()
                .is_some_and(|s| !owner_current(s))
        {
            pool_loading.set(false);
        }
    });
    let load_pools = use_callback(move |append: bool| {
        if !active || pool_loading() {
            return;
        }
        let source = run_view::capture(app);
        let after = if append && pool_source.peek().as_ref().is_some_and(owner_current) {
            pool_after()
        } else {
            None
        };
        pool_read_scope.set(Some(source.clone()));
        pool_loading.set(true);
        spawn(async move {
            let result = match endpoint(&source) {
                Ok(c) => {
                    c.list_pools(kanto_contracts::providers::pools::ListPools {
                        after: after.clone(),
                        limit: 50,
                    })
                    .await
                }
                Err(e) => Err(e),
            };
            if !owner_current(&source) {
                return;
            }
            pool_loading.set(false);
            match result {
                Ok(page) => {
                    let choices = page
                        .pools
                        .into_iter()
                        .filter(|p| !p.retired && !p.configuration.paused)
                        .flat_map(|p| {
                            p.configuration.aliases.into_iter().filter_map(move |a| {
                                a.id.map(|id| PoolChoice {
                                    pool_id: p.id.clone(),
                                    alias_id: id,
                                    revision: p.revision,
                                    label: format!("{} / {}", p.configuration.label, a.label),
                                })
                            })
                        })
                        .collect::<Vec<_>>();
                    if after.is_none() {
                        pool_choices.set(choices);
                    } else {
                        pool_choices.write().extend(choices);
                    }
                    pool_after.set(page.next_after);
                    pool_source.set(Some(source));
                }
                // Stop paging; the pools read so far stay listed.
                Err(_) => pool_after.set(None),
            }
        });
    });
    let _scope = {
        let s = app.read();
        (s.auth.owner_identity(), s.chat_sessions.authority.clone())
    };
    let source = owner_scope().source;
    let stale = !owner_current(&source);
    let original_owner = app
        .peek()
        .auth
        .owner_identity()
        .filter(|b| b.is_valid())
        .is_some_and(|b| {
            editor.owner.as_ref() == Some(&(b.runtime_id.clone(), b.principal_id.clone()))
        });
    let revalidate = use_callback(move |()| {
        if !active || !original_owner || !stale || revalidating() || draft.peek().activity.composing
        {
            return;
        }
        let fresh = run_view::capture(app);
        let id = draft.peek().id.clone();
        let revision = draft.peek().revision();
        revalidating.set(true);
        fresh.clone().spawn(async move {
            let result=async {
                fresh.revalidate_retained().await?;
                let c=endpoint(&fresh)?;
                if revision == 0 { Ok(None) } else { c.load_schedule(id).await.map(Some) }
            }.await;
            revalidating.set(false);
            if !owner_current(&fresh) {return;}
            match result {
                Ok(latest)=>{
                    let mut d=draft.write();d.pending=false;
                    if let (Some(base),Some(latest))=(d.baseline.clone(),latest) {
                        if base.revision!=latest.revision || base.retired!=latest.retired {
                            if latest.retired {
                                d.update_baseline(latest);
                                tab.set(0);
                            }
                            else if let Ok(local)=d.request() {d.conflict=Some(Conflict::new(&base.definition,local.definition,latest));}
                            else {d.notice=Some("This schedule changed elsewhere. Choose a model and time, then compare before saving.".into());}
                        }
                    }
                    on_revalidated.call(fresh.clone());
                    owner_scope.set(ScheduleScope {source:fresh,generation:Default::default()});
                },Err(_)=>crate::features::notice::show(app, "Couldn't check sign-in"),
            }
        });
    });
    let mut test_run = use_signal(|| None::<String>);
    let mut latest_test = use_signal(|| None::<(String, bool)>);
    use_effect(use_reactive!(|active| {
        let d = draft.read();
        if !active
            && !d.dirty()
            && !d.pending
            && !d.activity.composing
            && d.manual.is_none()
            && d.unconfirmed_save.is_none()
            && d.conflict.is_none()
            && !d.run_conflict
            && converting() == 0
            && !revalidating()
            && test_run().is_none()
        {
            on_clean.call(());
        }
    }));
    let current = draft();
    let retired = current.baseline.as_ref().is_some_and(|v| v.retired);
    let unavailable = current
        .baseline
        .as_ref()
        .and_then(|v| v.support_reason.clone());
    let can_action =
        active && !stale && !current.pending && !current.activity.composing && !retired;
    let back = use_callback(move |()| {
        if !active {
            return false;
        }
        if draft.peek().activity.composing {
            return true;
        }
        if draft.peek().conflict.is_some() {
            draft.write().conflict = None;
        } else if *confirm_discard.peek() {
            confirm_discard.set(false);
        } else if open_run.peek().is_some() {
            open_run.set(None);
        } else {
            on_back.call(());
        }
        true
    });
    crate::features::back::use_back_handler(move || back.call(()));
    let save_source = source.clone();
    let save = use_callback(move |()| {
        if !can_action {
            return;
        }
        let retained = {
            let d = draft.peek();
            if d.conflict.is_some() || (!d.definition_changed() && d.unconfirmed_save.is_none()) {
                return;
            }
            d.unconfirmed_save.clone()
        };
        let submitted = if let Some(submitted) = retained {
            Ok(submitted)
        } else {
            draft.peek().request()
        };
        let submitted = match submitted {
            Ok(r) => r,
            Err(error) => {
                crate::features::notice::show(app, error);
                return;
            }
        };
        let source = save_source.clone();
        let request = submitted.clone();
        // A saved schedule's own page stays open after Save; a modal closes.
        let stay = page && draft.peek().revision() > 0;
        {
            let mut d = draft.write();
            d.pending = true;
            d.unconfirmed_save = Some(submitted.clone());
        }
        source.clone().spawn(async move {
            let result = match endpoint(&source) {
                Ok(client) => {
                    let result = client.save_schedule(request.clone()).await;
                    if !crate::features::settings_services::write_settled(&result) && owner_current(&source) {
                        match client.load_schedule(request.id.clone()).await {
                            Ok(view) if request.expected_revision.checked_add(1) == Some(view.revision) && view.definition == request.definition => Ok(view),
                            _ => result,
                        }
                    } else { result }
                }
                Err(error) => Err(error),
            };
            if !owner_current(&source) {return;}
            // A typed refusal saved nothing, so the request is no longer unconfirmed.
            let settled = crate::features::settings_services::write_settled(&result);
            if settled { draft.write().unconfirmed_save = None; }
            match result {
                Ok(view) => {
                    draft.write().accepted(view.clone());
                    on_saved.call(view);
                    if desktop && !stay { on_back.call(()); }
                },
                Err(ClientError::Conflict)=>{
                    let latest=match endpoint(&source) {Ok(c)=>c.load_schedule(request.id).await,Err(e)=>Err(e)};
                    if !owner_current(&source) {return;}
                    let mut d=draft.write();d.pending=false;
                    if let Ok(latest)=latest {
                        if let Some(base)=d.baseline.clone() {
                            if let Ok(local)=d.request() {d.conflict=Some(Conflict::new(&base.definition,local.definition,latest));}
                            else {d.notice=Some("This schedule changed elsewhere. Choose a model and time, then compare again.".into());}
                        }
                        else if let Ok(local)=d.request() {d.conflict=Some(Conflict::without_baseline(local.definition,latest));}
                        else {d.notice=Some("This schedule was created elsewhere. Fill in the fields to compare.".into());}
                    } else {d.notice=Some("This schedule changed elsewhere, but couldn't be loaded.".into());}
                },Err(ClientError::InvalidRequest | ClientError::Forbidden | ClientError::Unauthorized)=>{let mut d=draft.write();d.pending=false;d.unconfirmed_save=None;drop(d);crate::features::notice::show(app, "Couldn't save schedule");},
                Err(_)=>{draft.write().pending=false;crate::features::notice::show(app, "Couldn't confirm save");},
            }
        });
    });
    let conversion_source = source.clone();
    // A one-time schedule: its chosen day and time, in its zone, become its instant.
    let convert = use_callback(move |()| {
        let local_datetime = once_local.peek().clone();
        let Some(timezone) = once_zone(&draft.peek().definition.timing) else {
            return;
        };
        if !can_action || local_datetime.is_empty() {
            return;
        }
        let request = ResolveScheduleTime {
            local_datetime,
            timezone,
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        };
        let source = conversion_source.clone();
        converting += 1;
        source.clone().spawn(async move {
            let result = match endpoint(&source) {
                Ok(c) => c.resolve_schedule_time(request.clone()).await,
                Err(e) => Err(e),
            };
            converting.with_mut(|count| *count = count.saturating_sub(1));
            if !owner_current(&source) {
                return;
            }
            // A newer day, time or zone has its own lookup.
            if *once_local.peek() != request.local_datetime
                || once_zone(&draft.peek().definition.timing).as_ref() != Some(&request.timezone)
            {
                return;
            }
            let mut d = draft.write();
            match result {
                Ok(result) => {
                    if let Some(at) = result.at {
                        d.definition.timing = ScheduleTiming::Once {
                            at,
                            timezone: request.timezone.clone(),
                        };
                        d.notice = None;
                    } else {
                        d.notice = Some(
                            "This time is skipped by daylight saving. Choose another time.".into(),
                        );
                    }
                }
                Err(_) => crate::features::notice::show(app, "Couldn't set time"),
            }
        });
    });
    // A one-time schedule's day and time; the machine works out the instant.
    let choose_once = use_callback(move |(day, time): (String, String)| {
        once_local.set(format!("{day}T{time}"));
        let mut d = draft.write();
        if let ScheduleTiming::Once { at, .. } = &mut d.definition.timing {
            *at = 0;
        }
        d.changed();
        drop(d);
        convert.call(());
    });
    let set_time = use_callback(move |(hour, minute): (u8, u8)| {
        let daily = {
            let mut d = draft.write();
            let daily = if let Some((_, h, m, ..)) = wall_mut(&mut d.definition.timing) {
                (*h, *m) = (hour, minute);
                true
            } else {
                false
            };
            if daily {
                d.changed();
            }
            daily
        };
        if !daily {
            // A time chosen before a day runs today.
            let (day, _) = once_parts(&draft.peek().definition.timing, &once_local.peek());
            let day = if day.is_empty() { today_value() } else { day };
            choose_once.call((day, format!("{hour:02}:{minute:02}")));
        }
    });
    let set_zone = use_callback(move |zone: String| {
        let (day, time) = once_parts(&draft.peek().definition.timing, &once_local.peek());
        let mut d = draft.write();
        let once = match &mut d.definition.timing {
            ScheduleTiming::Once { at, timezone } => {
                *timezone = zone;
                *at = 0;
                true
            }
            ScheduleTiming::Daily { timezone, .. } | ScheduleTiming::Weekly { timezone, .. } => {
                *timezone = zone;
                false
            }
        };
        d.changed();
        drop(d);
        // The same day and time, now in the new zone.
        if once && !day.is_empty() {
            once_local.set(format!("{day}T{time}"));
            convert.call(());
        }
    });
    let pause_source = source.clone();
    let toggle_pause = use_callback(move |()| {
        if !can_action || draft.peek().definition_changed() {
            return;
        }
        let target = ScheduleMutation {
            id: draft.peek().id.clone(),
            expected_revision: draft.peek().revision(),
        };
        let paused = !draft.peek().definition.paused;
        let source = pause_source.clone();
        draft.write().pending = true;
        source.clone().spawn(async move {
            let result = match endpoint(&source) {
                Ok(c) => c.pause_schedule(PauseSchedule { target, paused }).await,
                Err(e) => Err(e),
            };
            if !owner_current(&source) {
                return;
            }
            let mut d = draft.write();
            d.pending = false;
            match result {
                Ok(view) => {
                    d.paused(view.clone());
                    on_saved.call(view);
                }
                Err(_) => crate::features::notice::show(app, "Couldn't change schedule"),
            }
        });
    });
    let review_source = source.clone();
    let review = use_callback(move |()| {
        if !can_action || !draft.peek().run_conflict {
            return;
        }
        let source = review_source.clone();
        draft.write().pending = true;
        source.clone().spawn(async move {
            if review_latest(&source, draft, on_saved).await {
                tab.set(0);
            }
        });
    });
    let run_source = source.clone();
    let run = use_callback(move |()| {
        if !can_action
            || draft.peek().definition_changed()
            || draft.peek().revision() == 0
            || draft.peek().run_conflict
        {
            return;
        }
        let source = run_source.clone();
        draft.write().pending = true;
        source.clone().spawn(async move {
            let result = async {
                let c = endpoint(&source)?;
                let retained = draft.peek().manual.clone();
                let request = if let Some(request) = retained {
                    request
                } else {
                    let operation_id = c.schedule_operation_id().await?;
                    if !owner_current(&source) {
                        return Err(ClientError::StaleContext);
                    }
                    let request = RunScheduleNow {
                        target: ScheduleMutation {
                            id: draft.peek().id.clone(),
                            expected_revision: draft.peek().revision(),
                        },
                        operation_id,
                    };
                    draft.write().manual = Some(request.clone());
                    request
                };
                let result = c.run_schedule_now(request.clone()).await;
                if !crate::features::settings_services::write_settled(&result)
                    && owner_current(&source)
                {
                    c.run_schedule_now(request).await
                } else {
                    result
                }
            }
            .await;
            if !owner_current(&source) {
                return;
            }
            if matches!(&result, Err(ClientError::Conflict)) {
                {
                    let mut d = draft.write();
                    d.manual = None;
                    d.run_conflict = true;
                }
                if review_latest(&source, draft, on_saved).await {
                    tab.set(0);
                }
                return;
            }
            let settled = crate::features::settings_services::write_settled(&result);
            {
                let mut d = draft.write();
                d.pending = false;
                if settled {
                    d.manual = None;
                }
                match &result {
                    Ok(view) => {
                        latest_test.set(Some((view.id.clone(), view.outcome.is_some())));
                        test_run.set(view.outcome.is_none().then(|| view.id.clone()));
                        d.notice = Some(occurrence_notice(view));
                    }
                    Err(_) => {
                        d.notice = None;
                        crate::features::notice::show(
                            app,
                            if settled {
                                "Couldn't start run"
                            } else {
                                "Couldn't confirm run"
                            },
                        );
                    }
                }
            }
            let Ok(view) = result else {
                return;
            };
            if view.outcome.is_some() {
                return;
            }
            // Read History, never resubmit the test. Keep showing the result
            // even when it is a quiet outcome that won't produce attention.
            for _ in 0..150 {
                futures_timer::Delay::new(std::time::Duration::from_secs(2)).await;
                if !owner_current(&source) || test_run.peek().as_ref() != Some(&view.id) {
                    break;
                }
                let Ok(connection) = endpoint(&source) else {
                    break;
                };
                let Ok(page) = connection
                    .schedule_activity(view.schedule_id.clone(), None)
                    .await
                else {
                    continue;
                };
                if !owner_current(&source) || test_run.peek().as_ref() != Some(&view.id) {
                    break;
                }
                if let Some(row) = page
                    .occurrences
                    .iter()
                    .find(|row| row.id == view.id && row.outcome.is_some())
                {
                    latest_test.set(Some((row.id.clone(), true)));
                    draft.write().notice = Some(occurrence_notice(row));
                    break;
                }
            }
            if test_run.peek().as_ref() == Some(&view.id) {
                test_run.set(None);
            }
        });
    });
    let remove_source = source.clone();
    let remove = use_callback(move |()| {
        if !can_action {
            return;
        }
        let source = remove_source.clone();
        let target = ScheduleMutation {
            id: draft.peek().id.clone(),
            expected_revision: draft.peek().revision(),
        };
        draft.write().pending = true;
        source.clone().spawn(async move {
            let result = match endpoint(&source) {
                Ok(c) => c.retire_schedule(target).await,
                Err(e) => Err(e),
            };
            if !owner_current(&source) {
                return;
            }
            let mut d = draft.write();
            d.pending = false;
            match result {
                Ok(view) => {
                    let name = d.definition.name.clone();
                    d.update_baseline(view.clone());
                    drop(d);
                    on_saved.call(view);
                    crate::features::notice::show(app, format!("Deleted {name}."));
                    on_back.call(());
                }
                Err(_) => crate::features::notice::show(app, "Couldn't remove schedule"),
            }
        });
    });
    // The ⋯ menu's Run now: a schedule that can't run says why instead.
    let run_now = use_callback(move |()| {
        let problem = {
            let d = draft.peek();
            if d.run_conflict {
                None
            } else if let Some(reason) = d.baseline.as_ref().and_then(|v| v.support_reason.clone())
            {
                Some(reason)
            } else if d.definition_changed() {
                Some("Save your changes first.".to_owned())
            } else {
                None
            }
        };
        if draft.peek().run_conflict {
            review.call(());
        } else if let Some(problem) = problem {
            crate::features::notice::show(app, problem);
        } else {
            run.call(());
        }
    });
    let pause_now = use_callback(move |()| {
        let d = draft.peek();
        let resuming = d.definition.paused;
        let reason = d.baseline.as_ref().and_then(|v| v.support_reason.clone());
        let changed = d.definition_changed();
        drop(d);
        if changed {
            crate::features::notice::show(app, "Save your changes first.");
        } else if let (true, Some(reason)) = (resuming, reason) {
            crate::features::notice::show(app, reason);
        } else {
            toggle_pause.call(());
        }
    });
    let open_chat = use_callback(move |chat: i64| {
        if !owner_current(&owner_scope.peek().source) {
            return;
        }
        if let Ok(chat) = usize::try_from(chat) {
            crate::features::conversations::load_chat_by_id(app, chat);
            if app.peek().chat.selected_chat == chat {
                navigator.push(crate::routes::AppRoute::Chat {});
            }
        }
    });
    let form_shown = !(page && current.baseline.is_some()) || tab() == 1;
    use_effect(use_reactive!(|(active, stale, form_shown)| {
        if active
            && !stale
            && form_shown
            && pool_source.peek().is_none()
            && pool_read_scope.peek().is_none()
        {
            load_pools.call(false);
        }
    }));
    // Pools come a page at a time; keep reading until every one is listed.
    use_effect(use_reactive!(|active| {
        if active
            && pool_after().is_some()
            && !pool_loading()
            && pool_source.read().as_ref().is_some_and(owner_current)
        {
            load_pools.call(true);
        }
    }));
    let pools = if pool_source.read().as_ref().is_some_and(owner_current) {
        pool_choices()
    } else {
        Vec::new()
    };
    let no_models = current.definition.bot_id.is_none()
        && pools.is_empty()
        && !app
            .read()
            .account_catalogs
            .values()
            .any(|catalog| catalog.models.iter().any(|model| model.is_conversation()));
    let timing = &current.definition.timing;
    let once_timing = matches!(timing, ScheduleTiming::Once { .. });
    let repeat = repeat_index(timing);
    let chosen_days = match timing {
        ScheduleTiming::Weekly { days, .. } if repeat == Some(2) => Some(days.clone()),
        _ => None,
    };
    let zone = timing_zone(timing);
    let (once_day, once_time) = once_parts(timing, &once_local());
    let (hour, minute) = wall_time(timing).map_or_else(
        || clock_parts(&once_time),
        |(_, hour, minute, ..)| (hour, minute),
    );
    let clock = clock_label(hour, minute);
    // A one-time schedule's Day row: the chosen day's name, and each day with the time kept.
    let (day_value, day_choices) = if once_timing {
        let days = day_options(&once_day);
        let value = days
            .iter()
            .find(|day| day.value == once_day)
            .map_or_else(|| "Choose a day".to_owned(), |day| day.label.clone());
        let choices = days
            .into_iter()
            .map(|day| {
                let chosen = day.value == once_day;
                (
                    day.value.clone(),
                    day.value,
                    once_time.clone(),
                    day.label,
                    chosen,
                )
            })
            .collect::<Vec<_>>();
        (value, choices)
    } else {
        (String::new(), Vec::new())
    };
    let dirty = current.dirty();
    let definition_changed = current.definition_changed();
    let saved = current.revision() > 0;
    let paged = page && current.baseline.is_some();
    let heading = current
        .baseline
        .as_ref()
        .map(|v| v.definition.name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "New schedule".to_owned());
    let paused = current
        .baseline
        .as_ref()
        .is_some_and(|v| v.definition.paused);
    let menu =
        if retired || !saved {
            Vec::new()
        } else {
            vec![
                DetailAction::new("Run now", run_now).icon("play"),
                DetailAction::new(if paused { "Resume" } else { "Pause" }, pause_now)
                    .icon(if paused { "play" } else { "pause" }),
                DetailAction::new("Delete schedule", remove)
                    .icon("trash")
                    .danger(
                        "Delete schedule?",
                        "Upcoming runs stop. Past runs are kept.",
                        "Delete",
                    ),
            ]
        };
    let foot_shown = !retired && !stale && (!saved || dirty || current.unconfirmed_save.is_some());
    let notes = rsx! {
        if stale {
            p { role:"status", class:"sk-note", "This form is from an earlier session and can't be saved." }
            if original_owner { Button { class:"sk-btn", disabled:revalidating() || current.activity.composing, onclick:move |_| revalidate.call(()), "Check session again" } }
        }
        if retired { p { role:"status", class:"sk-note", "This schedule was deleted. Its runs are kept." } }
        if let Some(reason) = unavailable.clone() { p { role:"status", class:"sk-note", "{reason}" } }
        if let Some(notice) = current.notice.clone() { p { role:"status", class:"sk-note", "{notice}" } }
    };
    let fields = rsx! {
        Div { class:"schedule-form-wrap", hidden:stale, inert:stale.then_some("true"),
        Fieldset { class:"schedule-form", disabled:retired,
            oncompositionstart:move |_| draft.write().activity.composition(true), oncompositionend:move |_| draft.write().activity.composition(false),
            section { class:"schedule-form-section", aria_label:"Task",
                div { class:"sk-section-head", h2 { "Task" } }
                    div { class:"schedule-form-card sk-card",
                        label { class:"schedule-text-row", span { "Name" }
                            Input { aria_label:"Name", placeholder:"Morning review", value:current.definition.name.clone(),
                                oninput:move |e:FormEvent|{let mut d=draft.write();d.definition.name=e.value();d.changed();} }
                        }
                        label { class:"schedule-text-row", span { "Prompt" }
                            Textarea { aria_label:"Prompt", rows:"4", placeholder:"What should it do each time?",
                                value:display_text(&current.definition.prompt), oninput:move |e:FormEvent|draft.write().observe_prompt(e.value()) }
                        }
                    }
            }
            section { class:"schedule-form-section", aria_label:"Where",
                div { class:"sk-section-head", h2 { "Where" } }
                div { class:"schedule-form-card sk-card",
                    ResourceSelect {label:"Project",empty:"No project",value:current.definition.project_directory_id.clone(),choices:choices.projects.clone(),on_change:move |id|{let mut d=draft.write();d.definition.project_directory_id=id;d.changed();}}
                    // A bot's schedule runs on the bot's own agent and model.
                    if current.definition.bot_id.is_none() {
                        RunsWith { app, draft, pools, disabled:!can_action }
                    }
                }
                if no_models { p { role:"status", class:"sk-note", "Connect a provider to choose a model." } }
            }
            section { class:"schedule-form-section", aria_label:"When",
                div { class:"sk-section-head", h2 { "When" } }
                div { class:"schedule-form-card sk-card",
                    div { class:"schedule-editor-row schedule-seg-line", span { "Repeat" }
                        SkSeg { label:"Repeat", labels:vec!["Every day","Weekdays","Some days","Once"], selected:repeat,
                            on_change:move |index|{
                                let mut d=draft.write();
                                if index==3 && !matches!(d.definition.timing, ScheduleTiming::Once {..}) { once_local.set(String::new()); }
                                let zone=timing_zone(&d.definition.timing);
                                d.definition.timing=repeated(&d.definition.timing,index,zone,today());
                                d.changed();
                            }
                        }
                    }
                    if let Some(days) = chosen_days {
                        div { class:"schedule-editor-row", span { "Days" }
                            div { class:"sk-seg schedule-days", role:"group", aria_label:"Days",
                                for (day, letter, name) in WEEK {
                                    Button { r#type:"button", class:if days.contains(&day) {"on"} else {""}, aria_label:name, aria_pressed:days.contains(&day).to_string(),
                                        onclick:move |_|{let mut d=draft.write();if let ScheduleTiming::Weekly {days,..}=&mut d.definition.timing {toggle_day(days,day);}d.changed();},
                                        "{letter}"
                                    }
                                }
                            }
                        }
                    }
                    if once_timing {
                        PickerRow { label:"Day", value:day_value, open:day_open,
                            if day_open() {
                                div { class:"schedule-options", role:"listbox", aria_label:"Day",
                                    for (key, day, time, text, chosen) in day_choices {
                                        Button { key:"{key}", r#type:"button", class:"schedule-option", role:"option", aria_selected:chosen,
                                            onclick:move |_| {
                                                day_open.set(false);
                                                choose_once.call((day.clone(), time.clone()));
                                            },
                                            span { class:"schedule-option-text", "{text}" }
                                            if chosen { SkIcon { name:"check", size:16 } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    PickerRow { label:"Time", value:clock, open:time_open, width:280.0, on_open:move |_| zone_open.set(false),
                        if time_open() {
                            ScheduleTime { hour, minute, zone, zone_open:zone_open(), on_zone_open:move |open| zone_open.set(open),
                                on_time:move |time| set_time.call(time), on_zone:move |zone| set_zone.call(zone),
                                on_done:move |_| time_open.set(false) }
                        }
                    }
                }
            }
        }
        }
    };
    let actions = rsx! {
        Button { class:"sk-btn ml-auto", disabled:current.activity.composing, onclick:move |_| if dirty { confirm_discard.set(true) } else { back.call(()); }, "Cancel" }
        Button { class:"sk-btn primary sk-busy-control", disabled:!can_action || converting() > 0 || (!definition_changed && current.unconfirmed_save.is_none()) || current.conflict.is_some(),
            aria_busy:current.pending && current.unconfirmed_save.is_some(), onclick:move |_| save.call(()),
            crate::features::settings::kit::BusyLabel { label:if saved {"Save"} else {"Create"}, busy:current.pending && current.unconfirmed_save.is_some() }
        }
    };
    let dialogs = rsx! {
        crate::primitives::motion::Presented { open: active && !stale && confirm_discard(),
            if active && !stale && confirm_discard() {
                crate::features::dialogs::ConfirmSettingsActionDialog { title:"Discard schedule edits?".to_owned(), description:"Discard your changes to this schedule?".to_owned(), action:"Discard edits".to_owned(), on_cancel:move |_| confirm_discard.set(false), on_confirm:move |_| {
                    if draft.peek().activity.composing { return; }
                    let old = draft.peek().clone(); let mut restored = old.reopened(); restored.manual = old.manual; restored.unconfirmed_save = old.unconfirmed_save; restored.run_conflict = old.run_conflict;
                    draft.set(restored); confirm_discard.set(false); once_local.set(String::new());
                    // The schedule's own page stays open on its saved settings.
                    if !paged { on_back.call(()); }
                } }
            }
        }
        crate::primitives::motion::Presented { open: active && !stale && current.conflict.is_some(),
            if active && !stale && current.conflict.is_some() { ConflictDialog { draft } }
        }
    };
    let escape = move |event: KeyboardEvent| {
        if event.key() == Key::Escape
            && !event.is_composing()
            && event.default_action_enabled()
            && back.call(())
        {
            event.prevent_default();
            event.stop_propagation();
        }
    };
    if !paged {
        return rsx! {
            Button { class: "desktop-schedule-scrim", tabindex: "-1", aria_label: "Close schedule editor", disabled: current.activity.composing, onclick: move |_| { back.call(()); } }
            Section { class:"desktop-schedule-editor", inert:(!active).then_some("true"), aria_label:"Schedule editor", role:"dialog", aria_modal:"true", onkeydown: escape,
                Div { class: "desktop-schedule-head",
                    h2 { if current.definition.name.is_empty() { "New schedule" } else { "{current.definition.name}" } }
                    if !menu.is_empty() { ActionsMenu { actions: menu, label: "Schedule actions" } }
                    Button { class: "desktop-sidebar-tool", aria_label: "Close schedule editor", disabled: current.activity.composing, onclick: move |_| { back.call(()); }, crate::components::shared::icons::IconClose {} }
                }
                Div { class:"desktop-schedule-content",
                    Div { class:"desktop-schedule-body", {notes} {fields} }
                    if foot_shown { Div { class:"desktop-schedule-foot schedule-actions", {actions} } }
                }
                {dialogs}
            }
        };
    }
    // A saved schedule opens as its own page over Scheduled (mock SchedulePage):
    // its face or calendar, when and where it runs, the ⋯ menu, then History
    // and Settings. A run opens as a page under it.
    let bot = current
        .baseline
        .as_ref()
        .and_then(|v| v.definition.bot_id.clone());
    let lead = rsx! {
        span { class: "sk-hero-icon",
            if let Some(bot) = bot { crate::components::shared::avatar::BotAvatar { id: bot, size: 28, badge: false } }
            else { SkIcon { name: "calendar", size: 20 } }
        }
    };
    let subtitle = current
        .baseline
        .as_ref()
        .map(|v| {
            let offset =
                crate::platform::clock::utc_offset_minutes(crate::platform::clock::now_seconds());
            let project = v
                .definition
                .project_directory_id
                .as_ref()
                .and_then(|id| choices.projects.iter().find(|p| &p.0 == id))
                .map(|p| p.1.clone());
            [
                v.definition.paused.then(|| "Paused".to_owned()),
                Some(crate::features::workspace::dashboard::today::schedule_when(
                    &v.definition.timing,
                    v.next_at,
                    offset,
                )),
                project,
            ]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
        })
        .unwrap_or_default();
    let history = rsx! {
        section { aria_label: "History",
            Activity { scope: Rc::new(owner_scope()), id: current.id.clone(), latest_test, active: active && !stale && tab() == 0,
                page: runs, on_open: move |run| open_run.set(Some(run)) }
        }
    };
    let body = rsx! {
        {notes}
        if tab() == 0 { {history} } else { {fields} }
    };
    let footer = (tab() == 1 && foot_shown).then_some(actions);
    let tabs = vec!["History", "Settings"];
    let detail = if desktop {
        rsx! {
            DetailPage { title: heading.clone(), crumb: "Scheduled".to_owned(), on_close: move |_| { back.call(()); },
                lead, subtitle, menu, tabs, tab: tab(), on_tab: move |index| tab.set(index), footer, {body} }
        }
    } else {
        rsx! {
            PhoneDetailPage { title: heading.clone(), on_back: move |_| { back.call(()); },
                lead, subtitle, menu, tabs, tab: tab(), on_tab: move |index| tab.set(index), footer, {body} }
        }
    };
    let shown_run = open_run().map(|run| {
        runs.read()
            .as_ref()
            .and_then(|page| page.occurrences.iter().find(|o| o.id == run.id).cloned())
            .unwrap_or(run)
    });
    let run_page = shown_run.map(|run| {
        let title = schedule_date(run.due_at);
        let line = run_page_line(&run);
        let (tone, outcome) = run_chip(&run);
        let chat = run.work.as_ref().map(|work| work.chat_id);
        let lines = run
            .report
            .as_deref()
            .or(run.reason.as_deref())
            .or(run.summary.as_deref())
            .map(|text| text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect::<Vec<_>>())
            .unwrap_or_default();
        let empty = if run.outcome.is_none() { "Running now." } else { "No report." };
        let chips = rsx! {
            span { class: tone, "{outcome}" }
            if let Some(chat) = chat { Button { r#type: "button", class: "sk-btn", onclick: move |_| open_chat.call(chat), "Open run" } }
        };
        let report = rsx! {
            section { aria_label: "Report",
                div { class: "sk-section-head", h2 { "Report" } }
                div { class: "sk-card run-report",
                    if lines.is_empty() { p { "{empty}" } }
                    for line in lines { p { "{line}" } }
                }
            }
        };
        if desktop {
            rsx! { DetailPage { title, crumb: heading.clone(), on_close: move |_| open_run.set(None), subtitle: line, chips, {report} } }
        } else {
            rsx! { PhoneDetailPage { title, on_back: move |_| open_run.set(None), subtitle: line, chips, {report} } }
        }
    });
    rsx! {
        div { class: "settings-release schedule-page", "data-compact": (!desktop).to_string(), inert: (!active).then_some("true"),
            onkeydown: escape,
            style { dangerous_inner_html: include_str!("../../../assets/settings-kit.css") }
            style { dangerous_inner_html: include_str!("../../../assets/settings-crisp.css") }
            if !desktop { style { dangerous_inner_html: include_str!("../../components/mobile/settings/phone.css") } }
            {detail}
            {run_page}
            {dialogs}
        }
    }
}
async fn review_latest(
    source: &run_view::Source,
    mut draft: Signal<Draft>,
    on_saved: EventHandler<ScheduleView>,
) -> bool {
    let id = draft.peek().id.clone();
    let result = match endpoint(source) {
        Ok(c) => c.load_schedule(id).await,
        Err(error) => Err(error),
    };
    if !owner_current(source) {
        return false;
    }
    if let Ok(latest) = &result {
        on_saved.call(latest.clone());
    }
    let mut draft = draft.write();
    draft.pending = false;
    match result {
        Ok(latest) if latest.retired => {
            draft.update_baseline(latest);
            true
        }
        Ok(latest) => {
            if let Ok(local) = draft.request() {
                draft.conflict = Some(Conflict::without_baseline(local.definition, latest));
                draft.notice = None;
            } else {
                draft.notice = Some("Choose a model and time before comparing.".into());
            }
            false
        }
        Err(_) => {
            draft.notice = Some("Couldn't load schedule".into());
            false
        }
    }
}

type WallTime = (String, u8, u8, AmbiguousTime, GapTime);

/// The wall time of a daily or weekly schedule.
fn wall_time(timing: &ScheduleTiming) -> Option<WallTime> {
    match timing {
        ScheduleTiming::Daily {
            timezone,
            hour,
            minute,
            ambiguous,
            gap,
        }
        | ScheduleTiming::Weekly {
            timezone,
            hour,
            minute,
            ambiguous,
            gap,
            ..
        } => Some((timezone.clone(), *hour, *minute, *ambiguous, *gap)),
        _ => None,
    }
}

#[allow(clippy::type_complexity)]
fn wall_mut(
    timing: &mut ScheduleTiming,
) -> Option<(
    &mut String,
    &mut u8,
    &mut u8,
    &mut AmbiguousTime,
    &mut GapTime,
)> {
    match timing {
        ScheduleTiming::Daily {
            timezone,
            hour,
            minute,
            ambiguous,
            gap,
        }
        | ScheduleTiming::Weekly {
            timezone,
            hour,
            minute,
            ambiguous,
            gap,
            ..
        } => Some((timezone, hour, minute, ambiguous, gap)),
        _ => None,
    }
}

/// The days row, Sunday first as the mock draws it.
const WEEK: [(ScheduleWeekday, &str, &str); 7] = [
    (ScheduleWeekday::Sunday, "S", "Sunday"),
    (ScheduleWeekday::Monday, "M", "Monday"),
    (ScheduleWeekday::Tuesday, "T", "Tuesday"),
    (ScheduleWeekday::Wednesday, "W", "Wednesday"),
    (ScheduleWeekday::Thursday, "T", "Thursday"),
    (ScheduleWeekday::Friday, "F", "Friday"),
    (ScheduleWeekday::Saturday, "S", "Saturday"),
];
const WEEKDAYS: [ScheduleWeekday; 5] = [
    ScheduleWeekday::Monday,
    ScheduleWeekday::Tuesday,
    ScheduleWeekday::Wednesday,
    ScheduleWeekday::Thursday,
    ScheduleWeekday::Friday,
];

fn day_order(day: ScheduleWeekday) -> usize {
    WEEK.iter()
        .position(|(entry, ..)| *entry == day)
        .unwrap_or_default()
}

/// Every day, Weekdays, Some days or Once; None for a trigger this form doesn't offer.
fn repeat_index(timing: &ScheduleTiming) -> Option<usize> {
    match timing {
        ScheduleTiming::Daily { .. } => Some(0),
        ScheduleTiming::Weekly { days, .. } => {
            let weekdays =
                days.len() == WEEKDAYS.len() && WEEKDAYS.iter().all(|day| days.contains(day));
            Some(if weekdays { 1 } else { 2 })
        }
        ScheduleTiming::Once { .. } => Some(3),
    }
}

/// The timing for a Repeat choice. The time and zone carry over; Some days
/// starts from today, and Once keeps a date already chosen.
fn repeated(
    timing: &ScheduleTiming,
    index: usize,
    zone: String,
    today: ScheduleWeekday,
) -> ScheduleTiming {
    let (timezone, hour, minute, ambiguous, gap) =
        wall_time(timing).unwrap_or((zone.clone(), 9, 0, AmbiguousTime::Earlier, GapTime::Skip));
    let weekly = |days: Vec<ScheduleWeekday>| ScheduleTiming::Weekly {
        days,
        timezone: timezone.clone(),
        hour,
        minute,
        ambiguous,
        gap,
    };
    match index {
        0 => ScheduleTiming::Daily {
            timezone,
            hour,
            minute,
            ambiguous,
            gap,
        },
        1 => weekly(WEEKDAYS.to_vec()),
        2 => match timing {
            ScheduleTiming::Weekly { days, .. } if repeat_index(timing) == Some(2) => {
                weekly(days.clone())
            }
            _ => weekly(vec![today]),
        },
        _ => match timing {
            ScheduleTiming::Once { .. } => timing.clone(),
            _ => ScheduleTiming::Once {
                at: 0,
                timezone: zone,
            },
        },
    }
}

/// A day turns on or off; the last one stays on.
fn toggle_day(days: &mut Vec<ScheduleWeekday>, day: ScheduleWeekday) {
    if days.contains(&day) {
        if days.len() > 1 {
            days.retain(|entry| *entry != day);
        }
    } else {
        days.push(day);
        days.sort_by_key(|entry| day_order(*entry));
    }
}

/// Today on this device.
fn today() -> ScheduleWeekday {
    const MONDAY_FIRST: [ScheduleWeekday; 7] = [
        ScheduleWeekday::Monday,
        ScheduleWeekday::Tuesday,
        ScheduleWeekday::Wednesday,
        ScheduleWeekday::Thursday,
        ScheduleWeekday::Friday,
        ScheduleWeekday::Saturday,
        ScheduleWeekday::Sunday,
    ];
    let now = crate::platform::clock::now_seconds();
    let local = now + i64::from(crate::platform::clock::utc_offset_minutes(now)) * 60;
    // 1 January 1970 was a Thursday.
    MONDAY_FIRST[usize::try_from((local.div_euclid(86_400) + 3).rem_euclid(7)).unwrap_or_default()]
}

/// "9:00", the way the rest of the app writes a time.
fn clock_label(hour: u8, minute: u8) -> String {
    format!("{hour}:{minute:02}")
}

fn clock_parts(time: &str) -> (u8, u8) {
    let (hour, minute) = time.split_once(':').unwrap_or(("9", "0"));
    (hour.parse().unwrap_or(9), minute.parse().unwrap_or(0))
}

fn timing_zone(timing: &ScheduleTiming) -> String {
    match timing {
        ScheduleTiming::Once { timezone, .. }
        | ScheduleTiming::Daily { timezone, .. }
        | ScheduleTiming::Weekly { timezone, .. } => timezone.clone(),
    }
}

fn once_zone(timing: &ScheduleTiming) -> Option<String> {
    match timing {
        ScheduleTiming::Once { timezone, .. } => Some(timezone.clone()),
        _ => None,
    }
}

/// A one-time schedule's day ("2026-12-03") and time ("09:00"): its saved
/// instant in its zone, else the day and time being looked up.
fn once_parts(timing: &ScheduleTiming, pending: &str) -> (String, String) {
    let local = match timing {
        ScheduleTiming::Once { at, timezone } if *at > 0 => {
            crate::platform::clock::wall_clock(*at, timezone).unwrap_or_default()
        }
        _ => pending.to_owned(),
    };
    match local.split_once('T') {
        Some((day, time)) => (day.to_owned(), time.to_owned()),
        None => (String::new(), "09:00".to_owned()),
    }
}

/// The next 90 days on this device: Today, Tomorrow, then "Wed, Dec 9". A
/// chosen day outside them stays listed first.
fn day_options(current: &str) -> Vec<DropdownOption> {
    const WEEKDAY: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTH: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let now = crate::platform::clock::now_seconds();
    let today =
        (now + i64::from(crate::platform::clock::utc_offset_minutes(now)) * 60).div_euclid(86_400);
    let mut days = (0..90)
        .map(|index| {
            let day = today + index;
            let (year, month, date) =
                kanto_frontend_shared::presentation::relative_time::civil_from_days(day);
            let label = match index {
                0 => "Today".to_owned(),
                1 => "Tomorrow".to_owned(),
                // 1 January 1970 was a Thursday.
                _ => format!(
                    "{}, {} {date}",
                    WEEKDAY[usize::try_from((day + 4).rem_euclid(7)).unwrap_or_default()],
                    MONTH[usize::try_from(month - 1).unwrap_or_default() % 12]
                ),
            };
            DropdownOption {
                value: format!("{year:04}-{month:02}-{date:02}"),
                label,
            }
        })
        .collect::<Vec<_>>();
    if !current.is_empty() && !days.iter().any(|day| day.value == current) {
        days.insert(
            0,
            DropdownOption {
                value: current.to_owned(),
                label: current.to_owned(),
            },
        );
    }
    days
}

fn today_value() -> String {
    day_options("").swap_remove(0).value
}

/// "Local" for this device's zone, else its city: "New York".
fn zone_label(zone: &str, local: &str) -> String {
    if zone == local {
        "Local".to_owned()
    } else {
        zone.rsplit('/').next().unwrap_or(zone).replace('_', " ")
    }
}

/// Two wheels like a 24-hour clock, and the time zone behind one row.
#[component]
fn ScheduleTime(
    hour: u8,
    minute: u8,
    zone: String,
    /// The time zone list shows in place of the wheels.
    zone_open: bool,
    on_zone_open: EventHandler<bool>,
    on_time: EventHandler<(u8, u8)>,
    on_zone: EventHandler<String>,
    on_done: EventHandler<()>,
) -> Element {
    let mut query = use_signal(String::new);
    let local = crate::platform::clock::local_time_zone();
    if zone_open {
        let words = query().trim().to_lowercase();
        let mut names = vec![local.clone()];
        if local != "UTC" {
            names.push("UTC".to_owned());
        }
        names.extend(
            crate::platform::clock::time_zones()
                .into_iter()
                .filter(|name| *name != local && name != "UTC"),
        );
        let zones = names
            .into_iter()
            .filter(|name| {
                words.is_empty() || name.to_lowercase().replace('_', " ").contains(&words)
            })
            .map(|name| {
                let label = if name == local {
                    "Local time".to_owned()
                } else {
                    zone_label(&name, &local)
                };
                let full = name.replace('_', " ");
                let chosen = name == zone;
                (name.clone(), name, label, full, chosen)
            })
            .collect::<Vec<_>>();
        let none = zones.is_empty();
        return rsx! {
            div { class: "schedule-zone",
                div { class: "schedule-zone-head",
                    Button { r#type: "button", class: "schedule-zone-back", aria_label: "Back to time",
                        onclick: move |_| on_zone_open.call(false), SkIcon { name: "back", size: 16 } }
                    span { "Time zone" }
                }
                label { class: "schedule-zone-search",
                    SkIcon { name: "search", size: 14 }
                    Input { r#type: "search", aria_label: "Search time zones", placeholder: "Search cities", value: query(),
                        oninput: move |e: FormEvent| query.set(e.value()) }
                }
                div { class: "schedule-zone-options", role: "listbox", aria_label: "Time zone",
                    for (key, name, label, full, chosen) in zones {
                        Button { key: "{key}", r#type: "button", class: "schedule-zone-option", role: "option", aria_selected: chosen,
                            onclick: move |_| {
                                on_zone.call(name.clone());
                                on_zone_open.call(false);
                            },
                            span { class: "schedule-zone-text", span { "{label}" } small { "{full}" } }
                            if chosen { SkIcon { name: "check", size: 16 } }
                        }
                    }
                    if none { p { class: "schedule-zone-none", "No matches" } }
                }
            }
        };
    }
    let mut minutes = (0..60).step_by(5).collect::<Vec<u8>>();
    if !minutes.contains(&minute) {
        minutes.push(minute);
        minutes.sort_unstable();
    }
    let shown_zone = zone_label(&zone, &local);
    rsx! {
        div { class: "schedule-time",
            div { class: "schedule-time-wheels",
                TimeWheel { label:"Hour", options:(0..24).map(|n:u8|(n,n.to_string())).collect(), selected:hour,
                    on_change:move |n|on_time.call((n, minute)) }
                TimeWheel { label:"Minute", options:minutes.into_iter().map(|n|(n,format!("{n:02}"))).collect(), selected:minute,
                    on_change:move |n|on_time.call((hour, n)) }
            }
            div { class: "schedule-form-card sk-card",
                Button { r#type: "button", class: "schedule-editor-row schedule-picker-row",
                    onclick: move |_| {
                        query.set(String::new());
                        on_zone_open.call(true);
                    },
                    span { "Time zone" }
                    span { class: "schedule-picker-value", "{shown_zone}" SkIcon { name: "right", size: 15 } }
                }
            }
            div { class:"schedule-actions flex justify-end",
                Button { class:"sk-btn primary", onclick:move |_|on_done.call(()), "Done" }
            }
        }
    }
}

#[component]
fn TimeWheel(
    label: &'static str,
    options: Vec<(u8, String)>,
    selected: u8,
    on_change: EventHandler<u8>,
) -> Element {
    let keys = options.iter().map(|(value, _)| *value).collect::<Vec<_>>();
    let active = keys
        .iter()
        .position(|value| *value == selected)
        .unwrap_or(0);
    let focus = move |node: MountedEvent| {
        spawn(async move {
            let _ = node
                .scroll_to_with_options(ScrollToOptions {
                    behavior: ScrollBehavior::Instant,
                    vertical: ScrollLogicalPosition::Center,
                    horizontal: ScrollLogicalPosition::Nearest,
                })
                .await;
        });
    };
    rsx! {
        div { class:"schedule-time-wheel", role:"listbox", aria_label:label, tabindex:"0",
            onkeydown:move |e:KeyboardEvent| {
                let next = match e.key() {
                    Key::ArrowUp => active.saturating_sub(1),
                    Key::ArrowDown => (active+1).min(keys.len().saturating_sub(1)),
                    _ => return,
                };
                e.prevent_default(); e.stop_propagation();
                if let Some(value)=keys.get(next) { on_change.call(*value); }
            },
            for (value,text) in options {
                Button { key:"{value}-{selected}", role:"option", aria_selected:value==selected,
                    tabindex:"-1",
                    onmounted:move |node|if value==selected { focus(node); },
                    onclick:move |_|on_change.call(value), "{text}" }
            }
        }
    }
}

#[cfg(test)]
mod desktop_tests {
    use super::*;

    #[test]
    fn repeat_keeps_the_time_and_the_chosen_days() {
        let daily = ScheduleTiming::Daily {
            timezone: "Europe/Berlin".into(),
            hour: 7,
            minute: 30,
            ambiguous: AmbiguousTime::Later,
            gap: GapTime::NextValid,
        };
        assert_eq!(repeat_index(&daily), Some(0));
        let weekdays = repeated(&daily, 1, "UTC".into(), ScheduleWeekday::Sunday);
        assert_eq!(repeat_index(&weekdays), Some(1));
        assert_eq!(wall_time(&weekdays), wall_time(&daily));
        // Some days starts from today, not from the weekday set.
        let mut some = repeated(&weekdays, 2, "UTC".into(), ScheduleWeekday::Sunday);
        assert_eq!(repeat_index(&some), Some(2));
        if let ScheduleTiming::Weekly { days, .. } = &mut some {
            assert_eq!(days, &vec![ScheduleWeekday::Sunday]);
            toggle_day(days, ScheduleWeekday::Sunday);
            assert_eq!(
                days,
                &vec![ScheduleWeekday::Sunday],
                "the last day stays on"
            );
            toggle_day(days, ScheduleWeekday::Wednesday);
            toggle_day(days, ScheduleWeekday::Monday);
            assert_eq!(
                days,
                &vec![
                    ScheduleWeekday::Sunday,
                    ScheduleWeekday::Monday,
                    ScheduleWeekday::Wednesday
                ]
            );
        }
        assert_eq!(
            repeated(&some, 2, "UTC".into(), ScheduleWeekday::Friday),
            some
        );
        let once = repeated(&some, 3, "Asia/Tokyo".into(), ScheduleWeekday::Friday);
        assert_eq!(
            once,
            ScheduleTiming::Once {
                at: 0,
                timezone: "Asia/Tokyo".into()
            }
        );
        assert_eq!(
            wall_time(&repeated(&once, 0, "UTC".into(), ScheduleWeekday::Friday))
                .map(|w| (w.1, w.2)),
            Some((9, 0))
        );
    }

    #[test]
    fn one_time_day_and_time_read_back_from_the_instant_or_the_pending_choice() {
        let pending = ScheduleTiming::Once {
            at: 0,
            timezone: "UTC".into(),
        };
        assert_eq!(
            once_parts(&pending, "2026-12-03T07:05"),
            ("2026-12-03".to_owned(), "07:05".to_owned())
        );
        assert_eq!(
            once_parts(&pending, ""),
            (String::new(), "09:00".to_owned())
        );
        // 2026-12-03 07:05 UTC.
        let saved = ScheduleTiming::Once {
            at: 1_796_281_500,
            timezone: "UTC".into(),
        };
        assert_eq!(
            once_parts(&saved, "2001-01-01T00:00"),
            ("2026-12-03".to_owned(), "07:05".to_owned())
        );
        assert_eq!(clock_parts("07:05"), (7, 5));
        assert_eq!(clock_label(7, 5), "7:05");
        assert_eq!(zone_label("America/New_York", "UTC"), "New York");
        assert_eq!(zone_label("UTC", "UTC"), "Local");
        let days = day_options("");
        assert_eq!(days.len(), 90);
        assert_eq!(days[0].label, "Today");
        assert_eq!(days[1].label, "Tomorrow");
        assert_eq!(today_value(), days[0].value);
        assert_eq!(day_options("2001-01-01")[0].value, "2001-01-01");
    }
}

#[component]
fn ResourceSelect(
    label: String,
    /// What no choice means.
    #[props(default = "Default".to_owned())]
    empty: String,
    value: Option<String>,
    choices: Vec<(String, String)>,
    on_change: EventHandler<Option<String>>,
) -> Element {
    let mut options = vec![DropdownOption {
        value: String::new(),
        label: empty,
    }];
    options.extend(
        choices
            .into_iter()
            .map(|(value, label)| DropdownOption { value, label }),
    );
    rsx! {
        div { class:"schedule-editor-row",
            span { "{label}" }
            Dropdown { aria_label:label, class:"schedule-picker", options, value:value.unwrap_or_default(),
                on_change:move |value:String|on_change.call((!value.is_empty()).then_some(value)) }
        }
    }
}
#[component]
fn ConflictDialog(mut draft: Signal<Draft>) -> Element {
    // Resolving clears the conflict; keep it on screen while the dialog leaves.
    let Some(conflict) = crate::primitives::motion::use_retained(draft().conflict) else {
        return rsx! {};
    };
    rsx! {
        Div {class:"fixed inset-0 z-[5000] grid place-items-center bg-[var(--kanto-scrim)] p-4",role:"presentation",
            onclick:move |_|if !draft.peek().activity.composing {draft.write().conflict=None;},
            onkeydown:move |event:KeyboardEvent|if event.key()==Key::Escape && !event.is_composing() && !draft.peek().activity.composing {event.prevent_default();event.stop_propagation();draft.write().conflict=None;},
            Section {class:"kanto-dialog max-h-[85vh] overflow-auto",role:"dialog",aria_modal:"true",aria_label:"Resolve schedule conflict",onclick:move |event:MouseEvent|event.stop_propagation(),
                h3 {"Schedule changed"}
                p {"Review the saved schedule and apply the resolved fields before continuing."}
                details {summary {"Your prompt"}pre {class:"whitespace-pre-wrap","{conflict.local.prompt}"}}
                details {summary {"Saved prompt"}pre {class:"whitespace-pre-wrap","{conflict.latest.definition.prompt}"}}
                for field in conflict.fields.clone() {
                    Div {class:"flex min-h-11 flex-wrap items-center gap-2",span {"{field}"}
                        pre {class:"w-full whitespace-pre-wrap",{format!("Your field: {}\nSaved field: {}",serde_json::to_value(&conflict.local).ok().and_then(|v|v.get(field).cloned()).unwrap_or_default(),serde_json::to_value(&conflict.latest.definition).ok().and_then(|v|v.get(field).cloned()).unwrap_or_default())}}
                        Button {class:"kanto-button",onclick:move |_|if let Some(c)=draft.write().conflict.as_mut() {c.choose(field,true);},"Keep my field"}
                        Button {class:"kanto-button",onclick:move |_|if let Some(c)=draft.write().conflict.as_mut() {c.choose(field,false);},"Use saved field"}
                    }
                }
                Div {class:"mt-4 flex gap-2",
                    Button {class:"kanto-button",autofocus:true,onclick:move |_|draft.write().conflict=None,"Keep my edits"}
                    Button {class:"kanto-button",disabled:!conflict.fields.is_empty() || draft().activity.composing,onclick:move |_| {
                        let Some(c)=draft.peek().conflict.clone() else {return;};if !c.fields.is_empty() {return;}
                        let mut next=Draft::new(c.latest.id.clone(),Some(c.latest));next.definition=c.merged;
                        next.prompt_variants.insert(display_text(&next.definition.prompt),next.definition.prompt.clone());
                        next.manual=draft.peek().manual.clone();next.changed();draft.set(next);
                    },"Apply resolved fields to this draft"}
                }
            }
        }
    }
}
