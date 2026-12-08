use super::{
    protocol::{self, Message},
    DispatchGuard,
};
use reqwest::{
    header::{HeaderMap, HeaderValue, ACCEPT, CONTENT_TYPE},
    Client, Response,
};
use serde_json::{json, Value};
use std::time::Duration;

const INITIAL_PROTOCOL_VERSION: &str = protocol::INITIAL_VERSION;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// One POST, from connecting through the last response byte, may not stall a call.
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);
/// Ending a session is best effort and may not delay a finished call for long.
const CLEANUP_DEADLINE: Duration = Duration::from_secs(2);

pub struct Session<'a> {
    guard: &'a dyn DispatchGuard,
    client: &'a Client,
    capture: Option<&'a crate::configuration::network::CapturedHttpClient>,
    endpoint: &'a str,
    authorization: &'a str,
    session_id: Option<HeaderValue>,
    protocol_version: String,
    next_id: u64,
}

impl<'a> Session<'a> {
    pub async fn connect_guarded(
        client: &'a Client,
        endpoint: &'a str,
        authorization: &'a str,
        guard: &'a dyn DispatchGuard,
    ) -> anyhow::Result<Self> {
        Self::connect_inner(client, endpoint, authorization, guard, None).await
    }

    pub async fn connect_captured(
        capture: &'a crate::configuration::network::CapturedHttpClient,
        endpoint: &'a str,
        authorization: &'a str,
        guard: &'a dyn DispatchGuard,
    ) -> anyhow::Result<Self> {
        let client = capture
            .for_dispatch(i64::try_from(crate::storage::unix_timestamp()?)?)
            .await?;
        Self::connect_inner(client, endpoint, authorization, guard, Some(capture)).await
    }

    async fn connect_inner(
        client: &'a Client,
        endpoint: &'a str,
        authorization: &'a str,
        guard: &'a dyn DispatchGuard,
        capture: Option<&'a crate::configuration::network::CapturedHttpClient>,
    ) -> anyhow::Result<Self> {
        let mut session = Self {
            guard,
            client,
            capture,
            endpoint,
            authorization,
            session_id: None,
            protocol_version: INITIAL_PROTOCOL_VERSION.to_owned(),
            next_id: 1,
        };
        let initialized = session
            .request("initialize", protocol::initialize())
            .await?;
        let version = protocol::negotiated_version(&initialized)?;
        session.protocol_version = version.to_owned();
        session
            .notify("notifications/initialized", json!({}))
            .await?;
        Ok(session)
    }

    pub(crate) async fn list_tools(&mut self) -> anyhow::Result<Vec<protocol::ListedTool>> {
        let mut list = protocol::ToolList::default();
        loop {
            let page = self.request("tools/list", list.params()).await?;
            if list.push(page)? {
                return Ok(list.tools);
            }
        }
    }

    pub async fn call_tool(&mut self, name: &str, arguments: &Value) -> anyhow::Result<Value> {
        self.request("tools/call", json!({"name":name,"arguments":arguments}))
            .await
    }

    /// Ends the remote session once its call is done. Best effort: a server that
    /// already dropped the session, or a stalled one, must not fail a finished call.
    pub async fn close(mut self) {
        if let Some(task) = self.start_cleanup() {
            let _ = task.await;
        }
    }

    fn start_cleanup(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        if let Some((capture, guard)) = self.capture.zip(self.guard.http_dispatch_guard()) {
            let session_id = self.session_id.take()?;
            let mut headers = HeaderMap::new();
            headers.insert("mcp-session-id", session_id);
            let mut request = capture
                .request(reqwest::Method::DELETE, self.endpoint)
                .headers(headers)
                .header("mcp-protocol-version", &self.protocol_version)
                .timeout(CLEANUP_DEADLINE)
                .current()
                .guarded(guard);
            if !self.authorization.is_empty() {
                request = request.bearer_auth(self.authorization);
            }
            return Some(runtime.spawn(async move {
                let _ = tokio::time::timeout(CLEANUP_DEADLINE, request.send()).await;
            }));
        }
        let request = self.cleanup_request()?;
        Some(runtime.spawn(async move {
            let _ = tokio::time::timeout(CLEANUP_DEADLINE, request.send()).await;
        }))
    }

    fn cleanup_request(&mut self) -> Option<reqwest::RequestBuilder> {
        let session_id = self.session_id.take()?;
        let mut request = self
            .client
            .delete(self.endpoint)
            .header("mcp-session-id", session_id)
            .header("mcp-protocol-version", &self.protocol_version)
            .timeout(CLEANUP_DEADLINE);
        if !self.authorization.is_empty() {
            request = request.bearer_auth(self.authorization);
        }
        Some(request)
    }

