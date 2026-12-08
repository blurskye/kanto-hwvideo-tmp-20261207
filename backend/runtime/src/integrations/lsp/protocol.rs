//! Bounded async LSP transport. Reads are cancel-safe: the bytes of a partly read frame stay in the
//! transport, so a deadline can end a wait without corrupting the stream. A server that is still
//! loading is waited for once, when it starts; after that, requests are answered directly.
use anyhow::{ensure, Context, Result};
use kanto_contracts::lsp::LspServerConfig;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    os::unix::process::CommandExt,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub const MAX_FRAME: usize = 1024 * 1024;
// JSON can expand each document byte to six bytes; allow for its URI and
// the rest of the notification envelope as well.
const MAX_DOCUMENT_FRAME: usize = crate::projects::language::MAX_CONTENT * 6 + 32 * 1024;
const MAX_HEADER: usize = 8192;
/// How long a server must stay quiet, with no startup progress open, before it counts as ready.
const QUIET: Duration = Duration::from_secs(1);
/// A server that still reports progress after this long is treated as ready anyway.
const STARTUP_LIMIT: Duration = Duration::from_secs(60);
/// The longest a wait sleeps before it checks the clock again.
const POLL: Duration = Duration::from_millis(100);
/// Messages one call may read before it gives up, so a chatty server cannot hold a request.
const MESSAGE_BUDGET: usize = 512;
/// The LSP codes for "content modified" and "server cancelled": the server is still busy with the
/// document, and the same request can succeed later.
const CONTENT_MODIFIED: i64 = -32801;
const SERVER_CANCELLED: i64 = -32802;
/// What the editor is told while a server is still analyzing the project.
pub(super) const STILL_ANALYZING: &str =
    "The language server is still analyzing this project. Try again in a moment.";

/// A request the server answered as busy. The caller reports it as pending, not as a failure.
#[derive(Debug)]
pub(super) struct ServerBusy;
impl std::fmt::Display for ServerBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(STILL_ANALYZING)
    }
}
impl std::error::Error for ServerBusy {}

/// Reads LSP frames from a server's stdout. Bytes wait in `buffer` between calls, so a read that is
/// cancelled part way through a frame loses nothing: the next call completes that frame.
#[derive(Default)]
pub(super) struct FrameReader {
    buffer: Vec<u8>,
}
impl FrameReader {
    pub async fn next<R: AsyncRead + Unpin>(&mut self, reader: &mut R) -> Result<Value> {
        loop {
            if let Some(value) = self.take()? {
                return Ok(value);
            }
            let read = reader
                .read_buf(&mut self.buffer)
                .await
                .context("LSP server read failed.")?;
            ensure!(read > 0, "LSP server closed its stream.");
        }
    }
    /// Parses the first complete frame in the buffer, once all of it has arrived.
    fn take(&mut self) -> Result<Option<Value>> {
        let Some(end) = self
            .buffer
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        else {
            ensure!(self.buffer.len() < MAX_HEADER, "LSP header exceeds 8 KiB.");
            return Ok(None);
        };
        let body_start = end + 4;
        ensure!(body_start <= MAX_HEADER, "LSP header exceeds 8 KiB.");
        let length = content_length(std::str::from_utf8(&self.buffer[..body_start])?)?;
        if self.buffer.len() < body_start + length {
            return Ok(None);
        }
        let value: Value = serde_json::from_slice(&self.buffer[body_start..body_start + length])?;
        self.buffer.drain(..body_start + length);
        ensure!(
            value.is_object() && value.get("jsonrpc").and_then(Value::as_str) == Some("2.0"),
            "Invalid LSP JSON-RPC envelope."
        );
        Ok(Some(value))
    }
}
fn content_length(header: &str) -> Result<usize> {
    let mut length = None;
    for line in header.split("\r\n").filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':').context("Invalid LSP header.")?;
        if name.eq_ignore_ascii_case("Content-Length") {
            ensure!(length.is_none(), "Duplicate LSP Content-Length.");
            let value: usize = value.trim().parse()?;
            ensure!(value > 0 && value <= MAX_FRAME, "LSP frame exceeds 1 MiB.");
            length = Some(value);
        }
    }
    length.context("LSP frame missing Content-Length.")
}
pub async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, value: &Value) -> Result<()> {
    let body = serde_json::to_vec(value)?;
    let limit = match value.get("method").and_then(Value::as_str) {
        Some("textDocument/didOpen" | "textDocument/didChange" | "textDocument/didSave") => {
            MAX_DOCUMENT_FRAME
        }
        _ => MAX_FRAME,
    };
    ensure!(
        body.len() <= limit,
        "LSP outgoing frame exceeds its byte limit."
    );
    writer
        .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await?;
    writer.write_all(&body).await?;
    writer.flush().await?;
    Ok(())
}

