//! Typed operations and bounded stream framing shared by native and browser HTTP.
use crate::connection::{ClientError, GoalConnection, RunEvents, RuntimeConnection};
use kanto_contracts::{
    conversations::ChatGoal,
    runs::{AgentRunInspection, SequencedAgentEvent},
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::future::Future;
use std::time::Duration;

/// Request/response framing ceiling shared by every frontend transport.
pub const MAX_RESPONSE: usize = kanto_contracts::MAX_JSON_RESPONSE_BYTES;
/// Ordinary calls must finish, body included, within this time.
pub const UNARY_DEADLINE: Duration = Duration::from_secs(15);
pub trait Body<Chunk = Vec<u8>> {
    fn chunk(&mut self) -> impl Future<Output = Result<Option<Chunk>, ClientError>>;
}
/// How long one request may take. A unary call must finish, body included,
/// within its deadline. An event stream is bounded only until its response
/// head arrives: most streams are quiet between events, so a silent stream is
/// not a dead connection. `events` is the exception and watches for heartbeats.
#[derive(Clone, Copy)]
pub enum Deadline {
    Unary(Duration),
    Stream,
}
pub trait Transport {
    type Body: Body;

    /// The principal captured with the credential, not a label from a feature reply.
    fn expected_principal(&self) -> Option<&str> {
        None
    }

    /// Bind an existing credential when the transport has no captured principal yet.
    fn bind_principal(&self) -> impl Future<Output = Result<Self, ClientError>>
    where
        Self: Sized,
    {
        async { Err(ClientError::StaleContext) }
    }

    fn post(
        &self,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> impl Future<Output = Result<Self::Body, ClientError>>;

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> impl Future<Output = Result<Self::Body, ClientError>> {
        async move {
            if method != "POST" {
                return Err(ClientError::Incompatible);
            }
            self.post(path, body, deadline).await
        }
    }
}
#[derive(Clone)]
pub struct ServiceConnection<T>(pub(crate) T);
impl<T: Transport> ServiceConnection<T> {
    pub(super) async fn json<R: DeserializeOwned>(
        &self,
        path: &str,
        body: Value,
    ) -> Result<R, ClientError> {
        self.json_with(path, body, Deadline::Unary(UNARY_DEADLINE), MAX_RESPONSE)
            .await
    }
    /// For operations whose backend limit is longer than an ordinary call, or
    /// whose reply can be larger than the default bound.
    pub(super) async fn json_with<R: DeserializeOwned>(
        &self,
        path: &str,
        body: Value,
        deadline: Deadline,
        limit: usize,
    ) -> Result<R, ClientError> {
        self.request_json("POST", path, body, deadline, limit).await
    }

    pub(super) async fn request_json<R: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Value,
        deadline: Deadline,
        limit: usize,
    ) -> Result<R, ClientError> {
        let mut body = self.0.request(method, path, body, deadline).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = body.chunk().await? {
            if chunk.len() > limit.saturating_sub(bytes.len()) {
                return Err(ClientError::ResponseTooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| ClientError::InvalidResponse)
    }
}
impl<T: Transport> GoalConnection for ServiceConnection<T> {
    async fn goal(&self, chat_id: i64) -> Result<ChatGoal, ClientError> {
        if chat_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let goal: ChatGoal = self
            .json("/api/conversations/goal", json!({"chat_id":chat_id}))
            .await?;
        if goal.chat_id != chat_id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(goal)
    }
    async fn create_goal(&self, value: String) -> Result<ChatGoal, ClientError> {
        let goal: ChatGoal = self
            .json("/api/conversations/goal/create", json!({"value":value}))
            .await?;
        if goal.chat_id <= 0 || goal.revision != 1 {
            return Err(ClientError::InvalidResponse);
        }
        Ok(goal)
    }
    async fn save_goal(
        &self,
        chat_id: i64,
        expected_revision: u64,
        value: Option<String>,
    ) -> Result<ChatGoal, ClientError> {
        if chat_id <= 0 || expected_revision >= i64::MAX as u64 {
            return Err(ClientError::InvalidRequest);
        }
        let goal: ChatGoal = self
            .json(
                "/api/conversations/goal/save",
                json!({"chat_id":chat_id,"expected_revision":expected_revision,"value":value}),
            )
            .await?;
        if goal.chat_id != chat_id || goal.revision != expected_revision + 1 {
            return Err(ClientError::InvalidResponse);
        }
        Ok(goal)
    }
}
impl<T: Transport> RuntimeConnection for ServiceConnection<T> {
    type Events = FramedEvents<T::Body>;
    async fn background_jobs(
        &self,
        chat_id: i64,
        before: Option<&str>,
    ) -> Result<Vec<kanto_contracts::tools::project::BackgroundJob>, ClientError> {
        if chat_id <= 0 || before.is_some_and(|id| id.is_empty() || id.len() > 128) {
            return Err(ClientError::InvalidRequest);
        }
        let jobs: Vec<kanto_contracts::tools::project::BackgroundJob> = self
            .json(
                "/api/conversations/jobs",
                json!({"chat_id":chat_id,"before":before}),
            )
            .await?;
        if jobs.iter().any(|job| job.chat_id != chat_id) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(jobs)
    }
    async fn stop_background_job(
        &self,
        chat_id: i64,
        job_id: &str,
    ) -> Result<kanto_contracts::tools::project::JobOutput, ClientError> {
        if chat_id <= 0 || job_id.is_empty() || job_id.len() > 128 {
            return Err(ClientError::InvalidRequest);
        }
        let result: kanto_contracts::tools::project::JobOutput = self
            .json(
                "/api/conversations/jobs/stop",
                json!({"chat_id":chat_id,"job_id":job_id}),
            )
            .await?;
        if result.job_id != job_id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(result)
    }
    async fn workers(
        &self,
        chat_id: i64,
    ) -> Result<kanto_contracts::runs::workers::WorkerTree, ClientError> {
        if chat_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let tree: kanto_contracts::runs::workers::WorkerTree = self
            .json("/api/agent/workers", json!({"chat_id":chat_id}))
            .await?;
        if tree.root_chat_id.is_some_and(|id| id <= 0)
            || tree.workers.len() > 256
            || tree
                .workers
                .iter()
                .any(|w| w.chat_id <= 0 || w.depth < 0 || valid_run_id(&w.run_id).is_err())
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(tree)
    }
    async fn inspect_run(&self, run_id: &str) -> Result<Option<AgentRunInspection>, ClientError> {
        valid_run_id(run_id)?;
        let run: Option<AgentRunInspection> = self
            .json("/api/agent/run/inspect", json!({"run_id":run_id}))
            .await?;
        if run.as_ref().is_some_and(|run| {
            run.run_id != run_id
                || run
                    .settled_through
                    .is_some_and(|id| id <= 0 || run.status.is_active())
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(run)
    }
    async fn run_snapshot(
        &self,
        run_id: &str,
    ) -> Result<kanto_contracts::runs::ActiveAgentRun, ClientError> {
        valid_run_id(run_id)?;
        let snapshot: kanto_contracts::runs::ActiveAgentRun = self
            .json(
                kanto_contracts::daemon::observation::RUN_SNAPSHOT,
                json!({"run_id":run_id}),
            )
            .await
            .map_err(|error| match error {
                ClientError::Rejected(404) => ClientError::Incompatible,
                other => other,
            })?;
        if snapshot.run_id != run_id || !snapshot.has_valid_bounds() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(snapshot)
    }
    async fn cancel_run(&self, run_id: &str) -> Result<(), ClientError> {
        valid_run_id(run_id)?;
        self.json("/api/agent/run/cancel", json!({"run_id":run_id}))
            .await
    }
    async fn subscribe_run(
        &self,
        run_id: &str,
        after_sequence: i64,
    ) -> Result<Self::Events, ClientError> {
        valid_run_id(run_id)?;
        if after_sequence < 0 {
            return Err(ClientError::InvalidRequest);
        }
        Ok(FramedEvents::new(
            self.0
                .post(
                    kanto_contracts::daemon::observation::RUN_EVENTS,
                    json!({"run_id":run_id,"after_sequence":after_sequence}),
                    Deadline::Stream,
                )
                .await
                .map_err(|error| match error {
                    ClientError::Rejected(404) => ClientError::Incompatible,
                    other => other,
                })?,
            after_sequence,
        ))
    }
}

fn valid_run_id(id: &str) -> Result<(), ClientError> {
    kanto_contracts::runs::valid_run_id(id)
        .then_some(())
        .ok_or(ClientError::InvalidRequest)
}
/// Shared wire contract: map an HTTP-shaped response into a typed client error
/// before any operation decodes its body. The in-process SSR bridge and real
/// HTTP transports both use this so authorization/conflict semantics agree.
fn check_response(
    status: u16,
    content_type: Option<&str>,
    streaming: bool,
) -> Result<(), ClientError> {
    match status {
        200..=299 => {}
        401 => return Err(ClientError::Unauthorized),
        403 => return Err(ClientError::Forbidden),
        409 => return Err(ClientError::Conflict),
        412 | 428 => return Err(ClientError::StaleContext),
        400 | 422 => return Err(ClientError::InvalidRequest),
        405 | 426 => return Err(ClientError::Incompatible),
        status => return Err(ClientError::Rejected(status)),
    }
    // A 204 reply has no body, so it has no type to check.
    if status == 204 && !streaming {
        return Ok(());
    }
    let valid_type = if streaming {
        content_type.is_some_and(kanto_contracts::daemon::observation::is_json_stream)
    } else {
        content_type
            .and_then(|v| v.split(';').next())
            .map(str::trim)
            == Some("application/json")
    };
    if !valid_type {
        return Err(ClientError::InvalidResponse);
    }
    Ok(())
}

/// The most of a refusal body retained for parsing its message. A transport
/// may deliver a larger final chunk.
const REFUSAL_LIMIT: usize = 8 * 1024;

/// Checks a response head. An input refusal (400 or 422) or size limit (413)
/// can carry a short runtime message the caller can show.
pub async fn check_response_body<C: AsRef<[u8]>, B: Body<C>>(
    status: u16,
    content_type: Option<&str>,
    streaming: bool,
    body: &mut B,
) -> Result<(), ClientError> {
    match check_response(status, content_type, streaming) {
        Err(ClientError::InvalidRequest) => Err(refusal(status, body).await),
        Err(ClientError::Rejected(413)) => match refusal(status, body).await {
            ClientError::InvalidRequest => Err(ClientError::Rejected(413)),
            error => Err(error),
        },
        checked => checked,
    }
}

/// The error for a refused input: the sentence the runtime wrote for it, when its body has one.
pub fn refusal_from_bytes(status: u16, body: &[u8]) -> ClientError {
    if body.len() > REFUSAL_LIMIT {
        return ClientError::InvalidRequest;
    }
    use kanto_contracts::runs::submissions::ComposerRefusal;
    if status == 422 {
        if let Ok(ComposerRefusal::ProviderSignInRequired(refusal)) = serde_json::from_slice(body) {
            return ClientError::ProviderSignInRequired(refusal);
        }
    }
    match refusal_message(body) {
        Some(message) => ClientError::Refused { status, message },
        None => ClientError::InvalidRequest,
    }
}

async fn refusal<C: AsRef<[u8]>, B: Body<C>>(status: u16, body: &mut B) -> ClientError {
    let mut bytes = Vec::new();
    loop {
        match body.chunk().await {
            Ok(Some(chunk)) => {
                let chunk = chunk.as_ref();
                if chunk.len() > REFUSAL_LIMIT - bytes.len() {
                    return ClientError::InvalidRequest;
                }
                bytes.extend_from_slice(chunk);
            }
            Ok(None) => break,
            Err(_) => return ClientError::InvalidRequest,
        }
    }
    refusal_from_bytes(status, &bytes)
}

/// The sentence a server function error names: `data.ServerError.message` in its JSON body.
fn refusal_message(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let message = value.pointer("/data/ServerError/message")?.as_str()?.trim();
    (!message.is_empty() && message.len() <= 512).then(|| message.to_owned())
}

/// One bounded typed reader for the existing Dioxus stream wire. Dropping or
/// closing it drops the captured transport body; it never cancels runtime work.
pub struct FramedJson<B, R> {
    body: Option<B>,
    pending: Vec<u8>,
    offset: usize,
    frame: Vec<u8>,
    ended: bool,
    limit: usize,
    item: std::marker::PhantomData<R>,
}
pub struct FramedEvents<B> {
    frames: FramedJson<B, SequencedAgentEvent>,
    after_sequence: i64,
}

impl<B: Body> FramedEvents<B> {
    pub fn new(body: B, after_sequence: i64) -> Self {
        Self {
            frames: FramedJson::new(body),
            after_sequence,
        }
    }
}
impl<B: Body, R: DeserializeOwned> FramedJson<B, R> {
    pub(crate) fn new(body: B) -> Self {
        Self::bounded(body, MAX_RESPONSE)
    }
    pub(crate) fn bounded(body: B, limit: usize) -> Self {
        Self {
            body: Some(body),
            pending: vec![],
            offset: 0,
            frame: vec![],
            ended: false,
            limit: limit.min(MAX_RESPONSE),
            item: std::marker::PhantomData,
        }
    }
    pub(crate) fn close(&mut self) {
        self.ended = true;
        self.body.take();
        self.pending.clear();
        self.frame.clear();
    }
    pub(crate) async fn next_item(&mut self) -> Result<Option<R>, ClientError> {
        if self.ended {
            return Ok(None);
        }
        let result = self.read().await;
        if result.is_err() || matches!(result, Ok(None)) {
            self.close();
        }
        result
    }
    async fn read(&mut self) -> Result<Option<R>, ClientError> {
        loop {
            let (needed, header) = match frame_size_bounded(&self.frame, self.limit)? {
                Some((header, size)) => (header + size, header),
                None if self.frame.len() < 2 => (2, 0),
                None => (if self.frame[1] == 126 { 4 } else { 10 }, 0),
            };
            if header != 0 && self.frame.len() == needed {
                let event = serde_json::from_slice(&self.frame[header..])
                    .map_err(|_| ClientError::InvalidResponse)?;
                self.frame.clear();
                return Ok(Some(event));
            }
            if self.offset == self.pending.len() {
                self.pending.clear();
                self.offset = 0;
                let Some(chunk) = self
                    .body
                    .as_mut()
                    .ok_or(ClientError::InvalidResponse)?
                    .chunk()
                    .await?
                else {
                    return if self.frame.is_empty() {
                        Ok(None)
                    } else {
                        Err(ClientError::InvalidResponse)
                    };
                };
                self.pending = chunk;
            }
            // Consume only the current header/frame. HTTP chunk size is not a
            // protocol frame limit; legal coalescing never changes acceptance.
            let take = (needed - self.frame.len()).min(self.pending.len() - self.offset);
            self.frame
                .extend_from_slice(&self.pending[self.offset..self.offset + take]);
            self.offset += take;
        }
    }
}

impl<B: Body> RunEvents for FramedEvents<B> {
    async fn next(&mut self) -> Result<Option<SequencedAgentEvent>, ClientError> {
        let Some(event) = self.frames.next_item().await? else {
            return Ok(None);
        };
        if self.after_sequence.checked_add(1) != Some(event.sequence) {
            self.frames.close();
            return Err(ClientError::InvalidResponse);
        }
        self.after_sequence = event.sequence;
        Ok(Some(event))
    }
}
/// Pinned Dioxus 0.7.10 FIN/binary, unmasked WebSocket framing (not JSONL/SSE).
pub(crate) fn frame_size(bytes: &[u8]) -> Result<Option<(usize, usize)>, ClientError> {
    frame_size_bounded(bytes, MAX_RESPONSE)
}
fn frame_size_bounded(bytes: &[u8], limit: usize) -> Result<Option<(usize, usize)>, ClientError> {
    if bytes.len() < 2 {
        return Ok(None);
    }
    if bytes[0] != 0x82 || bytes[1] & 0x80 != 0 {
        return Err(ClientError::InvalidResponse);
    }
    let header = match bytes[1] {
        126 => 4,
        127 => 10,
        _ => 2,
    };
    if bytes.len() < header {
        return Ok(None);
    }
    let size = match header {
        4 => u16::from_be_bytes([bytes[2], bytes[3]]) as u64,
        10 => u64::from_be_bytes(
            bytes[2..10]
                .try_into()
                .map_err(|_| ClientError::InvalidResponse)?,
        ),
        _ => bytes[1] as u64,
    };
    if size > limit as u64 {
        return Err(ClientError::ResponseTooLarge);
    }
    if header == 4 && size < 126 || header == 10 && size <= u16::MAX as u64 {
        return Err(ClientError::InvalidResponse);
    }
    Ok(Some((header, size as usize)))
}

#[cfg(test)]
mod tests;
