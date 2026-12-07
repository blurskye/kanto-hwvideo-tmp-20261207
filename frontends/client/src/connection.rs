//! Explicit frontend connection ownership. No canonical state or process-global target.
use kanto_contracts::{
    conversations::ChatGoal,
    runs::{AgentRunInspection, SequencedAgentEvent},
};
use std::{fmt, future::Future, sync::Arc};

pub use kanto_contracts::runs::submissions::ProviderSignInRequired;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClientError {
    Unauthorized,
    Forbidden,
    Conflict,
    Incompatible,
    Offline,
    InvalidRequest,
    InvalidResponse,
    ResponseTooLarge,
    Rejected(u16),
    /// A refused input, with the sentence the runtime wrote for it.
    Refused {
        status: u16,
        message: String,
    },
    /// The selected provider account needs to be reconnected before sending.
    ProviderSignInRequired(ProviderSignInRequired),
    StaleContext,
}
impl ClientError {
    /// Diagnostic text for a collapsed Details section, never the main message.
    pub fn details(&self) -> String {
        format!("{self:?}")
    }

    /// Whether the runtime or the transport refused the call before doing it. Repeating such a call
    /// cannot repeat its effect, so it is safe to drop.
    pub fn definitely_rejected(&self) -> bool {
        matches!(
            self,
            Self::Unauthorized
                | Self::Forbidden
                | Self::InvalidRequest
                | Self::Refused { .. }
                | Self::ProviderSignInRequired(_)
                | Self::Incompatible
                | Self::StaleContext
        ) || matches!(
            self,
            Self::Rejected(400 | 401 | 403 | 404 | 405 | 413 | 422 | 428)
        )
    }
}
impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unauthorized => "Sign in to Kanto to continue.",
            Self::Forbidden => "You don't have permission to do that.",
            Self::Conflict => "This changed elsewhere. Reload before trying again.",
            Self::Incompatible => "Update Kanto to continue.",
            Self::Offline => "Can't reach Kanto. Check that it's running, then try again.",
            Self::InvalidRequest => "Check what you entered, then try again.",
            Self::InvalidResponse => "Kanto sent a reply we couldn't read.",
            Self::ResponseTooLarge => "There's too much to show at once.",
            Self::Refused { message, .. } => return f.write_str(message),
            Self::ProviderSignInRequired(refusal) => return fmt::Display::fmt(refusal, f),
            Self::Rejected(413) => "The request exceeds the transfer size limit.",
            Self::Rejected(_) => "Something went wrong.",
            Self::StaleContext => "Kanto restarted or you switched accounts. Reload to continue.",
        })
    }
}
impl std::error::Error for ClientError {}