    async fn request(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let response = self
            .post(json!({
                "jsonrpc":"2.0",
                "id":id,
                "method":method,
                "params":params
            }))
            .await?;
        if method == "initialize" {
            self.session_id = initialized_session_id(response.headers())?;
        }
        response_value(response, Some(id), self)
            .await?
            .map_err(|()| anyhow::anyhow!("MCP `{method}` failed; upstream message withheld"))
    }

    async fn notify(&mut self, method: &str, params: Value) -> anyhow::Result<()> {
        let response = self
            .post(json!({"jsonrpc":"2.0","method":method,"params":params}))
            .await?;
        if response.status().as_u16() == 202 || response.content_length() == Some(0) {
            return Ok(());
        }
        response_value(response, None, self)
            .await?
            .map_err(|()| anyhow::anyhow!("MCP `{method}` failed; upstream message withheld"))?;
        Ok(())
    }

    async fn post(&self, body: Value) -> anyhow::Result<Response> {
        let tool_call = body["method"] == "tools/call";
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        headers.insert(
            "mcp-protocol-version",
            HeaderValue::from_str(&self.protocol_version)?,
        );
        if let Some(session_id) = &self.session_id {
            headers.insert("mcp-session-id", session_id.clone());
        }

        let response = if let Some(capture) = self.capture {
            let mut request = capture
                .post(self.endpoint)
                .headers(headers)
                .timeout(REQUEST_DEADLINE)
                .json(&body);
            if !self.authorization.is_empty() {
                request = request.bearer_auth(self.authorization);
            }
            request
                .send_with_final_guard(
                    || async { Ok(()) },
                    || async {
                        self.guard.before_dispatch().await?;
                        if tool_call {
                            self.guard.mark_tool_request_started();
                        }
                        Ok(())
                    },
                )
                .await?
        } else {
            let mut request = self
                .client
                .post(self.endpoint)
                .headers(headers)
                .timeout(REQUEST_DEADLINE)
                .json(&body);
            if !self.authorization.is_empty() {
                request = request.bearer_auth(self.authorization);
            }
            self.guard.before_dispatch().await?;
            if tool_call {
                self.guard.mark_tool_request_started();
            }
            request.send().await?
        };
        anyhow::ensure!(
            response.status().is_success(),
            "MCP server returned HTTP {}",
            response.status()
        );
        Ok(response)
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // The request owns its client, endpoint and headers, so cleanup survives
        // initialization errors and cancellation of the operation borrowing us.
        let _ = self.start_cleanup();
    }
}

fn initialized_session_id(headers: &HeaderMap) -> anyhow::Result<Option<HeaderValue>> {
    let values = headers.get_all("mcp-session-id");
    let mut values = values.iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let bytes = value.as_bytes();
    anyhow::ensure!(
        values.next().is_none()
            && !bytes.is_empty()
            && bytes.iter().all(|byte| (0x21..=0x7e).contains(byte)),
        "Invalid MCP session ID"
    );
    Ok(Some(value.clone()))
}

async fn response_value(
    mut response: Response,
    id: Option<u64>,
    session: &Session<'_>,
) -> anyhow::Result<Result<Value, ()>> {
    let is_sse =
        content_type(response.headers()).is_some_and(|value| value.contains("text/event-stream"));
    if !is_sse {
        let bytes = bounded_bytes(response).await?;
        let Message::Response {
            id: response_id,
            outcome,
        } = protocol::parse_message(serde_json::from_slice(&bytes)?)?
        else {
            anyhow::bail!("MCP server returned no JSON-RPC response")
        };
        anyhow::ensure!(
            matches_id(&response_id, id),
            "MCP response ID did not match"
        );
        return Ok(outcome);
    }

    // An event stream may stay open after its answer; consume complete events
    // before reading another chunk. At EOF, also process an unterminated event.
    let mut events = EventStream::default();
    loop {
        let eof = match response.chunk().await? {
            Some(chunk) => {
                anyhow::ensure!(
                    events.bytes.len().saturating_add(chunk.len()) <= MAX_RESPONSE_BYTES,
                    "MCP response exceeds bound"
                );
                events.bytes.extend_from_slice(&chunk);
                false
            }
            None => {
                events.bytes.extend_from_slice(b"\n\n");
                true
            }
        };
        while let Some(event) = events.next_event() {
            match event_message(std::str::from_utf8(event)?, id)? {
                Some(Message::Request { method, id }) => {
                    // The status is enough; a body on this secondary POST is unused.
                    session.post(super::server_response(&method, id)).await?;
                }
                Some(Message::Response { outcome, .. }) => return Ok(outcome),
                _ => {}
            }
        }
        if eof {
            anyhow::bail!("MCP server returned no JSON-RPC event");
        }
    }
}

