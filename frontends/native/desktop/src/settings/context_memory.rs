//! Settings › Memory: how agents remember, the memory agent's model and embeddings, then a
//! search of what it knows. Each change saves at once against the revision it was made on.
//! What every agent is told is in Settings › Prompts.

mod embed;
pub(super) mod known;
#[cfg(test)]
mod tests;
use known::Known;

use super::detail::saved_tick;
use super::layout::{
    alert, card, note, outline_button, row, row_icon, row_text, run, section, select_with_hint,
    switch, titled, SelectMenu, CONTROL,
};
use super::models::{read_catalogs, retry_read, watch_model_changes, Catalogs};
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{div, prelude::*, ClickEvent, Context, Div, Entity, Render, SharedString, Task, Window};
use kanto_client::connection::ClientError;
use kanto_client::context_memory::original::{reference, MemoryOperationsConnection};
use kanto_contracts::memory::operations::{
    MemoryOperationIntent, MemoryOperationOutcome, MemoryOperationRefusal, MemoryOperationStatus,
    SaveMemorySettings, SubmitMemoryOperation,
};
use kanto_contracts::memory::{
    EmbeddingDescriptor, EmbeddingInitialization, EmbeddingInitializationState, MemorySettings,
    MemorySettingsSnapshot, DEFAULT_MEMORY_MODEL_LABEL,
};
use kanto_contracts::providers::pools::ModelSelection;
use kanto_frontend_shared::memory::agent_model_name;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FOLDER_HINT: &str =
    "The agent keeps its own memory.md and notes. memory.md is sent every session";
const AGENT_HINT: &str = "A second agent that reads every chat, learns, updates and deletes \
                          memories, and adds what matters when needed";
const MODEL_HINT: &str = "Recalls and learns. A cheap one is enough";
const LOAD_FAILED: &str = "Couldn't load memory settings.";
const SAVE_FAILED: &str = "Couldn't save memory.";
const UNCONFIRMED: &str = "Couldn't confirm the save.";
const NOT_OBSERVED: &str = "The save hasn't reached this machine.";
const STALE: &str = "These settings changed elsewhere.";
const SETUP_FAILED: &str = "Couldn't download the embedding model.";
/// How long "Saved" shows.
const SAVED_FOR: Duration = Duration::from_millis(1600);
/// How often a download that is still running is checked.
const SETUP_CHECK: Duration = Duration::from_secs(3);

/// A fresh id for an operation the daemon must not apply twice.
fn operation_id() -> String {
    kanto_frontend_shared::presentation::provider_accounts::operation_id(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos()),
    )
}

/// A model the memory agent can run on.
struct MemoryModel {
    selection: ModelSelection,
    label: SharedString,
}

/// The conversation models of the ready accounts, named by model and provider. A name two
/// accounts share also names its account.
fn memory_models(catalogs: &Catalogs) -> Vec<MemoryModel> {
    let mut models: Vec<(ModelSelection, String, &str)> = Vec::new();
    for catalog in catalogs.accounts.iter() {
        let provider = kanto_contracts::providers::inventory::find_provider(&catalog.provider_id)
            .map_or(catalog.provider_id.as_str(), |provider| provider.label);
        for model in &catalog.models {
            let retired = model
                .capabilities
                .lifecycle_status
                .value()
                .is_some_and(|status| !status.is_selectable());
            if !model.is_conversation() || retired {
                continue;
            }
            let selection = ModelSelection::Direct {
                provider_id: catalog.provider_id.clone(),
                account_id: catalog.account_id.clone(),
                model_id: model.id.clone(),
                protocol: model.protocol,
            };
            if models.iter().any(|(listed, ..)| *listed == selection) {
                continue;
            }
            let label = format!("{} · {provider}", model.label);
            models.push((selection, label, catalogs.account_name(catalog)));
        }
    }
    let mut counts = HashMap::new();
    for (_, label, _) in &models {
        *counts.entry(label.clone()).or_insert(0) += 1;
    }
    models
        .into_iter()
        .map(|(selection, label, account)| MemoryModel {
            label: if counts[&label] > 1 {
                format!("{label} · {account}").into()
            } else {
                label.into()
            },
            selection,
        })
        .collect()
}

