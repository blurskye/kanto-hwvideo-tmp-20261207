//! What the database tells the rest of the runtime after a change commits, so no
//! one polls. Writers name the person a change touches; a committed transaction
//! flushes its signals, a rolled-back one sends none.
//!
//! A signal is either a ready event for the person's connected devices, or a note
//! that the person's attention list may have changed. The runtime's attention
//! watcher turns the second into an event, because only it can see connectors and
//! secrets. Nothing here carries a credential, a message or any text a person wrote.
use kanto_contracts::events::AppEvent;
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
};
use tokio::sync::{broadcast, watch, Notify};

/// A slow client misses the oldest events and re-reads the state instead of stalling writers.
const QUEUE: usize = 256;

/// An event meant for one person's devices.
#[derive(Clone, Debug, PartialEq)]
pub struct Scoped {
    pub principal: String,
    pub event: AppEvent,
}

type RunSenders = Arc<Mutex<HashMap<String, watch::Sender<()>>>>;

/// Coalesced wakes for one run; dropping the last reader removes its channel.
pub struct RunChanges {
    run: String,
    senders: RunSenders,
    receiver: Option<watch::Receiver<()>>,
}

impl RunChanges {
    /// Wait for a committed change since the last wake.
    pub async fn changed(&mut self) {
        self.receiver
            .as_mut()
            .expect("Run reader still subscribed")
            .changed()
            .await
            .expect("Run sender lives as long as its readers");
    }
}

impl Drop for RunChanges {
    fn drop(&mut self) {
        let mut senders = self.senders.lock().unwrap_or_else(|e| e.into_inner());
        // Unsubscribe while holding the lock so concurrent drops see the count.
        drop(self.receiver.take());
        if senders
            .get(&self.run)
            .is_some_and(|sender| sender.receiver_count() == 0)
        {
            senders.remove(&self.run);
        }
    }
}

pub struct Signals {
    events: broadcast::Sender<Scoped>,
    runs: RunSenders,
    dirty: Mutex<BTreeSet<String>>,
    wake: Notify,
}

impl Default for Signals {
    fn default() -> Self {
        Self {
            events: broadcast::channel(QUEUE).0,
            runs: Arc::default(),
            dirty: Mutex::new(BTreeSet::new()),
            wake: Notify::new(),
        }
    }
}

impl Signals {
    pub fn publish(&self, principal: &str, event: AppEvent) {
        // No subscriber is the normal case; the send then has nobody to tell.
        let _ = self.events.send(Scoped {
            principal: principal.to_owned(),
            event,
        });
    }

    pub(crate) fn wake_run(&self, run: &str) {
        let senders = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sender) = senders.get(run) {
            sender.send_replace(());
        }
    }

    /// Subscribe before reading the durable cursor; the signal carries no run data.
    pub fn subscribe_run(&self, run: &str) -> RunChanges {
        let mut senders = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let receiver = senders
            .entry(run.to_owned())
            .or_insert_with(|| watch::channel(()).0)
            .subscribe();
        RunChanges {
            run: run.to_owned(),
            senders: Arc::clone(&self.runs),
            receiver: Some(receiver),
        }
    }

    /// Something that may change this person's attention list happened.
    pub fn touch(&self, principal: &str) {
        self.dirty
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(principal.to_owned());
        self.wake.notify_one();
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Scoped> {
        self.events.subscribe()
    }

    /// Everyone touched so far, without waiting.
    pub fn take_touched(&self) -> BTreeSet<String> {
        std::mem::take(&mut *self.dirty.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Waits until someone was touched, then takes every person touched so far.
    pub async fn touched(&self) -> BTreeSet<String> {
        loop {
            let taken = std::mem::take(&mut *self.dirty.lock().unwrap_or_else(|e| e.into_inner()));
            if !taken.is_empty() {
                return taken;
            }
            self.wake.notified().await;
        }
    }
}

/// A signal a transaction holds until it commits.
pub(super) enum Pending {
    Touch(String),
    Event(String, AppEvent),
    Run(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn touches_are_taken_together_and_only_when_something_happened() {
        let signals = Signals::default();
        signals.touch("b");
        signals.touch("a");
        signals.touch("a");
        assert_eq!(
            signals.touched().await.into_iter().collect::<Vec<_>>(),
            ["a", "b"]
        );
        let waiting = tokio::time::timeout(std::time::Duration::from_millis(50), signals.touched());
        assert!(waiting.await.is_err());
    }

    #[tokio::test]
    async fn an_event_reaches_every_subscriber_with_its_person() {
        let signals = Signals::default();
        let (mut one, mut two) = (signals.subscribe(), signals.subscribe());
        signals.publish("p", AppEvent::AttentionChanged { count: 1 });
        for receiver in [&mut one, &mut two] {
            let got = receiver.recv().await.unwrap();
            assert_eq!(got.principal, "p");
            assert_eq!(got.event, AppEvent::AttentionChanged { count: 1 });
        }
    }
}