fn matches_id(response_id: &Value, id: Option<u64>) -> bool {
    id.is_none_or(|id| response_id.as_u64() == Some(id))
}

async fn bounded_bytes(mut response: Response) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            bytes.len().saturating_add(chunk.len()) <= MAX_RESPONSE_BYTES,
            "MCP response exceeds bound"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn content_type(headers: &HeaderMap) -> Option<&str> {
    headers.get("content-type")?.to_str().ok()
}

/// The response is byte-bounded, so keep its bytes and advance offsets without
/// rescanning an incomplete event or moving the rest of the buffer on each event.
#[derive(Default)]
struct EventStream {
    bytes: Vec<u8>,
    cursor: usize,
    line_start: usize,
    event_start: usize,
    skip_lf: bool,
}

impl EventStream {
    fn next_event(&mut self) -> Option<&[u8]> {
        while let Some(&byte) = self.bytes.get(self.cursor) {
            let at = self.cursor;
            self.cursor += 1;
            if std::mem::take(&mut self.skip_lf) && byte == b'\n' {
                self.line_start = self.cursor;
                if self.event_start == at {
                    self.event_start = self.cursor;
                }
                continue;
            }
            if !matches!(byte, b'\r' | b'\n') {
                continue;
            }
            self.skip_lf = byte == b'\r';
            let blank = at == self.line_start;
            self.line_start = self.cursor;
            if blank {
                let start = std::mem::replace(&mut self.event_start, self.cursor);
                return Some(&self.bytes[start..at]);
            }
        }
        None
    }
}

