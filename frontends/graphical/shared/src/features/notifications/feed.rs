//! One retained root consumer of authorized durable cursor pages, woken by the
//! existing authenticated event stream.
use super::*;
use futures_util::{stream, StreamExt};
use kanto_client::{
    connection::ClientError,
    device_notifications::DeviceNotificationConnection,
    events::{subscribe, Update},
};
use kanto_contracts::{
    device_notifications::NotificationPage,
    events::{AppEvent, ChangeDomain},
};
use std::time::Duration;
#[cfg(any(test, target_arch = "wasm32"))]
use {kanto_contracts::runs::RunLifecycleState, std::collections::VecDeque};
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired;

fn refuse(owner: &Notifications, error: &ClientError) {
    owner.detach();
    #[cfg(target_arch = "wasm32")]
    owner.close_browser_requests();
    let mut refusal = owner.stream_refusal;
    refusal.set(Some(match error {
        ClientError::Incompatible => "This machine doesn't support this notification connection.",
        _ => "The machine refused the notification connection.",
    }));
}

fn current_page(page: &NotificationPage, runtime: &str, after: Option<u64>) -> bool {
    page.runtime_id == runtime
        && page.baseline <= i64::MAX as u64
        && page.next <= i64::MAX as u64
        && page.valid_for(after, 32)
}

/// The authenticated stream sends terminal RunChanged/RunSettled pairs after
/// committing the run and its notice. Reopening it sends an All invalidation,
/// not those pairs. Notice pages never provide a sound trigger.
#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Default)]
struct LiveChatEnds {
    pending: VecDeque<(String, bool)>,
    consumed: VecDeque<String>,
    connection: Permit,
}

