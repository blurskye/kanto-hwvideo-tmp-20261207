//! Bounded WebDriver BiDi transport and Firefox process lifecycle.

use crate::resource::{BrowserLimits, CgroupScope};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
#[cfg(all(test, target_os = "linux"))]
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
#[cfg(all(test, target_os = "linux"))]
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const MAX_MESSAGE: usize = 64 * 1024 * 1024;
const MAX_QUEUED_PACKETS: usize = 1024;
const MAX_BROADCAST_EVENTS: usize = 256;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const DATA_COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
/// A cold engine on slow hardware can take this long to answer its first command.
const STATUS_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const PROFILE_LOCK: &str = ".agentfox.lock";

fn command_timeout(method: &str) -> Duration {
    match method {
        "network.getData" => DATA_COMMAND_TIMEOUT,
        "session.status" => STATUS_COMMAND_TIMEOUT,
        _ => COMMAND_TIMEOUT,
    }
}

fn command_timeout_error(method: &str) -> String {
    format!(
        "BiDi {method} timed out after {} seconds; command retired; connection remains available",
        command_timeout(method).as_secs()
    )
}
const EVENT_WAIT: Duration = Duration::from_millis(750);
const MAX_INSPECT_REQUESTS: usize = 64;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_TOTAL_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_INSPECT_OUTPUT: usize = 8 * 1024 * 1024;
const MAX_DOM_DEPTH: u8 = 12;
const CAPSULE_START_TIMEOUT: Duration = Duration::from_secs(5);
const RENDER_VIEWPORT_WIDTH: u32 = 1024;
const RENDER_VIEWPORT_HEIGHT: u32 = 640;
const CAPSULE_OUTPUT_WIDTH: u32 = 1920;
const CAPSULE_OUTPUT_HEIGHT: u32 = 1080;
const CAPSULE_WINDOW_WIDTH: u32 = 1200;
const CAPSULE_WINDOW_HEIGHT: u32 = 800;
const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;
const MAX_JOURNAL_EVENTS: usize = 2_048;
const MAX_JOURNAL_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum JournalKind {
    Network,
    Console,
    Download,
}

#[derive(Default)]
struct JournalBuffer {
    recording: bool,
    max_events: usize,
    bytes: usize,
    bytes_by_method: HashMap<String, usize>,
    dropped: u64,
    dropped_by_method: HashMap<String, u64>,
    events: VecDeque<Value>,
}

#[derive(Default)]
struct EventJournals {
    context_top: HashMap<String, String>,
    realm_top: HashMap<String, String>,
    top_epoch: HashMap<String, u64>,
    buffers: HashMap<(JournalKind, String), JournalBuffer>,
}

impl EventJournals {
    fn update_contexts(&mut self, contexts: &HashMap<String, String>) {
        self.context_top.extend(contexts.clone());
    }

    fn start(&mut self, kind: JournalKind, top: &str, max_events: usize) {
        let buffer = self.buffers.entry((kind, top.to_string())).or_default();
        buffer.recording = true;
        buffer.max_events = max_events.clamp(1, MAX_JOURNAL_EVENTS);
    }

    fn stop(&mut self, kind: JournalKind, top: &str) {
        if let Some(buffer) = self.buffers.get_mut(&(kind, top.to_string())) {
            buffer.recording = false;
        }
    }

    fn clear(&mut self, kind: JournalKind, top: &str) {
        if let Some(buffer) = self.buffers.get_mut(&(kind, top.to_string())) {
            buffer.events.clear();
            buffer.bytes = 0;
            buffer.bytes_by_method.clear();
            buffer.dropped = 0;
            buffer.dropped_by_method.clear();
        }
    }

    fn snapshot(&self, kind: JournalKind, top: &str) -> (bool, u64, usize, Vec<Value>) {
        self.buffers
            .get(&(kind, top.to_string()))
            .map(|buffer| {
                (
                    buffer.recording,
                    buffer.dropped,
                    buffer.bytes,
                    buffer.events.iter().cloned().collect(),
                )
            })
            .unwrap_or((false, 0, 0, Vec::new()))
    }

    fn method_stats(&self, kind: JournalKind, top: &str, method: &str) -> (u64, usize) {
        self.buffers
            .get(&(kind, top.to_string()))
            .map(|buffer| {
                (
                    buffer.dropped_by_method.get(method).copied().unwrap_or(0),
                    buffer.bytes_by_method.get(method).copied().unwrap_or(0),
                )
            })
            .unwrap_or_default()
    }

