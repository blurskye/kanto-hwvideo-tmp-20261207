//! Test-only scheduling hook for the recovery ownership boundary.
//!
//! A deterministic regression needs to pause one recovery caller after its
//! cheap terminal/registry fast-path reads but before it claims the run owner,
//! so a live owner can claim inside that exact window. The hook is keyed per
//! run ID, installed and removed by a single fixture, and compiled only under
//! `cfg(test)`: production callers never pause here and no RPC can reach it.
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::Notify;

struct Hook {
    run_id: String,
    arrived: Arc<Notify>,
    release: Arc<Notify>,
}

/// A synchronous stale-open fixture: the claiming thread pauses after opening
/// the owner file but before locking it, so the fixture can unlink that inode
/// and let a replacement owner claim the path first.
struct ClaimHook {
    run_id: String,
    opened: mpsc::SyncSender<()>,
    release: Arc<Mutex<mpsc::Receiver<()>>>,
}

static CLAIM_HOOK: OnceLock<Mutex<Option<ClaimHook>>> = OnceLock::new();

fn claim_slot() -> &'static Mutex<Option<ClaimHook>> {
    CLAIM_HOOK.get_or_init(|| Mutex::new(None))
}

static HOOK: OnceLock<Mutex<Option<Hook>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Hook>> {
    HOOK.get_or_init(|| Mutex::new(None))
}

/// The two halves a fixture uses to observe arrival and release the pause.
pub(crate) struct BeforeClaimHook {
    pub(crate) arrived: Arc<Notify>,
    pub(crate) release: Arc<Notify>,
}

/// Install the pause for one run ID. Only one hook exists at a time; fixtures
/// use distinct run IDs and must call [`remove_before_claim_hook`] when done.
pub(crate) fn install_before_claim_hook(run_id: &str) -> BeforeClaimHook {
    let arrived = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    *slot().lock().unwrap() = Some(Hook {
        run_id: run_id.to_owned(),
        arrived: arrived.clone(),
        release: release.clone(),
    });
    BeforeClaimHook { arrived, release }
}

pub(crate) fn remove_before_claim_hook() {
    let _ = slot().lock().unwrap().take();
}

/// The two halves a fixture uses to observe the stale open and release it.
pub(crate) struct AfterOwnerOpenHook {
    pub(crate) opened: mpsc::Receiver<()>,
    pub(crate) release: mpsc::SyncSender<()>,
}

/// Install the stale-open pause for one run ID. Only one claim hook exists at
/// a time; fixtures must remove it when done.
pub(crate) fn install_after_owner_open_hook(run_id: &str) -> AfterOwnerOpenHook {
    let (opened, opened_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    *claim_slot().lock().unwrap() = Some(ClaimHook {
        run_id: run_id.to_owned(),
        opened,
        release: Arc::new(Mutex::new(release_rx)),
    });
    AfterOwnerOpenHook {
        opened: opened_rx,
        release: release_tx,
    }
}

pub(crate) fn remove_after_owner_open_hook() {
    let _ = claim_slot().lock().unwrap().take();
}

/// Pause the claiming caller for `run_id` after opening the owner file but
/// before it takes the lock. No-op unless a fixture installed the hook for this
/// run; the pause is synchronous because the claim itself is synchronous.
pub(crate) fn pause_after_owner_open(run_id: &str) {
    let (opened, release) = {
        let guard = claim_slot().lock().unwrap();
        match guard.as_ref() {
            Some(hook) if hook.run_id == run_id => (hook.opened.clone(), Arc::clone(&hook.release)),
            _ => return,
        }
    };
    // Rendezvous with the fixture, then wait for its release. Both sends are
    // bounded so a missing fixture cannot let this claimant run unbounded.
    let _ = opened.send(());
    let _ = release.lock().unwrap().recv();
}

/// Pause the recovery caller for `run_id` between its fast-path reads and its
/// owner claim. No-op unless a fixture installed the hook for this run.
pub(crate) async fn pause_before_claim(run_id: &str) {
    let (arrived, release) = {
        let guard = slot().lock().unwrap();
        match guard.as_ref() {
            Some(hook) if hook.run_id == run_id => (hook.arrived.clone(), hook.release.clone()),
            _ => return,
        }
    };
    // Register for the release before signalling arrival so a fast release
    // cannot be lost between the two waits.
    let release_wait = release.notified();
    arrived.notify_one();
    release_wait.await;
}
