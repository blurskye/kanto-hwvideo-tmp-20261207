//! Bounded application RPC over Iroh. HTTP semantics are adapted by the API owner,
//! not implemented here. Streams carry heartbeats and an explicit end/error marker.

use crate::{BootstrapClient, ControlRequest, EndpointId, PROTOCOL_VERSION};
use futures_util::{Stream, StreamExt};
use iroh::{
    endpoint::{Connection, RecvStream, SendStream},
    protocol::{AcceptError, ProtocolHandler},
    EndpointAddr,
};
use kanto_contracts::daemon::observation::is_json_stream;

use kanto_contracts::daemon::MAX_APPLICATION_BODY;
use serde::{Deserialize, Serialize};
use std::{fmt, pin::Pin, sync::Arc, time::Duration};

pub const APPLICATION_ALPN: &[u8] = b"kanto/application/1";
// Decoded body limit, plus base64 and bounded envelope fields.
pub const MAX_REQUEST_BYTES: usize = MAX_APPLICATION_BODY.div_ceil(3) * 4 + 16 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum RequestError {
    Invalid,
    TooLarge,
}
impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Invalid application request.",
            Self::TooLarge => "The request exceeds the transfer size limit.",
        })
    }
}
impl std::error::Error for RequestError {}

const MAX_FRAME_BYTES: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const END: u32 = u32::MAX;
const FAILED: u32 = u32::MAX - 1;

// No Debug: device credentials are transport-only secrets.
#[derive(Clone, Serialize, Deserialize)]
pub struct ApplicationRequest {
    pub auth: ControlRequest,
    pub method: String,
    pub path: String,
    pub content_type: String,
    #[serde(with = "body_bytes")]
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResponseHead {
    pub status: u16,
    pub content_type: String,
}

pub struct ApplicationResponse {
    pub head: ResponseHead,
    pub body: Pin<Box<dyn Stream<Item = anyhow::Result<Vec<u8>>> + Send>>,
}

impl ApplicationResponse {
    pub fn error(status: u16) -> Self {
        Self {
            head: ResponseHead {
                status,
                content_type: "application/json".into(),
            },
            body: Box::pin(futures_util::stream::once(async {
                Ok(br#"{"error":"Request rejected"}"#.to_vec())
            })),
        }
    }
}

mod body_bytes {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        STANDARD.decode(encoded).map_err(serde::de::Error::custom)
    }
}

pub trait ApplicationService: Clone + Send + Sync + 'static {
    /// Drop only work that the service knows can be canceled before the response head.
    fn cancel_on_disconnect(&self, _request: &ApplicationRequest) -> bool {
        false
    }

    /// The transport validates the request before dispatch.
    fn handle(
        &self,
        peer: EndpointId,
        request: ApplicationRequest,
    ) -> impl std::future::Future<Output = ApplicationResponse> + Send;
    /// Rechecked during a live stream as well as at request dispatch.
    /// An error carries the status to use when verification cannot admit the request.
    fn authorized(
        &self,
        peer: EndpointId,
        auth: &ControlRequest,
    ) -> impl std::future::Future<Output = Result<(), u16>> + Send;
}

#[derive(Clone)]
pub(crate) struct ApplicationProtocol<S> {
    service: S,
    permits: Arc<tokio::sync::Semaphore>,
    streams: Arc<tokio::sync::Semaphore>,
}
impl<S> ApplicationProtocol<S> {
    pub(crate) fn new(service: S) -> Self {
        Self {
            service,
            permits: Arc::new(tokio::sync::Semaphore::new(16)),
            streams: Arc::new(tokio::sync::Semaphore::new(16)),
        }
    }
}
impl<S> fmt::Debug for ApplicationProtocol<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApplicationProtocol")
    }
}

impl<S: ApplicationService> ProtocolHandler for ApplicationProtocol<S> {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        self.serve(connection)
            .await
            .map_err(|e| AcceptError::from_err(std::io::Error::other(e)))
    }
}