/// The Memory page. Every control saves the whole settings at once, one save at a time.
pub struct ContextMemoryPage {
    session: Session,
    /// The chat Settings opened from: embedding progress is read through it.
    chat_id: Option<i64>,
    /// The settings as last confirmed. A save names this revision.
    saved: Option<MemorySettingsSnapshot>,
    /// What the page shows: the saved settings, or the change on its way.
    draft: Option<MemorySettings>,
    load_failed: bool,
    busy: bool,
    pending: Option<SubmitMemoryOperation>,
    can_retry: bool,
    /// A change was refused because the settings changed elsewhere first.
    conflict: bool,
    error: Option<&'static str>,
    saved_tick: Option<Task<()>>,
    models: Rc<[MemoryModel]>,
    descriptors: Rc<[EmbeddingDescriptor]>,
    /// Embeddings switched on before there was a model to pick.
    switched_on: bool,
    /// A local model picked here. It downloads once the pick is saved; one saved before is
    /// never downloaded unasked.
    wanted: Option<String>,
    setup: Option<EmbeddingInitialization>,
    setup_failed: bool,
    setup_timer: Option<Task<()>>,
    menu: Option<&'static str>,
    known: Entity<Known>,
    watch: Option<Task<()>>,
    /// Turning embeddings on asks what to do with what it knows.
    asking: bool,
    /// Start over is forgetting what it knows.
    forgetting_all: bool,
    /// A ready local model picked here; what it knows is embedded once the pick is saved.
    reembed_wanted: Option<String>,
    /// How much of what it knows is embedded, while some is waiting.
    embedding: Option<u64>,
    index_timer: Option<Task<()>>,
}

