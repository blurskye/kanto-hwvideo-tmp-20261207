//! In-memory sends with observation and explicit retry of the same submission.
use super::{shared_draft::SendDraft, EditorOwner};
use crate::{
    features::{
        draft::Edit,
        run_view::{RetainedSubmission, Source},
        session::OwnerIdentity,
    },
    models::AppState,
};
use dioxus::prelude::*;
use futures_util::future::{select, Either};
use kanto_client::connection::{ClientError, RunSubmissionConnection};
use kanto_contracts::runs::submissions::*;
use std::{cell::RefCell, rc::Rc, time::Duration};

#[derive(Clone)]
pub(crate) struct Send {
    pub source: Source,
    pub owner: EditorOwner,
    pub ticket: Edit,
    pub edit: Edit,
    pub epoch: u64,
    pub retained: RetainedSubmission,
    pub composer: Option<SendDraft>,
    pub clears: bool,
    pub old_workspace: Option<crate::features::workspace::Scope>,
    pub project_view: Edit,
    pub pinned_project: Option<usize>,
}
#[derive(Clone)]
struct PendingSend {
    principal: String,
    submitted: SubmitComposerRun,
    send: Rc<Send>,
    prepared: bool,
    dispatched: bool,
    retry: Retry,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Retry {
    #[default]
    Observe,
    Available,
    Requested,
}
impl PartialEq for PendingSend {
    fn eq(&self, other: &Self) -> bool {
        self.principal == other.principal
            && self.submitted == other.submitted
            && self.prepared == other.prepared
            && self.dispatched == other.dispatched
            && self.retry == other.retry
            && Rc::ptr_eq(&self.send, &other.send)
    }
}
#[derive(Clone, Default, PartialEq)]
pub(crate) struct State {
    items: Vec<PendingSend>,
}
fn belongs(item: &PendingSend, binding: &OwnerIdentity) -> bool {
    binding.is_valid()
        && item.principal == binding.principal_id
        && item.submitted.reference.runtime_id == binding.runtime_id
}
pub(crate) fn blocked(state: &AppState) -> bool {
    state.auth.owner_identity().is_none_or(|binding| {
        state
            .chat_sessions
            .pending_sends
            .items
            .iter()
            .any(|i| belongs(i, &binding))
    })
}
pub(crate) fn owns_pending(state: &AppState) -> bool {
    state.chat_sessions.pending_sends.items.iter().any(|i| {
        super::active_owner(state) == Some(i.send.owner)
            && state.chat.pending_submission.as_ref() == Some(&i.send.ticket)
    })
}
pub(crate) fn has_pending(state: &AppState) -> bool {
    !state.chat_sessions.pending_sends.items.is_empty()
}
pub(crate) fn unresolved_for_chat(state: &AppState, chat: i64) -> bool {
    state.auth.owner_identity().is_some_and(|binding| {
        state.chat_sessions.pending_sends.items.iter().any(|i| {
            belongs(i, &binding)
                && (i.submitted.intent.chat_id == chat || i.submitted.intent.chat_id == 0)
        })
    })
}
pub(super) fn pending_for_owner(state: &AppState, owner: EditorOwner) -> bool {
    state
        .chat_sessions
        .pending_sends
        .items
        .iter()
        .any(|i| i.send.owner == owner && i.send.clears)
}
pub(super) fn matches_receipt(
    submitted: &SubmitComposerRun,
    receipt: &ComposerSubmissionReceipt,
) -> bool {
    if receipt.reference != submitted.reference
        || receipt.user_message_id <= 0
        || receipt.accepted_at <= 0
        || !super::state::matching_start(submitted.intent.chat_id, &receipt.run)
    {
        return false;
    }
    match (&submitted.composer_draft, &receipt.draft) {
        (None, ComposerDraftDisposition::NotSubmitted) => true,
        (
            Some(d),
            ComposerDraftDisposition::Consumed {
                chat_id,
                submitted_revision,
                resulting_revision,
            },
        ) => {
            *chat_id == d.chat_id
                && *submitted_revision == d.revision
                && d.revision.checked_add(1) == Some(*resulting_revision)
        }
        (
            Some(d),
            ComposerDraftDisposition::Retained {
                chat_id,
                submitted_revision,
            },
        ) => *chat_id == d.chat_id && *submitted_revision == d.revision,
        _ => false,
    }
}
pub(crate) fn start(
    mut app: Signal<AppState>,
    send: Send,
    request: kanto_contracts::runs::AgentChatIntent,
    reference: ComposerSubmissionReference,
) {
    let Some(binding) = send.retained.binding.as_ref() else {
        return;
    };
    let principal = binding.principal_id.clone();
    app.with_mut(|state| {
        state.chat_sessions.pending_sends.items.push(PendingSend {
            principal,
            submitted: SubmitComposerRun {
                reference,
                intent: request,
                composer_draft: None,
            },
            send: Rc::new(send),
            prepared: false,
            dispatched: false,
            retry: Retry::Observe,
        });
    });
}
fn remove(mut app: Signal<AppState>, reference: &ComposerSubmissionReference, principal: &str) {
    app.with_mut(|s| {
        s.chat_sessions
            .pending_sends
            .items
            .retain(|i| i.principal != principal || i.submitted.reference != *reference)
    });
}
fn rejected(mut app: Signal<AppState>, item: &PendingSend, error: ClientError) {
    // A later refusal says nothing about an earlier request's lost reply.
    if item.dispatched {
        return;
    }
    remove(app, &item.submitted.reference, &item.principal);
    app.with_mut(|state| {
        super::state::queue_rejected(state, item.send.owner, &item.submitted.reference)
    });
    if let Some(ticket) = &item.send.composer {
        super::shared_draft::rejected_send(app, ticket);
    }
    let intent = &item.submitted.intent;
    let unavailable = (error == MODEL_UNAVAILABLE).then(|| {
        (
            intent.preferred_provider_id.clone().unwrap_or_default(),
            intent.preferred_model_id.clone().unwrap_or_default(),
        )
    });
    // A signed-out account: a kept message shows in its chat with its sign-in
    // line, never a toast; one the composer keeps gets that line as a toast.
    if let ClientError::ProviderSignInRequired(refusal) = &error {
        app.with_mut(|state| {
            super::state::refuse_signed_out(state, &item.send, &refusal.account_id, refusal.saved);
            if refusal.saved.is_none() {
                let line = crate::features::provider_catalog::state::SignIn::from(refusal).line();
                state.ui.notice.show(line);
            }
        });
        if let Some(saved) = refusal.saved {
            crate::features::conversations::run::show_unsent(&item.send.source, saved);
        }
        return;
    }
    let model_gone = unavailable.is_some();
    app.with_mut(|state| {
        super::state::refuse_send(state, item.send.owner, &item.send.ticket, unavailable);
        // A gone model opens the picker instead.
        if !model_gone {
            state.ui.notice.show("Couldn't send the message.".into());
        }
    });
}
async fn dispatch_once<C: RunSubmissionConnection>(
    endpoint: &C,
    submitted: SubmitComposerRun,
) -> Result<ComposerAdmission, ClientError> {
    let admission = bounded(endpoint.submit_original_composer(submitted.clone())).await?;
    if matches_receipt(&submitted, &admission.receipt) {
        Ok(admission)
    } else {
        Err(ClientError::InvalidResponse)
    }
}
fn refused_before_acceptance(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::InvalidRequest
            | ClientError::ProviderSignInRequired(_)
            | ClientError::Unauthorized
            | ClientError::Forbidden
            | ClientError::StaleContext
            | ClientError::Rejected(410)
    )
}
/// The runtime answers a send with 410 when the chosen model is gone.
const MODEL_UNAVAILABLE: ClientError = ClientError::Rejected(410);
async fn bounded<T>(
    future: impl std::future::Future<Output = Result<T, ClientError>>,
) -> Result<T, ClientError> {
    match select(
        Box::pin(future),
        Box::pin(futures_timer::Delay::new(Duration::from_secs(15))),
    )
    .await
    {
        Either::Left((result, _)) => result,
        Either::Right(_) => Err(ClientError::Offline),
    }
}

