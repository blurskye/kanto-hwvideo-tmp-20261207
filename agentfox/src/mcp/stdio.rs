use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io::{self, BufRead, Read, Write};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::{sleep_until, timeout_at, Instant};

use super::{
    capped_response, error_response, normalize_tool, request_key, stdio_request, validate_message,
    MAX_REQUEST_BYTES,
};
use crate::capabilities::{McpTerminal, NormalizedMcpCall};
use crate::client::{AsyncDaemonClient, DaemonClient, MAX_RESPONSE_BYTES};
use crate::config::DaemonConfig;

const MAX_REQUESTS: usize = 32;
const EOF_GRACE: Duration = Duration::from_secs(30);
const OUTPUT_SLOTS: usize = 64;

#[cfg(test)]
mod tests;

enum Input {
    Message(Value),
    Invalid(Value),
    Blank,
}

fn read_frame(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Option<Input>> {
    line.clear();
    let read = (&mut *reader)
        .take((MAX_REQUEST_BYTES + 2) as u64)
        .read_until(b'\n', line)?;
    if read == 0 {
        return Ok(None);
    }
    let frame = line.strip_suffix(b"\n").unwrap_or(line);
    if frame.len() > MAX_REQUEST_BYTES {
        if !line.ends_with(b"\n") {
            // Resynchronize without holding the rest of the oversized line in memory.
            reader.skip_until(b'\n')?;
        }
        return Ok(Some(Input::Invalid(error_response(
            None,
            -32600,
            "MCP frame exceeds 1 MB",
        ))));
    }
    if frame.iter().all(u8::is_ascii_whitespace) {
        return Ok(Some(Input::Blank));
    }
    Ok(Some(match serde_json::from_slice(frame) {
        Ok(message) => Input::Message(message),
        Err(_) => Input::Invalid(error_response(None, -32700, "parse error")),
    }))
}

struct Packet {
    bytes: Vec<u8>,
    _permit: OwnedSemaphorePermit,
}

struct Output {
    sender: mpsc::Sender<Packet>,
    budget: Arc<Semaphore>,
}

impl Output {
    fn new() -> (Self, mpsc::Receiver<Packet>) {
        let (sender, rx) = mpsc::channel(OUTPUT_SLOTS);
        (
            Self {
                sender,
                budget: Arc::new(Semaphore::new(2 * MAX_RESPONSE_BYTES)),
            },
            rx,
        )
    }

    async fn write(&self, msg: &Value, deadline: Option<Instant>) -> Result<(), String> {
        let bytes = capped_response(msg);
        let deadline = deadline.unwrap_or_else(|| Instant::now() + EOF_GRACE);
        timeout_at(deadline, async {
            let permit = self
                .budget
                .clone()
                .acquire_many_owned(bytes.len() as u32)
                .await
                .map_err(|_| "MCP stdout byte budget closed".to_string())?;
            self.sender
                .send(Packet {
                    bytes,
                    _permit: permit,
                })
                .await
                .map_err(|_| "MCP stdout writer closed".to_string())
        })
        .await
        .map_err(|_| "MCP stdout did not drain before the deadline".to_string())?
    }

    fn progress(&self, msg: &Value) {
        if self.sender.capacity() <= MAX_REQUESTS {
            return;
        }
        let bytes = capped_response(msg);
        if let Ok(permit) = self
            .budget
            .clone()
            .try_acquire_many_owned(bytes.len() as u32)
        {
            let _ = self.sender.try_send(Packet {
                bytes,
                _permit: permit,
            });
        }
    }
}

fn writer_loop(mut writer: impl Write, mut packets: mpsc::Receiver<Packet>) -> io::Result<()> {
    while let Some(packet) = packets.blocking_recv() {
        writer.write_all(&packet.bytes)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    Ok(())
}

#[derive(Default)]
struct Sessions {
    all: bool,
    names: HashSet<String>,
}

impl Sessions {
    fn add(&mut self, call: &NormalizedMcpCall) {
        if !call.run.is_empty() {
            for step in &call.run {
                self.add(step);
            }
        } else if call.terminal == Some(McpTerminal::CloseAll) {
            self.all = true;
        } else if call.terminal.is_none()
            && !(call.command == Some("events") && call.payload["action"] == "wait")
        {
            // A long-poll must not hold the lane for the work that may emit its event.
            self.names.insert(call.session.clone());
        }
    }

    fn intersects(&self, other: &Self) -> bool {
        (self.all && (other.all || !other.names.is_empty()))
            || (other.all && !self.names.is_empty())
            || !self.names.is_disjoint(&other.names)
    }

    fn include(&mut self, other: &Self) {
        self.all |= other.all;
        self.names.extend(other.names.iter().cloned());
    }
}

struct Job {
    id: Value,
    key: String,
    generation: u64,
    sessions: Sessions,
    message: Value,
}

struct Running {
    sessions: Sessions,
    task: AbortHandle,
}

enum Notice {
    Progress(String, u64, Value),
    Complete(String, u64, Value),
}

struct Completion {
    sender: mpsc::UnboundedSender<Notice>,
    identity: Option<(String, u64, Value)>,
}

impl Completion {
    fn finish(&mut self, response: Option<Value>) {
        if let Some((key, generation, id)) = self.identity.take() {
            let output = response
                .unwrap_or_else(|| error_response(Some(id), -32603, "AgentFox request failed"));
            let _ = self.sender.send(Notice::Complete(key, generation, output));
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        // Panic/premature exit must free the slot. Cancellation removes the ID
        // first; that generation's completion will only release its session lane.
        self.finish(None);
    }
}

type Progress = Box<dyn Fn(Value) + Send>;

#[derive(Default)]
struct Schedule {
    generation: u64,
    ids: HashMap<String, u64>,
    pending: VecDeque<Job>,
    running: HashMap<u64, Running>,
}

impl Schedule {
    fn admit(&mut self, message: Value) -> Result<(), Value> {
        let id = message["id"].clone();
        let Some(key) = request_key(&id) else {
            return Err(error_response(None, -32600, "invalid JSON-RPC id"));
        };
        if self.ids.contains_key(&key) {
            return Err(error_response(None, -32600, "duplicate active JSON-RPC id"));
        }
        if self.pending.len() + self.running.len() >= MAX_REQUESTS {
            return Err(error_response(
                Some(id),
                -32000,
                "too many active MCP requests",
            ));
        }
        self.generation += 1;
        self.ids.insert(key.clone(), self.generation);
        let mut sessions = Sessions::default();
        if message["method"] == "tools/call" {
            if let Ok(call) = normalize_tool(&message) {
                sessions.add(&call);
            }
        }
        self.pending.push_back(Job {
            id,
            key,
            generation: self.generation,
            sessions,
            message,
        });
        Ok(())
    }

    fn cancel(&mut self, id: &Value) {
        if let Some(generation) = request_key(id).and_then(|key| self.ids.remove(&key)) {
            if let Some(running) = self.running.get(&generation) {
                running.task.abort();
            } else {
                self.pending.retain(|job| job.generation != generation);
            }
        }
    }

    fn on_notice(&mut self, notice: Notice) -> Option<Value> {
        match notice {
            Notice::Progress(key, generation, value) => {
                (self.ids.get(&key) == Some(&generation)).then_some(value)
            }
            Notice::Complete(key, generation, value) => {
                self.running.remove(&generation);
                if self.ids.get(&key) != Some(&generation) {
                    return None;
                }
                self.ids.remove(&key);
                Some(value)
            }
        }
    }

    fn pump<F, Fut>(&mut self, execute: &F, notices: &mpsc::UnboundedSender<Notice>)
    where
        F: Fn(Value, Progress) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = Option<Value>> + Send + 'static,
    {
        let mut blocked = Sessions::default();
        for running in self.running.values() {
            blocked.include(&running.sessions);
        }
        let mut index = 0;
        while let Some(job) = self.pending.get(index) {
            let waits = blocked.intersects(&job.sessions);
            // An older waiting job also blocks younger work on its other sessions.
            blocked.include(&job.sessions);
            if waits {
                index += 1;
                continue;
            }
            let job = self.pending.remove(index).expect("queued request");
            let execute = execute.clone();
            let generation = job.generation;
            let key = job.key;
            let progress_sender = notices.clone();
            let progress_key = key.clone();
            let completion = Completion {
                sender: notices.clone(),
                identity: Some((key, generation, job.id)),
            };
            // Move the guard into the future before spawn: abort before first
            // poll also releases its slot and session lanes.
            let task = tokio::spawn(async move {
                let mut completion = completion;
                let progress: Progress = Box::new(move |value| {
                    let _ = progress_sender.send(Notice::Progress(
                        progress_key.clone(),
                        generation,
                        value,
                    ));
                });
                completion.finish(execute(job.message, progress).await);
            });
            self.running.insert(
                generation,
                Running {
                    sessions: job.sessions,
                    task: task.abort_handle(),
                },
            );
        }
    }
}

impl Drop for Schedule {
    fn drop(&mut self) {
        for running in self.running.values() {
            running.task.abort();
        }
    }
}

async fn serve<F, Fut>(
    mut input: mpsc::Receiver<Result<Input, String>>,
    output: Output,
    mut writer_done: oneshot::Receiver<io::Result<()>>,
    execute: F,
    grace: Duration,
) -> Result<(), String>
where
    F: Fn(Value, Progress) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Option<Value>> + Send + 'static,
{
    let (notices_tx, mut notices) = mpsc::unbounded_channel();
    let mut schedule = Schedule::default();
    let mut deadline = None;
    loop {
        if deadline.is_some() && schedule.pending.is_empty() && schedule.running.is_empty() {
            break;
        }
        tokio::select! {
            biased;
            result = &mut writer_done => return writer_error(result),
            frame = input.recv(), if deadline.is_none() => {
                match frame.transpose()? {
                    Some(Input::Blank) => {}
                    Some(Input::Invalid(error)) => output.write(&error, deadline).await?,
                    Some(Input::Message(msg)) => match validate_message(&msg) {
                        Err(error) => output.write(&error, deadline).await?,
                        Ok(true) if msg["method"] == "notifications/cancelled" =>
                            schedule.cancel(&msg["params"]["requestId"]),
                        Ok(true) => {}
                        Ok(false) => {
                            if let Err(error) = schedule.admit(msg) {
                                output.write(&error, deadline).await?;
                            }
                        }
                    },
                    None => deadline = Some(Instant::now() + grace),
                }
            }
            _ = async { if let Some(deadline) = deadline { sleep_until(deadline).await; } }, if deadline.is_some() =>
                return Err("MCP stdin closed; outstanding requests exceeded the drain deadline".into()),
            Some(notice) = notices.recv() => {
                let is_progress = matches!(&notice, Notice::Progress(..));
                if let Some(message) = schedule.on_notice(notice) {
                    if is_progress {
                        // Progress is optional; keep capacity for replies.
                        output.progress(&message);
                    } else {
                        output.write(&message, deadline).await?;
                    }
                }
            }
        }
        schedule.pump(&execute, &notices_tx);
    }
    drop(output);
    match timeout_at(deadline.expect("EOF deadline"), writer_done).await {
        Ok(result) => writer_error(result),
        Err(_) => Err("MCP stdout did not finish before the drain deadline".into()),
    }
}

fn writer_error(result: Result<io::Result<()>, oneshot::error::RecvError>) -> Result<(), String> {
    result
        .map_err(|_| "MCP stdout writer exited".to_string())?
        .map_err(|error| format!("MCP stdout: {error}"))
}

pub fn run_mcp(config: DaemonConfig) -> Result<(), String> {
    if std::env::var_os("AGENTFOX_ENGINE_BROWSER").is_some() {
        if let Err(error) = DaemonClient::new(config.clone()).ensure_running() {
            eprintln!("agentfox: daemon unavailable during MCP startup: {error}");
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| format!("start MCP runtime: {error}"))?;
    let client = Arc::new(AsyncDaemonClient::new(config)?);
    let (input_tx, input) = mpsc::channel(MAX_REQUESTS);
    std::thread::Builder::new()
        .name("mcp-stdin".into())
        .spawn(move || {
            let mut reader = io::stdin().lock();
            let mut buffer = Vec::new();
            loop {
                match read_frame(&mut reader, &mut buffer) {
                    Ok(Some(frame)) => {
                        if input_tx.blocking_send(Ok(frame)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        let _ = input_tx.blocking_send(Err(format!("MCP stdin: {error}")));
                        break;
                    }
                }
            }
        })
        .map_err(|error| format!("start MCP stdin reader: {error}"))?;

    let (output, output_rx) = Output::new();
    let (writer_done_tx, writer_done) = oneshot::channel();
    std::thread::Builder::new()
        .name("mcp-stdout".into())
        .spawn(move || {
            let _ = writer_done_tx.send(writer_loop(io::stdout().lock(), output_rx));
        })
        .map_err(|error| format!("start MCP stdout writer: {error}"))?;

    let result = runtime.block_on(serve(
        input,
        output,
        writer_done,
        move |message, progress| {
            let client = client.clone();
            async move { stdio_request(&client, &message, progress).await }
        },
        EOF_GRACE,
    ));
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}