impl<S: ApplicationService> ApplicationProtocol<S> {
    async fn serve(&self, connection: Connection) -> anyhow::Result<()> {
        let permit = self.permits.clone().try_acquire_owned()?;
        let peer = connection.remote_id();
        let (mut send, mut recv) =
            tokio::time::timeout(IO_TIMEOUT, connection.accept_bi()).await??;
        let request: ApplicationRequest = {
            let bytes =
                tokio::time::timeout(IO_TIMEOUT, recv.read_to_end(MAX_REQUEST_BYTES)).await??;
            serde_json::from_slice(&bytes)?
        };
        let auth = request.auth.clone();
        let (mut response, authorized) = match request.validate() {
            Err(error) => {
                drop(request);
                let status = match error {
                    RequestError::Invalid => 400,
                    RequestError::TooLarge => 413,
                };
                (ApplicationResponse::error(status), false)
            }
            Ok(()) => match self.service.authorized(peer, &auth).await {
                Ok(()) => {
                    let cancel_on_disconnect = self.service.cancel_on_disconnect(&request);
                    let dispatch = self.service.handle(peer, request);
                    let response = if cancel_on_disconnect {
                        tokio::select! {
                            _ = connection.closed() => return Ok(()),
                            response = dispatch => response,
                        }
                    } else {
                        // A disconnect does not stop a dispatched mutation.
                        dispatch.await
                    };
                    (response, true)
                }
                Err(status) => {
                    drop(request);
                    (ApplicationResponse::error(status), false)
                }
            },
        };
        // Long-lived observers have their own bounded pool. They must not keep
        // the request slots needed to save, answer questions or stop a run.
        let mut request_permit = Some(permit);
        let content_type = &response.head.content_type;
        let event_stream =
            content_type.split(';').next().map(str::trim) == Some("text/event-stream");
        let _stream_permit = if is_json_stream(content_type) || event_stream {
            match self.streams.clone().try_acquire_owned() {
                Ok(permit) => {
                    request_permit.take();
                    Some(permit)
                }
                Err(_) => {
                    response = ApplicationResponse::error(429);
                    None
                }
            }
        } else {
            None
        };
        let head = serde_json::to_vec(&response.head)?;
        write_frame(&mut send, &head).await?;
        let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
        heartbeat.tick().await;
        loop {
            tokio::select! {
                _ = connection.closed() => break,
                _ = heartbeat.tick() => {
                    if !authorized || self.service.authorized(peer, &auth).await.is_err() {
                        write_marker(&mut send, FAILED).await?;
                        break;
                    }
                    write_marker(&mut send, 0).await?;
                }
                next = response.body.next() => match next {
                    Some(Ok(chunk)) => {
                        for part in chunk.chunks(MAX_FRAME_BYTES) { write_frame(&mut send, part).await?; }
                    }
                    Some(Err(_)) => { write_marker(&mut send, FAILED).await?; break; }
                    None => { write_marker(&mut send, END).await?; break; }
                }
            }
        }
        send.finish()?;
        let _ = tokio::time::timeout(IO_TIMEOUT, send.stopped()).await;
        Ok(())
    }
}

/// A validated and encoded request, ready to send without an endpoint.
pub struct PreparedApplicationRequest(Vec<u8>);

impl ApplicationRequest {
    /// Validate and encode the request before opening a connection.
    pub fn prepare(self) -> Result<PreparedApplicationRequest, RequestError> {
        self.validate()?;
        let bytes = serde_json::to_vec(&self).map_err(|_| RequestError::Invalid)?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(RequestError::TooLarge);
        }
        Ok(PreparedApplicationRequest(bytes))
    }

    pub fn validate(&self) -> Result<(), RequestError> {
        if self.body.len() > MAX_APPLICATION_BODY {
            return Err(RequestError::TooLarge);
        }
        if self.auth.protocol_version != PROTOCOL_VERSION
            || self.auth.device_id.len() > 80
            || !matches!(
                self.method.as_str(),
                "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
            )
            || !self.path.starts_with("/api/")
            || self.path.len() > 2048
            || self.path.contains(['\\', '#'])
            || self.path.chars().any(char::is_control)
            || self.content_type.len() > 128
            || self.content_type.chars().any(char::is_control)
        {
            return Err(RequestError::Invalid);
        }
        Ok(())
    }
}