fn event_message(block: &str, id: Option<u64>) -> anyhow::Result<Option<Message>> {
    let data = block
        .split(['\r', '\n'])
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim_start)
        .collect::<Vec<_>>()
        .join("\n");
    let Ok(value) = serde_json::from_str::<Value>(&data) else {
        return Ok(None);
    };
    // Notifications (including batches) do not answer this call. Requests
    // carry their own IDs, independent of the one the client is waiting for.
    let Some(message_id) = value.get("id") else {
        return Ok(None);
    };
    if value.get("method").is_none() && !matches_id(message_id, id) {
        return Ok(None);
    }
    Ok(Some(protocol::parse_message(value)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Allowed;
    impl DispatchGuard for Allowed {
        fn before_dispatch(
            &self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>>
        {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn remote_sessions_are_deleted_on_success_failed_initialize_and_cancelled_call() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        #[derive(Default)]
        struct ObserveTool(AtomicBool);
        impl DispatchGuard for ObserveTool {
            fn before_dispatch(
                &self,
            ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>>
            {
                Box::pin(async { Ok(()) })
            }

            fn mark_tool_request_started(&self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        for mode in ["success", "failed-initialize", "timeout"] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
            let peer = tokio::spawn(async move {
                let mut held = Vec::new();
                loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut bytes = Vec::new();
                    let mut chunk = [0; 4096];
                    let (end, length) = loop {
                        let n = stream.read(&mut chunk).await.unwrap();
                        assert!(n > 0);
                        bytes.extend_from_slice(&chunk[..n]);
                        if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                            let end = end + 4;
                            let header = std::str::from_utf8(&bytes[..end]).unwrap();
                            let length = header
                                .lines()
                                .filter_map(|l| l.split_once(':'))
                                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .map(|(_, v)| v.trim().parse::<usize>().unwrap())
                                .unwrap_or(0);
                            break (end, length);
                        }
                    };
                    while bytes.len() < end + length {
                        let n = stream.read(&mut chunk).await.unwrap();
                        assert!(n > 0);
                        bytes.extend_from_slice(&chunk[..n]);
                    }
                    let headers = std::str::from_utf8(&bytes[..end]).unwrap();
                    if headers.starts_with("DELETE ") {
                        assert!(headers
                            .to_ascii_lowercase()
                            .contains("mcp-session-id: fixture-session"));
                        stream.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        return;
                    }
                    let body: Value = serde_json::from_slice(&bytes[end..]).unwrap();
                    let method = body["method"].as_str().unwrap();
                    if method == "tools/call" && mode == "timeout" {
                        held.push(stream);
                        continue;
                    }
                    let result = if method == "initialize" {
                        json!({
                            "protocolVersion": if mode == "failed-initialize" { "unsupported" } else { INITIAL_PROTOCOL_VERSION },
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "fixture", "version": "1"}
                        })
                    } else {
                        json!({"content":[]})
                    };
                    let response =
                        json!({"jsonrpc":"2.0","id":body["id"],"result":result}).to_string();
                    let status = if method == "notifications/initialized" {
                        "202 Accepted"
                    } else {
                        "200 OK"
                    };
                    let session_id = if method == "initialize" {
                        "fixture-session"
                    } else {
                        assert!(headers
                            .to_ascii_lowercase()
                            .contains("mcp-session-id: fixture-session"));
                        "unexpected-session"
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                         Mcp-Session-Id: {session_id}\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n{response}",
                        response.len()
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
            });
            let client = Client::builder().no_proxy().build().unwrap();
            let guard = ObserveTool::default();
            let session =
                Session::connect_guarded(&client, &endpoint, "fixture-token", &guard).await;
            assert!(!guard.0.load(Ordering::Relaxed));
            if mode == "failed-initialize" {
                assert!(session.is_err());
            } else {
                let mut session = session.unwrap();
                if mode == "timeout" {
                    assert!(tokio::time::timeout(
                        Duration::from_millis(100),
                        session.call_tool("tool", &json!({}))
                    )
                    .await
                    .is_err());
                    drop(session);
                } else {
                    session.call_tool("tool", &json!({})).await.unwrap();
                    session.close().await;
                }
                assert!(guard.0.load(Ordering::Relaxed));
            }
            tokio::time::timeout(Duration::from_secs(3), peer)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn sse_ping_is_answered_before_the_original_response_even_with_the_same_id() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        async fn request(listener: &tokio::net::TcpListener) -> (tokio::net::TcpStream, Value) {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0; 4096];
            loop {
                let n = stream.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                    let end = end + 4;
                    let header = std::str::from_utf8(&bytes[..end]).unwrap();
                    let length: usize = header
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .unwrap()
                        .1
                        .trim()
                        .parse()
                        .unwrap();
                    if bytes.len() >= end + length {
                        return (
                            stream,
                            serde_json::from_slice(&bytes[end..end + length]).unwrap(),
                        );
                    }
                }
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (mut initialize, body) = request(&listener).await;
            assert_eq!(body["method"], "initialize");
            let ping = format!(
                "data: {}\n\n",
                json!({"jsonrpc":"2.0","id":body["id"],"method":"ping"})
            );
            let result = format!(
                "data: {}\n\n",
                json!({"jsonrpc":"2.0","id":body["id"],"result":{
                    "protocolVersion": INITIAL_PROTOCOL_VERSION,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fixture", "version": "1"}
                }})
            );
            initialize.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ping}", ping.len()+result.len()).as_bytes()).await.unwrap();
            let (mut reply, value) = request(&listener).await;
            assert_eq!(value, json!({"jsonrpc":"2.0","id":body["id"],"result":{}}));
            // Leave the acknowledgement body unfinished until the client consumes
            // the result on the original stream and posts its next message.
            reply
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 1\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            initialize.write_all(result.as_bytes()).await.unwrap();
            let (mut initialized, body) = request(&listener).await;
            assert_eq!(body["method"], "notifications/initialized");
            initialized
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let _session = tokio::time::timeout(
            Duration::from_secs(5),
            Session::connect_guarded(&client, &endpoint, "", &Allowed),
        )
        .await
        .unwrap()
        .unwrap();
        peer.await.unwrap();
    }

    struct RevokeBeforeThird(std::sync::atomic::AtomicUsize);
    impl DispatchGuard for RevokeBeforeThird {
        fn before_dispatch(
            &self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>>
        {
            Box::pin(async move {
                let count = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                anyhow::ensure!(count < 3, "fixture revocation before dispatch");
                Ok(())
            })
        }
    }
    #[tokio::test]
    async fn guard_is_rechecked_after_initialize_and_blocks_the_actual_tools_list_post() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let observed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = observed.clone();
        let server = tokio::spawn(async move {
            for index in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = vec![];
                let mut chunk = [0u8; 2048];
                while !bytes.windows(4).any(|b| b == b"\r\n\r\n") {
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    assert!(bytes.len() < 65536);
                }
                let header_end = bytes.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
                let headers = std::str::from_utf8(&bytes[..header_end]).unwrap();
                let length = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .unwrap()
                    .1
                    .trim()
                    .parse::<usize>()
                    .unwrap();
                assert!(length < 65536);
                while bytes.len() < header_end + length {
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                }
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let body = if index == 0 {
                    r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}}"#
                } else {
                    ""
                };
                let status = if index == 0 { "200 OK" } else { "202 Accepted" };
                let response=format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(3))
            .build()
            .unwrap();
        let guard = RevokeBeforeThird(std::sync::atomic::AtomicUsize::new(0));
        let mut session = Session::connect_guarded(&client, &endpoint, "", &guard)
            .await
            .unwrap();
        let error = session.list_tools().await.unwrap_err();
        assert!(error
            .to_string()
            .contains("fixture revocation before dispatch"));
        server.await.unwrap();
        assert_eq!(observed.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(guard.0.load(std::sync::atomic::Ordering::SeqCst), 3);
    }
    fn matching_result(events: &mut EventStream, id: Option<u64>) -> anyhow::Result<Option<Value>> {
        while let Some(event) = events.next_event() {
            if let Some(Message::Response {
                id: response_id,
                outcome: Ok(result),
            }) = event_message(std::str::from_utf8(event)?, id)?
            {
                return Ok(Some(json!({"id":response_id,"result":result})));
            }
        }
        Ok(None)
    }

    fn sse(bytes: &[u8], id: Option<u64>) -> anyhow::Result<Value> {
        let mut events = EventStream::default();
        events.bytes.extend_from_slice(bytes);
        events.bytes.extend_from_slice(b"\n\n");
        matching_result(&mut events, id)?
            .ok_or_else(|| anyhow::anyhow!("MCP server returned no JSON-RPC event"))
    }

    #[test]
    fn the_matching_answer_is_taken_before_the_stream_ends() {
        // The server keeps the stream open: nothing follows the complete answer.
        let mut events = EventStream::default();
        events
            .bytes
            .extend_from_slice(b"data: {\"jsonrpc\":\"2.0\",\"id\":7");
        assert!(matching_result(&mut events, Some(7)).unwrap().is_none());
        events.bytes.extend_from_slice(b",\"result\":{}}\n\n");
        assert_eq!(
            matching_result(&mut events, Some(7)).unwrap().unwrap()["id"],
            7
        );
    }

    #[test]
    fn all_sse_line_endings_work_across_every_chunk_split_without_eof() {
        for (line, blank) in [
            ("\n", "\n"),
            ("\r\n", "\r\n"),
            ("\r", "\r"),
            ("\r\n", "\r"),
            ("\n", "\r\n"),
        ] {
            let event = format!(
                "event: message{line}data: {{\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{{}}}}{line}{blank}"
            );
            for split in 0..=event.len() {
                let mut events = EventStream::default();
                events.bytes.extend_from_slice(&event.as_bytes()[..split]);
                let first = matching_result(&mut events, Some(7)).unwrap();
                events.bytes.extend_from_slice(&event.as_bytes()[split..]);
                let answer = first.or_else(|| matching_result(&mut events, Some(7)).unwrap());
                assert_eq!(answer.unwrap()["id"], 7, "{line:?}/{blank:?} split {split}");
            }
        }
    }

    #[test]
    fn parses_crlf_events_and_refuses_an_empty_stream() {
        assert_eq!(
            sse(
                b"event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\r\n\r\n",
                Some(1)
            )
            .unwrap()["id"],
            1
        );
        assert!(sse(b"event: ping\r\n\r\n", Some(1)).is_err());
    }

    #[test]
    fn parses_json_from_sse_data_event() {
        let value = sse(
            b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n",
            Some(1),
        )
        .unwrap();
        assert_eq!(value["id"], 1);
    }

    #[test]
    fn a_notification_before_the_answer_is_not_the_result() {
        let stream = b"data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{}}\n\n\
                       data: [{\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{}}]\n\n\
                       data: {\"id\":9,\"result\":{}}\n\n\
                       data: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"content\":[]}}\n\n";
        let value = sse(stream, Some(7)).unwrap();
        assert_eq!(value["id"], 7);
        assert!(sse(stream, Some(8)).is_err());
        let error = sse(stream, Some(9)).unwrap_err();
        assert!(error.to_string().contains("Invalid MCP JSON-RPC version"));
    }
}
