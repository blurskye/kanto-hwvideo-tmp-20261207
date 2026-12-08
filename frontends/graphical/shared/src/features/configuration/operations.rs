//! Root-retained original intent. Closing Settings is not disposal or replay.
use super::{instructions, AppState};
use crate::features::{
    draft::Edit,
    run_view::Source,
    session::operations::{Invocation, Owner},
};
use dioxus::prelude::*;
use kanto_client::{
    configuration::operations::{reference, ConfigurationOperationsConnection},
    connection::ClientError,
};
use kanto_contracts::configuration::{operations::*, Configuration, StoredAgent};
use std::rc::Rc;

#[derive(Clone)]
pub(super) struct Flight(Rc<Original>);
struct Original {
    submitted: SubmitConfigurationOperation,
    source: Source,
    lifetime: Owner,
    invocation: Invocation,
    edit: Edit,
    default_edit: Edit,
    default_change: bool,
    name_change: Option<NameChange>,
    agent_base: Option<Vec<StoredAgent>>,
    /// Exact original native draft is retained even where the established
    /// machine-name writer deliberately canonicalizes surrounding whitespace.
    machine_draft: String,
    instruction_move: Option<instructions::InstructionMove>,
}
impl Original {
    fn scope_current(&self) -> bool {
        self.invocation.current() && machine_current(&self.source)
    }
}
impl PartialEq for Flight {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
#[derive(Clone, PartialEq, Default)]
enum Outcome {
    #[default]
    Preparing,
    Dispatched,
    Unknown,
    Refused,
    Settled(ConfigurationOperationStatus),
}
#[derive(Clone, PartialEq, Default)]
pub(crate) struct State {
    flight: Option<Flight>,
    outcome: Outcome,
    checking: bool,
    original_review: bool,
    /// Read loading is separate from a write identity, and can settle exactly.
    pub(super) loading: Option<Edit>,
    review: Option<Review>,
}
#[derive(Clone)]
struct Review(Rc<ReviewCapture>);
struct ReviewCapture {
    saved: Configuration,
    source: Source,
    edit: Edit,
    known_revision: i64,
}
impl PartialEq for Review {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NameChange {
    Machine,
    Display,
}

fn machine_current(source: &Source) -> bool {
    source.root_current() && source.authority_current()
}

impl State {
    pub(crate) fn blocked(&self) -> bool {
        self.flight.is_some()
            && matches!(
                self.outcome,
                Outcome::Preparing | Outcome::Dispatched | Outcome::Unknown
            )
    }
    pub(crate) fn needs_check(&self) -> bool {
        self.blocked() && self.outcome == Outcome::Unknown
    }
    pub(super) fn read_current(&self) -> bool {
        self.flight
            .as_ref()
            .is_some_and(|flight| flight.0.lifetime.alive() && machine_current(&flight.0.source))
    }
    pub(super) fn name_conflict(&self) -> Option<NameChange> {
        if matches!(
            self.outcome,
            Outcome::Settled(ConfigurationOperationStatus::Rejected {
                reason: ConfigurationOperationRejection::Conflict,
                ..
            })
        ) {
            self.flight.as_ref().and_then(|flight| flight.0.name_change)
        } else {
            None
        }
    }
    fn owns(&self, flight: &Flight) -> bool {
        self.flight.as_ref() == Some(flight)
    }
    fn unresolved(&self) -> Option<Flight> {
        self.blocked().then(|| self.flight.clone()).flatten()
    }
}

pub(super) fn retain(
    mut app: Signal<AppState>,
    source: Source,
    configuration: Configuration,
    edit: Edit,
    default_edit: Edit,
    default_change: bool,
    name_change: Option<NameChange>,
    agent_base: Option<Vec<StoredAgent>>,
    instruction_move: Option<instructions::InstructionMove>,
) -> Result<Flight, ClientError> {
    if app.peek().settings.original.blocked() || app.peek().configuration_pending {
        return Err(ClientError::Conflict);
    }
    let lifetime = try_consume_context::<Owner>().ok_or(ClientError::StaleContext)?;
    let epoch = try_consume_context::<crate::features::authority_retirement::RootAuthority>()
        .ok_or(ClientError::StaleContext)?
        .capture()
        .map_err(|_| ClientError::StaleContext)?;
    if !machine_current(&source) || !lifetime.alive() {
        return Err(ClientError::StaleContext);
    }
    let runtime = source
        .identity()
        .filter(|identity| identity.is_valid())
        .ok_or(ClientError::Unauthorized)?
        .runtime_id
        .clone();
    // Only the EXISTING native/browser secure identity owner generates a nonce.
    let identity = crate::platform::submission_identity::new_reference(&runtime)
        .map_err(|_| ClientError::InvalidRequest)?;
    let reference = reference(identity.runtime_id, identity.nonce, &configuration)?;
    let invocation = lifetime
        .begin(epoch)
        .map_err(|_| ClientError::StaleContext)?;
    let flight = Flight(Rc::new(Original {
        submitted: SubmitConfigurationOperation {
            reference,
            configuration,
        },
        source,
        lifetime,
        invocation,
        edit,
        default_edit,
        default_change,
        name_change,
        agent_base,
        machine_draft: app.peek().machine_name.clone(),
        instruction_move,
    }));
    app.with_mut(|state| {
        state.settings.original.flight = Some(flight.clone());
        state.settings.original.outcome = Outcome::Preparing;
        state.settings.original.checking = false;
        state.settings.original.review = None;
        state.settings.original.original_review = false;
        state.configuration_pending = true;
        state.configuration_status = "Saving machine configuration…".into();
    });
    Ok(flight)
}
/// Parent's existing physical retirement guard must consume this exact gate.
pub(crate) fn blocks_retirement(state: &AppState) -> bool {
    state.settings.original.blocked()
}

fn owns(app: Signal<AppState>, flight: &Flight) -> bool {
    flight.0.lifetime.alive()
        && app
            .try_peek()
            .is_ok_and(|state| state.settings.original.owns(flight))
}
fn effect_current(app: Signal<AppState>, flight: &Flight) -> bool {
    owns(app, flight)
        && flight.0.invocation.current()
        && machine_current(&flight.0.source)
        && app.try_peek().is_ok_and(|state| {
            state.configuration_pending
                && state.configuration_edit.accepts(&flight.0.edit)
                && state.configuration.as_ref().is_some_and(|known| {
                    known.revision == flight.0.submitted.configuration.revision
                })
                && (!flight.0.default_change || state.default_runtime_edit == flight.0.default_edit)
        })
}
/// A PROVED before-dispatch refusal settles exact identity even after retirement
/// or an IME edit. It does not depend on equal text/current grants/replacement.
fn before_dispatch(mut app: Signal<AppState>, flight: &Flight, error: ClientError) {
    if owns(app, flight) {
        app.with_mut(|state| {
            if state.settings.original.outcome != Outcome::Preparing {
                return;
            }
            state.settings.original.outcome = Outcome::Refused;
            state.configuration_pending = false;
            state.configuration_status = if flight.0.agent_base.is_some() {
                "Couldn't save agent"
            } else {
                "Couldn't save settings"
            }
            .into();
            state.settings.error = Some(state.configuration_status.clone());
        });
        if flight.0.agent_base.is_some() {
            crate::features::notice::show(app, "Couldn't save agent");
        }
    }
    let _ = error;
}
fn unknown(mut app: Signal<AppState>, flight: &Flight) {
    if !owns(app, flight) {
        return;
    }
    app.with_mut(|state| {
        if matches!(
            state.settings.original.outcome,
            Outcome::Settled(_) | Outcome::Refused
        ) {
            return;
        }
        state.settings.original.outcome = Outcome::Unknown;
        state.configuration_pending = true;
        state.configuration_status =
            "Couldn't confirm the save. Check its status before saving again.".into();
        state.settings.error = Some(state.configuration_status.clone());
    });
}

pub(super) fn dispatch(
    app: Signal<AppState>,
    flight: Flight,
    send: futures_channel::oneshot::Sender<Result<(), ClientError>>,
) {
    let source = flight.0.source.clone();
    source.spawn(async move {
        if let Err(error) = flight.0.source.revalidate_retained().await {
            before_dispatch(app, &flight, error.clone());
            let _ = send.send(Err(error));
            return;
        }
        if !effect_current(app, &flight) {
            before_dispatch(app, &flight, ClientError::StaleContext);
            let _ = send.send(Err(ClientError::StaleContext));
            return;
        }
        let endpoint = match flight.0.source.owner_endpoint().cloned() {
            Ok(endpoint) => endpoint,
            Err(error) => {
                before_dispatch(app, &flight, error.clone());
                let _ = send.send(Err(error));
                return;
            }
        };
        // One claim on the exact original state immediately before typed dispatch.
        let mut app = app;
        let claimed = app.with_mut(|state| {
            if !state.settings.original.owns(&flight)
                || state.settings.original.outcome != Outcome::Preparing
            {
                return false;
            }
            state.settings.original.outcome = Outcome::Dispatched;
            true
        });
        if !claimed {
            let _ = send.send(Err(ClientError::StaleContext));
            return;
        }
        let result = endpoint
            .submit_configuration_operation(flight.0.submitted.clone())
            .await;
        // Fresh original proof on ALL outcomes, but not a retired-root effect
        // check: a matching receipt may settle only private flight custody.
        let verified = flight.0.source.revalidate_retained().await;
        if verified.is_err() || !owns(app, &flight) {
            unknown(app, &flight);
            let _ = send.send(Err(ClientError::StaleContext));
            return;
        }
        match result {
            Ok(status) if settle(app, &flight, status.clone()) => {
                let _ = send.send(outcome_result(&status));
            }
            Ok(_) => {
                unknown(app, &flight);
                let _ = send.send(Err(ClientError::InvalidResponse));
            }
            Err(error) => {
                // Even HTTP 4xx after dispatch is not a journal receipt proving
                // this exact original intent's outcome. No fallback or replay.
                unknown(app, &flight);
                let _ = send.send(Err(error));
            }
        }
    });
}
fn outcome_result(status: &ConfigurationOperationStatus) -> Result<(), ClientError> {
    match status {
        ConfigurationOperationStatus::Accepted(_) => Ok(()),
        ConfigurationOperationStatus::Rejected {
            reason: ConfigurationOperationRejection::Conflict,
            ..
        } => Err(ClientError::Conflict),
        ConfigurationOperationStatus::Rejected { .. } => Err(ClientError::InvalidRequest),
        ConfigurationOperationStatus::NotObserved { .. } => Err(ClientError::StaleContext),
    }
}
/// Receipt can release exact original gate despite newer IME text/retirement;
/// projection additionally requires the original root/invocation/revision.
fn settle(
    mut app: Signal<AppState>,
    flight: &Flight,
    status: ConfigurationOperationStatus,
) -> bool {
    if !owns(app, flight) || !status.matches(&flight.0.submitted) {
        return false;
    }
    if matches!(&status, ConfigurationOperationStatus::NotObserved { .. }) {
        unknown(app, flight);
        return false;
    }
    let default_current = flight.0.default_change
        && flight.0.source.authority_current()
        && flight.0.source.root_current();
    let projection = flight.0.scope_current();
    let chat_current = flight.0.source.current();
    let mut toast = false;
    let settled = app.with_mut(|state| {
        if !state.settings.original.owns(flight) {
            return false;
        }
        if let Outcome::Settled(previous) = &state.settings.original.outcome {
            return previous == &status;
        }
        if state.settings.original.outcome == Outcome::Refused {
            return false;
        }
        state.settings.original.outcome = Outcome::Settled(status.clone());
        state.configuration_pending = false;
        state.settings.original.checking = false;
        match &status {
            ConfigurationOperationStatus::Accepted(receipt) => {
                let untouched = state.configuration_edit.accepts(&flight.0.edit);
                let revision_current = state.configuration.as_ref().is_some_and(|known| known.revision == receipt.expected_revision);
                let default_current = default_current && state.default_runtime_edit == flight.0.default_edit;
                if revision_current && (projection || default_current) {
                    state.configuration = Some(receipt.configuration.clone());
                    if default_current {
                        state.empty_runtime = receipt.configuration.default_runtime.clone();
                    }
                }
                if projection && revision_current {
                    if untouched {
                        if flight.0.name_change == Some(NameChange::Machine) {
                            state.machine_name =
                                receipt.configuration.machine_name.clone().unwrap_or_default();
                        }
                        if let Some(proposal) = &flight.0.instruction_move {
                            proposal.accept(state);
                        }
                        if chat_current {
                            state.chat.composer_motion =
                                receipt.configuration.preferences.composer_motion;
                            state.chat.composer_stick_to_bottom =
                                receipt.configuration.preferences.composer_stick_to_bottom;
                        }
                    }
                }
                state.configuration_status = if (projection || default_current) && revision_current && untouched { "" }
                    else { "Saved. Edits made since then were kept." }.into();
                state.settings.error = None;
            }
            ConfigurationOperationStatus::Rejected { reason, .. } => {
                state.configuration_status = match reason {
                    ConfigurationOperationRejection::Conflict => "The settings changed. Your edits were kept; check them before saving again.",
                    ConfigurationOperationRejection::Invalid => "Some values aren't valid. Fix them and save again.",
                }.into();
                if projection && flight.0.agent_base.is_some() {
                    state.configuration_status = "Couldn't save agent".into();
                    toast = true;
                }
                state.settings.error = Some(state.configuration_status.clone());
                if projection && *reason == ConfigurationOperationRejection::Conflict {
                    if let Some(base) = &flight.0.agent_base {
                        state.agents.save_conflict =
                            Some(crate::features::agents::saving::SavedConflict::new(base.clone()));
                        state.configuration_status =
                            "Agent profiles changed. Your edits were kept.".into();
                        state.settings.error = None;
                    }
                }
            }
            ConfigurationOperationStatus::NotObserved { .. } => return false,
        }
        true
    });
    if toast {
        crate::features::notice::show(app, "Couldn't save agent");
    }
    settled
}

/// Check the retained request and retry it unchanged if the writer has no record.
pub(crate) fn check(mut app: Signal<AppState>) {
    let Some(flight) = app.peek().settings.original.unresolved() else {
        return;
    };
    if !owns(app, &flight)
        || app.peek().settings.original.checking
        || matches!(
            app.peek().settings.original.outcome,
            Outcome::Preparing | Outcome::Dispatched
        )
    {
        return;
    }
    app.write().settings.original.checking = true;
    let source = flight.0.source.clone();
    source.spawn(async move {
        let source = &flight.0.source;
        let result = async {
            if !owns(app, &flight) {
                return Err(ClientError::StaleContext);
            }
            source.revalidate_retained().await?;
            if !owns(app, &flight) {
                return Err(ClientError::StaleContext);
            }
            let endpoint = source.retained_endpoint()?.clone();
            let status = endpoint
                .configuration_operation_status(flight.0.submitted.reference.clone())
                .await?;
            source.revalidate_retained().await?;
            if !owns(app, &flight) || !status.matches(&flight.0.submitted) {
                return Err(ClientError::StaleContext);
            }
            if !matches!(&status, ConfigurationOperationStatus::NotObserved { .. }) {
                return Ok(status);
            }
            if !flight.0.invocation.current() || !machine_current(source) {
                return Err(ClientError::StaleContext);
            }
            let result = endpoint
                .submit_configuration_operation(flight.0.submitted.clone())
                .await;
            source.revalidate_retained().await?;
            result
        }
        .await;
        if !owns(app, &flight) {
            return;
        }
        match result {
            Ok(status) if settle(app, &flight, status.clone()) => {}
            _ => unknown(app, &flight),
        }
        app.write().settings.original.checking = false;
    });
}
pub(super) fn reviewed(
    mut app: Signal<AppState>,
    source: Source,
    edit: Edit,
    known_revision: i64,
    saved: Configuration,
) {
    app.write().settings.original.review = Some(Review(Rc::new(ReviewCapture {
        saved,
        source,
        edit,
        known_revision,
    })));
}
fn review_current(app: Signal<AppState>, review: &Review) -> bool {
    machine_current(&review.0.source)
        && app.try_peek().is_ok_and(|state| {
            !state.configuration_pending
                && !state.settings.original.blocked()
                && state.settings.original.review.as_ref() == Some(review)
                && state.configuration_edit.accepts(&review.0.edit)
                && state
                    .configuration
                    .as_ref()
                    .is_some_and(|known| known.revision == review.0.known_revision)
        })
}
fn rebase(mut app: Signal<AppState>, review: Review) {
    if !review_current(app, &review) {
        return;
    }
    let source = review.0.source.clone();
    source.spawn(async move {
        if review.0.source.revalidate_retained().await.is_err() || !review_current(app, &review) {
            return;
        }
        app.with_mut(|state| {
            // Explicit local review only: newest saved unrelated fields become
            // the next CAS base, while current drafts/selectors stay exact.
            super::adopt_display_name(state, &review.0.saved);
            state.configuration = Some(review.0.saved.clone());
            state.settings.original.review = None;
            state.configuration_edit.edited();
            state.configuration_status = "Saved version loaded. Your name edit was kept.".into();
        });
    });
}
#[component]
pub(super) fn ReviewedChanges(app: Signal<AppState>, agents: bool) -> Element {
    let state = app.read();
    let original = &state.settings.original;
    let display_name = super::display_name_dirty(&state);
    let machine_name = !display_name
        || original.name_conflict() == Some(NameChange::Machine)
        || state.configuration.as_ref().is_some_and(|saved| {
            state.machine_name != saved.machine_name.as_deref().unwrap_or_default()
        });
    let review = original
        .review
        .clone()
        .filter(|review| machine_current(&review.0.source));
    rsx! {
        if let Some(review) = review {
            div { class: "text-xs text-kanto-secondary",
                p { "Saved version {review.0.saved.revision}. Your current edits were not replaced." }
                if !agents {
                    if display_name {
                        p { "Saved name: {review.0.saved.preferences.display_name}" }
                    }
                    if machine_name {
                        p { "Saved machine name: {review.0.saved.machine_name.clone().unwrap_or_default()}" }
                    }
                    crate::primitives::controls::Button { r#type: "button", class: "min-h-11 px-3 text-xs", disabled: !review_current(app, &review),
                        onclick: move |_| rebase(app, review.clone()), "Keep my name edit on this version" }
                } else {
                    p { "Resolve agent conflicts in Agents before saving." }
                }
            }
        }
    }
}

fn review_original(mut app: Signal<AppState>, flight: Flight) {
    if !owns(app, &flight) {
        return;
    }
    let source = flight.0.source.clone();
    source.spawn(async move {
        if !owns(app, &flight)
            || flight.0.source.revalidate_retained().await.is_err()
            || !owns(app, &flight)
        {
            return;
        }
        app.write().settings.original.original_review = true;
    });
}

#[component]
pub(super) fn Reconciliation(app: Signal<AppState>) -> Element {
    let original = app.read().settings.original.clone();
    rsx! {
        if original.needs_check() {
            crate::primitives::controls::Button { r#type: "button", class: "min-h-11 px-3 text-xs", disabled: original.checking,
                onclick: move |_| check(app), "Check or retry save" }
            p { class: "text-xs text-kanto-secondary", role: "status", "If it wasn't received, retry the original save." }
            if let Some(flight) = original.flight.clone() {
                crate::primitives::controls::Button { r#type: "button", class: "min-h-11 px-3 text-xs",
                    onclick: { let flight = flight.clone(); move |_| review_original(app, flight.clone()) }, "Review what was sent" }
                if original.original_review && flight.0.source.authority_current() {
                    div { class: "text-xs text-kanto-secondary",
                        p { "Version {flight.0.submitted.configuration.revision} as sent · read-only" }
                        p { "Machine name as sent" }
                        pre { class: "whitespace-pre-wrap break-words", "{flight.0.machine_draft}" }
                        details { summary { "Common instructions as sent" }
                            pre { class: "whitespace-pre-wrap break-words", "{flight.0.submitted.configuration.primary_agent_prompt_text()}" }
                        }
                        for agent in &flight.0.submitted.configuration.agents {
                            details { key: "{agent.id}", summary { "Profile as sent: {agent.name}" }
                                pre { class: "whitespace-pre-wrap break-words", "{agent.prompt}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
pub(super) mod tests;