    fn capture(&mut self, packet: &Value) -> bool {
        let Some(method) = packet.get("method").and_then(Value::as_str) else {
            return false;
        };
        if method == "browsingContext.contextCreated" {
            if let Some(params) = packet.get("params") {
                if let Some(context) = params.get("context").and_then(Value::as_str) {
                    let top = params
                        .get("parent")
                        .and_then(Value::as_str)
                        .and_then(|parent| self.context_top.get(parent))
                        .cloned()
                        .unwrap_or_else(|| context.to_string());
                    self.context_top.insert(context.to_string(), top);
                }
            }
            return true;
        }
        if method == "browsingContext.navigationCommitted" {
            if let Some(context) = packet
                .get("params")
                .and_then(|value| value.get("context"))
                .and_then(Value::as_str)
            {
                if let Some(top) = self.context_top.get(context).cloned() {
                    if top == context {
                        let epoch = self.top_epoch.entry(top).or_default();
                        *epoch = epoch.saturating_add(1);
                    }
                }
            }
            return false;
        }
        if method == "script.realmCreated" {
            if let Some(realm) = packet.get("params").and_then(|value| value.get("realm")) {
                if let Some(id) = realm.get("realm").and_then(Value::as_str) {
                    let top = realm
                        .get("context")
                        .and_then(Value::as_str)
                        .and_then(|context| self.context_top.get(context))
                        .cloned()
                        .or_else(|| {
                            realm
                                .get("owners")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .find_map(|owner| {
                                    owner
                                        .as_str()
                                        .and_then(|owner| self.realm_top.get(owner))
                                        .cloned()
                                })
                        });
                    if let Some(top) = top {
                        self.realm_top.insert(id.to_string(), top);
                    }
                }
            }
            return self.any_recording(JournalKind::Console);
        }
        if method == "script.realmDestroyed" {
            if let Some(realm) = packet
                .get("params")
                .and_then(|value| value.get("realm"))
                .and_then(Value::as_str)
            {
                self.realm_top.remove(realm);
            }
            return self.any_recording(JournalKind::Console);
        }

        let kind = if method.starts_with("network.")
            || matches!(
                method,
                "agentfox:browser.eventSourceEvent" | "agentfox:browser.webSocketEvent"
            ) {
            JournalKind::Network
        } else if matches!(
            method,
            "log.entryAdded" | "agentfox:browser.workerLogEntryAdded"
        ) {
            JournalKind::Console
        } else if matches!(
            method,
            "browsingContext.downloadWillBegin" | "browsingContext.downloadEnd"
        ) {
            JournalKind::Download
        } else {
            return false;
        };
        let params = packet.get("params").unwrap_or(&Value::Null);
        let context = params.get("context").and_then(Value::as_str).or_else(|| {
            params
                .get("source")
                .and_then(|source| source.get("context"))
                .and_then(Value::as_str)
        });
        let realm = params
            .get("source")
            .and_then(|source| source.get("realm"))
            .and_then(Value::as_str);
        let routed = context
            .and_then(|context| self.context_top.get(context))
            .cloned()
            .or_else(|| realm.and_then(|realm| self.realm_top.get(realm)).cloned());
        let active: Vec<String> = self
            .buffers
            .iter()
            .filter(|((candidate, _), buffer)| *candidate == kind && buffer.recording)
            .map(|((_, top), _)| top.clone())
            .collect();
        let targets = match routed {
            Some(top) if active.iter().any(|candidate| candidate == &top) => vec![(top, false)],
            Some(_) => Vec::new(),
            None if active.len() == 1 => vec![(active[0].clone(), true)],
            None => active.into_iter().map(|top| (top, true)).collect(),
        };
        if targets.is_empty() {
            return false;
        }
        for (top, ambiguous) in targets {
            let mut event = packet.clone();
            if let Some(object) = event.as_object_mut() {
                object.insert(
                    "agentfox".into(),
                    json!({"topContext": &top, "ambiguousContext": ambiguous, "navigationEpoch": self.top_epoch.get(&top).copied().unwrap_or_default()}),
                );
            }
            self.push(kind, &top, event);
        }
        true
    }

    fn any_recording(&self, kind: JournalKind) -> bool {
        self.buffers
            .iter()
            .any(|((candidate, _), buffer)| *candidate == kind && buffer.recording)
    }

