//! Actual run hierarchy and observations. View closure never stops a worker.
use crate::tui::theme;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use kanto_client::connection::{
    ClientError, ClientSession, Reply, RunEvents, RuntimeConnection, Subscription,
};
use kanto_contracts::runs::{
    workers::{Worker, WorkerTree},
    AgentEvent, AgentRunInspection, RunLifecycleState, SequencedAgentEvent,
};
use kanto_frontend_shared::conversations::{
    ending::{ending_from_event, RunEnding},
    run_projection::{child_display_name, MessageRole, RunProjection},
};
use ratatui::{layout::Rect, text::Line, widgets::Paragraph, Frame};

mod view;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
pub(crate) use view::render;

#[derive(Clone, Debug)]
pub(crate) struct RunNode {
    pub run_id: String,
    pub parent_run_id: Option<String>,
    root_run_id: String,
    /// None means discovered in an event, awaiting authorized snapshot/inspection.
    pub worker: Option<Worker>,
    child_label: Option<(String, String)>,
    pub inspection: Option<AgentRunInspection>,
    started_at: Option<i64>,
    ended_at: Option<i64>,
    pub cursor: i64,
    pub snapshot_floor: i64,
    pub ending: Option<RunEnding>,
    failure: Option<String>,
    follow_error: Option<&'static str>,
    watching: bool,
    pub reports: BTreeMap<i64, String>,
    /// Only public text actually received through this run's authorized feed.
    pub projection: RunProjection,
    pub stop: Option<StopState>,
}
impl RunNode {
    fn status(&self) -> Option<RunLifecycleState> {
        let roster = self.worker.as_ref().map(|worker| worker.status);
        let inspected = self.inspection.as_ref().map(|inspection| inspection.status);
        roster
            .filter(|status| !status.is_active())
            .or_else(|| inspected.filter(|status| !status.is_active()))
            .or_else(|| roster.filter(|status| *status == RunLifecycleState::Cancelling))
            .or(inspected)
            .or(roster)
    }

    fn settled(&self) -> bool {
        self.ending.is_some_and(RunEnding::is_durable)
            || self.status().is_some_and(|status| !status.is_active())
    }

    pub(in crate::tui) fn status_label(&self) -> &'static str {
        view::status(self)
    }

    fn public_source(&self, tools: bool) -> String {
        let mut source = String::new();
        for message in &self.projection.messages {
            let label = match message.role {
                MessageRole::Assistant => "Answer",
                MessageRole::Thinking => "Thinking",
                MessageRole::Tool => "Tool",
            };
            if message.tool.is_some() && !tools {
                continue;
            }
            source.push_str(&format!("\n{label}\n"));
            if let Some(tool) = &message.tool {
                source.push_str(&format!("{}\n{}\n", tool.name, tool.arguments_json));
            }
            source.push_str(&message.content);
            source.push('\n');
        }
        source
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StopState {
    Pending(u64),
    Received,
    Unknown(String),
    Failed(String),
}
pub(crate) enum SubagentIntent {
    Refresh,
    Inspect(String),
    Updates(String),
    Stop(String),
    OpenChat(i64),
    Copy(String),
}
pub(crate) struct SubagentsPane<C> {
    session: ClientSession<C>,
    epoch: Arc<()>,
    chat_id: i64,
    expected_root: Option<String>,
    serial: u64,
    latest_refresh: u64,
    feeds: BTreeMap<String, u64>,
    readers: BTreeMap<String, tokio::sync::watch::Sender<()>>,
    pub detail_run: Option<String>,
    pub detail_top: usize,
    pub left: usize,
    pub root_run_id: Option<String>,
    pub nodes: BTreeMap<String, RunNode>,
    pub selected: usize,
    pub top: usize,
    pub more: bool,
    pub error: Option<String>,
    roster_loaded: bool,
    refresh_failed: bool,
    pub diagnostics: bool,
    stop_confirmation: Option<Identity>,
    pub composer_prefix: Option<crate::tui::prompt::AgentPick>,
}
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    run_id: String,
    chat_id: Option<i64>,
    parent_run_id: Option<String>,
    root_run_id: String,
}
enum RequestKind {
    Refresh,
    Updates {
        identity: Identity,
        cursor: i64,
        opening: bool,
        closed: tokio::sync::watch::Receiver<()>,
    },
    Stop(Identity, bool),
}
pub(crate) struct SubagentRequest<C> {
    id: u64,
    session: ClientSession<C>,
    epoch: Arc<()>,
    chat_id: i64,
    kind: RequestKind,
}
enum CompletionKind<E> {
    Refresh(Reply<WorkerTree>),
    Updates {
        identity: Identity,
        opening: bool,
        closed: tokio::sync::watch::Receiver<()>,
        reply: Reply<(AgentRunInspection, Result<Subscription<E>, ClientError>)>,
    },
    Stop {
        identity: Identity,
        uncertain: bool,
        reply: Reply<()>,
        inspection: Option<AgentRunInspection>,
    },
}
pub(crate) struct SubagentCompletion<E> {
    id: u64,
    epoch: Arc<()>,
    chat_id: i64,
    kind: CompletionKind<E>,
}
pub(crate) struct RunFeed<E, C> {
    session: ClientSession<C>,
    epoch: Arc<()>,
    generation: u64,
    run_id: String,
    subscription: Subscription<E>,
    closed: tokio::sync::watch::Receiver<()>,
    retried: bool,
}
pub(crate) struct RunUpdate {
    epoch: Arc<()>,
    generation: u64,
    run_id: String,
    reply: Reply<Option<SequencedAgentEvent>>,
}
impl<E: RunEvents, C> RunFeed<E, C> {
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub async fn next(&mut self) -> RunUpdate {
        let reply = tokio::select! {
            biased;
            _ = self.closed.changed() => self.session.reply(Err(ClientError::StaleContext)),
            reply = self.subscription.next() => reply,
        };
        RunUpdate {
            epoch: self.epoch.clone(),
            generation: self.generation,
            run_id: self.run_id.clone(),
            reply,
        }
    }
}

