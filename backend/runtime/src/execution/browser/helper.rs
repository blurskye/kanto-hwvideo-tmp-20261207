//! The browser helper's JSON-lines connection: `agentfox embed`, inside the session's
//! hidden display on Linux and on its own on Windows and macOS. Its first line is a
//! hello; replies are matched by ID. A person's live input does not come here: it
//! goes to the display's own pointer and keyboard (`kanto-browser-input`).
use crate::execution::json_process::{InputFull, Process, QueuedFrame, StderrTail};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    future::Future,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

const ERROR_LIMIT: usize = 400;
/// The helper's failure detail is at most this long (contract C1).
const DETAIL_LIMIT: usize = 2048;
/// Cause codes are short snake_case words.
const CAUSE_LIMIT: usize = 64;
/// Requests in flight to the engine; more wait in the request queue.
const MAX_PENDING: usize = 256;

/// The helper answered with an error.
#[derive(Debug)]
pub(crate) struct Refused {
    /// The helper's short text.
    pub(crate) message: String,
    /// Its cause code (contract C1), when it gave one.
    pub(crate) cause: Option<String>,
    /// More for the log, such as the engine's last stderr lines. It may name paths,
    /// so it never reaches a person or an agent.
    pub(crate) detail: Option<String>,
}

impl Refused {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            cause: None,
            detail: None,
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Refused {}

/// Why no hello arrived.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoHello {
    /// The helper (or the display it runs in) exited first.
    Exited,
    /// It is running but said nothing in time.
    Silent,
}

enum Request {
    Call(Value, oneshot::Sender<Result<Value>>),
}

enum Message {
    Event(Result<QueuedFrame>),
    Reply(oneshot::Sender<Result<Value>>, QueuedFrame),
}

#[derive(Debug)]
pub(crate) struct CallCancelled;

impl std::fmt::Display for CallCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The browser request was cancelled before dispatch.")
    }
}
impl std::error::Error for CallCancelled {}

#[derive(Clone)]
pub(crate) struct Caller {
    requests: mpsc::Sender<Request>,
    stopping: Arc<AtomicBool>,
}

/// A request slot that can be filled without waiting after the final permission check.
pub(crate) struct CallSlot<'a> {
    permit: mpsc::Permit<'a, Request>,
    stopping: &'a AtomicBool,
}

impl CallSlot<'_> {
    pub(crate) fn send(
        self,
        operation: &str,
        mut arguments: Value,
    ) -> Result<impl Future<Output = Result<Value>> + use<>> {
        if self.stopping.load(Ordering::Acquire) {
            bail!("The browser helper is stopping.");
        }
        arguments["op"] = json!(operation);
        let (reply, answer) = oneshot::channel();
        self.permit.send(Request::Call(arguments, reply));
        Ok(async move {
            answer
                .await
                .context("The browser helper stopped; the browser state is unknown.")?
        })
    }
}

impl Caller {
    fn new(requests: mpsc::Sender<Request>) -> Self {
        Self {
            requests,
            stopping: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) async fn reserve_call(&self) -> Result<CallSlot<'_>> {
        let permit = self
            .requests
            .reserve()
            .await
            .context("The browser helper stopped.")?;
        Ok(CallSlot {
            permit,
            stopping: &self.stopping,
        })
    }

    pub(crate) async fn call<T>(
        &self,
        operation: &str,
        arguments: Value,
        deadline: Duration,
        mut request: Option<&mut oneshot::Sender<T>>,
    ) -> Result<Value> {
        tokio::time::timeout(deadline, async {
            let slot = tokio::select! {
                biased;
                () = async {
                    match request.as_mut() {
                        Some(request) => request.closed().await,
                        None => std::future::pending().await,
                    }
                } => return Err(CallCancelled.into()),
                slot = self.reserve_call() => slot?,
            };
            if request.is_some_and(|request| request.is_closed()) {
                return Err(CallCancelled.into());
            }
            // Beyond this point the session owns settlement even if the caller leaves.
            slot.send(operation, arguments)?.await
        })
        .await
        .context("The browser did not answer in time.")?
    }
}