impl ContextMemoryPage {
    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let known = cx.new(|cx| Known::yours(session.clone(), cx));
        Self {
            session,
            chat_id: None,
            saved: None,
            draft: None,
            load_failed: false,
            busy: false,
            pending: None,
            can_retry: false,
            conflict: false,
            error: None,
            saved_tick: None,
            models: Rc::from([]),
            descriptors: Rc::from([]),
            switched_on: false,
            wanted: None,
            setup: None,
            setup_failed: false,
            setup_timer: None,
            menu: None,
            known,
            watch: None,
            asking: false,
            forgetting_all: false,
            reembed_wanted: None,
            embedding: None,
            index_timer: None,
        }
    }

    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_none() {
            self.watch = Some(watch_model_changes(&self.session, Self::reload, cx));
        }
        self.reload(cx);
    }

    /// Embedding progress is read through the chat Settings opened from.
    pub(super) fn set_chat_context(&mut self, chat_id: Option<i64>) {
        self.chat_id = chat_id;
    }

    /// Closes an open menu, as Escape does.
    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_ask(cx) {
            return true;
        }
        let known = self.known.update(cx, |known, cx| known.close_menu(cx));
        if self.menu.take().is_some() || known {
            cx.notify();
            true
        } else {
            false
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let (memory, descriptors, catalogs) = futures_util::join!(
                    retry_read(|| connection.context_memory_settings()),
                    retry_read(|| connection.list_embedding_descriptors()),
                    read_catalogs(&connection)
                );
                Ok((memory.ok(), descriptors.ok(), catalogs.ok()))
            },
            |page, result, cx| {
                let (memory, descriptors, catalogs) = result.unwrap_or((None, None, None));
                page.apply_reads(memory, descriptors, catalogs, cx);
            },
        );
        if self.pending.is_some() {
            self.check(cx);
        }
        self.known.update(cx, |known, cx| known.reload(cx));
    }

    fn apply_reads(
        &mut self,
        memory: Option<MemorySettingsSnapshot>,
        descriptors: Option<Vec<EmbeddingDescriptor>>,
        catalogs: Option<Catalogs>,
        cx: &mut Context<Self>,
    ) {
        if let Some(descriptors) = descriptors {
            self.descriptors = descriptors.into();
        }
        if let Some(catalogs) = catalogs {
            self.models = memory_models(&catalogs).into();
        }
        self.load_failed = memory.is_none() && self.saved.is_none();
        if let Some(latest) = memory {
            self.show(latest, cx);
        }
        cx.notify();
    }

    /// Takes newer saved settings. A save on its way keeps its change on screen until it is
    /// answered, and a change refused as stale stays until it is discarded or changed again.
    fn show(&mut self, latest: MemorySettingsSnapshot, cx: &mut Context<Self>) {
        if self
            .saved
            .as_ref()
            .is_some_and(|saved| saved.revision > latest.revision)
        {
            return;
        }
        if self.pending.is_none() && !self.conflict {
            self.draft = Some(latest.settings.clone());
        }
        self.saved = Some(latest);
        self.tell_known(cx);
    }

    fn tell_known(&mut self, cx: &mut Context<Self>) {
        let embeddings = self
            .saved
            .as_ref()
            .is_some_and(|saved| saved.settings.embedding_descriptor.is_some());
        self.known
            .update(cx, |known, cx| known.set_embeddings(embeddings, cx));
    }

    /// No change starts while one is unanswered.
    fn locked(&self) -> bool {
        self.saved.is_none() || self.busy || self.pending.is_some()
    }

    /// Changes the settings on screen and saves them.
    fn change(&mut self, edit: impl FnOnce(&mut MemorySettings), cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let (Some(saved), Some(draft)) = (&self.saved, &mut self.draft) else {
            return;
        };
        edit(draft);
        let settings = draft.clone();
        let revision = saved.revision;
        self.error = None;
        if settings == saved.settings {
            self.conflict = false;
            cx.notify();
            return;
        }
        self.conflict = false;
        let intent = MemoryOperationIntent::Settings(SaveMemorySettings {
            operation_id: operation_id(),
            value: MemorySettingsSnapshot { revision, settings },
        });
        let Ok(reference) = reference(self.session.runtime_id.clone(), &intent) else {
            self.revert(cx);
            return;
        };
        let submitted = SubmitMemoryOperation { reference, intent };
        self.pending = Some(submitted.clone());
        self.send(submitted, cx);
    }

    /// Puts the saved settings back on screen; the toast says the save failed.
    fn revert(&mut self, cx: &mut Context<Self>) {
        self.draft = self.saved.as_ref().map(|saved| saved.settings.clone());
        crate::toast::show(SAVE_FAILED, cx);
        cx.notify();
    }

    fn send(&mut self, submitted: SubmitMemoryOperation, cx: &mut Context<Self>) {
        self.can_retry = false;
        self.busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                if super::capture_settings_failures() {
                    return Ok(Err(ClientError::InvalidRequest));
                }
                Ok(connection.submit_memory_operation(submitted).await)
            },
            |page, result, cx| page.answered(result.unwrap_or(Err(ClientError::Offline)), cx),
        );
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if !self.busy && self.can_retry {
            if let Some(submitted) = self.pending.clone() {
                self.send(submitted, cx);
            }
        }
    }

    /// Asks what became of the save that went unanswered; it is never sent twice.
    fn check(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(submitted) = &self.pending else {
            return;
        };
        let reference = submitted.reference.clone();
        self.busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                Ok(retry_read(|| connection.memory_operation_status(reference.clone())).await)
            },
            |page, result, cx| {
                // A failed check says nothing about the original write.
                if let Ok(Ok(status)) = result {
                    page.answered(Ok(status), cx);
                } else {
                    page.busy = false;
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    fn answered(
        &mut self,
        result: Result<MemoryOperationStatus, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.can_retry = false;
        let outcome = match result {
            Ok(status)
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|sent| status.matches(sent)) =>
            {
                Some(status.outcome)
            }
            Err(error) if error.definitely_rejected() => Some(MemoryOperationOutcome::Refused(
                MemoryOperationRefusal::InvalidIntent,
            )),
            _ => None,
        };
        match outcome {
            Some(MemoryOperationOutcome::ConfirmedSettings(saved)) => {
                self.pending = None;
                self.error = None;
                self.confirmed(saved, cx);
            }
            Some(MemoryOperationOutcome::NotObserved) => {
                self.can_retry = true;
                self.error = Some(NOT_OBSERVED);
            }
            Some(MemoryOperationOutcome::Refused(MemoryOperationRefusal::VersionConflict)) => {
                self.pending = None;
                self.conflict = true;
                self.error = Some(STALE);
                self.reload(cx);
            }
            Some(MemoryOperationOutcome::Refused(_)) => {
                self.pending = None;
                self.revert(cx);
            }
            _ => self.error = Some(UNCONFIRMED),
        }
        cx.notify();
    }

    fn confirmed(&mut self, saved: MemorySettingsSnapshot, cx: &mut Context<Self>) {
        let picked = saved.settings.embedding_descriptor.clone();
        if self
            .saved
            .as_ref()
            .is_none_or(|current| current.revision <= saved.revision)
        {
            self.saved = Some(saved);
        }
        self.draft = self.saved.as_ref().map(|saved| saved.settings.clone());
        self.tell_known(cx);
        self.saved_tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = this.update(cx, |page, cx| {
                page.saved_tick = None;
                cx.notify();
            });
        }));
        if self.wanted.is_some() && self.wanted == picked {
            self.wanted = None;
            self.start_setup(cx);
        }
        if self.reembed_wanted.is_some() && self.reembed_wanted == picked {
            self.reembed_wanted = None;
            if let Some(revision) = self.saved.as_ref().map(|saved| saved.revision) {
                self.reembed(revision, cx);
            }
        }
    }

    /// Takes the saved settings, dropping the change that was refused as stale.
    fn discard(&mut self, cx: &mut Context<Self>) {
        self.conflict = false;
        self.wanted = None;
        self.error = None;
        self.draft = self.saved.as_ref().map(|saved| saved.settings.clone());
        cx.notify();
    }

    fn set_layer(&mut self, agent: bool, on: bool, cx: &mut Context<Self>) {
        self.change(
            |settings| {
                if agent {
                    settings.layers.agent = on;
                } else {
                    settings.layers.file = on;
                }
            },
            cx,
        );
    }

    fn pick_model(&mut self, index: usize, cx: &mut Context<Self>) {
        self.menu = None;
        let selection = match index {
            0 => None,
            index => match self.models.get(index - 1) {
                Some(model) => Some(model.selection.clone()),
                None => return cx.notify(),
            },
        };
        self.change(|settings| settings.agent_model = selection, cx);
    }

    /// On picks a provider's model first; a local one is never downloaded unasked.
    fn set_embeddings(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        self.switched_on = on;
        if !on {
            self.wanted = None;
            self.reembed_wanted = None;
            self.embedding = None;
            self.index_timer = None;
        }
        let first = self
            .descriptors
            .iter()
            .find(|descriptor| descriptor.provider.is_some())
            .cloned();
        self.change(
            move |settings| {
                if !on {
                    settings.embedding_descriptor = None;
                    settings.provider_embedding = None;
                } else if settings.embedding_descriptor.is_none() {
                    if let Some(first) = first {
                        settings.embedding_descriptor = Some(first.id);
                        settings.provider_embedding = first.provider;
                    }
                }
            },
            cx,
        );
    }

    /// Picking a provider's model is the consent to send it memories. A local one that is not
    /// on this machine yet downloads once the pick is saved, or now when it already is.
    fn pick_embedding(&mut self, index: usize, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(descriptor) = self.descriptors.get(index).cloned() else {
            return cx.notify();
        };
        if self.locked() {
            return cx.notify();
        }
        if descriptor.provider.is_none() && !descriptor.ready {
            let saved = self
                .saved
                .as_ref()
                .and_then(|saved| saved.settings.embedding_descriptor.as_ref());
            if saved == Some(&descriptor.id) {
                if !self.downloading(&descriptor.id) {
                    self.start_setup(cx);
                }
                return cx.notify();
            }
            self.wanted = Some(descriptor.id.clone());
        }
        let saved = self
            .saved
            .as_ref()
            .and_then(|saved| saved.settings.embedding_descriptor.as_ref());
        self.reembed_wanted =
            (descriptor.provider.is_none() && descriptor.ready && saved != Some(&descriptor.id))
                .then(|| descriptor.id.clone());
        self.change(
            |settings| {
                settings.provider_embedding = descriptor.provider;
                settings.embedding_descriptor = Some(descriptor.id);
            },
            cx,
        );
    }

    /// The setup of this model, if one was started here.
    fn setup_state(&self, descriptor: &str) -> Option<EmbeddingInitializationState> {
        self.setup
            .as_ref()
            .filter(|setup| setup.descriptor_id == descriptor)
            .map(|setup| setup.state)
    }

    /// Whether the setup of this model was started here and failed.
    fn setup_failed_for(&self, descriptor: &str) -> bool {
        self.setup_failed && self.setup_state(descriptor).is_some()
    }

    fn downloading(&self, descriptor: &str) -> bool {
        matches!(
            self.setup_state(descriptor),
            Some(EmbeddingInitializationState::Accepted | EmbeddingInitializationState::Running)
        )
    }

    /// Downloads the saved local model and embeds what it knows with it.
    fn start_setup(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = &self.saved else {
            return;
        };
        let Some(descriptor_id) = saved.settings.embedding_descriptor.clone() else {
            return;
        };
        let revision = saved.revision;
        let operation = operation_id();
        self.setup_failed = false;
        self.setup = Some(EmbeddingInitialization {
            operation_id: operation.clone(),
            descriptor_id: descriptor_id.clone(),
            state: EmbeddingInitializationState::Accepted,
            download: None,
        });
        let connection = self.session.connection.clone();
        let sent = operation.clone();
        run(
            cx,
            async move {
                connection
                    .initialize_context_embedding(operation, revision, descriptor_id)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |page, result, cx| page.setup_answered(&sent, result.ok(), false, cx),
        );
        cx.notify();
    }

    fn check_setup(&mut self, cx: &mut Context<Self>) {
        let Some(sent) = self.setup.as_ref().map(|setup| setup.operation_id.clone()) else {
            return;
        };
        let connection = self.session.connection.clone();
        let asked = sent.clone();
        run(
            cx,
            async move {
                retry_read(|| connection.inspect_context_embedding(asked.clone()))
                    .await
                    .map_err(|error| error.to_string())
            },
            move |page, result, cx| page.setup_answered(&sent, result.ok(), true, cx),
        );
    }

    /// A check that could not be read is tried again later; a start that was not taken failed.
    fn setup_answered(
        &mut self,
        sent: &str,
        answer: Option<EmbeddingInitialization>,
        checking: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .setup
            .as_ref()
            .is_none_or(|setup| setup.operation_id != sent)
        {
            return;
        }
        match answer.filter(|answer| answer.operation_id == sent) {
            Some(answer) => {
                let state = answer.state;
                self.setup = Some(answer);
                match state {
                    EmbeddingInitializationState::Accepted
                    | EmbeddingInitializationState::Running => self.check_setup_later(cx),
                    EmbeddingInitializationState::Completed => self.reload(cx),
                    EmbeddingInitializationState::Failed
                    | EmbeddingInitializationState::Unknown => self.setup_failed = true,
                }
            }
            None if checking => self.check_setup_later(cx),
            None => self.setup_failed = true,
        }
        cx.notify();
    }

    fn check_setup_later(&mut self, cx: &mut Context<Self>) {
        self.setup_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETUP_CHECK).await;
            let _ = this.update(cx, |page, cx| page.check_setup(cx));
        }));
    }

    /// The line under the page's first section when a save went wrong, with what to do.
    fn status(&self, theme: Theme, cx: &mut Context<Self>) -> Option<Div> {
        let message = self.error?;
        let action = if self.pending.is_some() && self.can_retry {
            Some(
                outline_button("memory-retry", "Retry", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.retry(cx))),
            )
        } else if self.pending.is_some() {
            Some(
                outline_button("memory-check", "Check", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.check(cx))),
            )
        } else if self.conflict {
            Some(
                outline_button("memory-discard", "Discard changes", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.discard(cx))),
            )
        } else {
            None
        };
        Some(
            div()
                .mt(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(alert(message.into(), theme))
                .children(action),
        )
    }

    fn layers(&self, settings: &MemorySettings, theme: Theme, cx: &mut Context<Self>) -> Div {
        let layer = |agent: bool, on: bool, last: bool, cx: &mut Context<Self>| {
            let (id, icon, title, hint) = if agent {
                ("memory-agent", icons::KIT_BRAIN, "Memory agent", AGENT_HINT)
            } else {
                (
                    "memory-folder",
                    icons::KIT_FOLDER,
                    "Memory folder",
                    FOLDER_HINT,
                )
            };
            row(theme, last)
                .child(row_icon(icon, theme))
                .child(row_text(title, hint, theme))
                .child(switch(id, on, theme).on_click(
                    cx.listener(move |page, _: &ClickEvent, _, cx| page.set_layer(agent, !on, cx)),
                ))
        };
        card(theme)
            .child(layer(false, settings.layers.file, false, cx))
            .child(layer(true, settings.layers.agent, true, cx))
    }

    fn model_picker(&self, settings: &MemorySettings, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut labels: Vec<SharedString> = vec![DEFAULT_MEMORY_MODEL_LABEL.into()];
        labels.extend(self.models.iter().map(|model| model.label.clone()));
        let mut selected = match &settings.agent_model {
            None => Some(0),
            Some(selection) => self
                .models
                .iter()
                .position(|model| &model.selection == selection)
                .map(|index| index + 1),
        };
        let mut unavailable = None;
        if selected.is_none() {
            let name = agent_model_name(settings, None);
            selected = Some(labels.len());
            unavailable = selected;
            labels.push(format!("{name} · not available").into());
        }
        let picker = select_with_hint(
            "memory-model",
            CONTROL,
            &labels,
            selected,
            self.menu == Some("model"),
            self.locked(),
            "Choose a model",
            unavailable,
            SelectMenu::Floating,
            theme,
            cx,
            |page, open, cx| {
                page.menu = open.then_some("model");
                cx.notify();
            },
            move |page, index, cx| {
                if unavailable != Some(index) {
                    page.pick_model(index, cx);
                }
            },
        );
        row(theme, false)
            .child(row_icon(icons::KIT_BRAIN, theme))
            .child(row_text("Model", MODEL_HINT, theme))
            .child(picker)
    }

    fn embeddings(&self, settings: &MemorySettings, theme: Theme, cx: &mut Context<Self>) -> Div {
        let picked = settings.embedding_descriptor.as_deref();
        let on = picked.is_some() || self.switched_on;
        let choice = picked.and_then(|id| {
            self.descriptors
                .iter()
                .find(|descriptor| descriptor.id == id)
        });
        let state = picked.and_then(|id| self.setup_state(id));
        let downloading = picked.is_some_and(|id| self.downloading(id));
        let failed = picked.is_some_and(|id| self.setup_failed_for(id));
        let ready = choice
            .is_some_and(|descriptor| descriptor.ready || descriptor.provider.is_some())
            || state == Some(EmbeddingInitializationState::Completed);
        let meta = if !on {
            "Off: searches memories by their words".to_owned()
        } else if picked.is_none() {
            "Needs an embedding model".to_owned()
        } else if !ready {
            "Searches by words until the model is downloaded".to_owned()
        } else if let Some(percent) = self.embedding {
            format!("Embedding what it knows {percent}%")
        } else {
            "Searches memories by meaning".to_owned()
        };
        let toggle = row(theme, !on)
            .child(row_icon(icons::KIT_SEARCH, theme))
            .child(row_text("Embeddings", meta, theme))
            .child(switch("memory-embeddings", on, theme).on_click(
                cx.listener(move |page, _: &ClickEvent, _, cx| page.toggle_embeddings(!on, cx)),
            ));
        let card = card(theme)
            .child(self.model_picker(settings, theme, cx))
            .child(toggle);
        if !on {
            return card;
        }
        let model_meta = if downloading {
            embed::download_words(
                self.setup
                    .as_ref()
                    .and_then(|setup| setup.download.as_ref()),
            )
        } else if failed {
            "Couldn't download it".to_owned()
        } else if choice.is_some_and(|descriptor| descriptor.provider.is_none()) {
            "Runs on this machine".to_owned()
        } else {
            String::new()
        };
        let mut labels: Vec<SharedString> = self
            .descriptors
            .iter()
            .map(|descriptor| format!("{} · {}", descriptor.label, descriptor.source).into())
            .collect();
        let mut selected = picked.and_then(|id| {
            self.descriptors
                .iter()
                .position(|descriptor| descriptor.id == id)
        });
        let mut unavailable = None;
        if picked.is_some() && selected.is_none() {
            selected = Some(labels.len());
            unavailable = selected;
            labels.push("Saved model · not available".into());
        }
        let picker = select_with_hint(
            "memory-embedding",
            CONTROL,
            &labels,
            selected,
            self.menu == Some("embedding"),
            self.locked(),
            "Choose a model",
            unavailable,
            SelectMenu::Floating,
            theme,
            cx,
            |page, open, cx| {
                page.menu = open.then_some("embedding");
                cx.notify();
            },
            move |page, index, cx| {
                if unavailable != Some(index) {
                    page.pick_embedding(index, cx);
                }
            },
        );
        card.child(
            row(theme, true)
                .child(row_icon(icons::KIT_LAYERS, theme))
                .child(row_text("Embedding model", model_meta, theme))
                .child(picker),
        )
    }
}