async fn write_marker(send: &mut SendStream, marker: u32) -> anyhow::Result<()> {
    tokio::time::timeout(IO_TIMEOUT, send.write_all(&marker.to_be_bytes())).await??;
    Ok(())
}
async fn write_frame(send: &mut SendStream, bytes: &[u8]) -> anyhow::Result<()> {
    anyhow::ensure!(bytes.len() <= MAX_FRAME_BYTES, "Response frame too large.");
    write_marker(send, bytes.len() as u32).await?;
    tokio::time::timeout(IO_TIMEOUT, send.write_all(bytes)).await??;
    Ok(())
}
async fn read_length(recv: &mut RecvStream) -> anyhow::Result<u32> {
    let mut length = [0; 4];
    tokio::time::timeout(IO_TIMEOUT, recv.read_exact(&mut length)).await??;
    Ok(u32::from_be_bytes(length))
}
async fn read_bytes(recv: &mut RecvStream, len: u32) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(len as usize <= MAX_FRAME_BYTES, "Response frame too large.");
    let mut bytes = vec![0; len as usize];
    tokio::time::timeout(IO_TIMEOUT, recv.read_exact(&mut bytes)).await??;
    Ok(bytes)
}

/// Owns the connection until the response is consumed or abandoned. Dropping this
/// closes only this RPC, not the client endpoint and never the authoritative run.
pub struct ApplicationReply {
    pub head: ResponseHead,
    connection: Connection,
    recv: RecvStream,
    ended: bool,
    reading: bool,
}
impl ApplicationReply {
    pub async fn next_chunk(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        anyhow::ensure!(
            !self.reading,
            "Framed read was interrupted; reconnect instead of resuming mid-frame."
        );
        if self.ended {
            return Ok(None);
        }
        self.reading = true;
        loop {
            match read_length(&mut self.recv).await? {
                0 => continue,
                END => {
                    self.ended = true;
                    self.reading = false;
                    return Ok(None);
                }
                FAILED => {
                    self.ended = true;
                    anyhow::bail!("Remote stream interrupted or access revoked.");
                }
                length => {
                    let bytes = read_bytes(&mut self.recv, length).await?;
                    self.reading = false;
                    return Ok(Some(bytes));
                }
            }
        }
    }
}
impl Drop for ApplicationReply {
    fn drop(&mut self) {
        self.connection
            .close(0u32.into(), b"application response closed");
    }
}

impl BootstrapClient {
    pub async fn call(
        &self,
        address: EndpointAddr,
        request: ApplicationRequest,
        response_timeout: Duration,
    ) -> anyhow::Result<ApplicationReply> {
        self.call_prepared(address, request.prepare()?, response_timeout)
            .await
    }

    /// Send a request that has already been validated and encoded.
    pub async fn call_prepared(
        &self,
        address: EndpointAddr,
        request: PreparedApplicationRequest,
        response_timeout: Duration,
    ) -> anyhow::Result<ApplicationReply> {
        tokio::time::timeout(response_timeout, async {
            let connection = self
                .endpoint
                .connect(address.clone(), APPLICATION_ALPN)
                .await?;
            anyhow::ensure!(
                connection.remote_id() == address.id,
                "Connected endpoint identity mismatch."
            );
            let (mut send, mut recv) = connection.open_bi().await?;
            send.write_all(&request.0).await?;
            send.finish()?;
            // The operation may not produce a head until its provider finishes.
            let mut length = [0; 4];
            recv.read_exact(&mut length).await?;
            let length = u32::from_be_bytes(length);
            let head: ResponseHead = serde_json::from_slice(&read_bytes(&mut recv, length).await?)?;
            anyhow::ensure!(
                (100..=599).contains(&head.status)
                    && head.content_type.len() <= 128
                    && !head.content_type.chars().any(char::is_control),
                "Invalid response head."
            );
            anyhow::Ok(ApplicationReply {
                head,
                connection,
                recv,
                ended: false,
                reading: false,
            })
        })
        .await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BootstrapRequest, BootstrapResponse, BootstrapServer, BootstrapService, ControlResponse,
        ControlService, InvitationPurpose, KantoTicket, NetworkMode, SecretKey,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn read_to_end(mut reply: ApplicationReply, limit: usize) -> anyhow::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        while let Some(chunk) = reply.next_chunk().await? {
            anyhow::ensure!(
                chunk.len() <= limit.saturating_sub(bytes.len()),
                "Response exceeds its byte limit."
            );
            bytes.extend(chunk);
        }
        Ok(bytes)
    }

