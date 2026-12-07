//! Task-local, test-only pause after recovery scans events, before any writer.
//! The fixture explicitly scopes each caller; no shared installation or grant.
use std::{future::Future, sync::Arc};
use tokio::sync::{watch, Barrier};

tokio::task_local! {
    static RECOVERY_SCAN: Arc<RecoveryScanProbe>;
}

pub(crate) struct RecoveryScanProbe {
    arrived: Barrier,
    release: watch::Sender<bool>,
}
impl RecoveryScanProbe {
    /// Callers plus the fixture observing their arrival rendezvous here.
    pub(crate) fn new(participants: usize) -> Arc<Self> {
        let (release, _) = watch::channel(false);
        Arc::new(Self {
            arrived: Barrier::new(participants),
            release,
        })
    }
    pub(crate) async fn scope<T>(self: Arc<Self>, future: impl Future<Output = T>) -> T {
        RECOVERY_SCAN.scope(self, future).await
    }
    pub(crate) async fn reached(&self) {
        self.arrived.wait().await;
    }
    pub(crate) fn release(&self) {
        self.release.send_replace(true);
    }
    async fn pause(&self) {
        let mut release = self.release.subscribe();
        self.arrived.wait().await;
        release
            .wait_for(|ready| *ready)
            .await
            .expect("original test release remains owned");
    }
}

pub(super) async fn after_scan() {
    if let Ok(probe) = RECOVERY_SCAN.try_with(Arc::clone) {
        probe.pause().await;
    }
}