pub trait GoalConnection {
    fn goal(&self, chat_id: i64) -> impl Future<Output = Result<ChatGoal, ClientError>>;
    fn create_goal(&self, value: String) -> impl Future<Output = Result<ChatGoal, ClientError>>;
    fn save_goal(
        &self,
        chat_id: i64,
        expected_revision: u64,
        value: Option<String>,
    ) -> impl Future<Output = Result<ChatGoal, ClientError>>;
}
pub trait RunSubmissionConnection {
    /// Submit with an identity retained before dispatch. After a lost reply,
    /// observe that original; any explicit retry must use the identical request.
    fn submit_original_composer(
        &self,
        _submitted: kanto_contracts::runs::submissions::SubmitComposerRun,
    ) -> impl Future<Output = Result<kanto_contracts::runs::submissions::ComposerAdmission, ClientError>>
    {
        async { Err(ClientError::Incompatible) }
    }
    /// Read-only ORIGINAL observation. NotObserved never authorizes replay.
    fn original_composer_status(
        &self,
        _reference: kanto_contracts::runs::submissions::ComposerSubmissionReference,
    ) -> impl Future<
        Output = Result<kanto_contracts::runs::submissions::ComposerSubmissionStatus, ClientError>,
    > {
        async { Err(ClientError::Incompatible) }
    }
    /// Retry a message a signed-out send kept, with a fresh reference. After a lost
    /// reply, observe that reference with `original_composer_status`.
    fn send_unsent_message(
        &self,
        _reference: kanto_contracts::runs::submissions::ComposerSubmissionReference,
        _message: kanto_contracts::runs::submissions::UnsentMessage,
    ) -> impl Future<Output = Result<kanto_contracts::runs::submissions::ComposerAdmission, ClientError>>
    {
        async { Err(ClientError::Incompatible) }
    }
    /// Remove a kept message instead of sending it.
    fn discard_unsent_message(
        &self,
        _message: kanto_contracts::runs::submissions::UnsentMessage,
    ) -> impl Future<Output = Result<(), ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn start_run(
        &self,
        request: kanto_contracts::runs::AgentChatIntent,
    ) -> impl Future<Output = Result<kanto_contracts::runs::StartedAgentRun, ClientError>>;
    fn active_run(
        &self,
        chat_id: i64,
    ) -> impl Future<Output = Result<Option<kanto_contracts::runs::ActiveAgentRun>, ClientError>>;
}
pub trait RunEvents {
    /// Reader lifetime is not execution lifetime. EOF is not a completed-run event.
    fn next(&mut self) -> impl Future<Output = Result<Option<SequencedAgentEvent>, ClientError>>;
}
pub trait RuntimeConnection: GoalConnection {
    type Events: RunEvents;
    fn background_jobs(
        &self,
        _chat_id: i64,
        _before: Option<&str>,
    ) -> impl Future<Output = Result<Vec<kanto_contracts::tools::project::BackgroundJob>, ClientError>>
    {
        async { Err(ClientError::Incompatible) }
    }
    fn stop_background_job(
        &self,
        _chat_id: i64,
        _job_id: &str,
    ) -> impl Future<Output = Result<kanto_contracts::tools::project::JobOutput, ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn workers(
        &self,
        _chat_id: i64,
    ) -> impl Future<Output = Result<kanto_contracts::runs::workers::WorkerTree, ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn inspect_run(
        &self,
        run_id: &str,
    ) -> impl Future<Output = Result<Option<AgentRunInspection>, ClientError>>;
    /// Exact read-only snapshot; unsupported adapters must not use latest/start.
    fn run_snapshot(
        &self,
        _run_id: &str,
    ) -> impl Future<Output = Result<kanto_contracts::runs::ActiveAgentRun, ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn subscribe_run(
        &self,
        run_id: &str,
        after_sequence: i64,
    ) -> impl Future<Output = Result<Self::Events, ClientError>>;
    fn cancel_run(&self, run_id: &str) -> impl Future<Output = Result<(), ClientError>>;
}

