//! Retained terminal state belongs above both workspace slots, not either tab. Each Terminal tab
//! keeps one engine session here, and the view draws the session its tab names. The engine decides
//! what each call is; this file adds what the web needs around it: the request waiting to be sent,
//! a stop waiting for a call in flight, and the text the input box holds.
use kanto_contracts::projects::terminal::{self as wire, *};
use kanto_frontend_shared::terminal::{
    valid_paste, Call, NotSent, Outcome, TerminalReply, TerminalRequest, TerminalSession,
};
use std::{
    collections::HashMap,
    rc::{Rc, Weak},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TerminalScope {
    pub target: wire::TerminalScope,
    pub principal_id: String,
    pub binding: crate::features::session::OwnerIdentity,
    pub retained_owner: Option<u64>,
    /// The workspace tab; a chat can have several terminals.
    pub tab: u64,
    /// Composition increments on runtime/auth/project/chat transitions, even A→B→A.
    pub epoch: u64,
}
impl TerminalScope {
    pub(crate) fn matches_app(&self, app: &crate::models::AppState) -> bool {
        self.binding.is_valid()
            && app.auth.owner_identity().as_ref() == Some(&self.binding)
            && self.target.runtime_id == self.binding.runtime_id
            && self.principal_id == self.binding.principal_id
            && self.retained_owner.is_some()
            && self.retained_owner == crate::features::chat_sessions::active_owner(app)
            && self.target.chat_id == app.chat.selected_chat as i64
            && app.projects.selected_id.as_deref() == Some(&self.target.project_directory_id)
            && !app.chat.loading_chat
            && app.projects.pending.is_none()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Identity {
    target: wire::TerminalScope,
    principal: String,
    owner: Option<u64>,
    tab: u64,
}
impl From<&TerminalScope> for Identity {
    fn from(scope: &TerminalScope) -> Self {
        Self {
            target: scope.target.clone(),
            principal: scope.principal_id.clone(),
            owner: scope.retained_owner,
            tab: scope.tab,
        }
    }
}

/// The terminal of Terminal tab `tab` in the chat on screen. None unless the project is ready, the
/// chat is saved and the owner is known. The workspace stamps its own epoch on the result.
pub(crate) fn terminal_scope(app: &crate::models::AppState, tab: u64) -> Option<TerminalScope> {
    if !crate::features::workspace::project_ready(app) || app.chat.selected_chat == 0 {
        return None;
    }
    let scope =
        crate::features::workspace::Scope::capture(app).filter(|scope| scope.owner.is_some())?;
    Some(TerminalScope {
        target: wire::TerminalScope {
            runtime_id: scope.runtime_id,
            project_directory_id: scope.project_directory_id?,
            chat_id: scope.chat_id,
        },
        principal_id: scope.principal_id,
        binding: app.auth.owner_identity()?,
        retained_owner: scope.owner,
        tab,
        epoch: 0,
    })
}

#[derive(Default)]
pub(crate) struct TerminalStore {
    models: HashMap<Identity, TerminalModel>,
    pub binding: Option<TerminalScope>,
    pub owner: Option<Rc<()>>,
}

/// One Terminal tab's shell: the engine's session plus what the web view keeps beside it.
pub(crate) struct TerminalModel {
    /// The protocol state: the last snapshot the runtime confirmed and the call in flight.
    pub session: TerminalSession,
    /// A start or command the session has made that the driver has not sent yet.
    pub outgoing: Option<TerminalRequest>,
    /// A request the driver has sent and not yet heard back about.
    pub in_flight: bool,
    driver: Weak<()>,
    /// Stop was pressed while a call was in flight. It is sent once that call settles.
    pub stop_requested: bool,
    /// The session's read was dropped with a view that is gone, so it must be asked again.
    pub reread: bool,
    error: Option<String>,
    /// A screen read or an acknowledgement for later queued keys cannot confirm this input.
    input_warning: Option<String>,
    /// The grid the screen was last measured at. The next request asks the shell for it.
    pub grid: Option<TerminalSize>,
    pub capture_text: String,
    pub capture_base: String,
    pub capture_rejected: Option<String>,
    pub capture_reset: bool,
    pub last_input_at: u128,
    pub composing: bool,
    pub paste_next: bool,
}

impl TerminalStore {
    /// A hidden pane is not a stopped process. Any busy terminal keeps the owning root alive.
    pub(crate) fn blocks_retirement(&self) -> bool {
        self.models.values().any(TerminalModel::busy)
    }
    pub(crate) fn blocks_chat_deletion(&self, runtime: &str, principal: &str, chat: i64) -> bool {
        self.models.iter().any(|(identity, model)| {
            identity.target.runtime_id == runtime
                && identity.principal == principal
                && identity.target.chat_id == chat
                && model.busy()
        })
    }
    pub(crate) fn workspace_tab_busy(
        &self,
        scope: &crate::features::workspace::Scope,
        tab: u64,
    ) -> bool {
        self.models.iter().any(|(identity, model)| {
            identity.target.runtime_id == scope.runtime_id
                && identity.principal == scope.principal_id
                && identity.target.chat_id == scope.chat_id
                && scope.project_directory_id.as_deref()
                    == Some(identity.target.project_directory_id.as_str())
                && identity.owner == scope.owner
                && identity.tab == tab
                && model.busy()
        })
    }
    /// A tab can close only once its shell is stopped; nothing else would stop it.
    pub(crate) fn busy(&self, scope: &TerminalScope) -> bool {
        self.model(scope).is_some_and(TerminalModel::busy)
    }
    /// Drop a closed tab's stopped terminal.
    pub(crate) fn forget(&mut self, scope: &TerminalScope) {
        if !self.busy(scope) {
            self.models.remove(&scope.into());
        }
    }
    pub fn activate(&mut self, scope: &TerminalScope, owner: Rc<()>) {
        let changed = self.binding.as_ref() != Some(scope)
            || !self.owner.as_ref().is_some_and(|v| Rc::ptr_eq(v, &owner));
        if !changed {
            return;
        }
        if let Some(previous) = self.binding.clone() {
            self.model_mut(&previous).retire_sink();
        }
        self.binding = Some(scope.clone());
        self.owner = Some(owner);
        let model = self.model_mut(scope);
        model.retire_sink();
        if model.in_flight {
            // Switching tabs doesn't unmount the driver or stop its reply.
            if model.driver.upgrade().is_some() {
                return;
            }
            model.in_flight = false;
            model.session.lose_reply();
        }
        if model.session.checking_cleanup() && model.outgoing.is_none() {
            // The old pane may have dropped the read. Resume checking without replaying the command.
            model.outgoing = model.session.replace_read();
        } else if model.session.pending().is_some() && model.outgoing.is_none() {
            // The call may or may not have run. Nothing repeats by itself; the user retries it.
            model.error = Some("Couldn't confirm the last action. Retry it.".into());
        } else if model.outgoing.is_none() && !model.session.unavailable() {
            model.reread = true;
        }
    }
    pub fn deactivate(&mut self, scope: &TerminalScope, owner: &Rc<()>) {
        if self.current(scope, owner) {
            self.model_mut(scope).retire_sink();
            self.owner = None;
        }
    }
    pub fn current(&self, scope: &TerminalScope, owner: &Rc<()>) -> bool {
        self.binding.as_ref() == Some(scope)
            && self.owner.as_ref().is_some_and(|v| Rc::ptr_eq(v, owner))
    }
    pub fn model(&self, scope: &TerminalScope) -> Option<&TerminalModel> {
        self.models.get(&scope.into())
    }
    pub fn model_mut(&mut self, scope: &TerminalScope) -> &mut TerminalModel {
        self.models
            .entry(scope.into())
            .or_insert_with(|| TerminalModel::new(scope.target.clone()))
    }
    /// Starts a shell. The view offers this only after the user agrees to full host access.
    pub fn start(&mut self, scope: &TerminalScope) {
        if self.binding.as_ref() != Some(scope) {
            return;
        }
        let model = self.model_mut(scope);
        if model.in_flight || model.session.pending().is_some() {
            return;
        }
        if model
            .session
            .snapshot()
            .is_some_and(|s| s.status.cleanup_confirmed)
            || model.session.unavailable()
        {
            // A stopped or vanished shell is replaced by a fresh session that can start again.
            model.session = TerminalSession::new(scope.target.clone());
        }
        let owner = format!("web-{:x}", crate::platform::clock::now_nanos());
        let size = model.grid.unwrap_or_default();
        match model.session.start(&owner, size) {
            Ok(request) => {
                model.outgoing = Some(request);
                model.error = None;
                model.input_warning = None;
            }
            Err(refused) => model.error = Some(refusal_text(refused).into()),
        }
    }
    /// Stops the shell. A stop pressed during a call waits for that call.
    pub fn stop(&mut self, scope: &TerminalScope) {
        if self.binding.as_ref() == Some(scope) {
            self.model_mut(scope).request_stop();
        }
    }
    /// Stops under retained authority, retrying only an outstanding Close.
    pub fn stop_retained(&mut self, scope: &TerminalScope) {
        if self.binding.as_ref() != Some(scope) {
            return;
        }
        let model = self.model_mut(scope);
        if model.session.stopping() {
            if !model.in_flight && model.outgoing.is_none() {
                model.outgoing = model.session.retry();
                model.error = None;
            }
        } else {
            model.request_stop();
        }
    }
    /// Sends typed text or a paste now, or holds it behind the call in flight.
    pub fn input(&mut self, scope: &TerminalScope, text: String, paste: bool) -> bool {
        if self.binding.as_ref() != Some(scope) {
            return false;
        }
        let model = self.model_mut(scope);
        if text.is_empty() {
            return true;
        }
        if (paste && !valid_paste(&text)) || text.len() > MAX_INPUT_BYTES {
            model.input_warning =
                Some("Input over 16 KiB or with escape sequences wasn't sent.".into());
            return false;
        }
        match model.session.input(text, paste) {
            Ok(request) => {
                if let Some(request) = request {
                    model.outgoing = Some(request);
                }
                model.last_input_at = crate::platform::clock::now_nanos();
                model.input_warning = None;
                true
            }
            Err(refused) => {
                model.input_warning = Some(refusal_text(refused).into());
                false
            }
        }
    }
    /// Reads a missing terminal again without replaying its retained call; otherwise retries it.
    pub fn retry(&mut self, scope: &TerminalScope) {
        if self.binding.as_ref() != Some(scope) {
            return;
        }
        let model = self.model_mut(scope);
        if model.in_flight || (model.session.pending().is_none() && !model.session.unavailable()) {
            return;
        }
        let request = if model.session.unavailable() {
            model.session.read()
        } else {
            model.session.retry()
        };
        if let Some(request) = request {
            model.outgoing = Some(request);
            model.error = None;
        }
    }
}

impl TerminalModel {
    fn new(target: wire::TerminalScope) -> Self {
        Self {
            session: TerminalSession::new(target),
            outgoing: None,
            in_flight: false,
            driver: Weak::new(),
            stop_requested: false,
            reread: false,
            error: None,
            input_warning: None,
            grid: None,
            capture_text: String::new(),
            capture_base: String::new(),
            capture_rejected: None,
            capture_reset: false,
            last_input_at: 0,
            composing: false,
            paste_next: false,
        }
    }
    fn retire_sink(&mut self) {
        self.capture_text.clear();
        self.capture_base.clear();
        self.capture_rejected = None;
        self.capture_reset = false;
        self.composing = false;
        self.paste_next = false;
        self.last_input_at = 0;
        self.discard_outgoing();
    }

    fn discard_outgoing(&mut self) {
        let Some(request) = self.outgoing.take() else {
            return;
        };
        if matches!(
            &request.call,
            Call::Command(TerminalCommand {
                action: TerminalAction::Close,
                ..
            })
        ) {
            self.outgoing = Some(request);
            return;
        }
        if self.session.discard_unsent(&request)
            && matches!(
                &request.call,
                Call::Command(TerminalCommand {
                    action: TerminalAction::Input { .. },
                    ..
                })
            )
        {
            self.input_warning = Some("Queued input wasn't sent.".into());
        }
    }

    pub fn accept_native_edit(&mut self, value: String, accepted: bool) {
        if accepted {
            self.capture_text = value;
        } else {
            self.capture_rejected = Some(value);
            self.capture_reset = true;
        }
    }

    pub fn needs_request(&self, retired: bool) -> bool {
        !self.in_flight
            && (self.outgoing.is_some()
                || (self.session.pending().is_none() && (self.reread || self.stop_requested))
                || self
                    .session
                    .can_poll(self.grid.unwrap_or_else(|| self.session.size()), retired))
    }

    /// Unknown Start/Close, EOF without cleanup and every queued or in-flight call mean the shell may
    /// still be running.
    fn busy(&self) -> bool {
        self.in_flight
            || self.composing
            || self.stop_requested
            || self.session.pending().is_some()
            || self.session.queued_items() > 0
            || self.session.snapshot().is_some_and(|s| {
                !s.status.cleanup_confirmed
                    || matches!(
                        s.status.phase,
                        TerminalPhase::Starting | TerminalPhase::Running | TerminalPhase::Closing
                    )
            })
    }
    /// Nothing is waiting to be sent or confirmed, so the input box may be reset.
    pub fn settled(&self) -> bool {
        !self.in_flight
            && self.outgoing.is_none()
            && self.session.pending().is_none()
            && self.session.queued_items() == 0
    }
    /// The request the driver sends next, if any. A request returned here is in flight until
    /// `finish`. A retired root may only read or stop.
    pub fn next_request(&mut self, retired: bool, owner: &Rc<()>) -> Option<TerminalRequest> {
        if self.in_flight {
            return None;
        }
        if retired && self.outgoing.as_ref().is_some_and(|r| !reads_or_stops(r)) {
            self.discard_outgoing();
        }
        let request = self.outgoing.take().or_else(|| self.poll(retired));
        self.in_flight = request.is_some();
        if self.in_flight {
            self.driver = Rc::downgrade(owner);
        }
        request
    }
    /// No shell asked for yet, or the last one vanished: the shown pane starts one.
    /// A refusal or an ended shell is not fresh, so nothing restarts in a loop.
    pub fn fresh(&self) -> bool {
        let snapshot = self.session.snapshot();
        let ended = snapshot.is_some_and(|s| s.status.cleanup_confirmed);
        !self.in_flight
            && self.outgoing.is_none()
            && self.error.is_none()
            && self.session.pending().is_none()
            && (snapshot.is_none() || self.session.unavailable())
            && !ended
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref().or(self.input_warning.as_deref())
    }

    /// Applies the reply to the request this terminal sent. The engine checks that it answers that
    /// request. The screen is shown only by a view whose source is current.
    pub fn finish(&mut self, reply: TerminalReply) {
        if !self.session.accepts(&reply.request) {
            return;
        }
        self.in_flight = false;
        let reading = matches!(&reply.request.call, Call::Read(_));
        let input = sends_input(&reply.request.call);
        let uncertain_input =
            self.session.uncertain() && self.session.pending().is_some_and(sends_input);
        let outcome = self.session.apply(reply);
        if self.session.unavailable() {
            // A remount probe or queued stop must not run after NotFound.
            // Only the owner's explicit Retry or Start should make another call.
            self.outgoing = None;
            self.reread = false;
            self.stop_requested = false;
        }
        let accepted = matches!(
            &outcome,
            Some(Outcome::Snapshot { .. } | Outcome::Superseded)
        );
        if accepted && uncertain_input {
            if reading && self.session.pending().is_none() {
                self.input_warning = Some("Couldn't confirm that the keys were sent.".into());
            } else if input {
                self.input_warning = None;
            }
        }
        match outcome {
            Some(Outcome::Snapshot {
                cleanup_confirmed,
                unsent_input,
            }) => {
                if cleanup_confirmed {
                    self.stop_requested = false;
                }
                self.error = unsent_input.then(|| {
                    if reading && uncertain_input {
                        "Couldn't confirm the last keys. Queued input wasn't run.".into()
                    } else {
                        "Terminal closed. Queued input wasn't run.".into()
                    }
                });
            }
            Some(Outcome::Superseded) => self.error = None,
            Some(Outcome::Failed { message, kept }) if input && (kept || uncertain_input) => {
                self.input_warning = Some(message);
                self.error = None;
            }
            Some(Outcome::Failed { message, .. }) if !reading || self.input_warning.is_none() => {
                self.error = Some(message);
            }
            _ => {}
        }
    }
    fn poll(&mut self, retired: bool) -> Option<TerminalRequest> {
        if self.reread && self.session.pending().is_none() {
            self.reread = false;
            if let Some(request) = self.session.retry() {
                return Some(request);
            }
        }
        if self.stop_requested && self.session.pending().is_none() {
            self.stop_requested = false;
            if self.stoppable() {
                return self.close();
            }
        }
        let size = self.grid.unwrap_or_else(|| self.session.size());
        self.session.poll(size, retired)
    }
    fn request_stop(&mut self) {
        if !self.stoppable() {
            return;
        }
        match self.close_request() {
            Ok(request) => self.outgoing = Some(request),
            // The call in flight settles first; the stop follows it.
            Err(NotSent::Busy) => self.stop_requested = true,
            Err(refused) => self.error = Some(refusal_text(refused).into()),
        }
    }
    fn close(&mut self) -> Option<TerminalRequest> {
        match self.close_request() {
            Ok(request) => Some(request),
            Err(refused) => {
                self.error = Some(refusal_text(refused).into());
                None
            }
        }
    }
    fn close_request(&mut self) -> Result<TerminalRequest, NotSent> {
        let queued = self.session.queued_items();
        let result = self.session.close();
        if queued > self.session.queued_items() {
            self.input_warning = Some("Queued input wasn't run.".into());
        }
        result
    }

    /// A stop applies while the shell is starting or running.
    pub fn stoppable(&self) -> bool {
        self.session.snapshot().is_some_and(|s| {
            matches!(
                s.status.phase,
                TerminalPhase::Starting | TerminalPhase::Running
            )
        })
    }
}

fn sends_input(call: &Call) -> bool {
    matches!(
        call,
        Call::Command(TerminalCommand {
            action: TerminalAction::Input { .. },
            ..
        })
    )
}

/// What a retired root may still send: a read, or a stop.
fn reads_or_stops(request: &TerminalRequest) -> bool {
    matches!(
        request.call,
        Call::Read(_)
            | Call::Command(TerminalCommand {
                action: TerminalAction::Close,
                ..
            })
    )
}

fn refusal_text(refused: NotSent) -> &'static str {
    match refused {
        NotSent::Busy => "The terminal is busy. Try again in a moment.",
        NotSent::NotStarted => "The terminal has not started.",
        NotSent::Stopping => "The terminal is stopping.",
        NotSent::NotReady => "The terminal isn't ready; input wasn't sent.",
        NotSent::TooMuchInput => "Too much input at once. This wasn't sent.",
        NotSent::InvalidOwner => "Couldn't start the terminal.",
        NotSent::Unavailable => "The terminal is gone. Start a new one.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_frontend_shared::terminal::TerminalFailure;

    fn scope(epoch: u64) -> TerminalScope {
        TerminalScope {
            target: wire::TerminalScope {
                runtime_id: "a".repeat(32),
                project_directory_id: "p".into(),
                chat_id: 1,
            },
            principal_id: "owner".into(),
            binding: kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            }
            .into(),
            retained_owner: Some(1),
            tab: 0,
            epoch,
        }
    }

    /// A snapshot of `scope`'s terminal in session `session-<chat>`.
    fn snapshot(
        scope: &TerminalScope,
        phase: TerminalPhase,
        confirmed: bool,
        revision: u64,
        sequence: u64,
    ) -> TerminalSnapshot {
        TerminalSnapshot {
            scope: scope.target.clone(),
            session_id: format!("session-{}", scope.target.chat_id),
            revision,
            next_sequence: sequence,
            status: TerminalStatus {
                phase,
                exit_code: None,
                signal: None,
                cleanup_confirmed: confirmed,
                output_bytes: 0,
                detail: None,
            },
            screen: None,
        }
    }

    /// Answers the start the session just made, as the driver would.
    fn answer_start(store: &mut TerminalStore, scope: &TerminalScope, reply: TerminalSnapshot) {
        let request = store
            .model_mut(scope)
            .session
            .start("test", TerminalSize::default())
            .unwrap();
        store.model_mut(scope).finish(TerminalReply {
            request,
            result: Ok(reply),
        });
    }

    #[test]
    fn missing_read_drops_an_unsent_stop_and_allows_restart() {
        let mut store = TerminalStore::default();
        let scope = scope(1);
        store.activate(&scope, Rc::new(()));
        answer_start(
            &mut store,
            &scope,
            snapshot(&scope, TerminalPhase::Running, false, 1, 1),
        );
        let model = store.model_mut(&scope);
        let read = model.next_request(false, &Rc::new(())).unwrap();
        assert!(matches!(read.call, Call::Read(_)));
        model.request_stop();
        assert!(model.outgoing.is_some());
        model.finish(TerminalReply {
            request: read,
            result: Err(TerminalFailure {
                message: "Not found".into(),
                definite: true,
                missing: true,
                not_running: false,
            }),
        });
        assert!(model.next_request(false, &Rc::new(())).is_none());
        assert!(!model.in_flight);
        store.start(&scope);
        let start = store
            .model_mut(&scope)
            .next_request(false, &Rc::new(()))
            .unwrap();
        assert!(matches!(start.call, Call::Start(_)));
    }

    #[test]
    fn a_b_a_rejects_stale_owner_and_epoch_but_retains_one_model() {
        let mut store = TerminalStore::default();
        let one = Rc::new(());
        let other = Rc::new(());
        let a = scope(1);
        store.activate(&a, one.clone());
        let model = store.model_mut(&a);
        model.capture_text = "draft".into();
        model.capture_base = "draft".into();
        model.composing = true;
        model.paste_next = true;
        let mut b = scope(2);
        b.target.runtime_id = "b".into();
        store.activate(&b, other.clone());
        let again = scope(3);
        store.activate(&again, other.clone());
        assert!(!store.current(&a, &one));
        assert!(!store.current(&again, &one));
        assert!(store.current(&again, &other));
        let model = store.model(&again).unwrap();
        assert!(model.capture_text.is_empty());
        assert!(model.capture_base.is_empty());
        assert!(!model.composing);
        assert!(!model.paste_next);
        assert_eq!(store.models.len(), 2);
    }

    #[test]
    fn each_tab_has_its_own_terminal_and_only_a_stopped_one_is_forgotten() {
        let mut store = TerminalStore::default();
        let owner = Rc::new(());
        let one = scope(1);
        let two = TerminalScope { tab: 1, ..scope(1) };
        store.activate(&one, owner.clone());
        answer_start(
            &mut store,
            &one,
            snapshot(&one, TerminalPhase::Running, false, 1, 1),
        );
        store.activate(&two, owner.clone());
        assert!(store.model(&two).unwrap().session.snapshot().is_none());
        assert!(store.busy(&one) && !store.busy(&two));
        store.forget(&one);
        store.forget(&two);
        assert!(
            store.model(&one).is_some(),
            "a running shell is never dropped"
        );
        assert!(store.model(&two).is_none());
    }

    #[test]
    fn returning_to_a_mounted_pane_keeps_its_start_refusal() {
        let mut store = TerminalStore::default();
        let a = scope(1);
        let mut b = scope(2);
        b.tab += 1;
        let owner = Rc::new(());
        store.activate(&a, owner.clone());
        store.start(&a);
        let request = store.model_mut(&a).next_request(false, &owner).unwrap();

        store.deactivate(&a, &owner);
        store.activate(&b, Rc::new(()));
        store.activate(&a, owner.clone());
        assert!(store.model(&a).unwrap().in_flight);
        store.model_mut(&a).finish(TerminalReply {
            request,
            result: Err(TerminalFailure {
                message: "Busy".into(),
                definite: true,
                missing: false,
                not_running: false,
            }),
        });
        let model = store.model(&a).unwrap();
        assert_eq!(model.error(), Some("Busy"));
        assert!(model.session.pending().is_none());
        assert!(!store.blocks_retirement());
    }

    #[test]
    fn activating_asks_for_nothing_and_a_second_start_sends_one_request() {
        let mut store = TerminalStore::default();
        let scope = scope(1);
        store.activate(&scope, Rc::new(()));
        assert!(store.model(&scope).unwrap().outgoing.is_none());
        assert!(store.model(&scope).unwrap().fresh());
        store.start(&scope);
        assert!(!store.model(&scope).unwrap().fresh());
        let request = store.model(&scope).unwrap().outgoing.clone();
        assert!(request.is_some());
        store.start(&scope);
        assert!(store
            .model(&scope)
            .unwrap()
            .outgoing
            .as_ref()
            .is_some_and(|sent| request
                .as_ref()
                .is_some_and(|first| sent.call == first.call)));
    }

    #[test]
    fn remounting_after_a_start_does_not_start_again() {
        // A start the pane sent: remounting keeps waiting for its reply, and
        // neither the new pane nor a second Start asks for another shell.
        let mut store = TerminalStore::default();
        let scope = scope(1);
        let pane = Rc::new(());
        store.activate(&scope, pane.clone());
        store.start(&scope);
        let sent = store.model_mut(&scope).next_request(false, &pane);
        assert!(sent.is_some());
        store.activate(&scope, Rc::new(()));
        assert!(!store.model(&scope).unwrap().fresh());
        store.start(&scope);
        assert!(store.model(&scope).unwrap().outgoing.is_none());

        // A start that never left the old pane is dropped with it: no shell
        // was asked for, so nothing is pending and the new pane may start one.
        let mut store = TerminalStore::default();
        store.activate(&scope, Rc::new(()));
        store.start(&scope);
        assert!(store.model(&scope).unwrap().outgoing.is_some());
        store.activate(&scope, Rc::new(()));
        assert!(store.model(&scope).unwrap().outgoing.is_none());
        assert!(store.model(&scope).unwrap().session.pending().is_none());
    }

    #[test]
    fn closed_inactive_terminal_blocks_until_exact_confirmed_cleanup_and_only_one_owner_is_released(
    ) {
        let mut store = TerminalStore::default();
        let a = scope(1);
        let owner = Rc::new(());
        store.activate(&a, owner.clone());
        answer_start(
            &mut store,
            &a,
            snapshot(&a, TerminalPhase::Running, false, 1, 1),
        );
        let mut b = scope(2);
        b.target.chat_id = 2;
        store.activate(&b, owner.clone());
        answer_start(
            &mut store,
            &b,
            snapshot(&b, TerminalPhase::Running, false, 1, 1),
        );
        store.input(&b, "pwd\r".into(), false);
        let closed_owner = Rc::new(());
        store.activate(&b, closed_owner.clone());
        let input = store
            .model_mut(&b)
            .next_request(false, &closed_owner)
            .unwrap();
        store.deactivate(&b, &closed_owner);
        drop(closed_owner);
        assert!(
            store.blocks_retirement(),
            "closing the view never stops its retained sessions"
        );
        store.activate(&a, owner.clone());
        store.stop(&a);
        let close = store.model_mut(&a).outgoing.take().unwrap();
        // A reply that does not consume the stop's sequence confirms nothing.
        store.model_mut(&a).finish(TerminalReply {
            request: close.clone(),
            result: Ok(snapshot(&a, TerminalPhase::Closing, false, 1, 1)),
        });
        assert!(
            store.blocks_retirement(),
            "unconsumed sequence is no confirmed stop"
        );
        store.retry(&a);
        let retried = store.model_mut(&a).outgoing.take().unwrap();
        store.model_mut(&a).finish(TerminalReply {
            request: retried,
            result: Ok(snapshot(&a, TerminalPhase::Closing, false, 2, 2)),
        });
        assert!(
            store.blocks_retirement(),
            "stop receipt alone cannot release the root"
        );
        store.model_mut(&a).session.queue_text("unsent");
        let read = store.model_mut(&a).session.read().unwrap();
        store.model_mut(&a).finish(TerminalReply {
            request: read,
            result: Ok(snapshot(&a, TerminalPhase::Closed, true, 3, 2)),
        });
        assert_eq!(
            store.model(&a).unwrap().session.queued_items(),
            0,
            "confirmed cleanup retires only unsent actions for this terminal"
        );
        assert!(
            store.blocks_retirement(),
            "the other terminal is still running"
        );
        store.activate(&b, owner.clone());
        store.retry(&b);
        let retried = store.model_mut(&b).next_request(false, &owner).unwrap();
        assert!(retried.call == input.call);
        store.model_mut(&b).finish(TerminalReply {
            request: retried,
            result: Err(TerminalFailure {
                message: "The terminal is not running.".into(),
                definite: true,
                missing: false,
                not_running: true,
            }),
        });
        let closing_owner = Rc::new(());
        store.activate(&b, closing_owner.clone());
        let abandoned = store
            .model_mut(&b)
            .next_request(false, &closing_owner)
            .unwrap();

        // Closing and reopening the panel drops the old driver but keeps the session.
        store.deactivate(&b, &closing_owner);
        drop(closing_owner);
        let reopened_owner = Rc::new(());
        store.activate(&b, reopened_owner.clone());
        let read = store
            .model_mut(&b)
            .next_request(false, &reopened_owner)
            .unwrap();
        assert!(matches!(&read.call, Call::Read(_)));
        assert!(read.call == abandoned.call);
        store.model_mut(&b).finish(TerminalReply {
            request: abandoned,
            result: Ok(snapshot(&b, TerminalPhase::Closed, true, 2, 2)),
        });
        assert!(store.model(&b).unwrap().in_flight);
        assert!(store.blocks_retirement());

        let wrong = {
            let mut wrong = snapshot(&b, TerminalPhase::Closed, true, 2, 2);
            wrong.session_id = "unrelated".into();
            wrong
        };
        store.model_mut(&b).finish(TerminalReply {
            request: read,
            result: Ok(wrong),
        });
        assert!(store.blocks_retirement());
        let read = store
            .model_mut(&b)
            .next_request(false, &reopened_owner)
            .unwrap();
        store.model_mut(&b).finish(TerminalReply {
            request: read,
            result: Ok(snapshot(&b, TerminalPhase::Closed, true, 2, 2)),
        });
        assert!(!store.blocks_retirement());
    }
}

#[cfg(test)]
mod deletion_tests {
    use super::*;
    #[test]
    fn hidden_terminal_models_are_checked_by_chat_and_machine() {
        let mut store = TerminalStore::default();
        let target = wire::TerminalScope {
            runtime_id: "runtime".into(),
            project_directory_id: "project".into(),
            chat_id: 7,
        };
        let mut model = TerminalModel::new(target.clone());
        model.in_flight = true;
        store.models.insert(
            Identity {
                target,
                principal: "owner".into(),
                owner: Some(1),
                tab: 1,
            },
            model,
        );
        assert!(store.blocks_chat_deletion("runtime", "owner", 7));
        assert!(!store.blocks_chat_deletion("runtime", "owner", 8));
        assert!(!store.blocks_chat_deletion("other", "owner", 7));
        store.models.values_mut().next().unwrap().in_flight = false;
        assert!(!store.blocks_chat_deletion("runtime", "owner", 7));
    }
}