impl<C: RuntimeConnection> RunFeed<C::Events, C> {
    pub fn recovered(&mut self) {
        self.retried = false;
    }

    pub async fn reconnect(&mut self, cursor: i64) -> bool {
        if std::mem::replace(&mut self.retried, true) {
            return false;
        }
        tokio::select! {
            biased;
            _ = self.closed.changed() => false,
            reply = async {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                self.session.subscribe_run(&self.run_id, cursor).await
            } => {
                if let Ok(subscription) = reply.into_current(&self.session) {
                    self.subscription = subscription;
                    true
                } else { false }
            }
        }
    }
}

pub(crate) async fn execute<C: RuntimeConnection>(
    request: SubagentRequest<C>,
) -> SubagentCompletion<C::Events> {
    let kind = match request.kind {
        RequestKind::Refresh => {
            let read = || request.session.connection().workers(request.chat_id);
            let result = match read().await {
                Err(error) if !error.definitely_rejected() => {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    read().await
                }
                result => result,
            };
            CompletionKind::Refresh(request.session.reply(result))
        }
        RequestKind::Stop(identity, was_uncertain) => {
            let read = || async {
                let inspection = request
                    .session
                    .inspect_run(&identity.run_id)
                    .await
                    .into_current(&request.session)?
                    .ok_or(ClientError::InvalidResponse)?;
                validate_inspection(&identity, &inspection)?;
                Ok::<_, ClientError>(inspection)
            };
            let mut inspection = None;
            let mut uncertain = was_uncertain;
            let result = async {
                let preflight = read().await?;
                let active = preflight.status.is_active();
                inspection = Some(preflight);
                if !active {
                    return Ok(());
                }
                let result = request
                    .session
                    .cancel_run(&identity.run_id)
                    .await
                    .into_current(&request.session);
                if result
                    .as_ref()
                    .err()
                    .is_some_and(|error| !stop_refused(error))
                {
                    uncertain = true;
                    let mut observed = read().await;
                    if observed
                        .as_ref()
                        .err()
                        .is_some_and(|error| !error.definitely_rejected())
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                        observed = read().await;
                    }
                    if let Ok(observed) = observed {
                        inspection = Some(observed);
                    }
                }
                result
            }
            .await;
            CompletionKind::Stop {
                identity,
                uncertain,
                reply: request.session.reply(result),
                inspection,
            }
        }
        RequestKind::Updates {
            identity,
            cursor,
            opening,
            mut closed,
        } => {
            let read = || async {
                let inspection = request
                    .session
                    .inspect_run(&identity.run_id)
                    .await
                    .into_current(&request.session)?
                    .ok_or(ClientError::InvalidResponse)?;
                validate_inspection(&identity, &inspection)?;
                if cursor > inspection.last_sequence {
                    return Err(ClientError::InvalidResponse);
                }
                Ok::<_, ClientError>(inspection)
            };
            // Replay from our actual applied cursor, not the snapshot's sequence:
            // the snapshot does not contain the answer or reports.
            let subscribe = || async {
                request
                    .session
                    .subscribe_run(&identity.run_id, cursor)
                    .await
                    .into_current(&request.session)
            };
            let result = tokio::select! {
                biased;
                _ = closed.changed() => Err(ClientError::StaleContext),
                result = async {
                    let inspection = match read().await {
                        Err(error) if !error.definitely_rejected() => {
                            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                            read().await
                        }
                        result => result,
                    }?;
                    let replay = match subscribe().await {
                        Err(error) if !error.definitely_rejected() => {
                            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                            subscribe().await
                        }
                        result => result,
                    };
                    Ok((inspection, replay))
                } => result,
            };
            CompletionKind::Updates {
                identity,
                opening,
                closed,
                reply: request.session.reply(result),
            }
        }
    };
    SubagentCompletion {
        id: request.id,
        epoch: request.epoch,
        chat_id: request.chat_id,
        kind,
    }
}
fn stop_refused(error: &ClientError) -> bool {
    *error != ClientError::StaleContext
        && (error.definitely_rejected() || *error == ClientError::Conflict)
}
fn validate_inspection(
    identity: &Identity,
    inspection: &AgentRunInspection,
) -> Result<(), ClientError> {
    if inspection.run_id != identity.run_id
        || inspection.chat_id <= 0
        || identity
            .chat_id
            .is_some_and(|chat| inspection.chat_id != chat)
        || inspection.parent_run_id != identity.parent_run_id
        || inspection.root_run_id != identity.root_run_id
        || inspection.last_sequence < 0
        || inspection.depth < 0
        || inspection.attempt < 0
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(())
}
fn node(run_id: String, parent_run_id: Option<String>, root_run_id: String) -> RunNode {
    RunNode {
        run_id,
        parent_run_id,
        root_run_id,
        worker: None,
        child_label: None,
        inspection: None,
        started_at: None,
        ended_at: None,
        cursor: 0,
        snapshot_floor: 0,
        ending: None,
        failure: None,
        follow_error: None,
        watching: false,
        reports: BTreeMap::new(),
        projection: RunProjection::new(0),
        stop: None,
    }
}
impl<C: Clone> SubagentsPane<C> {
    pub fn new(
        session: ClientSession<C>,
        chat_id: i64,
        expected_root: Option<String>,
    ) -> Result<Self, ClientError> {
        if chat_id <= 0
            || session.context().runtime_id.is_empty()
            || session.context().principal_id.is_empty()
            || expected_root.as_ref().is_some_and(|id| id.is_empty())
        {
            return Err(ClientError::InvalidRequest);
        }
        Ok(Self {
            session,
            epoch: Arc::new(()),
            chat_id,
            expected_root,
            serial: 0,
            latest_refresh: 0,
            feeds: BTreeMap::new(),
            readers: BTreeMap::new(),
            detail_run: None,
            detail_top: 0,
            left: 0,
            root_run_id: None,
            nodes: BTreeMap::new(),
            selected: 0,
            top: 0,
            more: false,
            error: None,
            roster_loaded: false,
            refresh_failed: false,
            diagnostics: false,
            stop_confirmation: None,
            composer_prefix: None,
        })
    }
    /// Only backend-observed workers can become conversation targets. Their
    /// own root may be an earlier turn in the same chat.
    pub fn chat_targets(&self) -> Option<(i64, Vec<i64>)> {
        let root = self.nodes.get(self.root_run_id.as_ref()?)?;
        if root.parent_run_id.is_some() {
            return None;
        }
        let main = root
            .worker
            .as_ref()
            .map(|worker| worker.chat_id)
            .or_else(|| root.inspection.as_ref().map(|run| run.chat_id))
            .filter(|&chat| chat > 0)?;
        let mut children = Vec::new();
        for (id, _, _) in self.rows() {
            let Some(worker) = self.nodes[&id].worker.as_ref() else {
                continue;
            };
            let worker_root = self
                .nodes
                .get(&worker.root_run_id)
                .and_then(|node| node.worker.as_ref());
            if worker.depth > 0
                && worker.parent_run_id.is_some()
                && worker_root.is_none_or(|root| root.chat_id == main)
                && worker.chat_id != main
                && !children.contains(&worker.chat_id)
            {
                children.push(worker.chat_id);
            }
        }
        Some((main, children))
    }
    pub fn observes_chat(&self, chat_id: i64) -> bool {
        self.chat_id == chat_id
            || self.nodes.values().any(|run| {
                run.worker
                    .as_ref()
                    .is_some_and(|worker| worker.chat_id == chat_id)
                    || run
                        .inspection
                        .as_ref()
                        .is_some_and(|run| run.chat_id == chat_id)
            })
    }

