//! One run reader per composition. Disposing a reader never cancels backend execution.
use super::{
    draft::Edit,
    session::{Connection, Endpoint},
};
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests;
pub(crate) fn provide(app: Signal<AppState>) {
    let connection = consume_context::<Connection>();
    let view = use_memo(move || {
        let state = app.read();
        (
            state.chat.selected_chat,
            state.chat.attachment_epoch,
            state.projects.selected_id.clone(),
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
            state.chat.loading_chat,
            state.chat.pending_submission.is_some(),
        )
    });
    use_effect(move || {
        let (chat, _, _, _, _, loading, submitting) = view();
        if chat > 0 && !loading && !submitting {
            crate::features::conversations::run::resume_chat_run(app, chat as i64);
        } else if let Some(reader) = connection.run_observer.borrow_mut().take() {
            reader.cancel();
        }
    });
}

#[derive(Clone, PartialEq)]
pub(crate) struct RetainedSubmission {
    pub binding: Option<super::session::OwnerIdentity>,
    pub chat_id: i64,
    pub project_directory_id: Option<String>,
    pub prompt: String,
    pub attachments: Vec<kanto_contracts::attachments::StoredAttachment>,
}

#[component]
pub(crate) fn SubmissionNotice(mut app: Signal<AppState>) -> Element {
    let state = app.read();
    let notice = state.chat.submission_notice.clone();
    let retry_runtime =
        (state.chat.runtime_read_failed && state.chat.runtime_unread && !state.chat.loading_chat)
            .then(|| state.chat.transcript_load.clone());
    drop(state);
    rsx! {
        crate::features::chat_sessions::pending_send::SendNotice { app }
        if let Some(load) = retry_runtime {
            Button { class: "kanto-button", onclick: move |_| {
                if app.peek().chat.transcript_load == load {
                    app.write().chat.runtime_read_failed = false;
                }
            }, "Retry loading chat settings" }
        }
        if let Some(notice) = notice {
            Div { class: "text-xs text-kanto-secondary", role: "status", crate::features::errors::InlineError { message: notice } }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Source {
    pub connection: Connection,
    pub app: Signal<AppState>,
    pub chat_id: i64,
    /// In-flight stream target provided by the chat route. `None` outside a
    /// chat composition (tests/SSR), where deltas fall back to `AppState`.
    pub live: Option<Signal<crate::features::live_run::LiveRun>>,
    epoch: u64,
    project_directory: Option<String>,
    account: Edit,
    runtime: Edit,
    binding: Option<super::session::OwnerIdentity>,
    paired: Option<super::session::VerifiedPairedOwner>,
    authority: Edit,
    root: Option<crate::features::authority_retirement::Epoch>,
}
pub(crate) fn capture(app: Signal<AppState>) -> Source {
    let root = match try_consume_context::<crate::features::authority_retirement::RootAuthority>() {
        Some(authority) => authority.capture().ok(),
        None => try_consume_context::<crate::features::authority_retirement::Relay>()
            .and_then(|relay| relay.entry_epoch()),
    };
    let mut connection = try_consume_context::<Connection>().unwrap_or(Connection {
        endpoint: Err(ClientError::Unauthorized),
        owner: dioxus::core::current_scope_id(),
        run_observer: Default::default(),
    });
    let state = app.peek();
    let binding = state.auth.owner_identity();
    let paired = try_consume_context::<super::session::VerifiedPairedOwner>();
    if let Some(owner) = binding.as_ref().and_then(|identity| identity.paired()) {
        connection.endpoint = if paired.as_ref() == Some(owner) {
            Ok(owner.endpoint())
        } else {
            Err(ClientError::StaleContext)
        };
    }
    Source {
        connection,
        app,
        chat_id: state.chat.selected_chat as i64,
        live: try_consume_context::<Signal<crate::features::live_run::LiveRun>>(),
        epoch: state.chat.attachment_epoch,
        project_directory: state.projects.selected_id.clone(),
        account: state.auth.selection_epoch.clone(),
        runtime: state.runtime.selection_epoch.clone(),
        binding,
        paired,
        authority: state.chat_sessions.authority.clone(),
        root,
    }
}
impl Source {
    pub(crate) fn identity(&self) -> Option<&super::session::OwnerIdentity> {
        self.binding.as_ref()
    }
    pub(crate) fn project_directory_id(&self) -> Option<&str> {
        self.project_directory.as_deref()
    }
    /// Capture once BEFORE await; never recapture a new epoch on a reply.
    pub(crate) async fn revalidate(&self) -> Result<(), ClientError> {
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        self.revalidate_retained().await?;
        if self.current() {
            Ok(())
        } else {
            Err(ClientError::StaleContext)
        }
    }
    pub(crate) async fn revalidate_runtime(&self) -> Result<(), ClientError> {
        self.verified_runtime_status().await.map(|_| ())
    }
    pub(crate) async fn verified_runtime_status(
        &self,
    ) -> Result<kanto_contracts::identity::AuthStatus, ClientError> {
        if !self.runtime_current() {
            return Err(ClientError::StaleContext);
        }
        let status = self.verified_retained_status().await?;
        if self.runtime_current() {
            Ok(status)
        } else {
            Err(ClientError::StaleContext)
        }
    }
    /// Revalidate the original owner independently of root retirement. Effects
    /// that require a live view or root must check that separately.
    pub(crate) async fn revalidate_retained(&self) -> Result<(), ClientError> {
        self.verified_retained_status().await.map(|_| ())
    }
    async fn verified_retained_status(
        &self,
    ) -> Result<kanto_contracts::identity::AuthStatus, ClientError> {
        if !self.authority_current() {
            return Err(ClientError::StaleContext);
        }
        let status = self
            .binding
            .as_ref()
            .ok_or(ClientError::Unauthorized)?
            .verified_status(&self.connection)
            .await?;
        if self.authority_current() {
            Ok(status)
        } else {
            Err(ClientError::StaleContext)
        }
    }
    pub(crate) fn root_current(&self) -> bool {
        self.root.as_ref().is_some_and(|root| root.current())
    }
    pub fn authority_current(&self) -> bool {
        self.app.try_peek().is_ok_and(|state| {
            state.auth.owner_identity() == self.binding
                && state.chat_sessions.authority == self.authority
                && self
                    .binding
                    .as_ref()
                    .is_some_and(|owner| owner.paired() == self.paired.as_ref())
        })
    }
    pub fn runtime_current(&self) -> bool {
        self.root_current()
            && self.authority_current()
            && self.app.try_peek().is_ok_and(|state| {
                state.auth.selection_epoch == self.account
                    && state.runtime.selection_epoch == self.runtime
            })
    }
    pub fn current(&self) -> bool {
        self.root_current()
            && self.authority_current()
            && self.app.try_peek().is_ok_and(|state| {
                state.chat.selected_chat as i64 == self.chat_id
                    && state.chat.attachment_epoch == self.epoch
                    && state.projects.selected_id == self.project_directory
                    && state.auth.selection_epoch == self.account
                    && state.runtime.selection_epoch == self.runtime
            })
    }
    /// Private original receipt/stop feedback may stay usable after retirement;
    /// this NEVER permits transcript/sidebar projection or a new effect.
    pub(crate) fn retained_view_current(&self) -> bool {
        self.authority_current()
            && self.app.try_peek().is_ok_and(|state| {
                state.chat.selected_chat as i64 == self.chat_id
                    && state.chat.attachment_epoch == self.epoch
                    && state.projects.selected_id == self.project_directory
            })
    }
    pub(crate) fn owns_transcript(&self) -> bool {
        self.authority_current()
            && self.app.try_peek().is_ok_and(|state| {
                state.chat.selected_chat as i64 == self.chat_id
                    && state.chat.attachment_epoch == self.epoch
            })
    }

    pub(crate) fn transcript_current(&self) -> bool {
        self.root_current() && self.owns_transcript()
    }

    pub(crate) fn transcript_endpoint(&self) -> Result<&Endpoint, ClientError> {
        if !self.owns_transcript() {
            return Err(ClientError::StaleContext);
        }
        self.owner_endpoint()
    }

    pub fn release_loading(&self) {
        if !self.root_current() || !self.authority_current() {
            return;
        }
        let mut app = self.app;
        app.with_mut(|s| {
            if s.chat.selected_chat as i64 == self.chat_id && s.chat.attachment_epoch == self.epoch
            {
                s.chat.loading_chat = false;
            }
        });
    }
    /// Best-effort discovery after an unconfirmed mutation, never adjudication or retry.
    pub async fn refresh_chats(&self) {
        if self.root_current() && self.authority_current() {
            self.app
                .clone()
                .with_mut(crate::features::projects::state::invalidate_chat_list_epoch);
        }
    }
    pub fn endpoint(&self) -> Result<&Endpoint, ClientError> {
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        self.connection.endpoint.as_ref().map_err(Clone::clone)
    }
    /// Owner-scoped reads such as the event feed do not follow a chat or model.
    pub(crate) fn owner_endpoint(&self) -> Result<&Endpoint, ClientError> {
        if !self.root_current() || !self.authority_current() {
            return Err(ClientError::StaleContext);
        }
        self.connection.endpoint.as_ref().map_err(Clone::clone)
    }
    /// Original receipt reads and bounded stop remain available while a root
    /// is retired. Callers must separately check the root before new effects.
    pub(crate) fn retained_endpoint(&self) -> Result<&Endpoint, ClientError> {
        if !self.authority_current() {
            return Err(ClientError::StaleContext);
        }
        self.connection.endpoint.as_ref().map_err(Clone::clone)
    }
    /// File custody follows the editor/chat and original authority, independent
    /// of the chat model selection. Navigation and root retirement still fence it.
    pub(crate) fn file_current(&self) -> bool {
        self.root_current() && self.retained_view_current()
    }
    pub(crate) fn materialized_chat(&self, chat_id: i64) -> Self {
        let mut admitted = self.clone();
        admitted.chat_id = chat_id;
        admitted
    }
    pub fn spawn(&self, future: impl std::future::Future<Output = ()> + 'static) {
        dioxus::core::Runtime::current().spawn(self.connection.owner, future);
    }
    pub fn observe(&self, future: impl std::future::Future<Output = ()> + 'static) {
        if let Some(previous) = self.connection.run_observer.borrow_mut().take() {
            previous.cancel();
        }
        let task = dioxus::core::Runtime::current().spawn(self.connection.owner, future);
        *self.connection.run_observer.borrow_mut() = Some(task);
    }
}