#[cfg(any(test, target_arch = "wasm32"))]
impl LiveChatEnds {
    fn observe(
        &mut self,
        update: &Update,
        prefs: NotificationPreferences,
        minute: Option<u16>,
        play: impl FnOnce(bool, &Permit),
    ) {
        const RECENT: usize = 32;
        match update {
            Update::Reconnecting { .. }
            | Update::Ended(_)
            | Update::Event(AppEvent::DataChanged {
                domain: ChangeDomain::All,
            }) => {
                self.pending.clear();
                self.connection.revoke();
                self.connection = Permit::default();
            }
            Update::Event(AppEvent::RunChanged { run_id, status, .. })
                if matches!(
                    status,
                    RunLifecycleState::Completed | RunLifecycleState::Failed
                ) && !self.consumed.contains(run_id)
                    && !self.pending.iter().any(|(id, _)| id == run_id) =>
            {
                if self.pending.len() == RECENT {
                    self.pending.pop_front();
                }
                self.pending
                    .push_back((run_id.clone(), *status == RunLifecycleState::Failed));
            }
            Update::Event(AppEvent::RunSettled {
                run_id,
                schedule_outcome,
            }) => {
                let Some(index) = self.pending.iter().position(|(id, _)| id == run_id) else {
                    return;
                };
                let Some((id, failed)) = self.pending.remove(index) else {
                    return;
                };
                if self.consumed.len() == RECENT {
                    self.consumed.pop_front();
                }
                self.consumed.push_back(id);
                if prefs.sound
                    && !schedule_outcome
                        .is_some_and(kanto_contracts::schedules::ScheduleOutcome::is_quiet)
                    && native::quiet_hours_allow(prefs.quiet_hours, minute)
                {
                    let failed = failed
                        || *schedule_outcome
                            == Some(kanto_contracts::schedules::ScheduleOutcome::Failed);
                    play(failed, &self.connection);
                }
            }
            _ => {}
        }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
impl Drop for LiveChatEnds {
    fn drop(&mut self) {
        self.connection.revoke();
    }
}

/// Root mounts once after session/device/notification contexts. Closing Settings
/// neither cancels this reader nor installs another native delivery owner.
pub(crate) fn follow(app: Signal<crate::models::AppState>, device: DeviceExperience) {
    let owner = consume_context::<Notifications>();
    let reader = owner.clone();
    let installed = use_hook(move || !reader.reader_live.replace(true));
    let dropped = owner.clone();
    use_drop(move || {
        if installed {
            dropped.disconnect();
            dropped.reader_live.set(false);
        }
    });
    if !installed {
        let mut error = owner.error;
        error.set(Some(
            "Notifications are already open in another view.".into(),
        ));
        return;
    }
    // Register synchronously before any future/effect. Logout can retire even
    // an initial baseline request whose page has not returned yet.
    let registered = owner.clone();
    use_hook(move || {
        *registered.active_source.borrow_mut() = Some(crate::features::run_view::capture(app));
    });
    let mut source = use_signal(|| None::<(Source, crate::features::draft::Edit)>);
    let mut after = use_signal(|| None::<u64>);
    let requested_owner = owner.clone();
    let scope = use_memo(move || {
        let s = app.read();
        (
            s.auth.selection_epoch.clone(),
            s.runtime.selection_epoch.clone(),
            s.auth.owner_identity(),
            (requested_owner.subscription)(),
        )
    });
    let changed = owner.clone();
    use_effect(move || {
        let (_, _, binding, generation) = scope();
        changed.detach();
        #[cfg(target_arch = "wasm32")]
        if changed
            .active_source
            .borrow()
            .as_ref()
            .and_then(Source::identity)
            != binding.as_ref()
        {
            changed.close_browser_requests();
        }
        let mut refusal = changed.stream_refusal;
        refusal.set(None);
        device.revoke_acquisitions();
        after.set(None);
        let next = binding
            .filter(|b| b.is_valid())
            .map(|_| (crate::features::run_view::capture(app), generation));
        *changed.active_source.borrow_mut() = next.as_ref().map(|(source, _)| source.clone());
        source.set(next);
    });
    #[cfg(test)]
    use_hook({
        let owner = owner.clone();
        move || owner.reader_starts.set(owner.reader_starts.get() + 1)
    });
    use_resource(move || {
        let owner = owner.clone();
        let captured = source();
        let ready = (owner.ready)() && (device.ready)();
        async move {
            let Some((captured, generation)) = captured.filter(|_| ready) else {
                return;
            };
            let current = || {
                owner.source_available(&captured)
                    && generation == *owner.subscription.peek()
                    && owner.stream_refusal.peek().is_none()
            };
            if !current() {
                return;
            }
            let Ok(endpoint) = captured.connection.endpoint.clone() else {
                return;
            };
            let subscription = subscribe(
                move || Ok(endpoint.clone()),
                Box::new(|wait| Box::pin(futures_timer::Delay::new(wait))),
            );
            // Initial connection, reconnection and stream gaps all send All.
            // Drain the ready burst before reading, leaving newer wakeups queued.
            let updates = stream::unfold(subscription, |mut sub| async move {
                sub.next().await.map(|update| (update, sub))
            });
            #[cfg(target_arch = "wasm32")]
            let updates = {
                let mut chat_ends = LiveChatEnds::default();
                let owner = &owner;
                let captured = &captured;
                let current = &current;
                updates.inspect(move |update| {
                    let value = device.value.peek();
                    let (prefs, revision) = (value.notifications, value.revision);
                    drop(value);
                    let now = js_sys::Date::new_0();
                    let minute = (now.get_hours() * 60 + now.get_minutes()) as u16;
                    chat_ends.observe(update, prefs, Some(minute), |failed, connection| {
                        if !current() || !*device.ready.peek() {
                            return;
                        }
                        let Some(permit) = owner
                            .feed
                            .borrow()
                            .as_ref()
                            .map(|feed| connection.intersect(&feed.permit))
                        else {
                            return;
                        };
                        let captured = captured.clone();
                        Runtime::current().spawn(
                            owner.owner,
                            native::play_chat_end_sound(failed, prefs.quiet_hours, move || {
                                permit.current()
                                    && captured.runtime_current()
                                    && device.ready.try_peek().is_ok_and(|ready| *ready)
                                    && device
                                        .value
                                        .try_peek()
                                        .is_ok_and(|v| v.revision == revision)
                                    && store::load_browser(Record::Preferences).and_then(|raw| {
                                        saved_choices_match(raw.as_deref(), revision, prefs)
                                    }) == Ok(true)
                            }),
                        );
                    });
                })
            };
            let wakes = updates
                .take_while(|update| {
                    let keep_reading = if let Update::Ended(error) = update {
                        if current() {
                            refuse(&owner, error);
                        }
                        false
                    } else {
                        true
                    };
                    std::future::ready(keep_reading)
                })
                .filter(|update| {
                    std::future::ready(matches!(
                        update,
                        Update::Event(AppEvent::DataChanged {
                            domain: ChangeDomain::All
                                | ChangeDomain::Notifications
                                | ChangeDomain::Accounts,
                        })
                    ))
                })
                .ready_chunks(32);
            futures_util::pin_mut!(wakes);
            while wakes.next().await.is_some() {
                while current() && *owner.ready.peek() && *device.ready.peek() {
                    let requested = *after.peek();
                    let page = async {
                        captured.revalidate_runtime().await?;
                        let page = captured
                            .connection
                            .endpoint
                            .as_ref()
                            .map_err(Clone::clone)?
                            .notification_page(requested)
                            .await?;
                        captured.revalidate_runtime().await?;
                        Ok::<_, ClientError>(page)
                    }
                    .await;
                    if !current() {
                        return;
                    }
                    let page = match page {
                        Ok(page)
                            if captured.identity().is_some_and(|identity| {
                                current_page(&page, &identity.runtime_id, requested)
                            }) =>
                        {
                            page
                        }
                        Err(
                            error @ (ClientError::Unauthorized
                            | ClientError::Forbidden
                            | ClientError::Incompatible),
                        ) => {
                            refuse(&owner, &error);
                            return;
                        }
                        Err(ClientError::StaleContext) => return,
                        Err(kanto_client::device_notifications::NOTIFICATION_CURSOR_RESET)
                            if requested.is_some() =>
                        {
                            after.set(None);
                            continue;
                        }
                        _ => {
                            // Retry only an unfinished read; never query an idle page.
                            futures_timer::Delay::new(Duration::from_secs(3)).await;
                            continue;
                        }
                    };
                    #[cfg(target_arch = "wasm32")]
                    if let Some(feed) = owner.feed.borrow().as_ref().filter(|feed| {
                        feed.source.app == captured.app && feed.source.runtime_current()
                    }) {
                        feed.notices.reconcile(&page.open_requests);
                    }
                    let Some(requested) = requested else {
                        owner.begin(captured.clone(), page.baseline);
                        after.set(Some(page.baseline));
                        break;
                    };
                    // Re-arm from the last acknowledged cursor, never the last
                    // notice accepted only in memory.
                    if !owner.feed_current()
                        || owner
                            .feed
                            .borrow()
                            .as_ref()
                            .is_none_or(|f| f.cursor != requested)
                    {
                        owner.begin(captured.clone(), requested);
                    }
                    let mut retry = false;
                    for fact in page.events {
                        let cursor = fact.cursor;
                        if (!fact.kind.needs_you() || page.open_requests.contains(&fact.event_id))
                            && owner.committed_wait(device, fact, &captured).await.is_err()
                        {
                            retry = true;
                            break;
                        }
                        if !current() {
                            return;
                        }
                        after.set(Some(cursor));
                    }
                    if retry {
                        futures_timer::Delay::new(Duration::from_secs(3)).await;
                    } else {
                        after.set(Some(page.next));
                        if !page.more {
                            break;
                        }
                    }
                }
                if !current() {
                    return;
                }
            }
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::device_preferences::NotificationKind;
    #[test]
    fn live_chat_end_chimes_once_but_muted_or_recovered_runs_do_not() {
        use kanto_contracts::device_preferences::QuietHours;
        let mut reader = LiveChatEnds::default();
        let mut heard = Vec::new();
        let mut prefs = NotificationPreferences {
            sound: true,
            ..Default::default()
        };
        let changed = |id: &str, status| {
            Update::Event(AppEvent::RunChanged {
                run_id: id.into(),
                chat_id: 1,
                status,
                step: None,
            })
        };
        let settled = |id: &str| {
            Update::Event(AppEvent::RunSettled {
                run_id: id.into(),
                schedule_outcome: None,
            })
        };
        let mut send = |update, prefs, minute| {
            reader.observe(&update, prefs, Some(minute), |failed, _| heard.push(failed));
        };
        for _ in 0..2 {
            send(
                changed("finished", RunLifecycleState::Completed),
                prefs,
                600,
            );
            send(settled("finished"), prefs, 600);
        }
        send(changed("failed", RunLifecycleState::Failed), prefs, 600);
        send(settled("failed"), prefs, 600);
        for (id, outcome) in [
            (
                "scheduled-no-change",
                kanto_contracts::schedules::ScheduleOutcome::NothingChanged,
            ),
            (
                "scheduled-error",
                kanto_contracts::schedules::ScheduleOutcome::Failed,
            ),
        ] {
            send(changed(id, RunLifecycleState::Completed), prefs, 600);
            send(
                Update::Event(AppEvent::RunSettled {
                    run_id: id.into(),
                    schedule_outcome: Some(outcome),
                }),
                prefs,
                600,
            );
        }
        send(changed("muted", RunLifecycleState::Completed), prefs, 600);
        send(settled("muted"), NotificationPreferences::default(), 600);
        prefs.quiet_hours = Some(QuietHours {
            start_minute: 1320,
            end_minute: 420,
        });
        send(changed("quiet", RunLifecycleState::Completed), prefs, 60);
        send(settled("quiet"), prefs, 60);
        send(changed("lost", RunLifecycleState::Completed), prefs, 600);
        send(
            Update::Reconnecting {
                error: ClientError::Offline,
                retry_in: Duration::ZERO,
            },
            prefs,
            600,
        );
        for domain in [
            ChangeDomain::All,
            ChangeDomain::Notifications,
            ChangeDomain::Usage,
        ] {
            send(Update::Event(AppEvent::DataChanged { domain }), prefs, 600);
        }
        send(settled("lost"), prefs, 600);
        assert_eq!(heard, [false, true, true]);
    }

    #[test]
    fn first_baseline_skips_history_but_reconnect_requires_same_acknowledged_cursor() {
        let mut page = NotificationPage {
            open_requests: vec![],
            runtime_id: "runtime".into(),
            baseline: 9,
            next: 9,
            more: false,
            events: vec![],
        };
        assert!(current_page(&page, "runtime", None));
        assert!(current_page(&page, "runtime", Some(9)));
        assert!(current_page(&page, "runtime", Some(8)));
        page.events.push(CommittedNotification {
            event_id: "run-completed:exact".into(),
            cursor: 9,
            kind: NotificationKind::Completion,
        });
        assert!(current_page(&page, "runtime", Some(8)));
        assert!(!current_page(&page, "other-runtime", Some(8)));
        assert!(!current_page(&page, "runtime", None));
        page.events[0].cursor = 8;
        assert!(!current_page(&page, "runtime", Some(8)));
    }
    #[test]
    fn malformed_or_unbounded_page_cannot_advance_reader_or_fake_empty_tail() {
        let mut page = NotificationPage {
            open_requests: vec![],
            runtime_id: "runtime".into(),
            baseline: 3,
            next: 1,
            more: false,
            events: vec![CommittedNotification {
                event_id: "event".into(),
                cursor: 1,
                kind: NotificationKind::Question,
            }],
        };
        assert!(!current_page(&page, "runtime", Some(0)));
        page.more = true;
        assert!(current_page(&page, "runtime", Some(0)));
        page.baseline = 1;
        assert!(!current_page(&page, "runtime", Some(0)));
        page.more = false;
        assert!(current_page(&page, "runtime", Some(0)));
        page.baseline = u64::MAX;
        assert!(!current_page(&page, "runtime", Some(0)));
    }
}