impl Render for ContextMemoryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let page = div().mt(-px(24.)).flex().flex_col();
        let Some(settings) = self.draft.clone() else {
            if !self.load_failed {
                return page;
            }
            let failure = card(theme).child(
                div()
                    .p(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(alert(LOAD_FAILED.into(), theme))
                    .child(
                        outline_button("memory-load-retry", "Retry", theme)
                            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.reload(cx))),
                    ),
            );
            return page.child(section("How agents remember", failure));
        };
        let saved = self.saved_tick.is_some().then(|| saved_tick(theme));
        let remember = div()
            .flex()
            .flex_col()
            .child(self.layers(&settings, theme, cx))
            .child(
                note("Each bot sets its own on its page.", theme)
                    .mt(px(8.))
                    .mx(px(2.)),
            )
            .children(self.status(theme, cx));
        let on = settings.embedding_descriptor.is_some() || self.switched_on;
        let setup_failed = on
            && settings
                .embedding_descriptor
                .as_deref()
                .is_some_and(|id| self.setup_failed_for(id));
        let agent = div()
            .flex()
            .flex_col()
            .child(self.embeddings(&settings, theme, cx))
            .when(setup_failed, |agent| {
                agent.child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(alert(SETUP_FAILED.into(), theme))
                        .child(
                            outline_button("memory-setup-retry", "Try again", theme).on_click(
                                cx.listener(|page, _: &ClickEvent, _, cx| page.start_setup(cx)),
                            ),
                        ),
                )
            });
        // The page starts 24 higher; the first section sits where every settings page starts.
        page.child(titled("How agents remember", saved, remember).mt(px(24.)))
            .child(section("Memory agent", agent))
            .child(self.known.clone())
            .children(self.ask_dialog(theme, window, cx))
    }
}