/// Cache/display labels from the selected profile, NOT authorization proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceContext {
    pub runtime_id: String,
    pub principal_id: String,
    pub project_directory_id: Option<String>,
}
#[derive(Clone)]
pub struct ClientSession<C> {
    connection: C,
    context: ResourceContext,
    epoch: Arc<()>,
}
/// Every outcome, including errors and EOF, retains the operation's source context.
pub struct Reply<T> {
    epoch: Arc<()>,
    value: Result<T, ClientError>,
}
impl<T> Reply<T> {
    pub fn into_current<C>(self, current: &ClientSession<C>) -> Result<T, ClientError> {
        if Arc::ptr_eq(&self.epoch, &current.epoch) {
            self.value
        } else {
            Err(ClientError::StaleContext)
        }
    }
}
impl<C> ClientSession<C> {
    /// A fresh session identity also protects A -> B -> A. Clone to capture an
    /// operation, create a new session when runtime/user/project context changes.
    pub fn new(connection: C, context: ResourceContext) -> Self {
        Self {
            connection,
            context,
            epoch: Arc::new(()),
        }
    }
    /// Immutable transport for feature adapters. Capture this session before
    /// awaiting and bind outcomes before publishing into a selectable view.
    pub fn connection(&self) -> &C {
        &self.connection
    }
    pub fn context(&self) -> &ResourceContext {
        &self.context
    }
    pub fn reply<T>(&self, value: Result<T, ClientError>) -> Reply<T> {
        Reply {
            epoch: self.epoch.clone(),
            value,
        }
    }
}
impl<C: GoalConnection> ClientSession<C> {
    /// One goal command flow for all frontends; writes carry an observed revision.
    pub async fn apply_goal(
        &self,
        chat_id: i64,
        command: kanto_frontend_shared::commands::goal::GoalCommand,
        revision: Option<u64>,
    ) -> Reply<ChatGoal> {
        use kanto_frontend_shared::commands::goal::GoalCommand;
        let result = async {
            if chat_id < 0 {
                return Err(ClientError::InvalidRequest);
            }
            if chat_id == 0 {
                return match command {
                    GoalCommand::Set(value) => self.connection.create_goal(value).await,
                    _ => Ok(ChatGoal {
                        chat_id: 0,
                        revision: 0,
                        value: None,
                    }),
                };
            }
            if command == GoalCommand::Show {
                return self.connection.goal(chat_id).await;
            }
            let revision = match revision {
                Some(revision) => revision,
                None => self.connection.goal(chat_id).await?.revision,
            };
            let value = match command {
                GoalCommand::Set(value) => Some(value),
                _ => None,
            };
            self.connection.save_goal(chat_id, revision, value).await
        }
        .await;
        self.reply(result)
    }
    pub async fn goal(&self, chat_id: i64) -> Reply<ChatGoal> {
        self.reply(self.connection.goal(chat_id).await)
    }
    pub async fn create_goal(&self, value: String) -> Reply<ChatGoal> {
        self.reply(self.connection.create_goal(value).await)
    }
    pub async fn save_goal(
        &self,
        chat_id: i64,
        revision: u64,
        value: Option<String>,
    ) -> Reply<ChatGoal> {
        self.reply(self.connection.save_goal(chat_id, revision, value).await)
    }
}
impl<C: RunSubmissionConnection> ClientSession<C> {
    pub async fn submit_original_composer(
        &self,
        submitted: kanto_contracts::runs::submissions::SubmitComposerRun,
    ) -> Reply<kanto_contracts::runs::submissions::ComposerAdmission> {
        if submitted.reference.runtime_id != self.context.runtime_id {
            return self.reply(Err(ClientError::StaleContext));
        }
        self.reply(self.connection.submit_original_composer(submitted).await)
    }
    pub async fn original_composer_status(
        &self,
        reference: kanto_contracts::runs::submissions::ComposerSubmissionReference,
    ) -> Reply<kanto_contracts::runs::submissions::ComposerSubmissionStatus> {
        if reference.runtime_id != self.context.runtime_id {
            return self.reply(Err(ClientError::StaleContext));
        }
        self.reply(self.connection.original_composer_status(reference).await)
    }
    pub async fn send_unsent_message(
        &self,
        reference: kanto_contracts::runs::submissions::ComposerSubmissionReference,
        message: kanto_contracts::runs::submissions::UnsentMessage,
    ) -> Reply<kanto_contracts::runs::submissions::ComposerAdmission> {
        if reference.runtime_id != self.context.runtime_id {
            return self.reply(Err(ClientError::StaleContext));
        }
        self.reply(
            self.connection
                .send_unsent_message(reference, message)
                .await,
        )
    }
    pub async fn discard_unsent_message(
        &self,
        message: kanto_contracts::runs::submissions::UnsentMessage,
    ) -> Reply<()> {
        self.reply(self.connection.discard_unsent_message(message).await)
    }
    pub async fn start_run(
        &self,
        request: kanto_contracts::runs::AgentChatIntent,
    ) -> Reply<kanto_contracts::runs::StartedAgentRun> {
        self.reply(self.connection.start_run(request).await)
    }
    pub async fn active_run(
        &self,
        chat_id: i64,
    ) -> Reply<Option<kanto_contracts::runs::ActiveAgentRun>> {
        self.reply(self.connection.active_run(chat_id).await)
    }
}
impl<C: RuntimeConnection> ClientSession<C> {
    pub async fn inspect_run(&self, run_id: &str) -> Reply<Option<AgentRunInspection>> {
        self.reply(self.connection.inspect_run(run_id).await)
    }
    pub async fn run_snapshot(&self, run_id: &str) -> Reply<kanto_contracts::runs::ActiveAgentRun> {
        self.reply(self.connection.run_snapshot(run_id).await)
    }
    pub async fn cancel_run(&self, run_id: &str) -> Reply<()> {
        // The mutation still settles on its original authority if the view changes.
        self.reply(self.connection.cancel_run(run_id).await)
    }
    pub async fn subscribe_run(
        &self,
        run_id: &str,
        after_sequence: i64,
    ) -> Reply<Subscription<C::Events>> {
        if run_id.is_empty() || after_sequence < 0 {
            return self.reply(Err(ClientError::InvalidRequest));
        }
        self.reply(
            self.connection
                .subscribe_run(run_id, after_sequence)
                .await
                .map(|events| Subscription {
                    events,
                    epoch: self.epoch.clone(),
                    run_id: run_id.to_owned(),
                    cursor: after_sequence,
                }),
        )
    }
}
pub struct Subscription<E> {
    events: E,
    epoch: Arc<()>,
    run_id: String,
    cursor: i64,
}
impl<E: RunEvents> Subscription<E> {
    pub fn run_id(&self) -> &str {
        &self.run_id
    }
    /// Not a persisted replay acknowledgment. Advance the accepted cursor only
    /// after into_current succeeds and the frontend projection commits.
    pub fn consumed_cursor(&self) -> i64 {
        self.cursor
    }
    pub async fn next(&mut self) -> Reply<Option<SequencedAgentEvent>> {
        let value = self.events.next().await;
        if let Ok(Some(event)) = &value {
            self.cursor = event.sequence;
        }
        Reply {
            epoch: self.epoch.clone(),
            value,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_use_plain_words_and_keep_status_in_details() {
        assert_eq!(
            ClientError::StaleContext.to_string(),
            "Kanto restarted or you switched accounts. Reload to continue."
        );
        assert_eq!(
            ClientError::Unauthorized.to_string(),
            "Sign in to Kanto to continue."
        );
        assert_eq!(
            ClientError::Offline.to_string(),
            "Can't reach Kanto. Check that it's running, then try again."
        );
        assert_eq!(
            ClientError::Rejected(503).to_string(),
            "Something went wrong."
        );
        assert!(ClientError::Rejected(503).details().contains("503"));
        for error in [
            ClientError::Forbidden,
            ClientError::Conflict,
            ClientError::Incompatible,
            ClientError::InvalidRequest,
            ClientError::InvalidResponse,
            ClientError::ResponseTooLarge,
        ] {
            let message = error.to_string();
            for jargon in [
                "runtime",
                "HTTP",
                "resource",
                "client safety limit",
                "operation",
            ] {
                assert!(!message.contains(jargon));
            }
        }
    }

    fn ready<T>(future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        match future
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(value) => value,
            _ => panic!("fixture must be ready"),
        }
    }
    #[derive(Clone)]
    struct FailedConnection {
        open: bool,
        settled: Arc<std::sync::atomic::AtomicUsize>,
    }
    struct FailedStream;
    impl RunEvents for FailedStream {
        async fn next(&mut self) -> Result<Option<SequencedAgentEvent>, ClientError> {
            Err(ClientError::Offline)
        }
    }
    impl GoalConnection for FailedConnection {
        async fn goal(&self, _: i64) -> Result<ChatGoal, ClientError> {
            Err(ClientError::Forbidden)
        }
        async fn create_goal(&self, _: String) -> Result<ChatGoal, ClientError> {
            Err(ClientError::Offline)
        }
        async fn save_goal(
            &self,
            _: i64,
            _: u64,
            _: Option<String>,
        ) -> Result<ChatGoal, ClientError> {
            Err(ClientError::Conflict)
        }
    }
    impl RuntimeConnection for FailedConnection {
        type Events = FailedStream;
        async fn inspect_run(&self, _: &str) -> Result<Option<AgentRunInspection>, ClientError> {
            Err(ClientError::Offline)
        }
        async fn subscribe_run(&self, _: &str, _: i64) -> Result<FailedStream, ClientError> {
            if self.open {
                Ok(FailedStream)
            } else {
                Err(ClientError::Unauthorized)
            }
        }
        async fn cancel_run(&self, _: &str) -> Result<(), ClientError> {
            self.settled
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }
    #[test]
    fn late_failures_and_mutation_acknowledgments_use_the_captured_authority() {
        let context = ResourceContext {
            runtime_id: "A".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        };
        let settled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let a = ClientSession::new(
            FailedConnection {
                open: false,
                settled: settled.clone(),
            },
            context.clone(),
        );
        let b = ClientSession::new(
            FailedConnection {
                open: true,
                settled: settled.clone(),
            },
            context,
        );
        assert_eq!(
            ready(a.goal(1)).into_current(&b),
            Err(ClientError::StaleContext)
        );
        assert!(matches!(
            ready(a.subscribe_run("run", 0)).into_current(&b),
            Err(ClientError::StaleContext)
        ));
        let acknowledgment = ready(a.cancel_run("run"));
        assert_eq!(settled.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            acknowledgment.into_current(&b),
            Err(ClientError::StaleContext)
        );
        let mut subscription = ready(b.subscribe_run("run", 7)).into_current(&b).unwrap();
        assert_eq!(
            ready(subscription.next()).into_current(&a),
            Err(ClientError::StaleContext)
        );
        assert_eq!(
            subscription.consumed_cursor(),
            7,
            "errors never advance a replay cursor"
        );
    }
    #[test]
    fn successes_errors_and_eof_are_bound_to_identity_not_reused_resource_labels() {
        let context = ResourceContext {
            runtime_id: "A".into(),
            principal_id: "owner".into(),
            project_directory_id: Some("1".into()),
        };
        let a = ClientSession::new((), context.clone());
        assert_eq!(a.reply(Ok(7)).into_current(&a.clone()), Ok(7));
        let again = ClientSession::new((), context.clone());
        assert_eq!(
            a.reply(Ok(7)).into_current(&again),
            Err(ClientError::StaleContext)
        );
        let b = ClientSession::new(
            (),
            ResourceContext {
                runtime_id: "B".into(),
                ..context
            },
        );
        for result in [
            Ok(7),
            Err(ClientError::Unauthorized),
            Err(ClientError::Conflict),
            Err(ClientError::Offline),
        ] {
            assert_eq!(
                a.reply(result).into_current(&b),
                Err(ClientError::StaleContext)
            );
        }
        assert_eq!(
            a.reply(Err::<(), _>(ClientError::Forbidden))
                .into_current(&again),
            Err(ClientError::StaleContext)
        );
        assert_eq!(
            a.reply(Ok(None::<()>)).into_current(&b),
            Err(ClientError::StaleContext)
        );
    }

    /// A request whose reply can be held open by the test, modelling an
    /// in-flight operation while the session identity changes under it.
    #[derive(Clone)]
    struct GatedGoal {
        open: std::rc::Rc<std::cell::Cell<bool>>,
    }
    impl GoalConnection for GatedGoal {
        async fn goal(&self, chat_id: i64) -> Result<ChatGoal, ClientError> {
            std::future::poll_fn(|_| {
                if self.open.get() {
                    std::task::Poll::Ready(Ok(ChatGoal {
                        chat_id,
                        revision: 1,
                        value: None,
                    }))
                } else {
                    std::task::Poll::Pending
                }
            })
            .await
        }
        async fn create_goal(&self, _: String) -> Result<ChatGoal, ClientError> {
            Err(ClientError::Offline)
        }
        async fn save_goal(
            &self,
            _: i64,
            _: u64,
            _: Option<String>,
        ) -> Result<ChatGoal, ClientError> {
            Err(ClientError::Offline)
        }
    }

    #[test]
    fn delayed_a_b_a_result_never_settles_on_the_returning_session() {
        let context = ResourceContext {
            runtime_id: "A".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        };
        let open = std::rc::Rc::new(std::cell::Cell::new(false));
        let a = ClientSession::new(GatedGoal { open: open.clone() }, context.clone());
        let mut delayed = std::pin::pin!(a.goal(1));
        let waker = std::task::Waker::noop();
        let mut poll = std::task::Context::from_waker(waker);
        assert!(
            delayed.as_mut().poll(&mut poll).is_pending(),
            "the reply must still be in flight when identity changes"
        );
        // A -> B -> A: another machine is selected while the request is
        // pending, then A's resource labels return as a fresh session owner.
        let _b = ClientSession::new(
            (),
            ResourceContext {
                runtime_id: "B".into(),
                ..context.clone()
            },
        );
        let a_again = ClientSession::new((), context.clone());
        open.set(true);
        let reply = match delayed.as_mut().poll(&mut poll) {
            std::task::Poll::Ready(reply) => reply,
            std::task::Poll::Pending => panic!("the delayed reply settles once open"),
        };
        assert_eq!(reply.into_current(&a_again), Err(ClientError::StaleContext));
        // The same epoch still belongs to its original session.
        assert_eq!(a.reply(Ok(7)).into_current(&a), Ok(7));
    }
}
