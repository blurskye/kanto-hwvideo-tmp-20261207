//! Retained frontend owners, not per-tab applications or backend execution.
//!
//! T and W are moved transcript/view and workbench owners. Neither needs Clone;
//! the registry never serializes or reconstructs their buffers. The root keeps
//! the one client coordinator, event loop and event reducer.
use crate::connection::Session;
use kanto_client::connection::ClientError;
use kanto_contracts::runs::access::AccessScope;
use kanto_frontend_shared::conversations::ending::RunEnding;
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use super::editor::Editor;
use super::events::{RequestOwner, RunTicket, RuntimeEnvelope, RuntimeEvent, TabId};
use super::projection::{ReadingPosition, TabProjection};

mod observation;
mod requests;
mod snapshot;
mod submission;
mod tabs;
#[cfg(test)]
pub(crate) use snapshot::ChatSnapshot;
pub(crate) use snapshot::{load_chat_snapshot, valid_transcript_page, ValidatedChatSnapshot};
#[cfg(test)]
mod original_tests;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ContextPin {
    #[default]
    Auto,
    Pinned(String),
}

/// Choices for the next send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ComposerContext {
    pub project: ContextPin,
    pub bot: Option<String>,
    pub agent: Option<String>,
    pub provider: Option<String>,
    pub account: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<kanto_contracts::providers::ThinkingVariant>,
    pub speed: Option<kanto_contracts::providers::SpeedVariant>,
    pub attachments: Vec<String>,
    pub selected_access: Option<AccessScope>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RequestKind {
    /// Read-only view replies expire on navigation, including errors.
    View,
    /// A read for a retained pane, independent of tab focus or closure.
    RetainedRead,
    /// Admission can arrive after navigation or closing its view.
    Submission,
    /// The accepted attempt's subscription, independent of selected view.
    Run,
    /// An issued effect (e.g. cancellation) keeps custody until acknowledged.
    Mutation,
}

struct CapturedRequest {
    owner: RequestOwner,
    kind: RequestKind,
    run_ticket: Option<RunTicket>,
}

/// A pending send keeps its request and draft revision until the server answers.
pub(crate) struct PendingSend {
    pub owner: RequestOwner,
    pub access: AccessScope,
    pub context: ComposerContext,
    pub display: String,
    editor_revision: u64,
    pub uncertain: bool,
    pub error: Option<String>,
    pub original_reference: kanto_contracts::runs::submissions::ComposerSubmissionReference,
    submitted: Arc<OnceLock<kanto_contracts::runs::submissions::SubmitComposerRun>>,
    original_reading: bool,
    preparation_claimed: bool,
    consume_editor: bool,
}
impl PendingSend {
    pub(crate) fn submitted(
        &self,
    ) -> Option<&kanto_contracts::runs::submissions::SubmitComposerRun> {
        self.submitted.get()
    }
}

/// Send choices captured before the asynchronous preparation starts.
pub(crate) struct SubmissionPreparation {
    owner: RequestOwner,
    access: AccessScope,
    context: ComposerContext,
    original_reference: kanto_contracts::runs::submissions::ComposerSubmissionReference,
    submitted: Arc<OnceLock<kanto_contracts::runs::submissions::SubmitComposerRun>>,
}
pub(crate) struct Admission {
    pub receipt: PendingSend,
    pub cleared_unchanged_draft: bool,
    pub existing_tab: Option<TabId>,
}

pub(crate) struct RunObservation {
    pub ticket: RunTicket,
    pub cursor: i64,
    pub ending: Option<RunEnding>,
    pub transport_error: Option<String>,
}
impl RunObservation {
    pub(super) fn unresolved(&self) -> bool {
        self.ending.is_none_or(|ending| !ending.is_durable())
    }
}

pub(crate) struct SessionState<T, W> {
    id: TabId,
    session: Session,
    chat_id: i64,
    title: String,
    closed: bool,
    selection_generation: u64,
    request_generation: u64,
    requests: BTreeMap<u64, CapturedRequest>,
    pending: Option<PendingSend>,
    run: Option<RunObservation>,
    snapshot_loaded: bool,
    clean_context: ComposerContext,
    /// These are the actual owners, moved once into this stable allocation.
    pub editor: Editor,
    pub transcript: T,
    pub workbench: W,
    pub reading: ReadingPosition,
    pub context: ComposerContext,
    /// Saved preference for a future send; never historical run provenance.
    pub saved_next_access: Option<AccessScope>,
    pub saved_runtime: Option<kanto_contracts::conversations::sessions::ChatRuntimeSelection>,
    /// Authoritative project from history, not the ambient selected project.
    pub chat_project: Option<kanto_contracts::projects::ProjectSelection>,
}

impl<T, W> SessionState<T, W> {
    fn new(id: TabId, session: &Session, chat_id: i64, transcript: T, workbench: W) -> Self {
        Self {
            id,
            session: session.clone(),
            chat_id,
            title: if chat_id == 0 {
                "New chat".into()
            } else {
                format!("Chat {chat_id}")
            },
            closed: false,
            selection_generation: 0,
            request_generation: 0,
            requests: BTreeMap::new(),
            pending: None,
            run: None,
            snapshot_loaded: false,
            clean_context: ComposerContext::default(),
            editor: Editor::default(),
            transcript,
            workbench,
            reading: ReadingPosition::FollowLatest,
            context: ComposerContext::default(),
            saved_next_access: None,
            saved_runtime: None,
            chat_project: None,
        }
    }

