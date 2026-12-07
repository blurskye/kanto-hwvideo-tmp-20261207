//! Retained ancestor coordination, not authentication or an effect executor.
//! Only the mounted ApplicationRoot publishes its actual physical/custody owners.
use crate::{
    features::{
        device_preferences::DeviceExperience,
        draft::Edit,
        notifications::Notifications,
        workspace::{self, Retirement},
    },
    models::AppState,
};
use dioxus::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

pub(crate) mod bootstrap;
#[cfg(test)]
pub(crate) mod fixtures;
// These mounted fixtures use the existing device owner with its honest
// non-native storage refusal, never a real installation/home or platform API.
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(crate) struct Relay(Rc<RefCell<State>>);
struct State {
    generation: Edit,
    key: Rc<()>,
    root: Option<Rc<Root>>,
    live: bool,
}
/// A captured lifetime identity. Equal machine/session labels cannot recreate it.
#[derive(Clone)]
pub(crate) struct Epoch {
    relay: Weak<RefCell<State>>,
    generation: Edit,
    key: Rc<()>,
}
impl PartialEq for Epoch {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.relay, &other.relay) && self.generation == other.generation
    }
}
/// Captured by leaf owners at their actual mounted root, never by looking down
/// from an ancestor task. This fences NEW frontend effects; it is not a grant.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct RootAuthority(Signal<Epoch>);
impl RootAuthority {
    pub(crate) fn epoch(self) -> Epoch {
        self.0.read().clone()
    }

    pub(crate) fn capture(self) -> Result<Epoch, Refusal> {
        self.0
            .try_peek()
            .map(|epoch| epoch.clone())
            .map_err(|_| Refusal::Stale)
    }
    pub(crate) fn current(self) -> bool {
        self.capture().is_ok_and(|epoch| epoch.current())
    }
}
pub(crate) fn provide_root_authority(epoch: &Epoch) -> RootAuthority {
    let mut owner = use_context_provider(|| RootAuthority(Signal::new(epoch.clone())));
    if epoch.current() && *owner.0.peek() != *epoch {
        owner.0.set(epoch.clone());
    }
    owner
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Refusal {
    Stale,
    RetainedCustody,
    CallInProgress,
    MissingGuard,
    RootAlreadyMounted,
}
impl Refusal {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Stale => "This reply came from an earlier connection and was ignored.",
            Self::RetainedCustody => "Finish drafts, uploads, editor changes and open terminals before changing account or machine.",
            Self::MissingGuard => "Couldn't check for unsaved work, so the account or machine wasn't changed.",
            Self::CallInProgress => "End the voice call before changing account or machine.",
            Self::RootAlreadyMounted => "Another window is still using this connection.",
        }
    }
}
struct Root {
    id: Edit,
    epoch: RefCell<Epoch>,
    live: Cell<bool>,
    app: Signal<AppState>,
    notifications: Notifications,
    device: DeviceExperience,
    guard: Option<Retirement>,
    /// The root's voice call owner. A live or unconfirmed call blocks retirement.
    calls: Option<crate::features::voice_call::VoiceCall>,
}
impl Root {
    fn check(&self) -> Result<(), Refusal> {
        if !self.live.get() {
            return Err(Refusal::Stale);
        }
        if self
            .calls
            .is_some_and(crate::features::voice_call::blocks_retirement)
        {
            return Err(Refusal::CallInProgress);
        }
        match self.guard {
            None => Err(Refusal::MissingGuard),
            Some(guard) if guard.blocked() => Err(Refusal::RetainedCustody),
            Some(_) => Ok(()),
        }
    }
    fn disarm(&self) {
        // These are the EXISTING owners, captured while their scope is mounted.
        // Physical revocation precedes even the generation invalidation below.
        if let Some(calls) = self.calls {
            crate::features::voice_call::revoke_physical(calls);
        }
        self.notifications.disconnect();
        self.device.revoke_acquisitions();
    }
    fn invalidate(&self) {
        self.disarm();
        let mut app = self.app;
        if let Ok(mut state) = app.try_write() {
            state.auth.selection_epoch = Edit::default();
        };
    }
}

