//! One root-owned informational event consumer. Durable intent precedes OS API.
use crate::{
    features::{device_preferences::DeviceExperience, run_view::Source},
    platform::{
        device_preferences::{self as store, Record},
        notifications::{self as native, Delivery, Permission, Permit},
    },
};
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};
use kanto_contracts::device_preferences::{CommittedNotification, NotificationPreferences};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, rc::Rc};
mod feed;
#[cfg(test)]
mod lifecycle_tests;
mod receipts;
pub(crate) use feed::follow;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReceiptState {
    Pending,
    Accepted,
    Suppressed,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    runtime: String,
    principal: String,
    event_id: String,
    state: ReceiptState,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    receipts: Vec<Receipt>,
    #[serde(default)]
    cursors: Vec<ReceiptCursor>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptCursor {
    runtime: String,
    principal: String,
    through: u64,
}
struct Feed {
    source: Source,
    permit: Permit,
    cursor: u64,
    #[cfg(target_arch = "wasm32")]
    notices: native::browser::RequestNotices,
}
impl Drop for Feed {
    fn drop(&mut self) {
        self.permit.revoke();
    }
}
#[derive(Clone)]
pub(crate) struct Notifications {
    pub permission: Signal<Permission>,
    pub error: Signal<Option<String>>,
    pub ready: Signal<bool>,
    pub stream_refusal: Signal<Option<&'static str>>,
    pub last_delivery: Signal<Option<Delivery>>,
    pub permission_pending: Signal<bool>,
    receipt_pending: Signal<bool>,
    journal: Rc<async_lock::Mutex<(Journal, Option<String>)>>,
    feed: Rc<RefCell<Option<Feed>>>,
    active_source: Rc<RefCell<Option<Source>>>,
    retired_source: Rc<RefCell<Option<Source>>>,
    retired: Rc<std::cell::Cell<bool>>,
    reader_live: Rc<std::cell::Cell<bool>>,
    #[cfg(test)]
    reader_starts: Rc<std::cell::Cell<usize>>,
    queued: Rc<std::cell::Cell<usize>>,
    feed_revision: Signal<crate::features::draft::Edit>,
    subscription: Signal<crate::features::draft::Edit>,
    owner: ScopeId,
}
fn use_notification_state() -> Notifications {
    let owner = use_context_provider(|| Notifications {
        permission: Signal::new(Permission::Unknown),
        error: Signal::new(None),
        ready: Signal::new(false),
        stream_refusal: Signal::new(None),
        last_delivery: Signal::new(None),
        permission_pending: Signal::new(false),
        receipt_pending: Signal::new(false),
        journal: Rc::new(async_lock::Mutex::new((Journal::default(), None))),
        feed: Default::default(),
        active_source: Default::default(),
        retired_source: Default::default(),
        retired: Default::default(),
        reader_live: Default::default(),
        #[cfg(test)]
        reader_starts: Default::default(),
        queued: Default::default(),
        feed_revision: Signal::new(crate::features::draft::Edit::default()),
        subscription: Signal::new(crate::features::draft::Edit::default()),
        owner: current_scope_id(),
    });
    let dropped = owner.clone();
    use_drop(move || dropped.disconnect());
    owner
}
#[cfg(test)]
pub(crate) fn retained_state_for_test() -> Notifications {
    use_notification_state()
}
#[cfg(test)]
impl Notifications {
    pub(crate) fn held_permit_for_test(&self) -> Option<Permit> {
        self.feed.borrow().as_ref().map(|feed| feed.permit.clone())
    }
    pub(crate) fn reader_starts_for_test(&self) -> usize {
        self.reader_starts.get()
    }
}
pub(crate) fn provide() -> Notifications {
    let owner = use_notification_state();
    let foreground = native::foreground();
    let selection = super::device_preferences::use_read_selection(try_consume_context());
    let observer = owner.clone();
    use_effect(move || {
        let _ = (foreground(), selection());
        observer.refresh_permission(false);
    });
    let start = owner.clone();
    use_effect(move || {
        let _ = (foreground(), selection());
        start.read_receipts();
    });
    let recovery = owner.clone();
    let unread = use_memo(move || !(recovery.ready)() && (recovery.error)().is_some());
    let recovery = owner.clone();
    use_effect(move || {
        if unread() {
            recovery.read_receipts();
        }
    });
    owner
}
impl Notifications {
    /// Wait until this fact's receipt is durable and its native attempt settled.
    /// Pull cursor is advanced by the root only after this acknowledgement.
    async fn committed_wait(
        &self,
        device: DeviceExperience,
        fact: CommittedNotification,
        source: &Source,
    ) -> Result<(), ()> {
        let event_id = fact.event_id.clone();
        let cursor = fact.cursor;
        let preference_revision = device.value.peek().revision;
        let permit = self
            .feed
            .borrow()
            .as_ref()
            .map(|f| f.permit.clone())
            .ok_or(())?;
        if !self.committed(device, fact) {
            return Err(());
        }
        loop {
            if !source.runtime_current()
                || !permit.current()
                || !*self.ready.peek()
                || !*device.ready.peek()
                || device.value.peek().revision != preference_revision
            {
                return Err(());
            }
            let Some(binding) = source.identity() else {
                return Err(());
            };
            {
                let journal = self.journal.lock().await;
                if !source.runtime_current()
                    || !permit.current()
                    || !*self.ready.peek()
                    || !*device.ready.peek()
                    || device.value.peek().revision != preference_revision
                {
                    return Err(());
                }
                if let Some(receipt) = journal.0.receipts.iter().find(|r| {
                    r.runtime == binding.runtime_id
                        && r.principal == binding.principal_id
                        && r.event_id == event_id
                }) {
                    if receipt.state != ReceiptState::Pending {
                        return Ok(());
                    }
                } else if receipts::through(&journal.0, &binding.runtime_id, &binding.principal_id)
                    .is_some_and(|through| cursor <= through)
                {
                    // The bounded detail receipt was evicted, but its durable
                    // attempted/suppressed high-water claim was not. ACK means
                    // consumed, never that an OS display was observed.
                    return Ok(());
                }
            }
            futures_timer::Delay::new(std::time::Duration::from_millis(25)).await;
        }
    }
    pub(crate) fn retired(&self) -> bool {
        let _ = (self.feed_revision)();
        self.retired.get()
    }
    pub(crate) fn permission(&self) -> Permission {
        (self.permission)()
    }
    pub(crate) fn feed_current(&self) -> bool {
        let _ = (self.feed_revision)();
        self.feed
            .borrow()
            .as_ref()
            .is_some_and(|f| f.source.runtime_current() && f.permit.current())
    }
    /// Parent invokes at each verified publisher subscription/mount change, even
    /// A→B→A. `after` is that publisher's committed baseline; not a guessed time.
    fn source_available(&self, source: &Source) -> bool {
        source.runtime_current() && !self.retired.get()
    }
    pub(crate) fn begin(&self, source: Source, after: u64) {
        let mut slot = self.feed.borrow_mut();
        if self.source_available(&source) && after <= i64::MAX as u64 {
            *self.active_source.borrow_mut() = Some(source.clone());
            if let Some(feed) = slot
                .as_mut()
                .filter(|feed| feed.source.app == source.app && feed.source.runtime_current())
            {
                // Re-arm queued delivery without closing notices already shown.
                feed.permit.revoke();
                feed.permit = Permit::default();
                feed.source = source;
                feed.cursor = after;
            } else {
                *slot = Some(Feed {
                    source,
                    permit: Permit::default(),
                    cursor: after,
                    #[cfg(target_arch = "wasm32")]
                    notices: Default::default(),
                });
            }
        } else {
            *slot = None;
        }
        drop(slot);
        let mut revision = self.feed_revision;
        revision.set(crate::features::draft::Edit::default());
        let mut delivery = self.last_delivery;
        delivery.set(None);
    }
    /// Parent invokes synchronously before logout/runtime/session replacement.
    pub(crate) fn disconnect(&self) {
        // Explicit retirement must not be undone by a transient reconnect while
        // logout/session replacement is still awaiting its acknowledgement.
        self.retired.set(true);
        *self.retired_source.borrow_mut() = self.active_source.borrow().clone();
        self.detach();
    }
    #[cfg(target_arch = "wasm32")]
    fn close_browser_requests(&self) {
        if let Some(feed) = self.feed.borrow().as_ref() {
            feed.notices.reconcile(&[]);
        }
    }
    /// Transport/reconciliation suspension, NOT permission to retire/reopen an
    /// authenticated source. Only a changed scope or explicit baseline can do so.
    fn detach(&self) {
        // Revoke thread-safe permits FIRST. Signal disposal cannot prevent
        // physical retirement of an already queued native callback.
        *self.feed.borrow_mut() = None;
        let mut revision = self.feed_revision;
        if revision.try_peek().is_ok() {
            revision.set(crate::features::draft::Edit::default());
        }
        let mut delivery = self.last_delivery;
        if delivery.try_peek().is_ok() {
            delivery.set(None);
        }
    }
    /// Explicitly start from the publisher's NEW committed baseline after a gap.
    /// Historical/missed notices are not fabricated or replayed. The captured
    /// generation also invalidates a response already in flight for this session.
    pub(crate) fn resubscribe(&self) {
        if self.retired.get() {
            let mut error = self.error;
            if error.try_peek().is_ok() {
                error.set(Some(
                    "Still switching accounts. Reconnect to get notifications.".into(),
                ));
            }
            return;
        }
        self.detach();
        *self.retired_source.borrow_mut() = None;
        let mut generation = self.subscription;
        generation.set(crate::features::draft::Edit::default());
    }
    /// Called only by ApplicationRoot after an exact current, verified entry
    /// epoch was published. Relay registration itself never reopens a source.
    /// Paired transports without a cookie binding are NOT fabricated as cookies.
    pub(crate) fn verified_baseline(&self, source: &Source) {
        if !self.retired.get()
            || !source.runtime_current()
            || source.connection.endpoint.is_err()
            || !source
                .identity()
                .is_some_and(|identity| identity.is_valid())
        {
            return;
        }
        self.retired.set(false);
        self.detach();
        *self.retired_source.borrow_mut() = None;
        *self.active_source.borrow_mut() = Some(source.clone());
        let mut generation = self.subscription;
        generation.set(crate::features::draft::Edit::default());
    }
    // No automatic permission prompt. Foreground observations may retry a
    // failed read once; explicit actions get feedback only in the clicked view.
    pub(crate) fn refresh_permission(&self, clicked: bool) {
        let mut owner = self.clone();
        if *owner.permission_pending.peek() {
            return;
        }
        let app = try_consume_context::<Signal<crate::models::AppState>>();
        let current = super::device_preferences::read_is_current(app);
        owner.permission_pending.set(true);
        // When invoked by the existing Allow button, start the browser prompt
        // on the click stack rather than from the spawned task.
        let request = clicked.then(native::request_permission);
        Runtime::current().spawn(owner.owner, async move {
            let requested = match request {
                Some(request) => request.await.is_ok(),
                None => true,
            };
            let observed = observe_permission(&current, native::permission).await;
            if current() {
                let failed = !requested
                    || observed.is_err()
                    || (clicked && !observed.as_ref().is_ok_and(Permission::deliverable));
                if let Ok(permission) = observed {
                    owner.permission.set(permission);
                }
                if let Some(app) = app.filter(|_| clicked && failed) {
                    crate::features::notice::show(app, "Couldn't change notifications.");
                }
            }
            owner.permission_pending.set(false);
        });
    }

    fn read_receipts(&self) {
        let mut owner = self.clone();
        if *owner.receipt_pending.peek() || *owner.ready.peek() {
            return;
        }
        let app = try_consume_context::<Signal<crate::models::AppState>>();
        let current = super::device_preferences::read_is_current(app);
        // Checking another process's CAS result never retries its native call.
        owner.detach();
        owner.receipt_pending.set(true);
        Runtime::current().spawn(owner.owner, async move {
            let mut journal = owner.journal.lock().await;
            let result = super::appearance::retry_device_read(|| async {
                if !current() {
                    return Err(());
                }
                let raw = store::load(Record::NotificationReceipts)
                    .await
                    .map_err(|_| ())?;
                Ok((decode_receipts(raw.as_deref())?, raw))
            })
            .await;
            owner.receipt_pending.set(false);
            if current() {
                if let Ok(value) = result {
                    *journal = value;
                    owner.ready.set(true);
                    owner.error.set(None);
                }
            }
        });
    }

    /// No UI inference: only an authorized, committed publisher calls this seam.
    /// Returns false on overflow/stale source so parent can resubscribe/reconcile.
    pub(crate) fn committed(&self, device: DeviceExperience, fact: CommittedNotification) -> bool {
        if !*self.ready.peek()
            || !*device.ready.peek()
            || fact.event_id.is_empty()
            || fact.event_id.len() > 128
            || fact.event_id.chars().any(char::is_control)
            || fact.cursor > i64::MAX as u64
        {
            return false;
        }
        // Only acknowledged choices may authorize an effect; capture before
        // spawning so a subsequent Save cannot retarget an already queued fact.
        let preferences = device.value.peek().notifications;
        let preferences_revision = device.value.peek().revision;
        #[cfg(target_arch = "wasm32")]
        let notices;
        let (source, permit) = {
            let mut slot = self.feed.borrow_mut();
            let Some(feed) = slot.as_mut() else {
                return false;
            };
            if !feed.source.runtime_current()
                || !feed.permit.current()
                || fact.cursor <= feed.cursor
            {
                return false;
            }
            if self.queued.get() >= 32 {
                return false;
            }
            feed.cursor = fact.cursor;
            #[cfg(target_arch = "wasm32")]
            {
                notices = feed.notices.handle();
            }
            (feed.source.clone(), feed.permit.clone())
        };
        let Some(binding) = source.identity().cloned().filter(|b| b.is_valid()) else {
            return false;
        };
        let mut owner = self.clone();
        self.queued.set(self.queued.get() + 1);
        Runtime::current().spawn(self.owner, async move {
            struct Queued(Rc<std::cell::Cell<usize>>);
            impl Drop for Queued {
                fn drop(&mut self) {
                    self.0.set(self.0.get().saturating_sub(1));
                }
            }
            let _queued = Queued(owner.queued.clone());
            let mut journal = owner.journal.lock().await;
            if !*owner.ready.peek()
                || !*device.ready.peek()
                || !source.runtime_current()
                || !permit.current()
                || preferences_revision != device.value.peek().revision
            {
                return;
            }
            // Any prior state, including Pending/Unknown from another process,
            // consumes this identity. Neither is an invitation to resend.
            if journal.0.receipts.iter().any(|r| {
                r.runtime == binding.runtime_id
                    && r.principal == binding.principal_id
                    && r.event_id == fact.event_id
            }) || receipts::through(&journal.0, &binding.runtime_id, &binding.principal_id)
                .is_some_and(|through| fact.cursor <= through)
            {
                return;
            }
            if source.revalidate_runtime().await.is_err() {
                owner.detach();
                owner.error.set(Some(
                    "Couldn't verify this device for notifications. Reconnect to try again.".into(),
                ));
                return;
            }
            if !permit.current() {
                return;
            }
            let minute = native::local_minute().await;
            let permission = native::permission().await;
            if !source.runtime_current()
                || !permit.current()
                || preferences_revision != device.value.peek().revision
            {
                return;
            }
            owner.permission.set(permission.clone());
            let eligible =
                fact.enabled(preferences) && delivery_allowed(preferences, &permission, minute);
            if let Err(e) = receipts::claim(
                &mut journal.0,
                &binding.runtime_id,
                &binding.principal_id,
                fact.cursor,
            ) {
                owner.error.set(Some(e));
                owner.ready.set(false);
                return;
            }
            receipts::retain(
                &mut journal.0,
                Receipt {
                    runtime: binding.runtime_id.clone(),
                    principal: binding.principal_id,
                    event_id: fact.event_id.clone(),
                    state: if eligible {
                        ReceiptState::Pending
                    } else {
                        ReceiptState::Suppressed
                    },
                },
            );
            if !eligible {
                if let Err(e) = persist(&mut journal).await {
                    owner.error.set(Some(e));
                    owner.ready.set(false);
                    return;
                }
                if source.runtime_current()
                    && permit.current()
                    && preferences_revision == device.value.peek().revision
                {
                    owner.last_delivery.set(Some(Delivery::Suppressed));
                }
                return;
            }
            // Revalidate after intent commit, before dispatch. Changes to sound,
            // quiet hours or session cannot leak an earlier notification effect.
            let effect_permit = permit.clone();
            let delivery = match deliver_after_commit(persist(&mut journal), || async {
                // The first observation may predate a slow durable write. Read
                // the actual clock and OS permission again at dispatch; native
                // adapters also check immediately at their physical boundary.
                let saved = store::load(Record::Preferences).await.and_then(|raw| {
                    saved_choices_match(raw.as_deref(), preferences_revision, preferences)
                });
                if !source.runtime_current()
                    || !effect_permit.current()
                    || !*device.ready.peek()
                    || preferences_revision != device.value.peek().revision
                {
                    return Delivery::Suppressed;
                }
                if saved != Ok(true) {
                    // Another process may have saved after this root's ACK.
                    // Reconcile its record, never display under stale choices.
                    let mut device = device;
                    device.revoke_acquisitions();
                    device.ready.set(false);
                    device.reconcile(source.app, None);
                    return Delivery::Suppressed;
                }
                if source.revalidate_runtime().await.is_err() || !effect_permit.current() {
                    return Delivery::Suppressed;
                }
                let minute = native::local_minute().await;
                let permission = native::permission().await;
                if source.runtime_current()
                    && effect_permit.current()
                    && *device.ready.peek()
                    && preferences_revision == device.value.peek().revision
                    && fact.enabled(preferences)
                    && delivery_allowed(preferences, &permission, minute)
                {
                    let Some(device_permit) = device.effect_permit() else {
                        return Delivery::Suppressed;
                    };
                    struct Release(Permit);
                    impl Drop for Release {
                        fn drop(&mut self) {
                            self.0.revoke();
                        }
                    }
                    let _release = Release(device_permit.clone());
                    let physical = effect_permit.intersect(&device_permit);
                    #[cfg(target_arch = "wasm32")]
                    if fact.kind.needs_you() {
                        return notices
                            .deliver(
                                fact.event_id,
                                fact.kind.message(),
                                preferences.quiet_hours,
                                physical,
                            )
                            .await;
                    }
                    native::deliver(
                        fact.kind.message(),
                        preferences.sound && permission.sound_supported(),
                        preferences.quiet_hours,
                        physical,
                    )
                    .await
                } else {
                    Delivery::Suppressed
                }
            })
            .await
            {
                Ok(delivery) => delivery,
                Err(e) => {
                    owner.error.set(Some(e));
                    owner.ready.set(false);
                    return;
                }
            };
            let receipt = journal.0.receipts.last_mut().expect("intent persisted");
            receipt.state = match delivery {
                Delivery::Accepted => ReceiptState::Accepted,
                Delivery::Suppressed => ReceiptState::Suppressed,
                Delivery::Unknown => ReceiptState::Unknown,
            };
            if let Err(e) = persist(&mut journal).await {
                owner.error.set(Some(e));
                owner.ready.set(false);
                if source.runtime_current()
                    && permit.current()
                    && preferences_revision == device.value.peek().revision
                {
                    owner.last_delivery.set(Some(Delivery::Unknown));
                }
                return;
            }
            if source.runtime_current()
                && permit.current()
                && preferences_revision == device.value.peek().revision
            {
                owner.last_delivery.set(Some(delivery));
            }
        });
        true
    }
}
async fn observe_permission<F: std::future::Future<Output = Permission>>(
    current: impl Fn() -> bool,
    mut read: impl FnMut() -> F,
) -> Result<Permission, ()> {
    super::appearance::retry_device_read(|| {
        let future = current().then(|| read());
        async move {
            let permission = future.ok_or(())?.await;
            (permission != Permission::Unknown)
                .then_some(permission)
                .ok_or(())
        }
    })
    .await
}

async fn deliver_after_commit<F, E>(
    commit: impl std::future::Future<Output = Result<(), String>>,
    effect: F,
) -> Result<Delivery, String>
where
    F: FnOnce() -> E,
    E: std::future::Future<Output = Delivery>,
{
    commit.await?;
    Ok(effect().await)
}
async fn persist(journal: &mut (Journal, Option<String>)) -> Result<(), String> {
    let raw = serde_json::to_string(&journal.0)
        .map_err(|_| "Couldn't save notification history.".to_owned())?;
    store::save(Record::NotificationReceipts, journal.1.clone(), raw.clone()).await?;
    journal.1 = Some(raw);
    Ok(())
}
fn decode_receipts(raw: Option<&str>) -> Result<Journal, ()> {
    let mut decoded = raw
        .map(serde_json::from_str::<Journal>)
        .transpose()
        .map_err(|_| ())?
        .unwrap_or_default();
    if !receipts::valid(&decoded) {
        return Err(());
    }
    for receipt in &mut decoded.receipts {
        if receipt.state == ReceiptState::Pending {
            receipt.state = ReceiptState::Unknown;
        }
    }
    Ok(decoded)
}

fn saved_choices_match(
    raw: Option<&str>,
    revision: u64,
    expected: NotificationPreferences,
) -> Result<bool, String> {
    let value = raw
        .map(|raw| {
            serde_json::from_str::<kanto_contracts::device_preferences::DevicePreferences>(raw)
                .map_err(|_| {
                    "Saved device settings couldn't be read. Change a setting to replace them."
                        .to_owned()
                })
        })
        .transpose()?
        .unwrap_or_default();
    value.validate().map_err(str::to_owned)?;
    Ok(value.revision == revision && value.notifications == expected)
}
#[cfg(test)]
fn allowed(
    prefs: NotificationPreferences,
    permission: &Permission,
    kind: kanto_contracts::device_preferences::NotificationKind,
    minute: Option<u16>,
) -> bool {
    prefs.enabled(kind) && delivery_allowed(prefs, permission, minute)
}
fn delivery_allowed(
    prefs: NotificationPreferences,
    permission: &Permission,
    minute: Option<u16>,
) -> bool {
    permission.deliverable() && native::quiet_hours_allow(prefs.quiet_hours, minute)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::notifications::BrowserPermission;
    use kanto_contracts::device_preferences::{NotificationKind, QuietHours};
    #[tokio::test]
    async fn permission_read_recovers_without_asking_again() {
        let granted = Permission::Browser(BrowserPermission::Granted);
        let mut readings = [Permission::Unknown, granted.clone()].into_iter();
        let permission =
            observe_permission(|| true, || std::future::ready(readings.next().unwrap())).await;
        assert_eq!(permission, Ok(granted));
        assert!(readings.next().is_none());
    }

    #[test]
    fn notification_effect_waits_for_durable_intent_and_never_runs_after_failed_commit() {
        use std::{
            future::Future,
            task::{Context, Poll, Waker},
        };
        let trace = Rc::new(RefCell::new(Vec::new()));
        let write_trace = trace.clone();
        let effect_trace = trace.clone();
        let (finish, wait) = futures_channel::oneshot::channel::<Result<(), String>>();
        let mut future = Box::pin(deliver_after_commit(
            async move {
                let result = wait.await.unwrap();
                if result.is_ok() {
                    write_trace.borrow_mut().push("committed");
                }
                result
            },
            move || async move {
                effect_trace.borrow_mut().push("native effect");
                Delivery::Accepted
            },
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut cx).is_pending());
        assert!(trace.borrow().is_empty());
        finish.send(Ok(())).unwrap();
        assert!(matches!(
            future.as_mut().poll(&mut cx),
            Poll::Ready(Ok(Delivery::Accepted))
        ));
        assert_eq!(*trace.borrow(), vec!["committed", "native effect"]);
        let effect_trace = trace.clone();
        let mut failed = Box::pin(deliver_after_commit(
            async { Err("save rejected".into()) },
            move || async move {
                effect_trace.borrow_mut().push("must not run");
                Delivery::Accepted
            },
        ));
        assert!(matches!(failed.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
        assert_eq!(trace.borrow().len(), 2);
    }
    #[test]
    fn publisher_context_changes_revoke_held_native_callbacks_and_reject_aba() {
        fn root() -> Element {
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let mut app = use_signal(crate::models::AppState::default);
            let owner = use_notification_state();
            use_hook(move || {
                app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                let first = crate::features::run_view::capture(app);
                assert!(first.runtime_current());
                owner.begin(first.clone(), 4);
                let held = owner.feed.borrow().as_ref().unwrap().permit.clone();
                app.write()
                    .runtime
                    .set_model_override("provider", "b".into());
                app.write()
                    .runtime
                    .set_model_override("provider", "a".into());
                assert!(!first.runtime_current());
                assert!(!owner.feed_current());
                owner.begin(crate::features::run_view::capture(app), 6);
                assert!(!held.current());
                assert!(owner.feed_current());
                owner.disconnect();
                assert!(!owner.feed_current());
            });
            rsx! { p { "Root event consumer" } }
        }
        VirtualDom::new(root).rebuild_in_place();
    }
    #[test]
    fn committed_browser_notice_requires_an_enabled_kind_and_actual_grant() {
        let event = CommittedNotification {
            event_id: "run-completed:exact".into(),
            cursor: 1,
            kind: NotificationKind::Completion,
        };
        let mut prefs = NotificationPreferences {
            completion: true,
            ..Default::default()
        };
        let granted = Permission::Browser(BrowserPermission::Granted);
        let denied = Permission::Browser(BrowserPermission::Denied);
        assert!(allowed(prefs, &granted, event.kind, Some(600)));
        assert!(!allowed(prefs, &denied, event.kind, Some(600)));
        prefs.completion = false;
        assert!(!allowed(prefs, &granted, event.kind, Some(600)));
    }
    #[test]
    fn quiet_hours_unknown_clock_and_permission_fail_closed() {
        let p = NotificationPreferences {
            completion: true,
            quiet_hours: Some(QuietHours {
                start_minute: 1320,
                end_minute: 420,
            }),
            ..Default::default()
        };
        assert!(!allowed(
            p,
            &Permission::Browser(BrowserPermission::Granted),
            NotificationKind::Completion,
            None
        ));
        assert!(!allowed(
            p,
            &Permission::Browser(BrowserPermission::Granted),
            NotificationKind::Completion,
            Some(60)
        ));
        assert!(!allowed(
            p,
            &Permission::Unknown,
            NotificationKind::Completion,
            Some(600)
        ));
        assert!(allowed(
            p,
            &Permission::Browser(BrowserPermission::Granted),
            NotificationKind::Completion,
            Some(600)
        ));
        assert!(!allowed(
            p,
            &Permission::Browser(BrowserPermission::Granted),
            NotificationKind::Failure,
            Some(600)
        ));
    }
    #[test]
    fn native_permits_revoke_queued_effects_including_same_labels_aba() {
        let old = Permit::default();
        let queued = old.clone();
        old.revoke();
        let new = Permit::default();
        assert!(!queued.current());
        assert!(new.current());
    }
    #[test]
    fn pending_receipt_is_not_a_success_or_retry_instruction() {
        let receipt = Receipt {
            runtime: "r".into(),
            principal: "p".into(),
            event_id: "e".into(),
            state: ReceiptState::Pending,
        };
        let raw = serde_json::to_string(&Journal {
            receipts: vec![receipt],
            ..Default::default()
        })
        .unwrap();
        let mut journal: Journal = serde_json::from_str(&raw).unwrap();
        for r in &mut journal.receipts {
            if r.state == ReceiptState::Pending {
                r.state = ReceiptState::Unknown;
            }
        }
        assert_eq!(journal.receipts[0].state, ReceiptState::Unknown);
        assert!(!raw.contains("prompt") && !raw.contains("credential"));
    }
}
