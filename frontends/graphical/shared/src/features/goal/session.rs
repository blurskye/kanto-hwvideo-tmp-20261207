//! Observation freshness and command settlement belong to different lifetimes.
use kanto_client::connection::{ClientError, ClientSession, Reply, ResourceContext};
use std::sync::Arc;

#[derive(Clone, PartialEq)]
pub(super) struct View {
    pub chat: usize,
    pub epoch: u64,
    pub project: Option<usize>,
    pub directory: Option<String>,
    pub binding: Option<crate::features::session::OwnerIdentity>,
    pub owner: Option<crate::features::chat_sessions::EditorOwner>,
    pub selection: crate::features::draft::Edit,
}
pub(super) struct GoalSession<C> {
    connection: C,
    context: ResourceContext,
    view: Option<View>,
    session: ClientSession<C>,
    latest: Arc<()>,
    pending: Option<(View, Arc<()>)>,
}
pub(super) struct Operation<C> {
    pub session: ClientSession<C>,
    latest: Arc<()>,
    pub command: bool,
    pub view: View,
    pub creates_chat: bool,
}
impl<C: Clone> GoalSession<C> {
    pub fn new(connection: C, context: ResourceContext) -> Self {
        let session = ClientSession::new(connection.clone(), context.clone());
        Self {
            connection,
            context,
            view: None,
            session,
            latest: Arc::new(()),
            pending: None,
        }
    }
    fn sync(&mut self, view: View) {
        if self.view.as_ref() != Some(&view) {
            self.session = ClientSession::new(
                self.connection.clone(),
                ResourceContext {
                    project_directory_id: view
                        .project
                        .map(|p| p.to_string())
                        .or(self.context.project_directory_id.clone()),
                    ..self.context.clone()
                },
            );
            self.view = Some(view);
            self.latest = Arc::new(());
        }
    }
    pub fn begin(&mut self, view: View, command: bool) -> Option<Operation<C>> {
        self.sync(view.clone());
        if self.pending.as_ref().is_some_and(|(pending, _)| {
            command || (pending.chat == view.chat && pending.project == view.project)
        }) {
            return None;
        }
        self.latest = Arc::new(());
        if command {
            self.pending = Some((view.clone(), self.latest.clone()));
        }
        Some(Operation {
            session: self.session.clone(),
            latest: self.latest.clone(),
            command,
            view,
            creates_chat: false,
        })
    }
    pub fn is_latest(&self, operation: &Operation<C>) -> bool {
        Arc::ptr_eq(&operation.latest, &self.latest)
    }
    pub fn accept<T>(
        &mut self,
        operation: &Operation<C>,
        reply: Reply<T>,
        view: View,
    ) -> Result<T, ClientError> {
        // Even a stale command settles its own pending slot, never another one.
        if operation.command
            && self
                .pending
                .as_ref()
                .is_some_and(|(_, id)| Arc::ptr_eq(id, &operation.latest))
        {
            self.pending = None;
        }
        self.sync(view);
        if !self.is_latest(operation) {
            return Err(ClientError::StaleContext);
        }
        reply.into_current(&self.session)
    }
}