    fn push(&mut self, kind: JournalKind, top: &str, event: Value) {
        let Some(buffer) = self.buffers.get_mut(&(kind, top.to_string())) else {
            return;
        };
        let size = serde_json::to_vec(&event).map_or(0, |bytes| bytes.len());
        let method = event
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        while !buffer.events.is_empty()
            && (buffer.events.len() >= buffer.max_events
                || buffer.bytes.saturating_add(size) > MAX_JOURNAL_BYTES)
        {
            if let Some(removed) = buffer.events.pop_front() {
                let removed_size = serde_json::to_vec(&removed).map_or(0, |bytes| bytes.len());
                let removed_method = removed
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                buffer.bytes = buffer.bytes.saturating_sub(removed_size);
                if let Some(bytes) = buffer.bytes_by_method.get_mut(removed_method) {
                    *bytes = bytes.saturating_sub(removed_size);
                }
                *buffer
                    .dropped_by_method
                    .entry(removed_method.to_string())
                    .or_default() += 1;
                buffer.dropped = buffer.dropped.saturating_add(1);
            }
        }
        if size > MAX_JOURNAL_BYTES {
            *buffer.dropped_by_method.entry(method).or_default() += 1;
            buffer.dropped = buffer.dropped.saturating_add(1);
            return;
        }
        buffer.bytes = buffer.bytes.saturating_add(size);
        *buffer.bytes_by_method.entry(method).or_default() += size;
        buffer.events.push_back(event);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderMode {
    NativeHeadless,
    Headed,
    Capsule,
}

impl RenderMode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "native-headless" => Ok(Self::NativeHeadless),
            "headed" => Ok(Self::Headed),
            "capsule" => Ok(Self::Capsule),
            _ => Err("render mode must be one of: native-headless, headed, capsule".into()),
        }
    }

    fn from_env() -> Result<Self, String> {
        match std::env::var("AGENTFOX_ENGINE_RENDER_MODE") {
            Ok(value) => Self::parse(&value),
            Err(std::env::VarError::NotPresent) => Ok(Self::NativeHeadless),
            Err(error) => Err(format!("AGENTFOX_ENGINE_RENDER_MODE: {error}")),
        }
    }

    pub(crate) fn from_launch_options(payload: &Value) -> Result<Self, String> {
        Self::from_launch_options_or(payload, Self::from_env)
    }

    fn from_launch_options_or(
        payload: &Value,
        fallback: impl FnOnce() -> Result<Self, String>,
    ) -> Result<Self, String> {
        match payload
            .get("launch_options")
            .and_then(|options| options.get("headless"))
        {
            Some(Value::Bool(true)) => Ok(Self::NativeHeadless),
            Some(Value::Bool(false)) => Ok(Self::Headed),
            Some(Value::String(value)) if value == "virtual" => Ok(Self::Capsule),
            Some(_) => Err("launch_options.headless must be true, false, or virtual".into()),
            None => fallback(),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::NativeHeadless => "native-headless",
            Self::Headed => "headed",
            Self::Capsule => "capsule",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EngineTransport {
    Pipe,
    WebSocket { port: u16 },
}

pub(crate) fn web_push_enabled(payload: &Value) -> Result<bool, String> {
    match payload
        .get("launch_options")
        .and_then(|options| options.get("web_push"))
    {
        Some(Value::Bool(enabled)) => Ok(*enabled),
        Some(_) => Err("launch_options.web_push must be a boolean".into()),
        None => match std::env::var("AGENTFOX_WEB_PUSH") {
            Ok(value) if matches!(value.as_str(), "1" | "true") => Ok(true),
            Ok(value) if matches!(value.as_str(), "0" | "false") => Ok(false),
            Ok(_) => Err("AGENTFOX_WEB_PUSH must be one of: 0, 1, false, true".into()),
            Err(std::env::VarError::NotPresent) => Ok(false),
            Err(error) => Err(format!("AGENTFOX_WEB_PUSH: {error}")),
        },
    }
}

impl EngineTransport {
    pub(crate) fn from_launch_options(payload: &Value) -> Result<Self, String> {
        let options = payload.get("launch_options").and_then(Value::as_object);
        let transport = options
            .and_then(|options| options.get("engine_transport"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| std::env::var("AGENTFOX_ENGINE_TRANSPORT").ok())
            .unwrap_or_else(|| "pipe".into());
        let configured_port = options
            .and_then(|options| options.get("bidi_port"))
            .map(|value| {
                value
                    .as_u64()
                    .filter(|port| *port <= u16::MAX as u64)
                    .map(|port| port as u16)
                    .ok_or_else(|| {
                        "launch_options.bidi_port must be an integer from 0 to 65535".to_string()
                    })
            })
            .transpose()?;
        let environment_port = || -> Result<u16, String> {
            match std::env::var("AGENTFOX_BIDI_PORT") {
                Ok(value) => value
                    .parse::<u16>()
                    .map_err(|_| "AGENTFOX_BIDI_PORT must be an integer from 0 to 65535".into()),
                Err(std::env::VarError::NotPresent) => Ok(0),
                Err(error) => Err(format!("AGENTFOX_BIDI_PORT: {error}")),
            }
        };
        match transport.as_str() {
            "pipe" if configured_port.is_some() => {
                Err("launch_options.bidi_port requires engine_transport=websocket".into())
            }
            "pipe" => Ok(Self::Pipe),
            "websocket" => Ok(Self::WebSocket {
                port: configured_port.unwrap_or(environment_port()?),
            }),
            _ => Err("engine transport must be one of: pipe, websocket".into()),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pipe => "pipe",
            Self::WebSocket { .. } => "websocket",
        }
    }
}

/// One direction of the engine's BiDi pipe: a socket on Unix, an anonymous pipe on Windows.
type PipeReader = Box<dyn tokio::io::AsyncRead + Send + Unpin>;
type PipeWriter = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;

struct MessageReader {
    stream: PipeReader,
    pending: Vec<u8>,
}

impl MessageReader {
    async fn next(&mut self) -> Result<Value, String> {
        loop {
            if let Some(end) = self.pending.iter().position(|byte| *byte == 0) {
                let frame: Vec<u8> = self.pending.drain(..=end).collect();
                return serde_json::from_slice(&frame[..frame.len() - 1])
                    .map_err(|error| format!("invalid BiDi JSON: {error}"));
            }
            let mut chunk = [0_u8; 64 * 1024];
            let count = self
                .stream
                .read(&mut chunk)
                .await
                .map_err(|error| format!("read BiDi pipe: {error}"))?;
            if count == 0 {
                return Err("BiDi connection closed".into());
            }
            if self.pending.len() + count > MAX_MESSAGE {
                return Err("BiDi message exceeded 64 MiB".into());
            }
            self.pending.extend_from_slice(&chunk[..count]);
        }
    }
}

type WebSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

enum WireTransport {
    Pipe {
        reader: MessageReader,
        writer: PipeWriter,
    },
    WebSocket(Box<WebSocket>),
}

struct BidiWire {
    transport: WireTransport,
    next_id: u64,
    issued_ids: HashSet<u64>,
    retired_ids: HashSet<u64>,
    events: VecDeque<Value>,
    event_sender: broadcast::Sender<Value>,
    journals: Arc<StdMutex<EventJournals>>,
    failed: Option<String>,
}

impl BidiWire {
    fn new_pipe(
        read: PipeReader,
        write: PipeWriter,
        journals: Arc<StdMutex<EventJournals>>,
        event_sender: broadcast::Sender<Value>,
    ) -> Self {
        Self::with_transport(
            WireTransport::Pipe {
                reader: MessageReader {
                    stream: read,
                    pending: Vec::new(),
                },
                writer: write,
            },
            journals,
            event_sender,
        )
    }

    fn new_websocket(
        websocket: WebSocket,
        journals: Arc<StdMutex<EventJournals>>,
        event_sender: broadcast::Sender<Value>,
    ) -> Self {
        Self::with_transport(
            WireTransport::WebSocket(Box::new(websocket)),
            journals,
            event_sender,
        )
    }

    fn with_transport(
        transport: WireTransport,
        journals: Arc<StdMutex<EventJournals>>,
        event_sender: broadcast::Sender<Value>,
    ) -> Self {
        Self {
            transport,
            next_id: 0,
            issued_ids: HashSet::new(),
            retired_ids: HashSet::new(),
            events: VecDeque::new(),
            event_sender,
            journals,
            failed: None,
        }
    }

    async fn call_cancellable<T>(
        &mut self,
        method: &str,
        params: Value,
        reply: &mut oneshot::Sender<T>,
    ) -> Result<Cancellable<Result<Value, String>>, String> {
        let id = self.send_command(method, params).await?;
        let result = tokio::time::timeout(command_timeout(method), async {
            loop {
                tokio::select! {
                    biased;
                    _ = reply.closed() => {
                        self.retire_response_id(id)?;
                        return Ok(Cancellable::Cancelled);
                    }
                    packet = self.read_classified_packet() => {
                        let (packet, kind) = packet?;
                        match kind {
                            PacketKind::Response(packet_id) if packet_id == id => {
                                self.complete_response_id(id)?;
                                return Ok(Cancellable::Completed(command_result(method, packet)));
                            }
                            PacketKind::Response(packet_id) if self.retired_ids.remove(&packet_id) => {}
                            PacketKind::Response(packet_id) => {
                                return self.fail(format!("unexpected BiDi response id {packet_id}; expected {id}"));
                            }
                            PacketKind::Event => self.queue_event(packet)?,
                        }
                    }
                }
            }
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => {
                self.retire_response_id(id)?;
                Ok(Cancellable::Completed(Err(command_timeout_error(method))))
            }
        }
    }

    async fn call_actor_owned(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.send_command(method, params).await?;
        let result = tokio::time::timeout(command_timeout(method), async {
            loop {
                let (packet, kind) = self.read_classified_packet().await?;
                match kind {
                    PacketKind::Response(packet_id) if packet_id == id => {
                        self.complete_response_id(id)?;
                        return command_result(method, packet);
                    }
                    PacketKind::Response(packet_id) if self.retired_ids.remove(&packet_id) => {}
                    PacketKind::Response(packet_id) => {
                        return self.fail(format!(
                            "unexpected BiDi response id {packet_id}; expected {id}"
                        ));
                    }
                    PacketKind::Event => self.queue_event(packet)?,
                }
            }
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => {
                self.retire_response_id(id)?;
                Err(command_timeout_error(method))
            }
        }
    }

    async fn call_until_event_cancellable<T>(
        &mut self,
        method: &str,
        params: Value,
        event_methods: &[String],
        finish_after_cancellation: bool,
        reply: &mut oneshot::Sender<T>,
    ) -> Result<Cancellable<Result<(Value, bool), String>>, String> {
        let id = self.send_command(method, params).await?;
        let result = tokio::time::timeout(command_timeout(method), async {
            let mut caller_cancelled = false;
            loop {
                tokio::select! {
                    biased;
                    _ = reply.closed(), if !caller_cancelled => {
                        if finish_after_cancellation {
                            caller_cancelled = true;
                        } else {
                            self.retire_response_id(id)?;
                            return Ok(Cancellable::Cancelled);
                        }
                    }
                    packet = self.read_classified_packet() => {
                        let (packet, kind) = packet?;
                        match kind {
                            PacketKind::Response(packet_id) if packet_id == id => {
                                self.complete_response_id(id)?;
                                let result = command_result(method, packet).map(|value| (value, false));
                                return Ok(if caller_cancelled {
                                    Cancellable::ActorOwned(result)
                                } else {
                                    Cancellable::Completed(result)
                                });
                            }
                            PacketKind::Response(packet_id) if self.retired_ids.remove(&packet_id) => {}
                            PacketKind::Response(packet_id) => {
                                return self.fail(format!("unexpected BiDi response id {packet_id}; expected {id}"));
                            }
                            PacketKind::Event if packet.get("method").and_then(Value::as_str)
                                == Some("browsingContext.userPromptOpened")
                                && packet.get("params").and_then(|params| params.get("type")).and_then(Value::as_str)
                                    == Some("beforeunload") => self.queue_event(packet)?,
                            PacketKind::Event if packet.get("method").and_then(Value::as_str)
                                .is_some_and(|event| event_methods.iter().any(|wanted| wanted == event)) => {
                                self.retire_response_id(id)?;
                                self.queue_event(packet)?;
                                let result = Ok((json!({}), true));
                                return Ok(if caller_cancelled {
                                    Cancellable::ActorOwned(result)
                                } else {
                                    Cancellable::Completed(result)
                                });
                            }
                            PacketKind::Event => self.queue_event(packet)?,
                        }
                    }
                }
            }
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => {
                self.retire_response_id(id)?;
                Ok(Cancellable::Completed(Err(command_timeout_error(method))))
            }
        }
    }

    async fn next_event_where_cancellable<T, F>(
        &mut self,
        timeout: Duration,
        predicate: F,
        reply: &mut oneshot::Sender<T>,
    ) -> Result<Cancellable<Option<Value>>, String>
    where
        F: Fn(&Value) -> bool,
    {
        if let Some(index) = self.events.iter().position(&predicate) {
            return Ok(Cancellable::Completed(self.events.remove(index)));
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            tokio::select! {
                biased;
                _ = reply.closed() => return Ok(Cancellable::Cancelled),
                _ = tokio::time::sleep_until(deadline) => return Ok(Cancellable::Completed(None)),
                packet = self.read_classified_packet() => {
                    let (packet, kind) = packet?;
                    match kind {
                        PacketKind::Response(id) => self.reject_unexpected_response(id)?,
                        PacketKind::Event if predicate(&packet) => return Ok(Cancellable::Completed(Some(packet))),
                        PacketKind::Event => self.queue_event(packet)?,
                    }
                }
            }
        }
    }

    async fn send_command(&mut self, method: &str, params: Value) -> Result<u64, String> {
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| "BiDi command id exhausted".to_string())?;
        let id = self.next_id;
        let bytes = serde_json::to_vec(&json!({
            "id": id,
            "method": method,
            "params": params,
        }))
        .map_err(|error| format!("encode BiDi command: {error}"))?;
        if bytes.len() >= MAX_MESSAGE {
            return Err("BiDi command exceeded 64 MiB".into());
        }
        let write_result = match &mut self.transport {
            WireTransport::Pipe { writer, .. } => {
                let mut frame = bytes;
                frame.push(0);
                match writer.write_all(&frame).await {
                    Ok(()) => writer.flush().await,
                    Err(error) => Err(error),
                }
                .map_err(|error| format!("write BiDi pipe: {error}"))
            }
            WireTransport::WebSocket(websocket) => websocket
                .send(Message::Text(
                    String::from_utf8(bytes)
                        .expect("serde_json always emits UTF-8")
                        .into(),
                ))
                .await
                .map_err(|error| format!("write BiDi WebSocket: {error}")),
        };
        if let Err(error) = write_result {
            return self.fail(error);
        }
        if !self.issued_ids.insert(id) {
            return self.fail(format!("duplicate issued BiDi command id {id}"));
        }
        Ok(id)
    }

    async fn read_packet(&mut self) -> Result<Value, String> {
        loop {
            let packet = match &mut self.transport {
                WireTransport::Pipe { reader, .. } => reader.next().await,
                WireTransport::WebSocket(websocket) => match websocket.next().await {
                    Some(Ok(Message::Text(text))) => serde_json::from_slice(text.as_bytes())
                        .map_err(|error| format!("invalid BiDi WebSocket JSON: {error}")),
                    Some(Ok(Message::Binary(bytes))) => serde_json::from_slice(&bytes)
                        .map_err(|error| format!("invalid BiDi WebSocket JSON: {error}")),
                    Some(Ok(Message::Ping(bytes))) => {
                        websocket
                            .send(Message::Pong(bytes))
                            .await
                            .map_err(|error| format!("reply to BiDi WebSocket ping: {error}"))?;
                        continue;
                    }
                    Some(Ok(Message::Pong(_))) | Some(Ok(Message::Frame(_))) => continue,
                    Some(Ok(Message::Close(frame))) => Err(frame.map_or_else(
                        || "BiDi WebSocket closed".to_string(),
                        |frame| format!("BiDi WebSocket closed: {}", frame.reason),
                    )),
                    Some(Err(error)) => Err(format!("read BiDi WebSocket: {error}")),
                    None => Err("BiDi WebSocket closed".into()),
                },
            };
            return match packet {
                Ok(packet) => Ok(packet),
                Err(error) => self.fail(error),
            };
        }
    }

    async fn read_classified_packet(&mut self) -> Result<(Value, PacketKind), String> {
        let packet = self.read_packet().await?;
        let kind = self.classify_packet(&packet)?;
        if kind == PacketKind::Event && self.event_sender.receiver_count() > 0 {
            let _ = self.event_sender.send(packet.clone());
        }
        Ok((packet, kind))
    }

    async fn next_classified_packet(&mut self) -> Result<(Value, PacketKind), String> {
        self.read_classified_packet().await
    }

    fn fail<T>(&mut self, error: String) -> Result<T, String> {
        self.failed = Some(error.clone());
        Err(error)
    }

    fn queue_event(&mut self, packet: Value) -> Result<(), String> {
        let captured = self
            .journals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .capture(&packet);
        let forwarded = match packet.get("method").and_then(Value::as_str) {
            Some("agentfox:browser.notification" | "network.responseCompleted") => true,
            Some("script.message") => {
                packet
                    .get("params")
                    .and_then(|params| params.get("channel"))
                    .and_then(Value::as_str)
                    == Some("agentfox-dom-mutations")
            }
            _ => false,
        };
        if captured || forwarded {
            return Ok(());
        }
        if self.events.len() >= MAX_QUEUED_PACKETS {
            return self.fail("too many queued BiDi events".into());
        }
        self.events.push_back(packet);
        Ok(())
    }

    fn classify_packet(&mut self, packet: &Value) -> Result<PacketKind, String> {
        let response_shaped = packet.get("id").is_some()
            || packet.get("result").is_some()
            || packet.get("type").is_some_and(|value| {
                !value.is_string() || matches!(value.as_str(), Some("success" | "error"))
            });
        if !response_shaped {
            return Ok(PacketKind::Event);
        }
        let result = match packet.get("id") {
            Some(Value::Number(number)) => number
                .as_u64()
                .map(PacketKind::Response)
                .ok_or_else(|| "BiDi response id is not an unsigned 64-bit integer".into()),
            Some(_) => Err("BiDi response id is not an unsigned 64-bit integer".into()),
            None => Err("BiDi response has no id".into()),
        };
        result
            .and_then(|kind| match packet.get("type").and_then(Value::as_str) {
                Some("success")
                    if packet.get("result").is_none()
                        || packet.get("error").is_some()
                        || packet.get("message").is_some() =>
                {
                    Err("BiDi success response has invalid result/error fields".into())
                }
                Some("error")
                    if packet.get("result").is_some()
                        || !packet.get("error").is_some_and(Value::is_string)
                        || !packet.get("message").is_some_and(Value::is_string) =>
                {
                    Err("BiDi error response has invalid result/error fields".into())
                }
                Some("success" | "error") => Ok(kind),
                _ => Err("BiDi response has invalid type".into()),
            })
            .or_else(|error| self.fail(error))
    }

    fn complete_response_id(&mut self, id: u64) -> Result<(), String> {
        if self.retired_ids.contains(&id) {
            return self.fail(format!("duplicate BiDi response id {id}"));
        }
        if !self.issued_ids.remove(&id) {
            return self.fail(format!("unexpected BiDi response id {id}"));
        }
        Ok(())
    }

    fn retire_response_id(&mut self, id: u64) -> Result<(), String> {
        if !self.issued_ids.remove(&id) {
            return self.fail(format!("cannot retire unknown BiDi response id {id}"));
        }
        if self.retired_ids.len() >= MAX_QUEUED_PACKETS {
            return self.fail("too many retired BiDi response ids".into());
        }
        self.retired_ids.insert(id);
        Ok(())
    }

    fn reject_unexpected_response(&mut self, id: u64) -> Result<(), String> {
        if self.retired_ids.remove(&id) {
            return Ok(());
        }
        if self.issued_ids.contains(&id) {
            return self.fail(format!("unexpected out-of-order BiDi response id {id}"));
        }
        self.fail(format!("unexpected BiDi response id {id}"))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PacketKind {
    Response(u64),
    Event,
}

enum Cancellable<T> {
    Completed(T),
    Cancelled,
    ActorOwned(T),
}

enum BidiRequest {
    Call {
        method: String,
        params: Value,
        permit: OwnedSemaphorePermit,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    CallUntilEvent {
        method: String,
        params: Value,
        event_methods: Vec<String>,
        permit: OwnedSemaphorePermit,
        reply: oneshot::Sender<Result<(Value, bool), String>>,
    },
    CallWithCleanup {
        method: String,
        params: Value,
        cleanup_method: String,
        cleanup_params: Value,
        permit: OwnedSemaphorePermit,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    CallWithCleanupUntilEvent {
        method: String,
        params: Value,
        cleanup_method: String,
        cleanup_params: Value,
        event_methods: Vec<String>,
        permit: OwnedSemaphorePermit,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    NextEvent {
        methods: Vec<String>,
        timeout: Duration,
        permit: OwnedSemaphorePermit,
        reply: oneshot::Sender<Result<Option<Value>, String>>,
    },
}

impl BidiRequest {
    fn reply_closed(&self) -> bool {
        match self {
            Self::Call { reply, .. } | Self::CallWithCleanup { reply, .. } => reply.is_closed(),
            Self::CallUntilEvent { reply, .. } => reply.is_closed(),
            Self::CallWithCleanupUntilEvent { reply, .. } => reply.is_closed(),
            Self::NextEvent { reply, .. } => reply.is_closed(),
        }
    }
}

#[derive(Clone)]
pub struct BidiConnection {
    requests: mpsc::Sender<BidiRequest>,
    failed: Arc<StdMutex<Option<String>>>,
    event_sender: broadcast::Sender<Value>,
    journals: Arc<StdMutex<EventJournals>>,
    permits: Arc<Semaphore>,
}

impl BidiConnection {
    /// A connection over a socket pair; only the scripted test sessions use it.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn new(read: StdUnixStream, write: StdUnixStream) -> Result<Self, String> {
        let open = |stream: StdUnixStream| {
            stream.set_nonblocking(true)?;
            UnixStream::from_std(stream)
        };
        let read = open(read).map_err(|error| format!("open BiDi read pipe: {error}"))?;
        let write = open(write).map_err(|error| format!("open BiDi write pipe: {error}"))?;
        Ok(Self::from_pipe(Box::new(read), Box::new(write)))
    }

    /// A connection over the engine's pipe: events and replies come in on `read`,
    /// commands go out on `write`.
    fn from_pipe(read: PipeReader, write: PipeWriter) -> Self {
        let journals = Arc::new(StdMutex::new(EventJournals::default()));
        let (event_sender, _) = broadcast::channel(MAX_BROADCAST_EVENTS);
        let wire = BidiWire::new_pipe(read, write, journals.clone(), event_sender.clone());
        Self::start(wire, journals, event_sender)
    }

    pub(crate) async fn connect_websocket(endpoint: &str) -> Result<Self, String> {
        let (websocket, _) = tokio::time::timeout(
            Duration::from_secs(5),
            tokio_tungstenite::connect_async(endpoint),
        )
        .await
        .map_err(|_| "timed out connecting to BiDi WebSocket".to_string())?
        .map_err(|error| format!("connect to BiDi WebSocket: {error}"))?;
        let journals = Arc::new(StdMutex::new(EventJournals::default()));
        let (event_sender, _) = broadcast::channel(MAX_BROADCAST_EVENTS);
        let wire = BidiWire::new_websocket(websocket, journals.clone(), event_sender.clone());
        Ok(Self::start(wire, journals, event_sender))
    }

    fn start(
        wire: BidiWire,
        journals: Arc<StdMutex<EventJournals>>,
        event_sender: broadcast::Sender<Value>,
    ) -> Self {
        let (requests, receiver) = mpsc::channel(64);
        let failed = Arc::new(StdMutex::new(None));
        tokio::spawn(run_bidi_actor(wire, receiver, failed.clone()));
        Self {
            requests,
            failed,
            event_sender,
            journals,
            permits: Arc::new(Semaphore::new(64)),
        }
    }

    pub(crate) fn subscribe_events(&self) -> broadcast::Receiver<Value> {
        self.event_sender.subscribe()
    }

    async fn acquire_permit(&self) -> Result<OwnedSemaphorePermit, String> {
        tokio::time::timeout(COMMAND_TIMEOUT, self.permits.clone().acquire_owned())
            .await
            .map_err(|_| "BiDi command limit remained full for 30 seconds".to_string())?
            .map_err(|_| "BiDi command limiter closed".to_string())
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(error) = self.failure() {
            return Err(error);
        }
        let permit = self.acquire_permit().await?;
        let (reply, response) = oneshot::channel();
        let request = BidiRequest::Call {
            method: method.to_string(),
            params,
            permit,
            reply,
        };
        tokio::time::timeout(COMMAND_TIMEOUT, self.requests.send(request))
            .await
            .map_err(|_| "BiDi command queue timed out after 30 seconds".to_string())?
            .map_err(|_| {
                self.failure()
                    .unwrap_or_else(|| "BiDi connection closed".into())
            })?;
        response.await.map_err(|_| {
            self.failure()
                .unwrap_or_else(|| "BiDi connection closed".into())
        })?
    }

    async fn call_until_event(
        &self,
        method: &str,
        params: Value,
        event_methods: &[&str],
    ) -> Result<(Value, bool), String> {
        if let Some(error) = self.failure() {
            return Err(error);
        }
        let permit = self.acquire_permit().await?;
        let (reply, response) = oneshot::channel();
        let request = BidiRequest::CallUntilEvent {
            method: method.to_string(),
            params,
            event_methods: event_methods
                .iter()
                .map(|method| (*method).to_string())
                .collect(),
            permit,
            reply,
        };
        tokio::time::timeout(COMMAND_TIMEOUT, self.requests.send(request))
            .await
            .map_err(|_| "BiDi command queue timed out after 30 seconds".to_string())?
            .map_err(|_| {
                self.failure()
                    .unwrap_or_else(|| "BiDi connection closed".into())
            })?;
        response.await.map_err(|_| {
            self.failure()
                .unwrap_or_else(|| "BiDi connection closed".into())
        })?
    }

    pub(crate) async fn call_with_cleanup(
        &self,
        method: &str,
        params: Value,
        cleanup_method: &str,
        cleanup_params: Value,
    ) -> Result<Value, String> {
        if let Some(error) = self.failure() {
            return Err(error);
        }
        let permit = self.acquire_permit().await?;
        let (reply, response) = oneshot::channel();
        let request = BidiRequest::CallWithCleanup {
            method: method.to_string(),
            params,
            cleanup_method: cleanup_method.to_string(),
            cleanup_params,
            permit,
            reply,
        };
        tokio::time::timeout(COMMAND_TIMEOUT, self.requests.send(request))
            .await
            .map_err(|_| "BiDi command queue timed out after 30 seconds".to_string())?
            .map_err(|_| {
                self.failure()
                    .unwrap_or_else(|| "BiDi connection closed".into())
            })?;
        response.await.map_err(|_| {
            self.failure()
                .unwrap_or_else(|| "BiDi connection closed".into())
        })?
    }

    async fn call_with_cleanup_until_event(
        &self,
        method: &str,
        params: Value,
        cleanup_method: &str,
        cleanup_params: Value,
        event_methods: &[&str],
    ) -> Result<bool, String> {
        if let Some(error) = self.failure() {
            return Err(error);
        }
        let permit = self.acquire_permit().await?;
        let (reply, response) = oneshot::channel();
        let request = BidiRequest::CallWithCleanupUntilEvent {
            method: method.to_string(),
            params,
            cleanup_method: cleanup_method.to_string(),
            cleanup_params,
            event_methods: event_methods
                .iter()
                .map(|method| (*method).to_string())
                .collect(),
            permit,
            reply,
        };
        tokio::time::timeout(COMMAND_TIMEOUT, self.requests.send(request))
            .await
            .map_err(|_| "BiDi command queue timed out after 30 seconds".to_string())?
            .map_err(|_| {
                self.failure()
                    .unwrap_or_else(|| "BiDi connection closed".into())
            })?;
        response.await.map_err(|_| {
            self.failure()
                .unwrap_or_else(|| "BiDi connection closed".into())
        })?
    }

    async fn next_event_method(
        &self,
        timeout: Duration,
        method: &str,
    ) -> Result<Option<Value>, String> {
        self.next_event_methods(timeout, &[method]).await
    }

    async fn next_event_methods(
        &self,
        timeout: Duration,
        methods: &[&str],
    ) -> Result<Option<Value>, String> {
        if let Some(error) = self.failure() {
            return Err(error);
        }
        let permit = self.acquire_permit().await?;
        let (reply, response) = oneshot::channel();
        self.requests
            .send(BidiRequest::NextEvent {
                methods: methods.iter().map(|method| (*method).to_string()).collect(),
                timeout,
                permit,
                reply,
            })
            .await
            .map_err(|_| {
                self.failure()
                    .unwrap_or_else(|| "BiDi connection closed".into())
            })?;
        response.await.map_err(|_| {
            self.failure()
                .unwrap_or_else(|| "BiDi connection closed".into())
        })?
    }

    fn update_journal_contexts(&self, contexts: &HashMap<String, String>) {
        self.journals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .update_contexts(contexts);
    }

    fn start_journal(&self, kind: JournalKind, top: &str, max_events: usize) {
        self.journals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .start(kind, top, max_events);
    }

    fn stop_journal(&self, kind: JournalKind, top: &str) {
        self.journals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .stop(kind, top);
    }

    fn clear_journal(&self, kind: JournalKind, top: &str) {
        self.journals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear(kind, top);
    }

    fn journal_snapshot(&self, kind: JournalKind, top: &str) -> (bool, u64, usize, Vec<Value>) {
        self.journals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .snapshot(kind, top)
    }

    fn journal_method_stats(&self, kind: JournalKind, top: &str, method: &str) -> (u64, usize) {
        self.journals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .method_stats(kind, top, method)
    }

    pub(crate) fn disable(&self, error: impl Into<String>) {
        *self
            .failed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(error.into());
    }

    pub(crate) fn failure(&self) -> Option<String> {
        self.failed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }
}

struct PendingBidiCall {
    deadline: tokio::time::Instant,
    method: String,
    _permit: OwnedSemaphorePermit,
    reply: oneshot::Sender<Result<Value, String>>,
}

async fn start_bidi_call(
    wire: &mut BidiWire,
    pending: &mut HashMap<u64, PendingBidiCall>,
    method: String,
    params: Value,
    permit: OwnedSemaphorePermit,
    reply: oneshot::Sender<Result<Value, String>>,
) -> Result<(), String> {
    if reply.is_closed() {
        return Ok(());
    }
    let id = wire.send_command(&method, params).await?;
    if pending.contains_key(&id) {
        return wire.fail(format!("duplicate pending BiDi command id {id}"));
    }
    pending.insert(
        id,
        PendingBidiCall {
            deadline: tokio::time::Instant::now() + command_timeout(&method),
            method,
            _permit: permit,
            reply,
        },
    );
    Ok(())
}

fn reject_bidi_request(request: BidiRequest, error: String) {
    match request {
        BidiRequest::Call { reply, .. } | BidiRequest::CallWithCleanup { reply, .. } => {
            let _ = reply.send(Err(error));
        }
        BidiRequest::CallUntilEvent { reply, .. } => {
            let _ = reply.send(Err(error));
        }
        BidiRequest::CallWithCleanupUntilEvent { reply, .. } => {
            let _ = reply.send(Err(error));
        }
        BidiRequest::NextEvent { reply, .. } => {
            let _ = reply.send(Err(error));
        }
    }
}

async fn run_serial_bidi_request(wire: &mut BidiWire, request: BidiRequest) -> Result<(), String> {
    match request {
        BidiRequest::Call { .. } => unreachable!("simple calls are dispatched concurrently"),
        BidiRequest::CallUntilEvent {
            method,
            params,
            event_methods,
            permit: _permit,
            mut reply,
        } => {
            if !reply.is_closed() {
                match wire
                    .call_until_event_cancellable(
                        &method,
                        params,
                        &event_methods,
                        false,
                        &mut reply,
                    )
                    .await?
                {
                    Cancellable::Completed(result) => {
                        let _ = reply.send(result);
                    }
                    Cancellable::Cancelled => {}
                    Cancellable::ActorOwned(_) => {
                        unreachable!("plain event calls are not actor-owned after cancellation")
                    }
                }
            }
        }
        BidiRequest::CallWithCleanup {
            method,
            params,
            cleanup_method,
            cleanup_params,
            permit: _permit,
            mut reply,
        } => {
            if !reply.is_closed() {
                let result = wire.call_cancellable(&method, params, &mut reply).await?;
                let cleanup = wire.call_actor_owned(&cleanup_method, cleanup_params).await;
                if let Cancellable::Completed(result) = result {
                    let cleanup_failed = cleanup.is_err();
                    let result = match cleanup {
                        Ok(_) => result,
                        Err(cleanup) => match result {
                            Ok(_) => Err(cleanup),
                            Err(main) => Err(format!("{main}; cleanup failed: {cleanup}")),
                        },
                    };
                    if reply.send(result).is_err() && cleanup_failed {
                        return wire
                            .fail("cancelled command cleanup failed after main response".into());
                    }
                } else if let Err(error) = cleanup {
                    return wire.fail(format!("cancelled command cleanup failed: {error}"));
                }
            }
        }
        BidiRequest::CallWithCleanupUntilEvent {
            method,
            params,
            cleanup_method,
            cleanup_params,
            event_methods,
            permit: _permit,
            mut reply,
        } => {
            if !reply.is_closed() {
                let result = wire
                    .call_until_event_cancellable(&method, params, &event_methods, true, &mut reply)
                    .await?;
                let interrupted = matches!(
                    &result,
                    Cancellable::Completed(Ok((_, true))) | Cancellable::ActorOwned(Ok((_, true)))
                );
                let defer_cleanup = matches!(&result, Cancellable::ActorOwned(Ok(_)));
                let cleanup = if interrupted || defer_cleanup {
                    // A completed action contains its key/pointer releases, but a prompt can open
                    // just after its response and block releaseActions. Dialog handling or session
                    // shutdown performs the final defensive cleanup after a cancelled caller.
                    Ok(json!({}))
                } else {
                    wire.call_actor_owned(&cleanup_method, cleanup_params).await
                };
                match result {
                    Cancellable::Completed(result) => {
                        let cleanup_failed = cleanup.is_err();
                        let result = match (result, cleanup) {
                            (Ok(_), Ok(_)) => Ok(interrupted),
                            (Err(main), Ok(_)) => Err(main),
                            (Ok(_), Err(cleanup)) => Err(cleanup),
                            (Err(main), Err(cleanup)) => {
                                Err(format!("{main}; cleanup failed: {cleanup}"))
                            }
                        };
                        if reply.send(result).is_err() && cleanup_failed {
                            return wire.fail(
                                "cancelled command cleanup failed after main response".into(),
                            );
                        }
                    }
                    Cancellable::Cancelled | Cancellable::ActorOwned(_) => {
                        if let Err(error) = cleanup {
                            return wire.fail(format!("cancelled command cleanup failed: {error}"));
                        }
                    }
                }
            }
        }
        BidiRequest::NextEvent {
            methods,
            timeout,
            permit: _permit,
            mut reply,
        } => {
            if !reply.is_closed() {
                if let Cancellable::Completed(result) = wire
                    .next_event_where_cancellable(
                        timeout,
                        |packet| {
                            packet
                                .get("method")
                                .and_then(Value::as_str)
                                .is_some_and(|method| methods.iter().any(|wanted| wanted == method))
                        },
                        &mut reply,
                    )
                    .await?
                {
                    let _ = reply.send(Ok(result));
                }
            }
        }
    }
    match &wire.failed {
        Some(error) => Err(error.clone()),
        None => Ok(()),
    }
}

async fn run_bidi_actor(
    mut wire: BidiWire,
    mut requests: mpsc::Receiver<BidiRequest>,
    failed: Arc<StdMutex<Option<String>>>,
) {
    const MAX_IN_FLIGHT_COMMANDS: usize = 64;
    let mut deferred = VecDeque::new();
    let mut pending_calls = HashMap::new();
    let mut receiver_open = true;
    let fatal = loop {
        if let Some(error) = failed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
        {
            break error;
        }
        if pending_calls.is_empty() {
            while deferred.front().is_some_and(BidiRequest::reply_closed) {
                deferred.pop_front();
            }
            if matches!(deferred.front(), Some(BidiRequest::Call { .. })) {
                let BidiRequest::Call {
                    method,
                    params,
                    permit,
                    reply,
                } = deferred.pop_front().expect("deferred call disappeared")
                else {
                    unreachable!();
                };
                if let Err(error) =
                    start_bidi_call(&mut wire, &mut pending_calls, method, params, permit, reply)
                        .await
                {
                    break error;
                }
                continue;
            }
            if let Some(request) = deferred.pop_front() {
                if let Err(error) = run_serial_bidi_request(&mut wire, request).await {
                    break error;
                }
                continue;
            }
            if !receiver_open {
                return;
            }
        }
        let next_deadline = pending_calls.values().map(|call| call.deadline).min();
        tokio::select! {
            request = requests.recv(), if receiver_open => {
                let Some(request) = request else {
                    receiver_open = false;
                    continue;
                };
                if pending_calls.len() + deferred.len() >= MAX_IN_FLIGHT_COMMANDS {
                    reject_bidi_request(request, "too many in-flight BiDi commands (maximum 64)".into());
                    continue;
                }
                if deferred.is_empty() {
                    match request {
                        BidiRequest::Call { method, params, permit, reply } => {
                            if let Err(error) = start_bidi_call(
                                &mut wire,
                                &mut pending_calls,
                                method,
                                params,
                                permit,
                                reply,
                            ).await {
                                break error;
                            }
                        }
                        request => deferred.push_back(request),
                    }
                } else {
                    deferred.push_back(request);
                }
            }
            packet = wire.next_classified_packet() => {
                match packet {
                    Ok((packet, PacketKind::Response(id))) => {
                        if let Some(call) = pending_calls.remove(&id) {
                            if let Err(error) = wire.complete_response_id(id) {
                                break error;
                            }
                            let _ = call.reply.send(command_result(&call.method, packet));
                        } else if wire.retired_ids.remove(&id) {
                            // A command interrupted by its documented event completed late.
                        } else {
                            break format!("unexpected BiDi response id {id}");
                        }
                    }
                    Ok((packet, PacketKind::Event)) => {
                        if let Err(error) = wire.queue_event(packet) {
                            break error;
                        }
                    }
                    Err(error) => break error,
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(10)), if !pending_calls.is_empty() => {
                let cancelled = pending_calls
                    .iter()
                    .filter_map(|(id, call)| call.reply.is_closed().then_some(*id))
                    .collect::<Vec<_>>();
                let mut retire_error = None;
                for id in cancelled {
                    if pending_calls.remove(&id).is_some() {
                        if let Err(error) = wire.retire_response_id(id) {
                            retire_error = Some(error);
                            break;
                        }
                    }
                }
                if let Some(error) = retire_error {
                    break error;
                }
            }
            _ = tokio::time::sleep_until(next_deadline.unwrap_or_else(tokio::time::Instant::now)), if next_deadline.is_some() => {
                let now = tokio::time::Instant::now();
                let expired = pending_calls
                    .iter()
                    .filter_map(|(id, call)| (call.deadline <= now).then_some(*id))
                    .collect::<Vec<_>>();
                let mut retire_error = None;
                for id in expired {
                    if let Some(call) = pending_calls.remove(&id) {
                        if let Err(error) = wire.retire_response_id(id) {
                            retire_error = Some(error);
                            break;
                        }
                        let _ = call.reply.send(Err(command_timeout_error(&call.method)));
                    }
                }
                if let Some(error) = retire_error {
                    break error;
                }
            }
        }
    };
    *failed.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(fatal.clone());
    requests.close();
    for (_, call) in pending_calls {
        let _ = call.reply.send(Err(fatal.clone()));
    }
    for request in deferred {
        reject_bidi_request(request, fatal.clone());
    }
    while let Ok(request) = requests.try_recv() {
        reject_bidi_request(request, fatal.clone());
    }
}

fn command_result(method: &str, packet: Value) -> Result<Value, String> {
    if packet.get("type").and_then(Value::as_str) == Some("error") {
        return Err(format!("BiDi {method}: {packet}"));
    }
    packet
        .get("result")
        .cloned()
        .ok_or_else(|| format!("BiDi {method} response has no result"))
}

mod engine;
mod launch;
mod operations;
mod profile;

#[cfg(target_os = "macos")]
pub(crate) use engine::watch_main;
pub(crate) use launch::{
    budget, elapsed_ms, LaunchCause, LaunchError, LaunchSteps, PersistentBidi, CLOSE_BUDGET,
    DETAIL_LIMIT, STARTUP_CALL_BUDGET,
};
pub use operations::{inspect, probe, raw, render};
pub(crate) use operations::{
    internal_target, secure_output, secure_screenshot, substitute_active_context, INTERNAL_SANDBOX,
};
pub(crate) use profile::{profile_below_root, secure_profile_path};

#[cfg(all(test, target_os = "linux"))]
mod tests;