    #[derive(Clone)]
    struct Service {
        peer: EndpointId,
        server: EndpointId,
        dispatches: Arc<AtomicUsize>,
        bodies: Arc<tokio::sync::Barrier>,
    }
    impl BootstrapService for Service {
        async fn check_invitation(&self, _: &[u8; 16], _: &[u8; 32]) -> bool {
            true
        }

        async fn handle(&self, _: EndpointId, _: BootstrapRequest) -> BootstrapResponse {
            BootstrapResponse::Invitation {
                server_name: "Fixture".into(),
                endpoint_id: self.server.to_string(),
                purpose: InvitationPurpose::PairDevice,
                expires_at: i64::MAX,
                owner_configured: true,
            }
        }
    }
    impl ControlService for Service {
        async fn is_active_endpoint(&self, peer: EndpointId) -> bool {
            peer == self.peer
        }

        async fn authenticate(&self, peer: EndpointId, auth: ControlRequest) -> ControlResponse {
            if self.authorized(peer, &auth).await.is_ok() {
                ControlResponse::Authenticated {
                    server_name: "Fixture".into(),
                    endpoint_id: self.server.to_string(),
                    user_id: "fixture-owner".into(),
                    role: "admin".into(),
                }
            } else {
                ControlResponse::error("denied", "Denied")
            }
        }
    }
    impl ApplicationService for Service {
        async fn authorized(&self, peer: EndpointId, auth: &ControlRequest) -> Result<(), u16> {
            if peer == self.peer
                && auth.protocol_version == PROTOCOL_VERSION
                && auth.device_id == "fixture-device"
                && auth.device_secret == [42; 32]
            {
                Ok(())
            } else {
                Err(401)
            }
        }
        async fn handle(&self, _: EndpointId, request: ApplicationRequest) -> ApplicationResponse {
            self.dispatches.fetch_add(1, Ordering::SeqCst);
            let body: Pin<Box<dyn Stream<Item = anyhow::Result<Vec<u8>>> + Send>> =
                match request.path.as_str() {
                    "/api/echo" => Box::pin(futures_util::stream::once(async { Ok(request.body) })),
                    "/api/slow" => {
                        tokio::time::sleep(Duration::from_secs(31)).await;
                        Box::pin(futures_util::stream::once(async { Ok(request.body) }))
                    }
                    "/api/app/tasks" | "/api/events" => Box::pin(futures_util::stream::pending()),
                    "/api/app/configuration/load" => {
                        let bodies = self.bodies.clone();
                        Box::pin(futures_util::stream::once(async move {
                            bodies.wait().await;
                            Ok(request.body)
                        }))
                    }
                    "/api/app/data/import_preview" => {
                        Box::pin(futures_util::stream::once(async move { Ok(request.body) }))
                    }
                    _ => Box::pin(futures_util::stream::once(async { Ok(b"{}".to_vec()) })),
                };
            ApplicationResponse {
                head: ResponseHead {
                    status: 200,
                    content_type: match request.path.as_str() {
                        "/api/app/tasks" => "text/event-stream",
                        "/api/events" => "application/stream+json",
                        _ => "application/json",
                    }
                    .into(),
                },
                body,
            }
        }
    }
    fn request(path: &str, body: Vec<u8>) -> ApplicationRequest {
        ApplicationRequest {
            auth: ControlRequest {
                protocol_version: PROTOCOL_VERSION,
                device_id: "fixture-device".into(),
                device_secret: [42; 32],
            },
            method: "POST".into(),
            path: path.into(),
            content_type: "application/json".into(),
            body,
        }
    }
    async fn fixture() -> (BootstrapServer, BootstrapClient, Service) {
        let client = BootstrapClient::bind(SecretKey::generate(), NetworkMode::Local)
            .await
            .unwrap();
        let server_key = SecretKey::generate();
        let service = Service {
            peer: client.endpoint_id(),
            server: server_key.public(),
            dispatches: Arc::new(AtomicUsize::new(0)),
            bodies: Arc::new(tokio::sync::Barrier::new(7)),
        };
        let server = BootstrapServer::bind_with_application(
            server_key,
            NetworkMode::Local,
            service.clone(),
            service.clone(),
            service.clone(),
        )
        .await
        .unwrap();
        (server, client, service)
    }