struct Sender(Option<dioxus::core::Task>);
impl Drop for Sender {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.cancel();
        }
    }
}
pub(super) fn provide(app: Signal<AppState>) {
    let sender = use_hook(|| Rc::new(RefCell::new(Sender(None))));
    let owner = dioxus::core::current_scope_id();
    let identity = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.chat_sessions.authority.clone(),
        )
    });
    use_effect(move || {
        if cfg!(feature = "server") {
            return;
        }
        if let Some(task) = sender.borrow_mut().0.take() {
            task.cancel();
        }
        let (Some(binding), _) = identity() else {
            return;
        };
        let source = crate::features::run_view::capture(app);
        sender.borrow_mut().0 = Some(dioxus::core::Runtime::current().spawn(owner, async move {
            let mut backoff = 1;
            loop {
                if !source.authority_current() {
                    return;
                }
                let pending = app
                    .peek()
                    .chat_sessions
                    .pending_sends
                    .items
                    .iter()
                    .filter(|i| belongs(i, &binding))
                    .cloned()
                    .collect::<Vec<_>>();
                if pending.is_empty() {
                    backoff = 1;
                    futures_timer::Delay::new(Duration::from_millis(100)).await;
                } else {
                    for item in pending {
                        retry(app, &source, item).await;
                    }
                    futures_timer::Delay::new(Duration::from_secs(backoff)).await;
                    backoff = (backoff * 2).min(8);
                }
            }
        }));
    });
}
async fn retry(mut app: Signal<AppState>, source: &Source, mut item: PendingSend) {
    // Navigation does not cancel sending; authorization still uses the captured machine.
    let Ok(endpoint) = source.retained_endpoint().cloned() else {
        return;
    };
    if let Err(error) = source.revalidate_retained().await {
        if source.authority_current() && refused_before_acceptance(&error) {
            rejected(app, &item, error);
        }
        return;
    }
    if item.dispatched {
        let status =
            bounded(endpoint.original_composer_status(item.submitted.reference.clone())).await;
        if !source.authority_current() {
            return;
        }
        match status {
            Ok(ComposerSubmissionStatus::Accepted(receipt))
                if matches_receipt(&item.submitted, &receipt) =>
            {
                remove(app, &item.submitted.reference, &item.principal);
                crate::features::conversations::run::message_sent(
                    (*item.send).clone(),
                    ComposerAdmission {
                        receipt,
                        startup: ComposerStartup::NotAttemptedForObservedAcceptance,
                    },
                )
                .await;
            }
            Ok(ComposerSubmissionStatus::NotObserved) if item.retry == Retry::Requested => {
                if !source.root_current() || !set_retry(app, &item, Retry::Observe) {
                    return;
                }
                // A previous attempt may still be racing this one. Only a matching
                // acceptance settles the original after an uncertain dispatch.
                if let Ok(admission) = dispatch_once(&endpoint, item.submitted.clone()).await {
                    remove(app, &item.submitted.reference, &item.principal);
                    crate::features::conversations::run::message_sent(
                        (*item.send).clone(),
                        admission,
                    )
                    .await;
                }
            }
            Ok(ComposerSubmissionStatus::NotObserved) if item.retry == Retry::Observe => {
                set_retry(app, &item, Retry::Available);
            }
            _ => {}
        }
        return;
    }
    if !item.prepared {
        let mut send = (*item.send).clone();
        if let Some(ticket) = send.composer.take() {
            match super::shared_draft::prepare_send(app, ticket).await {
                Ok(ticket) => {
                    item.submitted.composer_draft = ticket.snapshot();
                    send.composer = Some(ticket);
                }
                Err(ClientError::Offline) => return,
                Err(error) => {
                    rejected(app, &item, error);
                    return;
                }
            }
        }
        item.send = Rc::new(send);
        item.prepared = true;
        app.with_mut(|state| {
            if let Some(pending) = state
                .chat_sessions
                .pending_sends
                .items
                .iter_mut()
                .find(|i| {
                    i.principal == item.principal
                        && i.submitted.reference == item.submitted.reference
                })
            {
                *pending = item.clone();
            }
        });
    }
    if source.revalidate_retained().await.is_err() {
        return;
    }
    // Remember dispatch before awaiting: cancellation can also lose a reply.
    app.with_mut(|state| {
        if let Some(pending) = state
            .chat_sessions
            .pending_sends
            .items
            .iter_mut()
            .find(|pending| {
                pending.principal == item.principal
                    && pending.submitted.reference == item.submitted.reference
            })
        {
            pending.dispatched = true;
        }
    });
    match dispatch_once(&endpoint, item.submitted.clone()).await {
        Ok(admission) => {
            remove(app, &item.submitted.reference, &item.principal);
            crate::features::conversations::run::message_sent((*item.send).clone(), admission)
                .await;
        }
        Err(error) if refused_before_acceptance(&error) => {
            // Only the first dispatch's definitive reply can prove refusal.
            item.dispatched = false;
            rejected(app, &item, error);
        }
        // Observe a lost reply before letting the user retry the same request.
        Err(_) => {}
    }
}
pub(crate) fn pending_message(
    state: &AppState,
) -> Option<crate::features::conversations::state::ChatMessage> {
    use crate::features::conversations::state::{ChatMessage, MessageRole};
    let binding = state.auth.owner_identity()?;
    let item = state
        .chat_sessions
        .pending_sends
        .items
        .iter()
        .find(|item| {
            belongs(item, &binding) && super::active_owner(state) == Some(item.send.owner)
        })?;
    Some(ChatMessage {
        plan_request: false,
        id: usize::MAX,
        role: MessageRole::User,
        content: item.send.retained.prompt.clone(),
        attachments: item.send.retained.attachments.clone(),
        tool: None,
        persisted: false,
        reminder_names: Vec::new(),
    })
}
fn set_retry(mut app: Signal<AppState>, item: &PendingSend, retry: Retry) -> bool {
    app.with_mut(|state| {
        let pending = state
            .chat_sessions
            .pending_sends
            .items
            .iter_mut()
            .find(|pending| {
                pending.principal == item.principal
                    && pending.submitted.reference == item.submitted.reference
                    && pending.retry == item.retry
            });
        let Some(pending) = pending else {
            return false;
        };
        pending.retry = retry;
        true
    })
}

#[component]
pub(crate) fn SendNotice(app: Signal<AppState>) -> Element {
    let item = {
        let state = app.read();
        state.auth.owner_identity().and_then(|binding| {
            state
                .chat_sessions
                .pending_sends
                .items
                .iter()
                .find(|item| belongs(item, &binding) && item.retry == Retry::Available)
                .cloned()
        })
    };
    let Some(item) = item else {
        return VNode::empty();
    };
    let source = crate::features::run_view::capture(app);
    rsx! {
        crate::primitives::controls::Button { r#type: "button", class: "text-xs",
            onclick: move |_| {
                if source.root_current() && source.authority_current() {
                    set_retry(app, &item, Retry::Requested);
                }
            },
            "Retry last message"
        }
    }
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod continuation_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{retain_pending_for_test, settle_pending_for_test};