pub(crate) fn provide() -> Relay {
    let relay = use_context_provider(|| {
        Relay(Rc::new(RefCell::new(State {
            generation: Edit::default(),
            key: Rc::new(()),
            root: None,
            live: true,
        })))
    });
    let dropped = relay.clone();
    use_drop(move || {
        let root = {
            let mut state = dropped.0.borrow_mut();
            state.live = false;
            state.generation = Edit::default();
            state.root.take()
        };
        if let Some(root) = root {
            root.disarm();
        }
    });
    relay
}
/// Disposable mounted fixtures use the production owners, never substitute
/// authentication or reach a native preference store. Transport/identity proof
/// is still supplied and verified by each fixture's real request path.
#[cfg(test)]
pub(crate) fn provide_test_root(app: Signal<AppState>) -> Relay {
    assert!(
        !cfg!(target_arch = "wasm32"),
        "Mounted test root requires the non-native disposable validation graph."
    );
    let relay = provide();
    let epoch = relay.capture();
    provide_root_authority(&epoch);
    use_context_provider(|| app);
    crate::features::session::provide();
    let operations = crate::features::session::operations::use_owner();
    use_context_provider(|| operations);
    crate::features::conversations::composer::access::provide();
    workspace::provide(app);
    let device = crate::features::device_preferences::provide(app);
    let notifications = crate::features::notifications::retained_state_for_test();
    register(&epoch, app, notifications, device).expect("Disposable SAME root registration");
    relay
}

impl Epoch {
    pub(crate) fn current(&self) -> bool {
        self.relay.upgrade().is_some_and(|relay| {
            let state = relay.borrow();
            state.live && state.generation == self.generation
        })
    }
    pub(crate) fn relay(&self) -> Result<Relay, Refusal> {
        self.relay.upgrade().map(Relay).ok_or(Refusal::Stale)
    }
    // Renderer identity only, never an operation nonce or authentication proof.
    // A captured old Epoch retains the allocation, preventing address reuse ABA.
    pub(crate) fn key(&self) -> String {
        format!("{:p}", Rc::as_ptr(&self.key))
    }
}
impl Relay {
    pub(crate) fn capture(&self) -> Epoch {
        let state = self.0.borrow();
        Epoch {
            relay: Rc::downgrade(&self.0),
            generation: state.generation.clone(),
            key: state.key.clone(),
        }
    }
    /// Onboarding has no feature root yet. It may capture its actual ancestor
    /// entry epoch, but an ancestor cannot bypass an already registered root.
    pub(crate) fn entry_epoch(&self) -> Option<Epoch> {
        let state = self.0.borrow();
        if !state.live || state.root.is_some() {
            return None;
        }
        drop(state);
        Some(self.capture())
    }
    fn matches(&self, epoch: &Epoch) -> bool {
        Weak::ptr_eq(&epoch.relay, &Rc::downgrade(&self.0)) && epoch.current()
    }
    pub(crate) fn check(&self, epoch: &Epoch) -> Result<(), Refusal> {
        if !self.matches(epoch) {
            return Err(Refusal::Stale);
        }
        let root = self.0.borrow().root.clone();
        root.map_or(Ok(()), |root| root.check())
    }
    pub(crate) fn blocked(&self) -> bool {
        self.check(&self.capture()).is_err()
    }
    /// Why logging out or switching must wait, in a few words.
    pub(crate) fn blocker(&self) -> Option<&'static str> {
        match self.check(&self.capture()) {
            Ok(()) => None,
            Err(Refusal::RetainedCustody) => Some(
                self.0
                    .borrow()
                    .root
                    .as_ref()
                    .and_then(|root| root.guard)
                    .and_then(Retirement::blocker)
                    .unwrap_or("Finish pending work first."),
            ),
            Err(Refusal::CallInProgress) => Some("End the voice call first."),
            Err(Refusal::MissingGuard) => {
                Some("Unsaved work could not be checked. Reload the page.")
            }
            Err(Refusal::Stale | Refusal::RootAlreadyMounted) => {
                Some("This connection was replaced. Reload the page.")
            }
        }
    }
    /// Observed authentication/identity refusal revokes the original physical
    /// permits even with dirty custody. This changes NO account, machine, text,
    /// receipt or selection and supplies no replacement authority. Custody may
    /// block switching/rearming, but cannot keep a refused authority alive.
    pub(crate) fn suspend(&self, epoch: &Epoch) -> Result<(), Refusal> {
        if !self.matches(epoch) {
            return Err(Refusal::Stale);
        }
        let root = self.0.borrow().root.clone();
        if let Some(root) = root {
            root.invalidate();
        }
        let mut state = self.0.borrow_mut();
        state.generation = Edit::default();
        state.key = Rc::new(());
        Ok(())
    }
    /// Accept no effect. Retain the real custody guard even after an unknown
    /// logout, and synchronously revoke before the caller mutates its authority.
    pub(crate) fn retire(&self, epoch: &Epoch) -> Result<Epoch, Refusal> {
        self.check(epoch)?;
        let root = self.0.borrow().root.clone();
        if let Some(root) = root {
            root.invalidate();
        }
        {
            let mut state = self.0.borrow_mut();
            state.generation = Edit::default();
            state.key = Rc::new(());
        }
        Ok(self.capture())
    }
}