    // This tests the actual pinned QUIC/framing boundary. It does not establish
    // the Android/Dioxus early-mount lifetime; that needs the matching APK probe.
    #[tokio::test]
    async fn abandoning_one_reply_keeps_parallel_rpcs_and_control_bootstrap_alive() {
        let (server, client, service) = fixture().await;
        tokio::time::timeout(Duration::from_secs(10), async {
            let abandoned = client
                .call(
                    server.endpoint_addr(),
                    request("/api/app/tasks", vec![]),
                    IO_TIMEOUT,
                )
                .await
                .unwrap();
            let payload = vec![17; MAX_FRAME_BYTES * 3 + 103];
            let replies = futures_util::future::try_join_all((0..6).map(|_| {
                client.call(
                    server.endpoint_addr(),
                    request("/api/app/configuration/load", payload.clone()),
                    IO_TIMEOUT,
                )
            }))
            .await
            .unwrap();
            // Every sibling has its response head, while its body remains gated.
            drop(abandoned);
            let ticket = KantoTicket::generate(server.endpoint_addr(), i64::MAX);
            let (control, bootstrap) = tokio::join!(
                client.authenticate_endpoint(
                    server.endpoint_addr(),
                    "fixture-device".into(),
                    [42; 32]
                ),
                client.inspect(&ticket),
            );
            assert!(matches!(
                control.unwrap(),
                ControlResponse::Authenticated { .. }
            ));
            assert!(matches!(
                bootstrap.unwrap(),
                BootstrapResponse::Invitation { .. }
            ));
            service.bodies.wait().await;
            for reply in replies {
                assert_eq!(
                    read_to_end(reply, MAX_REQUEST_BYTES).await.unwrap(),
                    payload
                );
            }
            let reply = client
                .call(
                    server.endpoint_addr(),
                    request("/api/auth/status", vec![]),
                    IO_TIMEOUT,
                )
                .await
                .unwrap();
            assert_eq!(read_to_end(reply, 32).await.unwrap(), b"{}");
            assert_eq!(service.dispatches.load(Ordering::SeqCst), 8);
        })
        .await
        .expect("parallel application/control/bootstrap calls finish");
        client.close().await;
        server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn full_subscription_pool_leaves_control_requests_available() {
        for (path, media_type) in [
            ("/api/app/tasks", "text/event-stream"),
            ("/api/events", "application/stream+json"),
        ] {
            assert_full_subscription_pool_leaves_control_requests_available(path, media_type).await;
        }
    }

    async fn assert_full_subscription_pool_leaves_control_requests_available(
        path: &str,
        media_type: &str,
    ) {
        let (server, client, _) = fixture().await;
        let mut subscriptions = Vec::new();
        for _ in 0..16 {
            let reply = client
                .call(server.endpoint_addr(), request(path, vec![]), IO_TIMEOUT)
                .await
                .unwrap();
            assert_eq!(reply.head.status, 200, "{path}");
            assert_eq!(reply.head.content_type, media_type);
            subscriptions.push(reply);
        }
        let excess = client
            .call(server.endpoint_addr(), request(path, vec![]), IO_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(excess.head.status, 429, "{path}");
        read_to_end(excess, 128).await.unwrap();
        let control = client
            .call(
                server.endpoint_addr(),
                request("/api/echo", b"stop".to_vec()),
                IO_TIMEOUT,
            )
            .await
            .unwrap();
        assert_eq!(read_to_end(control, 32).await.unwrap(), b"stop", "{path}");
        drop(subscriptions);
        client.close().await;
        server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn supported_large_bodies_cross_the_real_envelope() {
        let (server, client, service) = fixture().await;
        // A maximum voice turn's JSON and an 8 MiB portable backup body.
        for payload in [vec![b'A'; 1_920_000 + 1024], vec![b'0'; 8 * 1024 * 1024]] {
            let request = request("/api/echo", payload.clone());
            let encoded = serde_json::to_vec(&request).unwrap();
            assert!(encoded.len() <= MAX_REQUEST_BYTES);
            assert_eq!(
                serde_json::from_slice::<ApplicationRequest>(&encoded)
                    .unwrap()
                    .body,
                payload
            );
            let reply = client
                .call_prepared(
                    server.endpoint_addr(),
                    request.prepare().unwrap(),
                    IO_TIMEOUT,
                )
                .await
                .unwrap();
            assert_eq!(
                read_to_end(reply, MAX_APPLICATION_BODY).await.unwrap(),
                payload
            );
        }
        assert_eq!(service.dispatches.load(Ordering::SeqCst), 2);
        client.close().await;
        server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn operation_deadline_allows_a_delayed_response_head() {
        let (server, client, service) = fixture().await;
        let reply = client
            .call(
                server.endpoint_addr(),
                request("/api/slow", b"result".to_vec()),
                Duration::from_secs(40),
            )
            .await
            .unwrap();
        assert_eq!(read_to_end(reply, 32).await.unwrap(), b"result");
        assert_eq!(service.dispatches.load(Ordering::SeqCst), 1);
        client.close().await;
        server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn maintenance_sized_json_crosses_real_iroh_and_oversize_is_explicit() {
        let (server, client, service) = fixture().await;
        let text = "x".repeat(600 * 1024);
        let body =
            serde_json::to_vec(&serde_json::json!({"backup":{"messages":[text, text]}})).unwrap();
        let reply = client
            .call(
                server.endpoint_addr(),
                request("/api/app/data/import_preview", body.clone()),
                IO_TIMEOUT,
            )
            .await
            .unwrap();
        assert_eq!(reply.head.status, 200);
        assert_eq!(
            read_to_end(reply, MAX_APPLICATION_BODY).await.unwrap(),
            body
        );
        let oversized = request(
            "/api/app/data/import_preview",
            vec![b'x'; MAX_APPLICATION_BODY + 1],
        );
        let error = client
            .call(server.endpoint_addr(), oversized, IO_TIMEOUT)
            .await
            .err()
            .unwrap();
        assert_eq!(
            error.downcast_ref::<RequestError>(),
            Some(&RequestError::TooLarge)
        );
        assert_eq!(service.dispatches.load(Ordering::SeqCst), 1);
        client.close().await;
        server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn application_device_proof_is_checked_before_dispatch() {
        let (server, client, service) = fixture().await;
        let mut denied = request("/api/auth/status", vec![]);
        denied.auth.device_secret = [0; 32];
        let reply = client
            .call(server.endpoint_addr(), denied, IO_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(reply.head.status, 401);
        read_to_end(reply, 128).await.unwrap();
        assert_eq!(service.dispatches.load(Ordering::SeqCst), 0);
        client.close().await;
        server.shutdown().await.unwrap();
    }
}
