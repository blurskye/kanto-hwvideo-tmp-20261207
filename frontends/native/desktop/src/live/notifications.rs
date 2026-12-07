//! Device notifications come from committed pages, not from stream EOF or run guesses.
#[cfg(target_os = "linux")]
use crate::settings::prefs;
use futures_util::{stream, StreamExt};
use kanto_client::{
    connection::ClientError,
    device_notifications::{DeviceNotificationConnection, NOTIFICATION_CURSOR_RESET},
    native::NativeConnection,
};
#[cfg(any(target_os = "linux", test))]
use kanto_contracts::device_preferences::{NotificationKind, NotificationPreferences};
use kanto_contracts::{
    device_notifications::NotificationPage, device_preferences::CommittedNotification,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Inbox {
    cursor: Option<(String, u64)>,
    through: Option<u64>,
    recent: VecDeque<String>,
    shown: HashMap<String, u32>,
    closing: HashSet<u32>,
}

impl Inbox {
    fn baseline(&mut self, page: NotificationPage) {
        self.cursor = Some((page.runtime_id, page.next));
        self.recent.clear();
    }

    fn admit(&mut self, event: &CommittedNotification) -> bool {
        if self.recent.contains(&event.event_id) {
            return false;
        }
        self.recent.push_back(event.event_id.clone());
        if self.recent.len() > 1024 {
            self.recent.pop_front();
        }
        true
    }

    fn queue_all_closes(&mut self) {
        self.closing.extend(self.shown.drain().map(|(_, id)| id));
    }

    async fn close_pending(&mut self) {
        for delay in [0, 1, 2] {
            if self.closing.is_empty() {
                return;
            }
            if delay > 0 {
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
            let ids = self.closing.iter().copied().collect::<Vec<_>>();
            let mut results = stream::iter(ids)
                .map(|id| async move { (id, platform::close(id).await) })
                .buffer_unordered(8);
            while let Some((id, closed)) = results.next().await {
                if closed {
                    self.closing.remove(&id);
                }
            }
        }
    }

    pub(super) async fn close_all(&mut self) {
        self.queue_all_closes();
        self.close_pending().await;
    }

    pub(super) async fn changed(
        &mut self,
        connection: &NativeConnection,
    ) -> Result<(), ClientError> {
        if !cfg!(target_os = "linux") {
            return Ok(());
        }
        let result = self.read_pages(connection).await;
        self.close_pending().await;
        result
    }

    async fn read_pages(&mut self, connection: &NativeConnection) -> Result<(), ClientError> {
        let Some((runtime, mut after)) = self.cursor.clone() else {
            self.baseline(connection.notification_page(None).await?);
            return Ok(());
        };
        loop {
            let page = match connection.notification_page(Some(after)).await {
                Ok(page) if page.runtime_id == runtime => page,
                Ok(_) | Err(NOTIFICATION_CURSOR_RESET) => {
                    // A replaced machine or reset cursor does not replay its history.
                    self.queue_all_closes();
                    self.cursor = None;
                    self.through = None;
                    self.recent.clear();
                    self.baseline(connection.notification_page(None).await?);
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            for event_id in self.shown.keys().cloned().collect::<Vec<_>>() {
                if !page.open_requests.contains(&event_id) {
                    if let Some(id) = self.shown.get(&event_id).copied() {
                        if platform::close(id).await {
                            self.shown.remove(&event_id);
                        }
                    }
                }
            }
            let through = *self.through.get_or_insert(page.baseline);
            for event in page
                .events
                .iter()
                .take_while(|event| event.cursor <= through)
            {
                after = event.cursor;
                self.cursor = Some((runtime.clone(), after));
                // Advance before calling the OS. A lost reply may still have displayed it.
                let needs_you = event.kind.needs_you();
                if self.admit(event) && (!needs_you || page.open_requests.contains(&event.event_id))
                {
                    if let Some(id) = platform::deliver(event).await {
                        if needs_you {
                            self.shown.insert(event.event_id.clone(), id);
                        }
                    }
                }
            }
            after = page.next.min(through);
            self.cursor = Some((runtime.clone(), after));
            if after == through {
                // Newer notices belong to the next invalidation.
                self.through = None;
                return Ok(());
            }
            if !page.more || page.next > through {
                // A prior page promised this watermark. Keep it and the last
                // acknowledged cursor so a retry cannot skip the missing notices.
                return Err(ClientError::InvalidResponse);
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn eligible(
    event: &CommittedNotification,
    preferences: NotificationPreferences,
    allowed: bool,
    minute: u16,
) -> bool {
    allowed
        && event.enabled(preferences)
        && preferences
            .quiet_hours
            .is_none_or(|hours| hours.valid() && !hours.contains(minute))
}

#[cfg(target_os = "linux")]
fn eligible_now(event: &CommittedNotification) -> bool {
    use chrono::Timelike;
    let now = chrono::Local::now();
    let prefs = prefs::current();
    eligible(
        event,
        prefs.notifications,
        prefs.notifications_allowed,
        (now.hour() * 60 + now.minute()) as u16,
    )
}

/// The Linux notification service handles permission/delivery; no shell and no service auto-start.
/// None is unsupported or unreachable, Some says whether the service can also play a sound.
pub(crate) async fn capabilities() -> Option<bool> {
    platform::capabilities().await
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::{collections::HashMap, future::Future, time::Duration};
    use zbus::{proxy::MethodFlags, zvariant::OwnedValue, Connection, Proxy};

    const SERVICE: &str = "org.freedesktop.Notifications";
    async fn bounded<T>(future: impl Future<Output = zbus::Result<T>>) -> Option<T> {
        tokio::time::timeout(Duration::from_secs(2), future)
            .await
            .ok()?
            .ok()
    }
    async fn proxy() -> Option<Proxy<'static>> {
        let connection = bounded(Connection::session()).await?;
        bounded(Proxy::new_owned(
            connection,
            SERVICE,
            "/org/freedesktop/Notifications",
            SERVICE,
        ))
        .await
    }
    async fn sound(proxy: &Proxy<'_>) -> Option<bool> {
        let capabilities = bounded(proxy.call_with_flags::<_, _, Vec<String>>(
            "GetCapabilities",
            MethodFlags::NoAutoStart.into(),
            &(),
        ))
        .await??;
        Some(capabilities.iter().any(|capability| capability == "sound"))
    }
    pub(super) async fn capabilities() -> Option<bool> {
        sound(&proxy().await?).await
    }

    pub(super) async fn close(id: u32) -> bool {
        let Some(proxy) = proxy().await else {
            return false;
        };
        bounded(proxy.call_with_flags::<_, _, ()>(
            "CloseNotification",
            MethodFlags::NoAutoStart.into(),
            &(id,),
        ))
        .await
        .is_some()
    }

    pub(super) async fn deliver(event: &CommittedNotification) -> Option<u32> {
        if !eligible_now(event) {
            return None;
        }
        let proxy = proxy().await?;
        let kind = event.kind;
        let sound_supported = kind == NotificationKind::Completion
            && prefs::current().notifications.sound
            && sound(&proxy).await == Some(true);
        // Recheck the saved choices and clock after any platform reads.
        if !eligible_now(event) {
            return None;
        }
        let sound = sound_supported && prefs::current().notifications.sound;
        let mut hints = HashMap::<String, OwnedValue>::new();
        hints.insert("suppress-sound".into(), OwnedValue::from(!sound));
        hints.insert("transient".into(), OwnedValue::from(true));
        if sound {
            if let Ok(name) = OwnedValue::try_from(zbus::zvariant::Value::from("complete")) {
                hints.insert("sound-name".into(), name);
            }
        }
        let args = (
            "Kanto Bot".to_owned(),
            0u32,
            String::new(),
            "Kanto Bot".to_owned(),
            kind.message().to_owned(),
            Vec::<String>::new(),
            hints,
            -1i32,
        );
        bounded(proxy.call_with_flags::<_, _, u32>(
            "Notify",
            MethodFlags::NoAutoStart.into(),
            &args,
        ))
        .await?
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;
    pub(super) async fn capabilities() -> Option<bool> {
        None
    }
    pub(super) async fn deliver(_: &CommittedNotification) -> Option<u32> {
        None
    }
    pub(super) async fn close(_: u32) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::device_preferences::QuietHours;

    #[test]
    fn duplicate_commit_ids_are_not_dispatched_twice() {
        let mut inbox = Inbox::default();
        let event = CommittedNotification {
            event_id: "done".into(),
            cursor: 1,
            kind: NotificationKind::Completion,
        };
        assert!(inbox.admit(&event));
        assert!(!inbox.admit(&CommittedNotification { cursor: 2, ..event }));
    }

    #[test]
    fn completion_obeys_the_saved_choice_and_overnight_quiet_hours() {
        let prefs = NotificationPreferences {
            completion: true,
            quiet_hours: Some(QuietHours {
                start_minute: 1320,
                end_minute: 420,
            }),
            ..NotificationPreferences::default()
        };
        let mut event = CommittedNotification {
            event_id: "done".into(),
            cursor: 1,
            kind: NotificationKind::Completion,
        };
        assert!(!eligible(&event, prefs, true, 300));
        assert!(eligible(&event, prefs, true, 420));
        event.kind = NotificationKind::Failure;
        assert!(!eligible(&event, prefs, true, 420));
        let prefs = NotificationPreferences {
            failure: true,
            ..prefs
        };
        assert!(eligible(&event, prefs, true, 420));
        assert!(!eligible(&event, prefs, false, 420));
        assert!(!eligible(&event, prefs, true, 300));
    }
}
