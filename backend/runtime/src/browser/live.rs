//! Owns the session's input peers. The session's recorder owns the picture and sound.
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
};
use tokio::{
    sync::{mpsc, oneshot, Notify},
    task::{JoinHandle, JoinSet},
};

type Viewer = Pin<Box<dyn Future<Output = ()> + Send>>;

const MAX_PEERS: usize = 16;

#[derive(Clone)]
pub(crate) struct Live {
    sender: mpsc::Sender<Viewer>,
    peers: Arc<PeerSlots>,
}

// None means an offer is being prepared or a replacement is waiting for teardown.
type PeerSlots = Mutex<HashMap<u64, Option<RunningPeer>>>;

struct RunningPeer {
    slot: Weak<PeerSlot>,
    stop: Arc<Notify>,
    stopped: oneshot::Receiver<()>,
}

pub(super) struct PeerSlot {
    peers: Arc<PeerSlots>,
    viewer: u64,
}

impl Drop for PeerSlot {
    fn drop(&mut self) {
        self.peers
            .lock()
            .expect("browser peers lock")
            .remove(&self.viewer);
    }
}

impl Live {
    pub(crate) fn start() -> (Self, JoinHandle<()>) {
        let (sender, mut receiver) = mpsc::channel::<Viewer>(MAX_PEERS);
        let task = tokio::spawn(async move {
            let mut viewers = JoinSet::new();
            loop {
                tokio::select! {
                    viewer = receiver.recv() => match viewer {
                        Some(viewer) => { viewers.spawn(viewer); }
                        None => return,
                    },
                    _ = viewers.join_next(), if !viewers.is_empty() => {},
                }
            }
        });
        (
            Self {
                sender,
                peers: Arc::default(),
            },
            task,
        )
    }

    /// Counts offers being prepared and peers queued, running or shutting down.
    pub(super) async fn reserve(&self, viewer: u64) -> Option<Arc<PeerSlot>> {
        let (slot, stop, stopped) = {
            let mut peers = self.peers.lock().expect("browser peers lock");
            if let Some(peer) = peers.get_mut(&viewer) {
                let slot = peer.as_ref()?.slot.upgrade()?;
                let RunningPeer { stop, stopped, .. } = peer.take()?;
                (slot, stop, stopped)
            } else {
                if peers.len() >= MAX_PEERS {
                    return None;
                }
                peers.insert(viewer, None);
                return Some(Arc::new(PeerSlot {
                    peers: self.peers.clone(),
                    viewer,
                }));
            }
        };
        // Keep the reservation while the old peer releases its input and sockets.
        stop.notify_one();
        stopped.await.ok()?;
        Some(slot)
    }

    pub(super) fn attach<F>(&self, slot: Arc<PeerSlot>, run: impl FnOnce(Arc<Notify>) -> F) -> bool
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let stop = Arc::new(Notify::new());
        let viewer = run(stop.clone());
        let (finished, stopped) = oneshot::channel();
        self.peers.lock().expect("browser peers lock").insert(
            slot.viewer,
            Some(RunningPeer {
                slot: Arc::downgrade(&slot),
                stop,
                stopped,
            }),
        );
        self.sender
            .try_send(Box::pin(async move {
                viewer.await;
                drop(slot);
                let _ = finished.send(());
            }))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn peer_reservations_are_bounded_and_release_the_viewers_slot() {
        let (live, task) = Live::start();
        let mut slots = Vec::new();
        for viewer in 0..MAX_PEERS as u64 {
            slots.push(live.reserve(viewer).await.unwrap());
        }
        assert!(live.reserve(MAX_PEERS as u64).await.is_none());

        let first = slots.remove(0);
        assert!(live.reserve(0).await.is_none());
        let (finished, mut done) = oneshot::channel();
        assert!(live.attach(first, |stop| async move {
            stop.notified().await;
            finished.send(()).unwrap();
        }));
        let replacement = live.reserve(0).await.unwrap();
        done.try_recv().unwrap();
        assert!(live.reserve(MAX_PEERS as u64).await.is_none());

        drop(replacement);
        assert!(live.reserve(MAX_PEERS as u64).await.is_some());
        assert!(live.reserve(0).await.is_some());
        drop(live);
        task.await.unwrap();
    }
}
