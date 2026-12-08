//! Safe Settings update lifecycle; installation owner owns actual install/restart.
use crate::{
    features::{
        draft::Edit,
        run_view::{capture, Source},
    },
    models::AppState,
    platform::device_preferences::{self as store, Record},
};
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};
use kanto_client::{connection::ClientError, update_metadata::UpdateMetadataConnection};
use kanto_contracts::update_metadata::*;
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RetainedIntent {
    runtime: String,
    principal: String,
    request: ApplyUpdate,
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Updates {
    pub frontend: Signal<Option<InstalledBuild>>,
    pub frontend_error: Signal<Option<String>>,
    pub metadata: Signal<Option<InstallationMetadata>>,
    pub check: Signal<Option<UpdateCheck>>,
    pub preview: Signal<Option<UpdatePreview>>,
    pub outcome: Signal<Option<UpdateOutcome>>,
    pub pending: Signal<bool>,
    pub error: Signal<Option<String>>,
    pub intent_error: Signal<Option<String>>,
    pub ready: Signal<bool>,
    intent_pending: Signal<bool>,
    pub licences: Signal<Option<InstalledLicences>>,
    pub licence_error: Signal<Option<String>>,
    retained: Signal<Option<RetainedIntent>>,
    raw: Signal<Option<String>>,
    epoch: Signal<Edit>,
    source: Signal<Option<Source>>,
    owner: ScopeId,
}
fn use_update_state(frontend: Option<InstalledBuild>) -> Updates {
    let valid = frontend.filter(InstalledBuild::valid);
    use_context_provider(|| Updates {
        frontend: Signal::new(valid),
        frontend_error: Signal::new(None),
        metadata: Signal::new(None),
        check: Signal::new(None),
        preview: Signal::new(None),
        outcome: Signal::new(None),
        pending: Signal::new(false),
        error: Signal::new(None),
        intent_error: Signal::new(None),
        ready: Signal::new(false),
        intent_pending: Signal::new(false),
        licences: Signal::new(None),
        licence_error: Signal::new(None),
        retained: Signal::new(None),
        raw: Signal::new(None),
        epoch: Signal::new(Edit::default()),
        source: Signal::new(None),
        owner: current_scope_id(),
    })
}
pub(crate) fn provide_packaged(app: Signal<AppState>) -> Updates {
    let frontend = use_hook(crate::platform::update_metadata::packaged_frontend);
    let mut updates = provide(app, frontend.clone().ok().flatten());
    use_effect(move || {
        if let Err(e) = &frontend {
            updates.frontend_error.set(Some(e.clone()));
        }
    });
    updates
}
pub(crate) fn provide(app: Signal<AppState>, frontend: Option<InstalledBuild>) -> Updates {
    let mut updates = use_update_state(frontend);
    use_future(move || async move {
        let result = super::appearance::retry_device_read(load_intent).await;
        updates.finish_intent_read(result);
    });
    // Machine/user/session epochs are observed, not display labels. Retained
    // unknown intent stays bound to its original owner; no automatic apply.
    let scope = use_memo(move || {
        let s = app.read();
        (
            s.auth.selection_epoch.clone(),
            s.runtime.selection_epoch.clone(),
            s.auth.owner_identity(),
            s.chat_sessions.authority.clone(),
        )
    });
    use_effect(move || {
        let _ = scope();
        updates.invalidate();
    });
    updates
}
impl Updates {
    pub(crate) fn invalidate(mut self) {
        self.epoch.set(Edit::default());
        self.source.set(None);
        self.metadata.set(None);
        self.licences.set(None);
        self.licence_error.set(None);
        self.check.set(None);
        self.preview.set(None);
        self.outcome.set(None);
        self.error.set(None);
        self.pending.set(false);
    }
    pub(crate) fn current(self) -> bool {
        (self.source)().as_ref().is_some_and(|s| {
            s.runtime_current()
                && s.identity()
                    .is_some_and(crate::features::session::OwnerIdentity::is_valid)
        })
    }
    fn start(mut self, source: Source) -> Option<Edit> {
        if *self.pending.peek()
            && !self
                .source
                .peek()
                .as_ref()
                .is_some_and(Source::runtime_current)
        {
            // Retire only the original READ/UI flight, never a retained apply
            // intent. A stale reply cannot release a newer epoch below.
            self.pending.set(false);
        }
        if *self.pending.peek()
            || *self.intent_pending.peek()
            || !source.runtime_current()
            || !source
                .identity()
                .is_some_and(crate::features::session::OwnerIdentity::is_valid)
        {
            return None;
        }
        let epoch = Edit::default();
        self.epoch.set(epoch.clone());
        self.source.set(Some(source));
        self.pending.set(true);
        self.error.set(None);
        Some(epoch)
    }
    fn accepts(self, source: &Source, epoch: &Edit) -> bool {
        source.runtime_current()
            && source
                .identity()
                .is_some_and(crate::features::session::OwnerIdentity::is_valid)
            && self.epoch.try_peek().is_ok_and(|e| *e == *epoch)
    }
    pub(crate) fn load(self, app: Signal<AppState>) {
        self.load_while(app, || true);
    }
    pub(crate) fn load_while(mut self, app: Signal<AppState>, active: impl Fn() -> bool + 'static) {
        let source = capture(app);
        let Some(epoch) = self.start(source.clone()) else {
            return;
        };
        Runtime::current().spawn(self.owner, async move {
            let result = super::settings_services::retry_read(
                || active() && self.accepts(&source, &epoch),
                || async { endpoint(&source)?.installation_metadata().await },
            )
            .await;
            if self.accepts(&source, &epoch) {
                if !active() {
                    self.pending.set(false);
                    return;
                }
                match result {
                    Ok(view)
                        if source
                            .identity()
                            .is_some_and(|owner| owner.runtime_id == view.runtime_id) =>
                    {
                        let build_id = view.daemon.build_id.clone();
                        self.licences.set(None);
                        self.licence_error.set(None);
                        self.metadata.set(Some(view));
                        let notices = match endpoint(&source) {
                            Ok(e) => e.installation_licences().await,
                            Err(e) => Err(e),
                        };
                        if !self.accepts(&source, &epoch) {
                            return;
                        }
                        self.pending.set(false);
                        match notices {
                            Ok(v) if v.build_id == build_id => self.licences.set(Some(v)),
                            Ok(_) => self
                                .licence_error
                                .set(Some("The licence list doesn't match this version.".into())),
                            Err(_) => self
                                .licence_error
                                .set(Some("Couldn't load the licence list.".into())),
                        }
                    }
                    Ok(_) => {
                        self.pending.set(false);
                        self.error
                            .set(Some(ClientError::InvalidResponse.to_string()));
                    }
                    Err(e) => {
                        self.pending.set(false);
                        self.error.set(Some(e.to_string()));
                    }
                }
            }
        });
    }
    pub(crate) fn check_now(mut self, app: Signal<AppState>) {
        if !self.current() {
            return;
        }
        let Some(view) = self.metadata.peek().clone() else {
            return;
        };
        if !matches!(view.update_support, UpdateSupport::InstallationOwner { .. }) {
            return;
        }
        let source = capture(app);
        let Some(epoch) = self.start(source.clone()) else {
            return;
        };
        Runtime::current().spawn(self.owner, async move {
            let result = match endpoint(&source) {
                Ok(e) => e.check_update(view.revision).await,
                Err(e) => Err(e),
            };
            if !self.accepts(&source, &epoch) {
                return;
            }
            self.pending.set(false);
            self.preview.set(None);
            match result {
                Ok(v) => self.check.set(Some(v)),
                Err(e) => self.error.set(Some(e.to_string())),
            }
        });
    }
    pub(crate) fn preview_now(mut self, app: Signal<AppState>) {
        if !self.current() {
            return;
        }
        let Some(view) = self.metadata.peek().clone() else {
            return;
        };
        let Some(UpdateCheck::Available { candidate_id, .. }) = self.check.peek().clone() else {
            return;
        };
        let source = capture(app);
        let Some(epoch) = self.start(source.clone()) else {
            return;
        };
        self.preview.set(None);
        if self.retained.peek().is_none()
            && self.outcome.peek().as_ref().is_some_and(|outcome| {
                matches!(
                    outcome,
                    UpdateOutcome::Applied { .. } | UpdateOutcome::Blocked { .. }
                )
            })
        {
            self.outcome.set(None);
        }
        Runtime::current().spawn(self.owner, async move {
            let result = match endpoint(&source) {
                Ok(e) => e.preview_update(view.revision, candidate_id).await,
                Err(e) => Err(e),
            };
            if !self.accepts(&source, &epoch) {
                return;
            }
            self.pending.set(false);
            match result {
                Ok(v) => self.preview.set(Some(v)),
                Err(e) => self.error.set(Some(e.to_string())),
            }
        });
    }
    pub(crate) fn apply(mut self, app: Signal<AppState>) {
        if !self.current()
            || !*self.ready.peek()
            || *self.intent_pending.peek()
            || self.retained.peek().is_some()
        {
            return;
        }
        let Some(preview) = self.preview.peek().clone().filter(|p| p.can_apply) else {
            return;
        };
        // Full existing custody guard includes drafts, IME, uploads, buffers,
        // terminals and pending work. Never clear them to permit an update.
        if crate::features::workspace::retirement_blocked(
            crate::features::workspace::capture_retirement(Some(app)),
        ) || crate::features::machines::switch_blocked(&app.peek())
        {
            self.error
                .set(Some("Finish or save your work before updating.".into()));
            return;
        }
        let source = capture(app);
        let Some(binding) = source.identity().cloned().filter(|b| b.is_valid()) else {
            return;
        };
        let Some(epoch) = self.start(source.clone()) else {
            return;
        };
        let request = ApplyUpdate {
            operation_id: format!(
                "settings-update-{}-{}",
                preview.expected_revision, preview.preview_id
            ),
            expected_revision: preview.expected_revision,
            preview_id: preview.preview_id,
            candidate_id: preview.candidate_id,
        };
        let intent = RetainedIntent {
            runtime: binding.runtime_id,
            principal: binding.principal_id,
            request: request.clone(),
        };
        let previous = self.raw.peek().clone();
        self.intent_pending.set(true);
        Runtime::current().spawn(self.owner, async move {
            let raw = serde_json::to_string(&Some(&intent))
                .map_err(|_| "Update intent could not be encoded.".to_owned());
            let result = match raw {
                Ok(raw) => store::save(Record::UpdateIntent, previous, raw.clone())
                    .await
                    .map(|_| raw),
                Err(e) => Err(e),
            };
            self.intent_pending.set(false);
            let raw = match result {
                Ok(raw) => raw,
                Err(_) => {
                    self.ready.set(false);
                    self.intent_error.set(Some(
                        "Couldn't save the update choice. Check for a pending update before trying again.".into(),
                    ));
                    if self.accepts(&source, &epoch) {
                        self.pending.set(false);
                    }
                    return;
                }
            };
            self.raw.set(Some(raw));
            self.retained.set(Some(intent));
            if !self.accepts(&source, &epoch) {
                return;
            }
            // Server must durably accept this id, bind preview/revision and
            // recheck current installation/grants/work before its actual effect.
            let result = match endpoint(&source) {
                Ok(e) => e.apply_update(request.clone()).await,
                Err(e) => Err(e),
            };
            if !self.accepts(&source, &epoch) {
                return;
            }
            self.pending.set(false);
            match result {
                Ok(v) if matches_outcome(&v, &request.operation_id) => self.outcome.set(Some(v)),
                Ok(_) => {
                    self.outcome.set(Some(UpdateOutcome::Unknown {
                        operation_id: request.operation_id,
                    }));
                    self.error.set(Some(
                        "The update reply didn't match. Check the update status.".into(),
                    ));
                }
                Err(e) => {
                    self.outcome.set(Some(UpdateOutcome::Unknown {
                        operation_id: request.operation_id,
                    }));
                    self.error.set(Some(format!(
                        "{e} Check this operation's status; do not apply again."
                    )));
                }
            }
        });
    }
    pub(crate) fn reconcile(mut self, app: Signal<AppState>) {
        let Some(intent) = self.retained.peek().clone() else {
            return;
        };
        if !app.peek().auth.owner_identity().as_ref().is_some_and(|b| {
            b.is_valid() && b.runtime_id == intent.runtime && b.principal_id == intent.principal
        }) {
            return;
        }
        let source = capture(app);
        let Some(epoch) = self.start(source.clone()) else {
            return;
        };
        Runtime::current().spawn(self.owner, async move {
            let result = match endpoint(&source) {
                Ok(e) => e.update_status(intent.request.operation_id.clone()).await,
                Err(e) => Err(e),
            };
            if !self.accepts(&source, &epoch) {
                return;
            }
            self.pending.set(false);
            match result {
                Ok(v) if matches_outcome(&v, &intent.request.operation_id) => {
                    let terminal = matches!(
                        v,
                        UpdateOutcome::Applied { .. } | UpdateOutcome::Blocked { .. }
                    );
                    self.outcome.set(Some(v));
                    if terminal {
                        // Retire only the captured journal entry. A later session
                        // may not clear a newer operation or publish stale feedback.
                        let previous = self.raw.peek().clone();
                        self.intent_pending.set(true);
                        let saved =
                            store::save(Record::UpdateIntent, previous, "null".into()).await;
                        self.intent_pending.set(false);
                        match saved {
                            Ok(()) => {
                                if self
                                    .retained
                                    .peek()
                                    .as_ref()
                                    .is_some_and(|r| r.request == intent.request)
                                {
                                    self.raw.set(Some("null".into()));
                                    self.retained.set(None);
                                }
                            }
                            Err(e) if self.accepts(&source, &epoch) => self.error.set(Some(e)),
                            Err(_) => (),
                        }
                    }
                }
                Ok(_) => self
                    .error
                    .set(Some("The update status didn't match. Check again.".into())),
                Err(e) => self.error.set(Some(e.to_string())),
            }
        });
    }
    pub(crate) fn has_current_intent(self, app: Signal<AppState>) -> bool {
        (self.retained)().as_ref().is_some_and(|i| {
            app.read().auth.owner_identity().as_ref().is_some_and(|b| {
                b.is_valid() && i.runtime == b.runtime_id && i.principal == b.principal_id
            })
        })
    }
    pub(crate) fn intent_in_flight(self) -> bool {
        (self.intent_pending)()
    }
    pub(crate) fn read_retained_intent(mut self) {
        if *self.pending.peek() || *self.intent_pending.peek() || *self.ready.peek() {
            return;
        }
        self.intent_pending.set(true);
        Runtime::current().spawn(self.owner, async move {
            let result = load_intent().await;
            self.finish_intent_read(result);
            self.intent_pending.set(false);
        });
    }

    fn finish_intent_read(
        &mut self,
        result: Result<(Option<RetainedIntent>, Option<String>), String>,
    ) {
        match result {
            Ok((intent, raw)) => {
                self.retained.set(intent);
                self.raw.set(raw);
                self.intent_error.set(None);
                self.ready.set(true);
            }
            Err(error) => {
                self.ready.set(false);
                self.intent_error.set(Some(error));
            }
        }
    }
}

async fn load_intent() -> Result<(Option<RetainedIntent>, Option<String>), String> {
    let raw = store::load(Record::UpdateIntent)
        .await
        .map_err(|_| "Couldn't read the saved update choice.".to_owned())?;
    let intent = raw
        .as_deref()
        .map(serde_json::from_str::<Option<RetainedIntent>>)
        .transpose()
        .map_err(|_| "Saved update choice damaged. Ask the installer to repair it.".to_owned())?
        .flatten();
    Ok((intent, raw))
}
#[cfg(test)]
mod tests;
fn matches_outcome(outcome: &UpdateOutcome, expected: &str) -> bool {
    let id = match outcome {
        UpdateOutcome::Accepted { operation_id }
        | UpdateOutcome::Blocked { operation_id, .. }
        | UpdateOutcome::Unknown { operation_id } => operation_id,
        UpdateOutcome::Applied {
            operation_id,
            installed,
        } => {
            if !installed.valid() {
                return false;
            }
            operation_id
        }
    };
    !expected.is_empty() && id == expected
}
fn endpoint(source: &Source) -> Result<&crate::features::session::Endpoint, ClientError> {
    if !source.runtime_current()
        || !source
            .identity()
            .is_some_and(crate::features::session::OwnerIdentity::is_valid)
    {
        return Err(ClientError::StaleContext);
    }
    source.connection.endpoint.as_ref().map_err(Clone::clone)
}