/// The progress a server has open during startup, and when it last reported any. Servers report
/// indexing and loading as `$/progress` tokens.
#[derive(Default)]
struct Progress {
    open: BTreeSet<String>,
    last_event: Option<Instant>,
}
impl Progress {
    fn observe(&mut self, params: &Value) {
        let token = params
            .get("token")
            .map(Value::to_string)
            .unwrap_or_default();
        match params.pointer("/value/kind").and_then(Value::as_str) {
            Some("begin") => {
                self.open.insert(token);
            }
            Some("end") => {
                self.open.remove(&token);
            }
            _ => {}
        }
        self.last_event = Some(Instant::now());
    }
}

pub(super) struct Process {
    child: Child,
    group: Option<rustix::process::Pid>,
    stdin: ChildStdin,
    stdout: ChildStdout,
    frames: FrameReader,
    next_id: u64,
    started: Instant,
    progress: Progress,
    /// Latched once the server has finished its startup work.
    ready: bool,
    pub diagnostics: super::diagnostics::Inbox,
    _root: super::ProjectRoot,
}
impl Process {
    pub fn start(config: &LspServerConfig, root: super::ProjectRoot) -> Result<Self> {
        ensure!(
            cfg!(target_os = "linux"),
            "Pinned LSP process cwd is currently Linux-only."
        );
        // Administrator-configured executable only; no inherited provider/auth
        // environment, project PATH resolution or shell interpolation. This is
        // NOT an execution sandbox: a trusted server has daemon OS rights.
        let mut command = Command::new(&config.command);
        command.env_clear().envs(super::execution_environment());
        command
            .envs(&config.env)
            .args(&config.args)
            .current_dir(root.cwd())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let mut child = command.spawn()?;
        let group = rustix::process::Pid::from_raw(child.id().context("LSP PID missing.")? as i32)
            .context("Invalid LSP PID.")?;
        let stdin = child.stdin.take().context("LSP stdin missing.")?;
        let stdout = child.stdout.take().context("LSP stdout missing.")?;
        Ok(Self {
            child,
            group: Some(group),
            stdin,
            stdout,
            frames: FrameReader::default(),
            next_id: 1,
            started: Instant::now(),
            progress: Progress::default(),
            ready: false,
            diagnostics: Default::default(),
            _root: root,
        })
    }
    pub async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        write_frame(
            &mut self.stdin,
            &json!({"jsonrpc":"2.0","method":method,"params":params}),
        )
        .await?;
        if method == "textDocument/didOpen" && !self.ready {
            self.started = Instant::now();
            self.progress.last_event = Some(self.started);
        }
        Ok(())
    }
    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .context("LSP request counter exhausted.")?;
        write_frame(
            &mut self.stdin,
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )
        .await?;
        // Bound even a server that emits endless diagnostics, asks client-side
        // effects or floods unrelated replies before the requested result.
        for _ in 0..MESSAGE_BUDGET {
            let message = self.frames.next(&mut self.stdout).await?;
            if self.server_message(&message).await? {
                continue;
            }
            // Requests are serialized. An unexpected reply is a protocol error,
            // never a response silently thrown away by notification draining.
            ensure!(
                message.get("id").and_then(Value::as_u64) == Some(id),
                "Unexpected LSP response identity."
            );
            if let Some(error) = message.get("error") {
                if matches!(
                    error.get("code").and_then(Value::as_i64),
                    Some(CONTENT_MODIFIED | SERVER_CANCELLED)
                ) {
                    return Err(ServerBusy.into());
                }
                anyhow::bail!("Language server rejected the operation.");
            }
            return message
                .get("result")
                .cloned()
                .context("LSP response has no result.");
        }
        anyhow::bail!("LSP message budget exhausted.")
    }
    /// The server was asked to check the document after a save. Readiness waits for that check, so
    /// the next request reads the report it publishes.
    pub fn expect_check(&mut self) {
        self.ready = false;
        self.progress.last_event = Some(Instant::now());
    }
    /// Waits, for at most `wait`, until the server has finished its startup work. Returns whether it
    /// has. Cancelling the wait loses no bytes, so the next call continues where this one stopped.
    pub async fn await_ready(&mut self, wait: Duration) -> Result<bool> {
        if self.ready {
            return Ok(true);
        }
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            // Check the quiet time at least every poll, even when no message arrives.
            let read =
                tokio::time::timeout(remaining.min(POLL), self.frames.next(&mut self.stdout)).await;
            match read {
                Ok(message) => self.absorb(message?).await?,
                Err(_) if self.is_ready() => return Ok(true),
                Err(_) => {}
            }
        }
    }
    /// Whether the server has finished its startup: no progress is open and it has been quiet for
    /// `QUIET`. Once true it stays true, so a later flycheck run never blocks a request.
    fn is_ready(&mut self) -> bool {
        if !self.ready {
            let quiet_since = self.progress.last_event.unwrap_or(self.started);
            self.ready = (self.progress.open.is_empty() && quiet_since.elapsed() >= QUIET)
                || self.started.elapsed() >= STARTUP_LIMIT;
        }
        self.ready
    }
    /// Handles a message that no request is waiting for.
    async fn absorb(&mut self, message: Value) -> Result<()> {
        ensure!(
            self.server_message(&message).await?,
            "Unexpected response from the language server."
        );
        Ok(())
    }
    /// The newest versioned report for the tracked document, waiting at most `wait` for one. Reports
    /// the server already sent are read first, so an older report never hides a newer one.
    pub async fn published_diagnostics(
        &mut self,
        wait: Duration,
    ) -> Result<Option<super::diagnostics::LanguagePush>> {
        for _ in 0..MESSAGE_BUDGET {
            let read =
                tokio::time::timeout(Duration::ZERO, self.frames.next(&mut self.stdout)).await;
            match read {
                Ok(message) => self.absorb(message?).await?,
                Err(_) => break,
            }
        }
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(report) = self.diagnostics.current() {
                return Ok(Some(report));
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            let read = tokio::time::timeout(remaining, self.frames.next(&mut self.stdout)).await;
            if let Ok(message) = read {
                self.absorb(message?).await?;
            }
        }
    }
    async fn server_message(&mut self, message: &Value) -> Result<bool> {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Ok(false);
        };
        if let Some(id) = message.get("id") {
            let response = server_request(id, method, &message["params"])?;
            write_frame(&mut self.stdin, &response).await?;
        } else if method == "textDocument/publishDiagnostics" {
            self.diagnostics.publish(&message["params"])?;
        } else if method == "$/progress" {
            self.progress.observe(&message["params"]);
        }
        Ok(true)
    }
    pub async fn stop(&mut self) -> Result<()> {
        if let Some(group) = self.group {
            match rustix::process::kill_process_group(group, rustix::process::Signal::KILL) {
                Ok(()) | Err(rustix::io::Errno::SRCH) => {}
                Err(error) => return Err(error.into()),
            }
            // Never send to a recycled process group after the child is reaped.
            self.group = None;
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), self.child.wait()).await??;
        Ok(())
    }
}
// Configuration requests return one structured empty configuration per item.
// No ambient project config, filesystem read, dynamic permission or client edit.
fn server_request(id: &Value, method: &str, params: &Value) -> Result<Value> {
    let result = match method {
        "workspace/applyEdit" => {
            json!({"applied":false,"failureReason":"Kanto requires explicit revision-bound buffer proposals."})
        }
        "workspace/configuration" => {
            let items = params
                .get("items")
                .and_then(Value::as_array)
                .context("Invalid workspace configuration request.")?;
            ensure!(
                items.len() <= 64,
                "Workspace configuration request exceeds limit."
            );
            Value::Array(items.iter().map(|_| json!({})).collect())
        }
        "window/workDoneProgress/create" | "workspace/diagnostic/refresh" => Value::Null,
        _ => {
            return Ok(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Client operation unavailable."}}),
            )
        }
    };
    Ok(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
impl Drop for Process {
    fn drop(&mut self) {
        // Own process group only, never an ambient user process. Tokio reaps the
        // direct child after kill_on_drop; explicit shutdown additionally waits.
        if let Some(group) = self.group.take() {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        let _ = self.child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn rejects_lengths_before_allocating_and_has_real_deadline() {
        for header in [
            "Content-Length: 9999999999\r\n\r\n",
            "Content-Length: 2\r\ncontent-length: 2\r\n\r\n",
            "No-Length: 1\r\n\r\n",
        ] {
            assert!(FrameReader::default()
                .next(&mut header.as_bytes())
                .await
                .is_err());
        }
        let (mut writer, mut reader) = tokio::io::duplex(64);
        writer
            .write_all(b"Content-Length: 42\r\n\r\n{")
            .await
            .unwrap();
        assert!(tokio::time::timeout(
            std::time::Duration::from_millis(20),
            FrameReader::default().next(&mut reader)
        )
        .await
        .is_err());
    }
    #[tokio::test]
    async fn roundtrip_bounded_frame() {
        let value = json!({"jsonrpc":"2.0","id":1,"result":"é🙂"});
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &value).await.unwrap();
        assert_eq!(
            FrameReader::default()
                .next(&mut bytes.as_slice())
                .await
                .unwrap(),
            value
        );
    }
    #[tokio::test]
    async fn a_cancelled_read_keeps_the_part_of_a_frame_already_received() {
        let value = json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":"t"}});
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &value).await.unwrap();
        let split = bytes.len() - 5;
        let (mut writer, mut reader) = tokio::io::duplex(1024);
        let mut frames = FrameReader::default();
        writer.write_all(&bytes[..split]).await.unwrap();
        // The wait ends before the frame is complete; the bytes already received are kept.
        assert!(tokio::time::timeout(
            std::time::Duration::from_millis(20),
            frames.next(&mut reader)
        )
        .await
        .is_err());
        writer.write_all(&bytes[split..]).await.unwrap();
        assert_eq!(frames.next(&mut reader).await.unwrap(), value);
    }
}