#[derive(Clone)]
pub(crate) struct Registration {
    relay: Relay,
    root: Rc<Root>,
}
/// A hook on the ACTUAL ApplicationRoot, after workspace/access/device owners.
/// No ancestor tries to consume descendant contexts; no effect tick is needed.
pub(crate) fn register(
    epoch: &Epoch,
    app: Signal<AppState>,
    notifications: Notifications,
    device: DeviceExperience,
) -> Result<Registration, Refusal> {
    let relay = consume_context::<Relay>();
    // The call owner is provided above the root, so its live state is read at check time.
    let calls = use_hook(try_consume_context::<crate::features::voice_call::VoiceCall>);
    let registration = use_hook(|| Registration {
        relay: relay.clone(),
        root: Rc::new(Root {
            id: Edit::default(),
            epoch: RefCell::new(epoch.clone()),
            live: Cell::new(true),
            app,
            notifications,
            device,
            guard: workspace::capture_retirement(Some(app)),
            calls,
        }),
    });
    let dropped = registration.clone();
    use_drop(move || dropped.dispose());
    registration.publish(epoch)?;
    Ok(registration)
}
impl Registration {
    fn publish(&self, epoch: &Epoch) -> Result<(), Refusal> {
        if !self.root.live.get() {
            return Err(Refusal::Stale);
        }
        let existing = self.relay.0.borrow().root.clone();
        // Retired roots remain mounted to resolve custody. A re-render is NOT a
        // verified recovery and must neither replace nor re-arm their source.
        if existing
            .as_ref()
            .is_some_and(|root| root.id == self.root.id)
            && *self.root.epoch.borrow() == *epoch
        {
            return Ok(());
        }
        if !self.relay.matches(epoch) {
            // A stale publication for this SAME retained scope cannot retire
            // the newer source already registered by that scope. Unregistered
            // stale roots retire only their own physical handles.
            if !existing
                .as_ref()
                .is_some_and(|root| root.id == self.root.id)
            {
                self.root.disarm();
            }
            return Err(Refusal::Stale);
        }
        if let Some(existing) = existing {
            if existing.id != self.root.id {
                existing.check()?;
                if existing.epoch.borrow().current() {
                    self.root.disarm();
                    return Err(Refusal::RootAlreadyMounted);
                }
            }
            // A verified recovery of THIS mounted root keeps all custody. The
            // bootstrap owner guarded any actual binding/selection mutation.
            existing.disarm();
        }
        *self.root.epoch.borrow_mut() = epoch.clone();
        self.relay.0.borrow_mut().root = Some(self.root.clone());
        Ok(())
    }
    fn dispose(&self) {
        self.root.live.set(false);
        self.root.disarm(); // revoke THIS root even if a native callback holds it
        let mut state = self.relay.0.borrow_mut();
        if state
            .root
            .as_ref()
            .is_some_and(|root| root.id == self.root.id)
        {
            if self.root.epoch.borrow().generation == state.generation {
                state.generation = Edit::default();
                state.key = Rc::new(());
            }
            state.root = None;
        }
    }
}
