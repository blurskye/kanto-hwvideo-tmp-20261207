//! Original invocation and mounted lifetime, separate from scheduling ScopeId.
use crate::features::authority_retirement::{Epoch, Refusal};
use dioxus::prelude::*;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

#[derive(Clone)]
pub(crate) struct Owner {
    state: Rc<RefCell<Lifetime>>,
    pub(crate) scope: ScopeId,
}
struct Lifetime {
    live: bool,
    invocation: Rc<()>,
}
#[derive(Clone)]
pub(crate) struct Invocation {
    owner: Weak<RefCell<Lifetime>>,
    id: Rc<()>,
    pub(crate) epoch: Epoch,
}

pub(crate) fn use_owner() -> Owner {
    let owner = use_hook(|| Owner {
        state: Rc::new(RefCell::new(Lifetime {
            live: true,
            invocation: Rc::new(()),
        })),
        scope: dioxus::core::current_scope_id(),
    });
    let dropped = owner.clone();
    use_drop(move || dropped.state.borrow_mut().live = false);
    owner
}
impl Owner {
    pub(crate) fn alive(&self) -> bool {
        self.state.borrow().live
    }
    pub(crate) fn invalidate(&self) {
        self.state.borrow_mut().invocation = Rc::new(());
    }
    pub(crate) fn begin(&self, epoch: Epoch) -> Result<Invocation, Refusal> {
        let mut state = self.state.borrow_mut();
        if !state.live || !epoch.current() {
            return Err(Refusal::Stale);
        }
        state.invocation = Rc::new(());
        Ok(Invocation {
            owner: Rc::downgrade(&self.state),
            id: state.invocation.clone(),
            epoch,
        })
    }
}
impl Invocation {
    pub(crate) fn current(&self) -> bool {
        self.epoch.current()
            && self.owner.upgrade().is_some_and(|owner| {
                let state = owner.borrow();
                state.live && Rc::ptr_eq(&state.invocation, &self.id)
            })
    }
    pub(crate) fn check(&self) -> Result<(), Refusal> {
        if self.current() {
            Ok(())
        } else {
            Err(Refusal::Stale)
        }
    }
}
impl PartialEq for Invocation {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.owner, &other.owner) && Rc::ptr_eq(&self.id, &other.id)
    }
}

/// Original source/policy revisions, not editor contents or cached authority.
/// Equal labels after A-B-A do not restore the captured opaque revisions.
#[derive(Clone)]
pub(crate) struct View {
    binding: Option<crate::features::session::OwnerIdentity>,
    principal: Option<String>,
    account: crate::features::draft::Edit,
    selection: crate::features::draft::Edit,
    session: crate::features::draft::Edit,
}
impl View {
    pub(crate) fn capture(state: &crate::models::AppState) -> Self {
        Self {
            binding: state.auth.owner_identity(),
            principal: state.auth.principal_id.clone(),
            account: state.auth.selection_epoch.clone(),
            selection: state.runtime.selection_epoch.clone(),
            session: state.chat_sessions.authority.clone(),
        }
    }
    pub(crate) fn current(&self, app: Signal<crate::models::AppState>) -> bool {
        app.try_peek().is_ok_and(|state| {
            state.auth.owner_identity() == self.binding
                && state.auth.principal_id == self.principal
                && state.auth.selection_epoch == self.account
                && state.runtime.selection_epoch == self.selection
                && state.chat_sessions.authority == self.session
        })
    }
}