    pub(crate) fn id(&self) -> TabId {
        self.id
    }
    pub(crate) fn session(&self) -> &Session {
        &self.session
    }
    pub(crate) fn chat_id(&self) -> i64 {
        self.chat_id
    }
    pub(crate) fn effective_project(&self) -> Option<String> {
        match &self.context.project {
            ContextPin::Pinned(id) => Some(id.clone()),
            ContextPin::Auto => match &self.chat_project {
                Some(project) => project
                    .directory
                    .as_ref()
                    .map(|directory| directory.id.clone()),
                None if self.chat_id == 0 => self.session.context().project_directory_id.clone(),
                None => None,
            },
        }
    }
    pub(crate) fn title(&self) -> &str {
        &self.title
    }
    pub(crate) fn set_title(&mut self, title: String) {
        self.title = title;
    }
    pub(crate) fn is_closed(&self) -> bool {
        self.closed
    }
    pub(crate) fn pending(&self) -> Option<&PendingSend> {
        self.pending.as_ref()
    }
    pub(crate) fn run(&self) -> Option<&RunObservation> {
        self.run.as_ref()
    }
    pub(crate) fn snapshot_loaded(&self) -> bool {
        self.snapshot_loaded
    }
    pub(crate) fn selection_generation(&self) -> u64 {
        self.selection_generation
    }

    pub(super) fn has_view_request(&self, generation: u64) -> bool {
        self.requests.get(&generation).is_some_and(|request| {
            request.kind == RequestKind::View && self.request_matches(&request.owner).is_some()
        })
    }

    pub(crate) fn blockers(&self, resources: ResourceBlockers) -> CloseBlockers {
        CloseBlockers {
            // Model, agent and access choices are preferences, not content a quit
            // would lose; only attached files count as unsent context.
            dirty: !self.editor.is_empty()
                || self.context.attachments != self.clean_context.attachments
                || resources.dirty,
            live: self.run.as_ref().is_some_and(RunObservation::unresolved) || resources.live,
            unconfirmed: self.pending.is_some(),
            pending_effect: resources.pending_effect
                || self.requests.values().any(|request| {
                    matches!(
                        request.kind,
                        RequestKind::Mutation | RequestKind::Submission
                    )
                }),
        }
    }

    fn bump_selection(&mut self) {
        self.selection_generation += 1;
        // An old view reply cannot revive after A -> B -> A or close -> reopen.
        // Issued effects/admissions/streams keep their exact captured owners.
        self.requests
            .retain(|_, request| request.kind != RequestKind::View);
    }

    fn request_matches(&self, owner: &RequestOwner) -> Option<&CapturedRequest> {
        let request = self.requests.get(&owner.request_generation)?;
        if owner.source_chat != request.owner.source_chat
            || !owner.is_current(
                self.id,
                &self.session,
                request.owner.selection_generation,
                request.owner.request_generation,
            )
            || owner.session.context() != self.session.context()
        {
            return None;
        }
        if request.kind == RequestKind::View
            && (self.closed
                || owner.selection_generation != self.selection_generation
                || owner.source_chat != self.chat_id)
        {
            return None;
        }
        Some(request)
    }
}

/// Supplied by the real transcript/workbench owner, not inferred from its label.
/// A terminal disconnect is live/unknown until its actual protocol resolves it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResourceBlockers {
    pub dirty: bool,
    pub live: bool,
    pub pending_effect: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CloseBlockers {
    pub dirty: bool,
    pub live: bool,
    pub unconfirmed: bool,
    pub pending_effect: bool,
}
impl CloseBlockers {
    pub(crate) fn any(self) -> bool {
        self.dirty || self.live || self.unconfirmed || self.pending_effect
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseResolution {
    /// Safe default: only clean/resolved owners may close without a dialog.
    IfSafe,
    /// Explicitly keep all custody in a closed slot. This is NOT stop/discard.
    Retain,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionError {
    MissingTab,
    WrongScope,
    StaleOwner,
    InvalidSnapshot,
    SubmissionUnresolved,
    RunUnresolved,
    ChatAlreadyRetained,
    GenerationExhausted,
    IdentityUnavailable,
    Guarded(CloseBlockers),
}
impl std::fmt::Display for SessionError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str(match self {
            Self::MissingTab => "This tab isn't open anymore.",
            Self::WrongScope => "Connect to this tab's machine first.",
            Self::StaleOwner => "This reply is out of date and was ignored.",
            Self::InvalidSnapshot => "This reply is for a different chat and was ignored.",
            Self::SubmissionUnresolved => "Check the chat before sending again.",
            Self::RunUnresolved => "The run is still going. Closing doesn't stop it.",
            Self::ChatAlreadyRetained => "This chat is open in another tab.",
            Self::GenerationExhausted => "Too many tabs were opened. Restart the app.",
            Self::IdentityUnavailable => super::runs::SEND_FAILED,
            Self::Guarded(_) => {
                "This tab has unsaved work or a running task. Keep it open or finish it first."
            }
        })
    }
}
impl std::error::Error for SessionError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReconcileResult {
    Applied { visible: bool },
    Stale,
    Duplicate,
    WrongRun,
}

/// Closed slots retain all state until explicit, guarded principal retirement.
/// No persistence of tokens/epochs/authority and no ambient HOME restoration.
pub(crate) struct RetainedSessions<T, W> {
    slots: Vec<Box<SessionState<T, W>>>,
    selected: Option<TabId>,
    closed_order: Vec<TabId>,
    next_id: u64,
}
impl<T, W> Default for RetainedSessions<T, W> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            selected: None,
            closed_order: Vec::new(),
            next_id: 1,
        }
    }
}

fn same_epoch(a: &Session, b: &Session) -> bool {
    a.context() == b.context() && a.reply(Ok(())).into_current(b).is_ok()
}
fn scope(session: &Session) -> (String, String) {
    (
        session.context().runtime_id.clone(),
        session.context().principal_id.clone(),
    )
}