pub(crate) struct Helper {
    caller: Caller,
    events: mpsc::Receiver<Message>,
    stop: Option<oneshot::Sender<Duration>>,
    /// Ends with whether the helper closed on its own, without being killed.
    task: JoinHandle<bool>,
    /// The helper's hello (contract C1), until it is taken.
    hello: Option<oneshot::Receiver<u32>>,
    /// The end of the stderr of the helper and everything it started.
    tail: StderrTail,
}

impl Helper {
    /// Starts `program` with `arguments`: `agentfox embed`, or a display that runs it.
    pub(crate) async fn start(
        program: &Path,
        arguments: &[String],
        cwd: &Path,
        environment: &[(&str, String)],
    ) -> Result<Self> {
        let tail = StderrTail::default();
        let mut process =
            Process::start_with_tail(program, arguments, cwd, environment, tail.clone()).await?;
        let (requests, mut inbox) = mpsc::channel(256);
        let (events, receiver) = mpsc::channel(128);
        let (stop, stopping) = oneshot::channel();
        let (hello, greeted) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut hello = Some(hello);
            let (grace, asked) = tokio::select! {
                biased;
                grace = stopping => (grace.unwrap_or_default(), true),
                () = dispatch(&mut process, &mut inbox, &events, &mut hello) => (Duration::ZERO, false),
            };
            drop(hello);
            drop(inbox);
            drop(events);
            // A helper that ended by itself is not a close that failed.
            process.shutdown(grace).await.is_some() || !asked
        });
        Ok(Self {
            caller: Caller::new(requests),
            events: receiver,
            stop: Some(stop),
            task,
            hello: Some(greeted),
            tail,
        })
    }

    /// Waits up to `budget` for the helper's hello and returns the pid it names.
    pub(crate) async fn hello(&mut self, budget: Duration) -> Result<u32, NoHello> {
        let Some(greeted) = self.hello.as_mut() else {
            return Err(NoHello::Exited);
        };
        let pid = match tokio::time::timeout(budget, greeted).await {
            Ok(Ok(pid)) => Ok(pid),
            Ok(Err(_)) => Err(NoHello::Exited),
            Err(_) => Err(NoHello::Silent),
        };
        self.hello = None;
        pid
    }

    /// The end of the helper's stderr, waiting briefly for a helper that just exited
    /// to finish writing it.
    pub(crate) async fn stderr_tail(&self, limit: usize) -> String {
        self.tail.settled(Duration::from_millis(250)).await;
        self.tail.text(limit)
    }

    pub(crate) fn stopped(&self) -> bool {
        self.events.is_closed()
    }

    pub(crate) fn caller(&self) -> Caller {
        self.caller.clone()
    }

    pub(crate) async fn call<T>(
        &mut self,
        operation: &str,
        arguments: Value,
        deadline: Duration,
        on_event: &mut impl FnMut(Value) -> Result<()>,
        request: Option<&mut oneshot::Sender<T>>,
    ) -> Result<Value> {
        let caller = self.caller.clone();
        self.with_events(
            caller.call(operation, arguments, deadline, request),
            on_event,
        )
        .await?
    }

    pub(crate) async fn with_events<T>(
        &mut self,
        answer: impl Future<Output = T>,
        on_event: &mut impl FnMut(Value) -> Result<()>,
    ) -> Result<T> {
        tokio::pin!(answer);
        loop {
            tokio::select! {
                biased;
                reply = &mut answer => return Ok(reply),
                message = self.events.recv() => match message {
                    Some(Message::Event(event)) => on_event(event?.decode()?)?,
                    Some(Message::Reply(answer, frame)) => {
                        let _ = answer.send(frame.decode().and_then(reply_result));
                    }
                    None => bail!("The browser helper stopped; the browser state is unknown."),
                }
            }
        }
    }

    pub(crate) async fn next_event(&mut self) -> Option<Result<Value>> {
        loop {
            match self.events.recv().await? {
                Message::Event(event) => return Some(event.and_then(|frame| frame.decode())),
                Message::Reply(answer, frame) => {
                    let _ = answer.send(frame.decode().and_then(reply_result));
                }
            }
        }
    }

    /// Asks the helper to close and waits up to `grace` before killing it. Returns
    /// false when it had to be killed.
    pub(crate) async fn shutdown(&mut self, grace: Duration) -> bool {
        // Stop does not wait for room in either queue. The dispatcher keeps
        // ownership of the child until it has been killed and reaped.
        self.caller.stopping.store(true, Ordering::Release);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(grace);
        }
        matches!((&mut self.task).await, Ok(true))
    }
}