    pub fn retry_cursor(&self, id: &str) -> Option<i64> {
        let run = self.nodes.get(id)?;
        // A terminal roster row does not prove the last replay frames arrived.
        let drained = run.ending.is_some_and(RunEnding::is_durable)
            || run.inspection.as_ref().is_some_and(|inspection| {
                !inspection.status.is_active() && run.cursor >= inspection.last_sequence
            });
        (!drained).then_some(run.cursor)
    }

    pub fn end_feed<E>(&mut self, feed: &RunFeed<E, C>, failed: bool) {
        if !Arc::ptr_eq(&self.epoch, &feed.epoch)
            || self.feeds.get(&feed.run_id) != Some(&feed.generation)
        {
            return;
        }
        self.feeds.remove(&feed.run_id);
        self.readers.remove(&feed.run_id);
        if let Some(run) = self.nodes.get_mut(&feed.run_id) {
            run.watching = false;
            if failed {
                run.follow_error = Some("Updates stopped. Press u to retry.");
            }
        }
    }

    pub fn can_retire(&self) -> bool {
        self.nodes.values().all(|run| {
            // Child events can replay old workers omitted from the roster.
            // Only a roster or inspection can establish a live worker.
            (run.status().is_none() || run.settled())
                && !matches!(
                    run.stop,
                    Some(StopState::Pending(_) | StopState::Unknown(_))
                )
        })
    }
    pub fn is_current(&self, current: &ClientSession<C>) -> bool {
        self.session.reply(Ok(())).into_current(current).is_ok()
    }
    fn request(&mut self, kind: RequestKind) -> SubagentRequest<C> {
        self.serial += 1;
        SubagentRequest {
            id: self.serial,
            session: self.session.clone(),
            epoch: self.epoch.clone(),
            chat_id: self.chat_id,
            kind,
        }
    }
    pub fn begin_refresh(&mut self) -> SubagentRequest<C> {
        let request = self.request(RequestKind::Refresh);
        self.latest_refresh = request.id;
        request
    }
    fn identity(&self, id: &str) -> Result<Identity, ClientError> {
        let node = self.nodes.get(id).ok_or(ClientError::InvalidRequest)?;
        let chat_id = node
            .worker
            .as_ref()
            .map(|w| w.chat_id)
            .or_else(|| node.inspection.as_ref().map(|i| i.chat_id));
        Ok(Identity {
            run_id: id.into(),
            chat_id,
            parent_run_id: node.parent_run_id.clone(),
            root_run_id: node.root_run_id.clone(),
        })
    }
    pub fn begin_inspect(&mut self, id: &str) -> Result<Option<SubagentRequest<C>>, ClientError> {
        let identity = self.identity(id)?;
        if self.detail_run.as_deref() != Some(id) {
            self.detail_top = 0;
            self.left = 0;
        }
        self.detail_run = Some(id.into());
        if self.feeds.contains_key(id) {
            self.error = None;
            return Ok(None);
        }
        Ok(Some(self.follow(identity, true)))
    }
    pub fn begin_updates(&mut self, id: &str) -> Result<SubagentRequest<C>, ClientError> {
        let identity = self.identity(id)?;
        Ok(self.follow(identity, false))
    }
    fn follow(&mut self, identity: Identity, opening: bool) -> SubagentRequest<C> {
        let id = identity.run_id.clone();
        let run = self
            .nodes
            .get_mut(&id)
            .expect("follow captures an existing node");
        let cursor = run.cursor;
        run.watching = false;
        let (sender, closed) = tokio::sync::watch::channel(());
        let request = self.request(RequestKind::Updates {
            identity,
            cursor,
            opening,
            closed,
        });
        self.feeds.insert(id.clone(), request.id);
        // Dropping the previous sender cancels both setup and reads.
        self.readers.insert(id, sender);
        request
    }
    pub fn begin_stop(&mut self, id: &str) -> Result<SubagentRequest<C>, ClientError> {
        let identity = self.identity(id)?;
        let run = &self.nodes[id];
        if identity.chat_id.is_none() {
            return Err(ClientError::StaleContext);
        }
        if matches!(run.stop, Some(StopState::Pending(_) | StopState::Received)) {
            return Err(ClientError::Conflict);
        }
        if run.settled() {
            return Err(ClientError::InvalidRequest);
        }
        let was_uncertain = matches!(run.stop, Some(StopState::Unknown(_)));
        let request = self.request(RequestKind::Stop(identity, was_uncertain));
        self.nodes.get_mut(id).unwrap().stop = Some(StopState::Pending(request.id));
        Ok(request)
    }
    pub fn redirect_unavailable(&self) -> &'static str {
        "Redirecting workers isn't available yet."
    }
    pub fn resume_unavailable(&self) -> &'static str {
        "Resuming isn't available. Open the subagent's chat instead."
    }
    pub fn accept<E>(
        &mut self,
        current: &ClientSession<C>,
        completion: SubagentCompletion<E>,
    ) -> Result<Option<RunFeed<E, C>>, ClientError> {
        if !self.is_current(current)
            || !Arc::ptr_eq(&self.epoch, &completion.epoch)
            || self.chat_id != completion.chat_id
        {
            return Err(ClientError::StaleContext);
        }
        match completion.kind {
            CompletionKind::Refresh(reply) => {
                if completion.id != self.latest_refresh {
                    return Err(ClientError::StaleContext);
                }
                let result = reply
                    .into_current(current)
                    .and_then(|tree| self.install_tree(tree));
                if result.is_err() {
                    self.refresh_failed = true;
                }
                result?;
            }
            CompletionKind::Updates {
                identity,
                opening,
                closed,
                reply,
            } => {
                if self.feeds.get(&identity.run_id) != Some(&completion.id) {
                    return Err(ClientError::StaleContext);
                }
                let mut inspected = false;
                let result = reply
                    .into_current(current)
                    .and_then(|(inspection, replay)| {
                        self.install_inspection(inspection)?;
                        inspected = true;
                        self.error = None;
                        replay
                    });
                let subscription = match result {
                    Ok(subscription) => subscription,
                    Err(error) => {
                        self.feeds.remove(&identity.run_id);
                        self.readers.remove(&identity.run_id);
                        let message = if opening && !inspected {
                            "Couldn't open the worker. Press u to retry."
                        } else {
                            "Couldn't follow the worker. Press u to retry."
                        };
                        if let Some(run) = self.nodes.get_mut(&identity.run_id) {
                            run.follow_error = Some(message);
                        }
                        return Err(error);
                    }
                };
                let run = self
                    .nodes
                    .get_mut(&identity.run_id)
                    .ok_or(ClientError::StaleContext)?;
                run.follow_error = None;
                run.watching = true;
                return Ok(Some(RunFeed {
                    session: self.session.clone(),
                    epoch: self.epoch.clone(),
                    generation: completion.id,
                    closed,
                    run_id: identity.run_id,
                    subscription,
                    retried: false,
                }));
            }
            CompletionKind::Stop {
                identity,
                uncertain,
                reply,
                inspection,
            } => {
                let run = self
                    .nodes
                    .get_mut(&identity.run_id)
                    .ok_or(ClientError::StaleContext)?;
                if run.stop != Some(StopState::Pending(completion.id)) {
                    return Err(ClientError::StaleContext);
                }
                run.stop = Some(match reply.into_current(current) {
                    Ok(()) => StopState::Received, // cancellation request, NOT physical settlement
                    Err(error) if uncertain => StopState::Unknown(error.to_string()),
                    Err(error) => StopState::Failed(error.to_string()),
                });
                if let Some(inspection) = inspection {
                    self.install_inspection(inspection)?;
                }
            }
        }
        Ok(None)
    }
    fn install_tree(&mut self, tree: WorkerTree) -> Result<(), ClientError> {
        if tree.workers.len() > 256
            || self
                .expected_root
                .as_ref()
                .is_some_and(|root| tree.root_run_id.as_ref() != Some(root))
        {
            return Err(ClientError::InvalidResponse);
        }
        let mut seen = BTreeSet::new();
        for worker in &tree.workers {
            if worker.run_id.is_empty()
                || worker.root_run_id.is_empty()
                || worker.chat_id <= 0
                || worker.depth < 0
                || !seen.insert(&worker.run_id)
                || worker.parent_run_id.as_ref() == Some(&worker.run_id)
            {
                return Err(ClientError::InvalidResponse);
            }
            if worker.parent_run_id.is_none()
                && worker.chat_id != self.chat_id
                && tree.root_run_id.as_ref() != Some(&worker.run_id)
            {
                return Err(ClientError::InvalidResponse);
            }
            if let Some(existing) = self.nodes.get(&worker.run_id) {
                if existing.parent_run_id != worker.parent_run_id
                    || existing.root_run_id != worker.root_run_id
                {
                    return Err(ClientError::InvalidResponse);
                }
            }
        }
        if !tree.workers.is_empty()
            && self.expected_root.is_none()
            && !tree.workers.iter().any(|w| w.chat_id == self.chat_id)
        {
            return Err(ClientError::InvalidResponse);
        }
        // Refresh is chat-scoped unless explicitly pinned. Old controls keep
        // their run identities, but superseded reads/feeds cannot change the new tree.
        if self.root_run_id.is_some() && self.root_run_id != tree.root_run_id {
            self.composer_prefix = None;
            self.nodes.retain(|_, node| {
                matches!(
                    node.stop,
                    Some(StopState::Pending(_) | StopState::Unknown(_))
                )
            });
            self.feeds.clear();
            self.readers.clear();
            self.detail_run = None;
            for run in self.nodes.values_mut() {
                run.follow_error = None;
                run.watching = false;
            }
            self.stop_confirmation = None;
            self.selected = 0;
            self.top = 0;
        }
        // A partial snapshot of the same root cannot erase observed children.
        let selected_id = self.rows().get(self.selected).map(|(id, _, _)| id.clone());
        self.root_run_id = tree.root_run_id;
        self.more = tree.more;
        for worker in tree.workers {
            let entry = self.nodes.entry(worker.run_id.clone()).or_insert_with(|| {
                node(
                    worker.run_id.clone(),
                    worker.parent_run_id.clone(),
                    worker.root_run_id.clone(),
                )
            });
            if !worker.status.is_active() {
                entry.stop = None;
            }
            // Lifecycle invalidations refresh this roster. Replay carries no
            // timestamps and must not wait on unrelated history.
            entry.started_at = entry.started_at.or(worker.started_at);
            entry.ended_at = entry.ended_at.or(worker.ended_at);
            entry.worker = Some(worker);
        }
        if let Some(id) = selected_id {
            if let Some(index) = self.rows().iter().position(|(row, _, _)| row == &id) {
                self.selected = index;
            }
        }
        self.roster_loaded = true;
        self.refresh_failed = false;
        self.error = None;
        Ok(())
    }
    fn install_inspection(&mut self, inspection: AgentRunInspection) -> Result<(), ClientError> {
        let run = self
            .nodes
            .get_mut(&inspection.run_id)
            .ok_or(ClientError::InvalidResponse)?;
        if run.root_run_id != inspection.root_run_id
            || run.parent_run_id != inspection.parent_run_id
            || run
                .worker
                .as_ref()
                .is_some_and(|w| w.chat_id != inspection.chat_id)
        {
            return Err(ClientError::InvalidResponse);
        }
        if inspection.last_sequence < run.snapshot_floor || inspection.last_sequence < run.cursor {
            return Ok(()); // Newer metadata does not invalidate the read or opening intent.
        }
        if !inspection.status.is_active() {
            run.stop = None;
        }
        run.snapshot_floor = inspection.last_sequence;
        run.inspection = Some(inspection);
        Ok(())
    }
    /// Returns false on duplicate replay. Gaps keep their last applied cursor and request a fresh snapshot/reconnect.
    pub fn accept_update(
        &mut self,
        current: &ClientSession<C>,
        update: RunUpdate,
    ) -> Result<bool, ClientError> {
        if !self.is_current(current)
            || !Arc::ptr_eq(&self.epoch, &update.epoch)
            || self.feeds.get(&update.run_id) != Some(&update.generation)
        {
            return Err(ClientError::StaleContext);
        }
        let event = match update.reply.into_current(current) {
            Ok(Some(event)) => event,
            Ok(None) => {
                return Ok(false);
            }
            Err(error) => {
                return Err(error);
            }
        };
        let child = match &event.event {
            AgentEvent::ChildRunStarted { run_id, .. }
            | AgentEvent::ChildRunProgress { run_id, .. }
            | AgentEvent::ChildRunCompleted { run_id, .. } => Some(run_id.clone()),
            _ => None,
        };
        if child.as_ref().is_some_and(|id| {
            id.is_empty()
                || id == &update.run_id
                || matches!(&event.event, AgentEvent::ChildRunStarted { depth, .. } if *depth < 0)
                || self
                    .nodes
                    .get(id)
                    .is_some_and(|n| n.parent_run_id.as_deref() != Some(update.run_id.as_str()))
        }) {
            return Err(ClientError::InvalidResponse);
        }
        let run = self
            .nodes
            .get_mut(&update.run_id)
            .ok_or(ClientError::InvalidResponse)?;
        if let AgentEvent::RunStarted { parent_run_id, .. } = &event.event {
            if parent_run_id != &run.parent_run_id {
                return Err(ClientError::InvalidResponse);
            }
        }
        if event.sequence <= run.cursor {
            return Ok(false);
        }
        if event.sequence != run.cursor + 1 {
            return Err(ClientError::InvalidResponse);
        }
        if let AgentEvent::RunFailed { message, .. } = &event.event {
            run.failure = Some(message.clone());
        }
        if event.sequence > run.snapshot_floor && run.ending.is_none() {
            run.ending = ending_from_event(&event.event); // shared terminal truth; Done never settles
            if run.ending.is_some_and(RunEnding::is_durable) {
                run.stop = None;
            }
        }
        run.projection.apply(&event.event);
        if let AgentEvent::ChildRunCompleted { summary, .. } = &event.event {
            run.reports.insert(event.sequence, summary.clone());
        }
        run.cursor = event.sequence;
        // The SOURCE stream is the actual parent. Never attach a child to whichever root is selected.
        if let Some(child) = child {
            let root = run.root_run_id.clone();
            let selected_id = self.rows().get(self.selected).map(|(id, _, _)| id.clone());
            let node = self
                .nodes
                .entry(child.clone())
                .or_insert_with(|| node(child, Some(update.run_id), root));
            if let AgentEvent::ChildRunStarted {
                agent_name: name,
                task,
                ..
            } = &event.event
            {
                node.child_label = Some((child_display_name(name).to_owned(), task.clone()));
            }
            if let Some(id) = selected_id {
                if let Some(index) = self.rows().iter().position(|(row, _, _)| row == &id) {
                    self.selected = index;
                }
            }
        }
        Ok(true)
    }
    pub fn rows(&self) -> Vec<(String, usize, bool)> {
        let mut children: BTreeMap<Option<&str>, Vec<&str>> = BTreeMap::new();
        for node in self.nodes.values() {
            children
                .entry(node.parent_run_id.as_deref())
                .or_default()
                .push(&node.run_id);
        }
        let mut output = Vec::with_capacity(self.nodes.len());
        let mut seen = BTreeSet::new();
        let mut stack = Vec::new();
        if let Some(roots) = children.get(&None) {
            stack.extend(roots.iter().rev().map(|&id| (id, 0usize)));
        }
        while let Some((id, depth)) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            output.push((id.to_owned(), depth.min(16), false));
            if let Some(branch) = children.get(&Some(id)) {
                stack.extend(branch.iter().rev().map(|&id| (id, depth + 1)));
            }
        }
        for id in self.nodes.keys().filter(|id| !seen.contains(id.as_str())) {
            output.push((id.clone(), 0, true));
        }
        output
    }
    pub fn detail_source(&self, id: &str) -> Option<String> {
        self.worker_source(id, true, true)
    }
    fn arm_stop(&mut self, id: &str) {
        if self.nodes.get(id).is_some_and(|run| {
            matches!(run.stop, Some(StopState::Pending(_) | StopState::Received)) || run.settled()
        }) {
            return;
        }
        match self.identity(id) {
            Ok(identity) if identity.chat_id.is_some() => self.stop_confirmation = Some(identity),
            _ => self.error = Some("Open this worker before stopping it.".into()),
        }
    }
    pub fn input_is_modal(&self) -> bool {
        self.stop_confirmation.is_some()
    }
    pub fn handle_key(&mut self, key: KeyEvent) -> Option<SubagentIntent> {
        if key.kind == KeyEventKind::Release
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        if let Some(capture) = self.stop_confirmation.clone() {
            if key.kind != KeyEventKind::Press {
                return None;
            }
            self.stop_confirmation = None;
            if key.code == KeyCode::Char('y') {
                if self.identity(&capture.run_id).ok().as_ref() == Some(&capture) {
                    return Some(SubagentIntent::Stop(capture.run_id));
                }
                self.error = Some("This worker changed. Open it again before stopping.".into());
            }
            return None;
        }
        if key.code == KeyCode::Char('v') {
            self.diagnostics = !self.diagnostics;
            self.detail_top = 0;
            self.left = 0;
            if self.detail_run.is_none() {
                self.detail_run = self.rows().get(self.selected).map(|(id, _, _)| id.clone());
            }
            return None;
        }
        if let Some(id) = self.detail_run.clone() {
            let length = self.visible_source(&id).lines().count();
            match key.code {
                KeyCode::Esc => {
                    self.detail_run = None;
                    self.diagnostics = false;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.detail_top = self
                        .detail_top
                        .saturating_add(1)
                        .min(length.saturating_sub(1))
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.detail_top = self.detail_top.saturating_sub(1)
                }
                KeyCode::PageDown => {
                    self.detail_top = self
                        .detail_top
                        .saturating_add(20)
                        .min(length.saturating_sub(1))
                }
                KeyCode::PageUp => self.detail_top = self.detail_top.saturating_sub(20),
                KeyCode::Home => self.detail_top = 0,
                KeyCode::End => self.detail_top = length.saturating_sub(1),
                KeyCode::Left | KeyCode::Char('h') => self.left = self.left.saturating_sub(8),
                KeyCode::Right | KeyCode::Char('l') => self.left = self.left.saturating_add(8),
                KeyCode::Char('y') => return self.detail_source(&id).map(SubagentIntent::Copy),
                KeyCode::Char('u') => return Some(SubagentIntent::Updates(id)),
                KeyCode::Char('r') => return Some(SubagentIntent::Refresh),
                KeyCode::Char('s') => self.arm_stop(&id),
                KeyCode::Char('o') => {
                    if let Ok(identity) = self.identity(&id) {
                        if let Some(chat) = identity.chat_id {
                            return Some(SubagentIntent::OpenChat(chat));
                        }
                    }
                }
                _ => {}
            }
            return None;
        }
        let rows = self.rows();
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = self
                    .selected
                    .saturating_add(1)
                    .min(rows.len().saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Char('r') => return Some(SubagentIntent::Refresh),
            KeyCode::Enter => {
                if let Some((id, _, _)) = rows.get(self.selected) {
                    return Some(SubagentIntent::Inspect(id.clone()));
                }
            }
            KeyCode::Char('u') => {
                if let Some((id, _, _)) = rows.get(self.selected) {
                    return Some(SubagentIntent::Updates(id.clone()));
                }
            }
            KeyCode::Char('s') => {
                if let Some((id, _, _)) = rows.get(self.selected) {
                    self.arm_stop(id);
                }
            }
            KeyCode::PageDown => {
                self.selected = self
                    .selected
                    .saturating_add(20)
                    .min(rows.len().saturating_sub(1))
            }
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(20),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = rows.len().saturating_sub(1),
            KeyCode::Char('o') => {
                if let Some((id, _, _)) = rows.get(self.selected) {
                    if let Some(chat) = self.nodes.get(id).and_then(|n| {
                        n.worker
                            .as_ref()
                            .map(|w| w.chat_id)
                            .or_else(|| n.inspection.as_ref().map(|i| i.chat_id))
                    }) {
                        return Some(SubagentIntent::OpenChat(chat));
                    }
                }
            }
            KeyCode::Char('d') => self.error = Some(self.redirect_unavailable().into()),
            KeyCode::Char('c') => self.error = Some(self.resume_unavailable().into()),
            _ => {}
        }
        self.top = self.selected.saturating_sub(1);
        None
    }
    fn visible_source(&self, id: &str) -> String {
        self.worker_source(id, self.diagnostics, false)
            .unwrap_or_default()
    }

    fn worker_source(&self, id: &str, tools: bool, for_copy: bool) -> Option<String> {
        let run = self.nodes.get(id)?;
        let status = view::status(run);
        let mut source = if for_copy {
            format!("{}\n{status}\n", view::name(run))
        } else if status == "Didn't finish" {
            format!("{}\n", crate::tui::transcript::TURN_FAILED)
        } else {
            format!("{status}\n")
        };
        if !for_copy && run.watching && !run.settled() {
            source.push_str("Watching\n");
        }
        if let Some(worker) = &run.worker {
            source.push('\n');
            source.push_str(&worker.assignment);
            source.push('\n');
        }
        if let Some(error) = run
            .worker
            .as_ref()
            .and_then(|worker| worker.error.as_deref())
            .or(run.failure.as_deref())
        {
            source.push('\n');
            source.push_str(error);
            source.push('\n');
        }
        source.push_str(&run.public_source(tools));
        for report in run.reports.values() {
            source.push_str("\nReport\n");
            source.push_str(report);
            source.push('\n');
        }
        Some(source)
    }
}

#[cfg(test)]
mod tests;