fn reply_result(mut value: Value) -> Result<Value> {
    if value.get("ok") == Some(&Value::Bool(true)) {
        Ok(value["result"].take())
    } else {
        let message = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("The browser helper failed.");
        let cause = value
            .get("cause")
            .and_then(Value::as_str)
            .filter(|cause| {
                (1..=CAUSE_LIMIT).contains(&cause.len())
                    && cause.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            })
            .map(str::to_owned);
        let detail = value
            .get("detail")
            .and_then(Value::as_str)
            .map(|detail| bounded(detail, DETAIL_LIMIT))
            .filter(|detail| !detail.is_empty());
        Err(Refused {
            message: message.chars().take(ERROR_LIMIT).collect(),
            cause,
            detail,
        }
        .into())
    }
}

/// At most `limit` bytes of `text`, cut at a character boundary.
fn bounded(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

async fn dispatch(
    process: &mut Process,
    inbox: &mut mpsc::Receiver<Request>,
    events: &mpsc::Sender<Message>,
    hello: &mut Option<oneshot::Sender<u32>>,
) {
    let mut next_id = 1u64;
    let mut pending = HashMap::new();
    loop {
        tokio::select! {
            // Past MAX_PENDING requests, callers wait in the queue until answers come.
            request = inbox.recv(), if pending.len() < MAX_PENDING => match request {
                Some(Request::Call(mut value, reply)) => {
                    let id = next_id;
                    next_id += 1;
                    value["id"] = json!(id);
                    match process.send(&value) {
                        Ok(()) => {
                            pending.insert(id, reply);
                        }
                        Err(error) => {
                            let fatal = !error.is::<InputFull>();
                            let _ = reply.send(Err(error));
                            if fatal {
                                return;
                            }
                        }
                    }
                }
                None => return,
            },
            frame = process.next_raw_frame() => match frame {
                Some(Ok(frame)) => {
                    let value = match frame.decode() {
                        Ok(value) => value,
                        Err(error) => {
                            let _ = events.send(Message::Event(Err(error))).await;
                            return;
                        }
                    };
                    // The first line says the helper runs; it is never a reply.
                    if let Some(greeting) = value.get("hello") {
                        if let Some(hello) = hello.take() {
                            let pid = greeting.get("pid").and_then(Value::as_u64).unwrap_or(0);
                            let _ = hello.send(u32::try_from(pid).unwrap_or(0));
                        }
                        continue;
                    }
                    let message = if value.get("event").is_some() {
                        Message::Event(Ok(frame))
                    } else if let Some(reply) = value
                        .get("id")
                        .and_then(Value::as_u64)
                        .and_then(|id| pending.remove(&id))
                    {
                        Message::Reply(reply, frame)
                    } else {
                        continue;
                    };
                    if events.send(message).await.is_err() {
                        return;
                    }
                }
                Some(Err(error)) => {
                    let _ = events.send(Message::Event(Err(error))).await;
                    return;
                }
                None => return,
            }
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_signals_stop_even_with_full_queues() {
        let (requests, _inbox) = mpsc::channel(1);
        let (reply, _answer) = oneshot::channel();
        requests.try_send(Request::Call(json!({}), reply)).unwrap();
        let caller = Caller::new(requests);
        let (events, receiver) = mpsc::channel(1);
        events
            .try_send(Message::Event(Err(anyhow::anyhow!("test"))))
            .unwrap();
        let (stop, stopping) = oneshot::channel();
        let (ack, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            tokio::select! {
                grace = stopping => ack.send(grace.unwrap()).unwrap(),
                _ = events.send(Message::Event(Err(anyhow::anyhow!("test")))) => panic!("the event queue should be full"),
            }
            true
        });
        let mut helper = Helper {
            caller,
            events: receiver,
            stop: Some(stop),
            task,
            hello: None,
            tail: StderrTail::default(),
        };
        assert!(helper.shutdown(Duration::from_secs(3)).await);
        assert_eq!(stopped.await.unwrap(), Duration::from_secs(3));
    }
}
