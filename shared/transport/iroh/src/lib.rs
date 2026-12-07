//! Native-only Iroh transport for Kanto Bot bootstrap and authenticated device enrollment.
//!
//! This crate must never be linked into the browser/WASM target. UI contracts carry
//! connection tickets as opaque strings; parsing, endpoint keys, dialing, and protocol
//! handling stay in a trusted Rust backend.

pub mod application;
pub mod identity;
pub mod inspection;

use std::{
    collections::HashMap,
    fmt,
    net::IpAddr,
    str::FromStr,
    sync::{Arc, Mutex},
    time::Duration,
};

use iroh::{
    endpoint::{presets, Connection, PathId, ReadToEndError, SendStream},
    protocol::{AcceptError, ProtocolHandler, Router},
    RelayUrl, TransportAddr,
};
pub use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use iroh_tickets::{ParseError, Ticket};
use rand::Rng;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::{sync::Semaphore, time::Instant};

pub const BOOTSTRAP_ALPN: &[u8] = b"kanto/bootstrap/1";
pub const CONTROL_ALPN: &[u8] = b"kanto/control/1";
pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_TICKET_CHARS: usize = 4096;
pub const MAX_BOOTSTRAP_MESSAGE_BYTES: usize = 64 * 1024;
const PROTOCOL_IO_TIMEOUT: Duration = Duration::from_secs(15);
const INSPECT_TIMEOUT: Duration = Duration::from_secs(30);
const ENROLL_TIMEOUT: Duration = Duration::from_secs(45);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
const BOOTSTRAP_PROOF_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PENDING_BOOTSTRAPS: usize = 8;
const MAX_PENDING_BOOTSTRAPS_PER_SOURCE: usize = 2;
const MAX_CONCURRENT_BOOTSTRAPS: usize = 16;
// Limit unverified lookups well below the runtime's shared connection pool.
const MAX_CONCURRENT_INVITATION_CHECKS: usize = 2;
const MAX_CONCURRENT_ENDPOINT_CHECKS: usize = 2;
const MAX_CONCURRENT_CONTROL_AUTHS: usize = 64;
const UNREACHABLE: &str =
    "Couldn't reach that machine; check that it's running and online, then try again.";

/// Accept a copyable routing ticket or a manually entered public endpoint ID.
/// Parsing an address grants no permissions; enrollment/device proof is separate.
pub fn parse_endpoint(value: &str) -> anyhow::Result<EndpointAddr> {
    let value = value.trim();
    anyhow::ensure!(
        value.len() <= MAX_TICKET_CHARS,
        "Endpoint address is too large."
    );
    if value.starts_with("endpoint") {
        let ticket: iroh_tickets::endpoint::EndpointTicket = value.parse()?;
        Ok(ticket.endpoint_addr().clone())
    } else {
        Ok(EndpointAddr::new(
            value
                .strip_prefix("iroh://")
                .unwrap_or(value)
                .parse::<EndpointId>()?,
        ))
    }
}

pub fn encode_endpoint(endpoint: EndpointAddr) -> String {
    iroh_tickets::endpoint::EndpointTicket::new(endpoint).to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkMode {
    /// Internet-capable endpoint using Iroh's default address lookup and relays.
    N0,
    /// Loopback-only endpoint for deterministic tests and local development.
    Local,
}

#[derive(Clone, PartialEq, Eq)]
pub struct KantoTicket {
    endpoint: EndpointAddr,
    invitation_id: [u8; 16],
    invitation_secret: [u8; 32],
    expires_at: i64,
    protocol_min: u16,
    protocol_max: u16,
}

#[derive(Serialize, Deserialize)]
enum TicketWireFormat {
    V1(TicketV1),
}

#[derive(Serialize, Deserialize)]
struct TicketV1 {
    endpoint: EndpointAddr,
    invitation_id: [u8; 16],
    invitation_secret: [u8; 32],
    expires_at: i64,
    protocol_min: u16,
    protocol_max: u16,
}

impl KantoTicket {
    pub fn new(
        endpoint: EndpointAddr,
        invitation_id: [u8; 16],
        invitation_secret: [u8; 32],
        expires_at: i64,
    ) -> Self {
        Self {
            endpoint,
            invitation_id,
            invitation_secret,
            expires_at,
            protocol_min: PROTOCOL_VERSION,
            protocol_max: PROTOCOL_VERSION,
        }
    }

    pub fn generate(endpoint: EndpointAddr, expires_at: i64) -> Self {
        let mut invitation_id = [0_u8; 16];
        let mut invitation_secret = [0_u8; 32];
        rand::rng().fill_bytes(&mut invitation_id);
        rand::rng().fill_bytes(&mut invitation_secret);
        Self::new(endpoint, invitation_id, invitation_secret, expires_at)
    }

    pub fn endpoint(&self) -> &EndpointAddr {
        &self.endpoint
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.id
    }

    pub fn invitation_id(&self) -> [u8; 16] {
        self.invitation_id
    }

    pub fn invitation_secret(&self) -> [u8; 32] {
        self.invitation_secret
    }

    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }

    pub fn supports_current_protocol(&self) -> bool {
        self.protocol_min <= PROTOCOL_VERSION && self.protocol_max >= PROTOCOL_VERSION
    }

    pub fn endpoint_routing_ticket(&self) -> String {
        iroh_tickets::endpoint::EndpointTicket::new(self.endpoint.clone()).encode_string()
    }
}

impl Ticket for KantoTicket {
    const KIND: &'static str = "kanto";

    fn encode_bytes(&self) -> Vec<u8> {
        postcard::to_stdvec(&TicketWireFormat::V1(TicketV1 {
            endpoint: self.endpoint.clone(),
            invitation_id: self.invitation_id,
            invitation_secret: self.invitation_secret,
            expires_at: self.expires_at,
            protocol_min: self.protocol_min,
            protocol_max: self.protocol_max,
        }))
        .expect("Kanto Bot ticket serialization must succeed")
    }

    fn decode_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        let TicketWireFormat::V1(ticket) = postcard::from_bytes(bytes)?;
        if ticket.invitation_id == [0; 16] {
            return Err(ParseError::verification_failed("empty invitation id"));
        }
        if ticket.invitation_secret == [0; 32] {
            return Err(ParseError::verification_failed("empty invitation secret"));
        }
        if ticket.expires_at <= 0 {
            return Err(ParseError::verification_failed("invalid expiration"));
        }
        if ticket.protocol_min == 0 || ticket.protocol_min > ticket.protocol_max {
            return Err(ParseError::verification_failed("invalid protocol range"));
        }
        Ok(Self {
            endpoint: ticket.endpoint,
            invitation_id: ticket.invitation_id,
            invitation_secret: ticket.invitation_secret,
            expires_at: ticket.expires_at,
            protocol_min: ticket.protocol_min,
            protocol_max: ticket.protocol_max,
        })
    }

    fn decode_string(value: &str) -> Result<Self, ParseError> {
        let value = value.trim();
        if value.len() > MAX_TICKET_CHARS {
            return Err(ParseError::verification_failed("ticket is too large"));
        }
        let ticket = <Self as DecodeTicketUnbounded>::decode_string_unbounded(value)?;
        Ok(ticket)
    }
}

/// Private helper avoids recursively calling the overridden `decode_string`.
trait DecodeTicketUnbounded: Ticket {
    fn decode_string_unbounded(value: &str) -> Result<Self, ParseError> {
        let expected = Self::KIND;
        let Some(rest) = value.strip_prefix(expected) else {
            return Err(ParseError::wrong_prefix(expected));
        };
        let bytes = data_encoding::BASE32_NOPAD
            .decode(rest.to_ascii_uppercase().as_bytes())
            .map_err(|_| ParseError::verification_failed("ticket encoding is invalid"))?;
        Self::decode_bytes(&bytes)
    }
}
impl<T: Ticket> DecodeTicketUnbounded for T {}

impl FromStr for KantoTicket {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ticket::decode_string(value)
    }
}

impl fmt::Display for KantoTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.encode_string())
    }
}

impl fmt::Debug for KantoTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KantoTicket")
            .field("endpoint_id", &self.endpoint_id())
            .field("expires_at", &self.expires_at)
            .field("protocol_min", &self.protocol_min)
            .field("protocol_max", &self.protocol_max)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum BootstrapRequest {
    PairWithSetupCode {
        code: String,
        device_id: String,
        device_name: String,
        device_secret: [u8; 32],
    },
    PairDevice {
        invitation_id: [u8; 16],
        invitation_secret: [u8; 32],
        device_id: String,
        device_name: String,
        device_secret: [u8; 32],
    },
    Inspect {
        invitation_id: [u8; 16],
        invitation_secret: [u8; 32],
    },
    ClaimOwner {
        invitation_id: [u8; 16],
        invitation_secret: [u8; 32],
        username: String,
        password: String,
        device_id: String,
        device_name: String,
        device_secret: [u8; 32],
    },
}

impl BootstrapRequest {
    fn exchange_timeout(&self) -> Duration {
        match self {
            Self::Inspect { .. } => INSPECT_TIMEOUT,
            Self::ClaimOwner { .. } | Self::PairDevice { .. } | Self::PairWithSetupCode { .. } => {
                ENROLL_TIMEOUT
            }
        }
    }

    fn invitation_proof(&self) -> Option<(&[u8; 16], &[u8; 32])> {
        match self {
            Self::PairWithSetupCode { .. } => None,
            Self::Inspect {
                invitation_id,
                invitation_secret,
            }
            | Self::PairDevice {
                invitation_id,
                invitation_secret,
                ..
            }
            | Self::ClaimOwner {
                invitation_id,
                invitation_secret,
                ..
            } => Some((invitation_id, invitation_secret)),
        }
    }

    pub fn inspect(ticket: &KantoTicket) -> Self {
        Self::Inspect {
            invitation_id: ticket.invitation_id(),
            invitation_secret: ticket.invitation_secret(),
        }
    }

    pub fn claim_owner(
        ticket: &KantoTicket,
        username: String,
        password: String,
        device_id: String,
        device_name: String,
        device_secret: [u8; 32],
    ) -> Self {
        Self::ClaimOwner {
            invitation_id: ticket.invitation_id(),
            invitation_secret: ticket.invitation_secret(),
            username,
            password,
            device_id,
            device_name,
            device_secret,
        }
    }
}

/// What an invitation lets the receiving device do.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InvitationPurpose {
    BootstrapOwner,
    PairDevice,
}

impl InvitationPurpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BootstrapOwner => "bootstrap_owner",
            Self::PairDevice => "pair_device",
        }
    }
}

impl FromStr for InvitationPurpose {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "bootstrap_owner" => Ok(Self::BootstrapOwner),
            "pair_device" => Ok(Self::PairDevice),
            _ => Err("unknown invitation purpose"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BootstrapResponse {
    Invitation {
        server_name: String,
        endpoint_id: String,
        purpose: InvitationPurpose,
        expires_at: i64,
        owner_configured: bool,
    },
    Claimed {
        server_name: String,
        endpoint_id: String,
        device_id: String,
        user_id: String,
        role: String,
    },
    Error {
        code: String,
        message: String,
    },
}

impl BootstrapResponse {
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Error {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ControlRequest {
    pub protocol_version: u16,
    pub device_id: String,
    pub device_secret: [u8; 32],
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ControlResponse {
    Authenticated {
        server_name: String,
        endpoint_id: String,
        user_id: String,
        role: String,
    },
    Error {
        code: String,
        message: String,
    },
}

impl ControlResponse {
    /// Refuses authentication for a device that is not authorized on this server.
    pub fn unauthorized_device() -> Self {
        Self::error(
            "unauthorized_device",
            "This device is not authorized for the selected server.",
        )
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Error {
            code: code.into(),
            message: message.into(),
        }
    }
}

pub trait BootstrapService: Clone + Send + Sync + 'static {
    /// Check the invitation before spending capacity on enrollment work.
    fn check_invitation(
        &self,
        invitation_id: &[u8; 16],
        invitation_secret: &[u8; 32],
    ) -> impl std::future::Future<Output = bool> + Send;

    fn handle(
        &self,
        remote_endpoint_id: EndpointId,
        request: BootstrapRequest,
    ) -> impl std::future::Future<Output = BootstrapResponse> + Send;
}

pub trait ControlService: Clone + Send + Sync + 'static {
    /// An active endpoint can attempt authentication but still needs its device proof.
    fn is_active_endpoint(
        &self,
        remote_endpoint_id: EndpointId,
    ) -> impl std::future::Future<Output = bool> + Send;

    fn authenticate(
        &self,
        remote_endpoint_id: EndpointId,
        request: ControlRequest,
    ) -> impl std::future::Future<Output = ControlResponse> + Send;
}

#[derive(Clone)]
struct BootstrapProtocol<S> {
    service: S,
    pending_sources: Arc<Mutex<HashMap<BootstrapSource, usize>>>,
    invitation_checks: Arc<Semaphore>,
    permits: Arc<Semaphore>,
}

impl<S> BootstrapProtocol<S> {
    fn new(service: S) -> Self {
        Self {
            service,
            pending_sources: Arc::default(),
            invitation_checks: Arc::new(Semaphore::new(MAX_CONCURRENT_INVITATION_CHECKS)),
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_BOOTSTRAPS)),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum BootstrapSource {
    Ip(IpAddr),
    Relay(RelayUrl),
    Other,
}

impl BootstrapSource {
    fn from_connection(connection: &Connection) -> Self {
        let paths = connection.paths();
        let Some(path) = paths.get(PathId::ZERO).or_else(|| paths.iter().next()) else {
            return Self::Other;
        };
        match path.remote_addr() {
            TransportAddr::Ip(addr) => Self::Ip(addr.ip().to_canonical()),
            // For a relayed peer, Iroh exposes the relay but not the peer's IP.
            TransportAddr::Relay(url) => Self::Relay(url.clone()),
            _ => Self::Other,
        }
    }
}

struct PendingBootstrap<'a> {
    sources: &'a Mutex<HashMap<BootstrapSource, usize>>,
    source: BootstrapSource,
}

impl Drop for PendingBootstrap<'_> {
    fn drop(&mut self) {
        let mut sources = self
            .sources
            .lock()
            .expect("pending bootstrap sources lock poisoned");
        let count = sources
            .get_mut(&self.source)
            .expect("pending bootstrap source missing");
        *count -= 1;
        if *count == 0 {
            sources.remove(&self.source);
        }
    }
}

impl<S> fmt::Debug for BootstrapProtocol<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BootstrapProtocol")
    }
}

impl<S: BootstrapService> ProtocolHandler for BootstrapProtocol<S> {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let started = Instant::now();
        let proof_deadline = started + BOOTSTRAP_PROOF_TIMEOUT;
        let remote_endpoint_id = connection.remote_id();
        let source = BootstrapSource::from_connection(&connection);
        let pending = {
            let mut sources = self
                .pending_sources
                .lock()
                .expect("pending bootstrap sources lock poisoned");
            if sources.values().sum::<usize>() >= MAX_PENDING_BOOTSTRAPS {
                return Err(protocol_error("too many pending bootstrap requests"));
            }
            let count = sources.entry(source.clone()).or_default();
            if *count >= MAX_PENDING_BOOTSTRAPS_PER_SOURCE {
                return Err(protocol_error(
                    "too many pending bootstrap requests from this source",
                ));
            }
            *count += 1;
            PendingBootstrap {
                sources: &self.pending_sources,
                source,
            }
        };
        let (send, request) = tokio::time::timeout_at(
            proof_deadline,
            read_request::<BootstrapRequest>(&connection),
        )
        .await
        .map_err(|_| protocol_error("bootstrap proof timed out"))??;
        let valid = match &request {
            Ok(request) => {
                let Some((id, secret)) = request.invitation_proof() else {
                    // A short-code attempt stays in the unverified lane, with
                    // existing source permits and a bounded handler deadline.
                    let deadline = started + request.exchange_timeout();
                    let response = tokio::time::timeout_at(
                        deadline,
                        self.service.handle(remote_endpoint_id, request.clone()),
                    )
                    .await
                    .map_err(|_| protocol_error("setup code enrollment timed out"))?;
                    return write_response(
                        send,
                        &response,
                        deadline,
                        "bootstrap response exceeded its size limit",
                        "bootstrap response timed out",
                    )
                    .await;
                };
                tokio::time::timeout_at(started + request.exchange_timeout(), async {
                    let _check = self
                        .invitation_checks
                        .acquire()
                        .await
                        .map_err(|_| protocol_error("invitation checks closed"))?;
                    Ok::<_, AcceptError>(self.service.check_invitation(id, secret).await)
                })
                .await
                .map_err(|_| protocol_error("invitation check timed out"))??
            }
            Err(_) => false,
        };
        let (_pending, _permit) = if valid {
            let permit = self
                .permits
                .try_acquire()
                .map_err(|_| protocol_error("too many concurrent bootstrap requests"))?;
            drop(pending);
            (None, Some(permit))
        } else {
            (Some(pending), None)
        };
        let response = match request {
            Ok(request) if valid => self.service.handle(remote_endpoint_id, request).await,
            Ok(_) => BootstrapResponse::error(
                "invitation_invalid",
                "The invitation is invalid, expired, or already used.",
            ),
            Err(_) => {
                BootstrapResponse::error("invalid_request", "The bootstrap request is invalid.")
            }
        };
        let deadline = if valid {
            Instant::now() + PROTOCOL_IO_TIMEOUT
        } else {
            proof_deadline
        };
        write_response(
            send,
            &response,
            deadline,
            "bootstrap response exceeded its size limit",
            "bootstrap response timed out",
        )
        .await
    }
}

#[derive(Clone)]
struct ControlProtocol<S> {
    service: S,
    endpoint_checks: Arc<Semaphore>,
    permits: Arc<Semaphore>,
}

impl<S> ControlProtocol<S> {
    fn new(service: S) -> Self {
        Self {
            service,
            endpoint_checks: Arc::new(Semaphore::new(MAX_CONCURRENT_ENDPOINT_CHECKS)),
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_CONTROL_AUTHS)),
        }
    }
}

impl<S> fmt::Debug for ControlProtocol<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ControlProtocol")
    }
}

impl<S: ControlService> ProtocolHandler for ControlProtocol<S> {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let started = Instant::now();
        let remote_endpoint_id = connection.remote_id();
        let (send, request) = tokio::time::timeout_at(
            started + PROTOCOL_IO_TIMEOUT,
            read_request::<ControlRequest>(&connection),
        )
        .await
        .map_err(|_| protocol_error("control authentication timed out"))??;
        let (_permit, response) = match request {
            Ok(request) if request.protocol_version == PROTOCOL_VERSION => {
                let active = {
                    let _check = self
                        .endpoint_checks
                        .try_acquire()
                        .map_err(|_| protocol_error("too many pending control endpoint checks"))?;
                    tokio::time::timeout_at(
                        started + CONTROL_TIMEOUT,
                        self.service.is_active_endpoint(remote_endpoint_id),
                    )
                    .await
                    .map_err(|_| protocol_error("control endpoint check timed out"))?
                };
                if active {
                    let permit = self.permits.try_acquire().map_err(|_| {
                        protocol_error("too many concurrent control authentications")
                    })?;
                    let response = self.service.authenticate(remote_endpoint_id, request).await;
                    (Some(permit), response)
                } else {
                    (None, ControlResponse::unauthorized_device())
                }
            }
            Ok(_) => (
                None,
                ControlResponse::error(
                    "unsupported_protocol",
                    "The control protocol version is unsupported.",
                ),
            ),
            Err(_) => (
                None,
                ControlResponse::error("invalid_request", "The control request is invalid."),
            ),
        };
        write_response(
            send,
            &response,
            Instant::now() + PROTOCOL_IO_TIMEOUT,
            "control response exceeded its size limit",
            "control response timed out",
        )
        .await
    }
}

pub struct BootstrapServer {
    endpoint: Endpoint,
    router: Router,
}

impl BootstrapServer {
    pub async fn bind_with_application<
        S: BootstrapService,
        C: ControlService,
        A: application::ApplicationService,
    >(
        secret_key: SecretKey,
        network: NetworkMode,
        bootstrap_service: S,
        control_service: C,
        application_service: A,
    ) -> anyhow::Result<Self> {
        let endpoint = bind_endpoint(
            secret_key,
            network,
            vec![
                BOOTSTRAP_ALPN.to_vec(),
                CONTROL_ALPN.to_vec(),
                application::APPLICATION_ALPN.to_vec(),
            ],
        )
        .await?;
        let router = Router::builder(endpoint.clone())
            .accept(BOOTSTRAP_ALPN, BootstrapProtocol::new(bootstrap_service))
            .accept(CONTROL_ALPN, ControlProtocol::new(control_service))
            .accept(
                application::APPLICATION_ALPN,
                application::ApplicationProtocol::new(application_service),
            )
            .spawn();
        Ok(Self { endpoint, router })
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub async fn shutdown(self) -> anyhow::Result<()> {
        self.router.shutdown().await.map_err(anyhow::Error::msg)?;
        self.endpoint.close().await;
        Ok(())
    }
}

/// A failed bootstrap or control exchange, before any server response is usable.
#[derive(Debug)]
pub enum ExchangeError {
    Unreachable,
    InvalidRequest(&'static str),
    InvalidResponse,
}

impl fmt::Display for ExchangeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => formatter.write_str(UNREACHABLE),
            Self::InvalidRequest(message) => formatter.write_str(message),
            Self::InvalidResponse => {
                formatter.write_str("The other machine returned an invalid reply.")
            }
        }
    }
}

impl std::error::Error for ExchangeError {}

#[derive(Clone)]
pub struct BootstrapClient {
    endpoint: Endpoint,
}

impl BootstrapClient {
    pub async fn bind(secret_key: SecretKey, network: NetworkMode) -> anyhow::Result<Self> {
        Ok(Self {
            endpoint: bind_endpoint(secret_key, network, Vec::new()).await?,
        })
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub async fn request(
        &self,
        ticket: &KantoTicket,
        request: BootstrapRequest,
    ) -> Result<BootstrapResponse, ExchangeError> {
        if !ticket.supports_current_protocol() {
            return Err(ExchangeError::InvalidRequest(
                "This pairing ticket is from a different Kanto Bot version; update both machines.",
            ));
        }
        self.request_endpoint(ticket.endpoint().clone(), request)
            .await
    }

    pub async fn request_endpoint(
        &self,
        address: EndpointAddr,
        request: BootstrapRequest,
    ) -> Result<BootstrapResponse, ExchangeError> {
        exchange_json(
            &self.endpoint,
            address,
            BOOTSTRAP_ALPN,
            &request,
            "Bootstrap request is too large.",
            request.exchange_timeout(),
        )
        .await
    }

    pub async fn inspect(&self, ticket: &KantoTicket) -> Result<BootstrapResponse, ExchangeError> {
        self.request(ticket, BootstrapRequest::inspect(ticket))
            .await
    }

    pub async fn authenticate(
        &self,
        ticket: &KantoTicket,
        device_id: String,
        device_secret: [u8; 32],
    ) -> Result<ControlResponse, ExchangeError> {
        self.authenticate_endpoint(ticket.endpoint().clone(), device_id, device_secret)
            .await
    }

    pub async fn authenticate_endpoint(
        &self,
        address: EndpointAddr,
        device_id: String,
        device_secret: [u8; 32],
    ) -> Result<ControlResponse, ExchangeError> {
        if device_id.len() > 80 {
            return Err(ExchangeError::InvalidRequest(
                "Device identity is too large.",
            ));
        }
        let request = ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id,
            device_secret,
        };
        exchange_json(
            &self.endpoint,
            address,
            CONTROL_ALPN,
            &request,
            "Control request is too large.",
            CONTROL_TIMEOUT,
        )
        .await
    }

    pub async fn close(self) {
        self.endpoint.close().await;
    }
}

async fn read_request<T: DeserializeOwned>(
    connection: &Connection,
) -> Result<(SendStream, serde_json::Result<T>), AcceptError> {
    let (send, mut recv) = connection.accept_bi().await.map_err(AcceptError::from)?;
    let bytes = recv
        .read_to_end(MAX_BOOTSTRAP_MESSAGE_BYTES)
        .await
        .map_err(|error| AcceptError::from_err(std::io::Error::other(error)))?;
    Ok((send, serde_json::from_slice(&bytes)))
}

async fn write_response(
    mut send: SendStream,
    response: &impl Serialize,
    deadline: Instant,
    too_large: &'static str,
    timeout: &'static str,
) -> Result<(), AcceptError> {
    if Instant::now() >= deadline {
        return Err(protocol_error(timeout));
    }
    let encoded = serde_json::to_vec(response)
        .map_err(|error| AcceptError::from_err(std::io::Error::other(error)))?;
    if encoded.len() > MAX_BOOTSTRAP_MESSAGE_BYTES {
        return Err(AcceptError::from_err(std::io::Error::other(too_large)));
    }
    // Writing and acknowledgement share a deadline so a stalled peer cannot
    // keep a handler's concurrency permit.
    tokio::time::timeout_at(deadline, async {
        send.write_all(&encoded).await?;
        send.finish()?;
        send.stopped().await?;
        anyhow::Ok(())
    })
    .await
    .map_err(|_| protocol_error(timeout))?
    .map_err(|error| AcceptError::from_err(std::io::Error::other(error)))
}

async fn exchange_json<T: Serialize, R: DeserializeOwned>(
    endpoint: &Endpoint,
    address: EndpointAddr,
    alpn: &[u8],
    request: &T,
    too_large: &'static str,
    timeout: Duration,
) -> Result<R, ExchangeError> {
    let encoded = serde_json::to_vec(request)
        .map_err(|_| ExchangeError::InvalidRequest("Could not encode the pairing request."))?;
    if encoded.len() > MAX_BOOTSTRAP_MESSAGE_BYTES {
        return Err(ExchangeError::InvalidRequest(too_large));
    }
    let deadline = Instant::now() + timeout;
    let expected_peer = address.id;
    let connection = tokio::time::timeout_at(deadline, endpoint.connect(address, alpn))
        .await
        .map_err(|_| ExchangeError::Unreachable)?
        .map_err(|_| ExchangeError::Unreachable)?;
    let result = tokio::time::timeout_at(deadline, async {
        if connection.remote_id() != expected_peer {
            return Err(ExchangeError::InvalidResponse);
        }
        let (mut send, mut recv) = connection
            .open_bi()
            .await
            .map_err(|_| ExchangeError::Unreachable)?;
        send.write_all(&encoded)
            .await
            .map_err(|_| ExchangeError::Unreachable)?;
        send.finish().map_err(|_| ExchangeError::Unreachable)?;
        let response = recv
            .read_to_end(MAX_BOOTSTRAP_MESSAGE_BYTES)
            .await
            .map_err(|error| match error {
                ReadToEndError::TooLong => ExchangeError::InvalidResponse,
                _ => ExchangeError::Unreachable,
            })?;
        serde_json::from_slice(&response).map_err(|_| ExchangeError::InvalidResponse)
    })
    .await;
    // Close on errors and timeouts as well as successful exchanges.
    connection.close(0_u32.into(), b"exchange complete");
    result.map_err(|_| ExchangeError::Unreachable)?
}

fn protocol_error(message: &'static str) -> AcceptError {
    AcceptError::from_err(std::io::Error::new(std::io::ErrorKind::TimedOut, message))
}

async fn bind_endpoint(
    secret_key: SecretKey,
    network: NetworkMode,
    alpns: Vec<Vec<u8>>,
) -> anyhow::Result<Endpoint> {
    let endpoint = match network {
        NetworkMode::N0 => {
            let mut builder = Endpoint::builder(presets::N0).secret_key(secret_key);
            if !alpns.is_empty() {
                builder = builder.alpns(alpns);
            }
            builder.bind().await?
        }
        NetworkMode::Local => {
            let mut builder = Endpoint::builder(presets::Minimal)
                .secret_key(secret_key)
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0")?;
            if !alpns.is_empty() {
                builder = builder.alpns(alpns);
            }
            builder.bind().await?
        }
    };
    Ok(endpoint)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) async fn bind_bootstrap(
        service: impl BootstrapService,
    ) -> anyhow::Result<BootstrapServer> {
        let endpoint = bind_endpoint(
            SecretKey::generate(),
            NetworkMode::Local,
            vec![BOOTSTRAP_ALPN.to_vec()],
        )
        .await?;
        let router = Router::builder(endpoint.clone())
            .accept(BOOTSTRAP_ALPN, BootstrapProtocol::new(service))
            .spawn();
        Ok(BootstrapServer { endpoint, router })
    }

    #[derive(Clone)]
    struct TestService;

    impl BootstrapService for TestService {
        async fn check_invitation(&self, _: &[u8; 16], _: &[u8; 32]) -> bool {
            true
        }

        async fn handle(
            &self,
            remote_endpoint_id: EndpointId,
            _request: BootstrapRequest,
        ) -> BootstrapResponse {
            BootstrapResponse::Invitation {
                server_name: "Test Kanto Bot".into(),
                endpoint_id: remote_endpoint_id.to_string(),
                purpose: InvitationPurpose::BootstrapOwner,
                expires_at: i64::MAX,
                owner_configured: false,
            }
        }
    }

    #[derive(Clone)]
    struct TestControl;

    impl ControlService for TestControl {
        async fn is_active_endpoint(&self, _: EndpointId) -> bool {
            true
        }

        async fn authenticate(&self, peer: EndpointId, request: ControlRequest) -> ControlResponse {
            if request.device_id == "paired" && request.device_secret == [7; 32] {
                ControlResponse::Authenticated {
                    server_name: "Test Kanto Bot".into(),
                    endpoint_id: peer.to_string(),
                    user_id: "owner".into(),
                    role: "admin".into(),
                }
            } else {
                ControlResponse::error("unauthorized", "Device authentication failed.")
            }
        }
    }

    #[tokio::test]
    async fn bounded_exchanges_preserve_bootstrap_and_control_decisions() {
        let endpoint = bind_endpoint(
            SecretKey::generate(),
            NetworkMode::Local,
            vec![BOOTSTRAP_ALPN.to_vec(), CONTROL_ALPN.to_vec()],
        )
        .await
        .unwrap();
        let router = Router::builder(endpoint.clone())
            .accept(BOOTSTRAP_ALPN, BootstrapProtocol::new(TestService))
            .accept(CONTROL_ALPN, ControlProtocol::new(TestControl))
            .spawn();
        let client = BootstrapClient::bind(SecretKey::generate(), NetworkMode::Local)
            .await
            .unwrap();
        let ticket = KantoTicket::generate(endpoint.addr(), i64::MAX);
        assert!(matches!(
            client.inspect(&ticket).await.unwrap(),
            BootstrapResponse::Invitation { .. }
        ));
        assert!(matches!(
            client
                .authenticate_endpoint(endpoint.addr(), "paired".into(), [7; 32])
                .await
                .unwrap(),
            ControlResponse::Authenticated { .. }
        ));
        assert!(
            matches!(client.authenticate_endpoint(endpoint.addr(), "paired".into(), [8;32]).await.unwrap(), ControlResponse::Error { code, .. } if code == "unauthorized")
        );
        let unsupported: ControlResponse = exchange_json(
            &client.endpoint,
            endpoint.addr(),
            CONTROL_ALPN,
            &ControlRequest {
                protocol_version: PROTOCOL_VERSION + 1,
                device_id: "paired".into(),
                device_secret: [7; 32],
            },
            "too large",
            CONTROL_TIMEOUT,
        )
        .await
        .unwrap();
        assert!(
            matches!(unsupported, ControlResponse::Error { code, .. } if code == "unsupported_protocol")
        );
        let invalid: BootstrapResponse = exchange_json(
            &client.endpoint,
            endpoint.addr(),
            BOOTSTRAP_ALPN,
            &42,
            "too large",
            INSPECT_TIMEOUT,
        )
        .await
        .unwrap();
        assert!(
            matches!(invalid, BootstrapResponse::Error { code, .. } if code == "invalid_request")
        );
        let oversized = client
            .request_endpoint(
                endpoint.addr(),
                BootstrapRequest::PairDevice {
                    invitation_id: [1; 16],
                    invitation_secret: [2; 32],
                    device_id: "paired".into(),
                    device_name: "x".repeat(MAX_BOOTSTRAP_MESSAGE_BYTES),
                    device_secret: [7; 32],
                },
            )
            .await
            .unwrap_err();
        assert!(oversized
            .to_string()
            .contains("Bootstrap request is too large"));
        client.close().await;
        router.shutdown().await.unwrap();
        endpoint.close().await;
    }

    #[test]
    fn ticket_round_trips_without_debugging_its_secret() {
        let endpoint = EndpointAddr::new(SecretKey::generate().public());
        let ticket = KantoTicket::generate(endpoint, 42);
        let encoded = ticket.to_string();
        let decoded: KantoTicket = encoded.parse().unwrap();
        assert_eq!(ticket, decoded);
        assert!(!format!("{ticket:?}").contains(&encoded));
    }

    #[test]
    fn rejects_wrong_and_oversized_ticket_kinds() {
        assert!("endpoint123".parse::<KantoTicket>().is_err());
        assert!(format!("kanto{}", "a".repeat(MAX_TICKET_CHARS + 1))
            .parse::<KantoTicket>()
            .is_err());
    }

    #[tokio::test]
    async fn connects_to_the_node_pinned_by_the_ticket() {
        let server = bind_bootstrap(TestService).await.unwrap();
        let ticket = KantoTicket::generate(server.endpoint_addr(), i64::MAX);
        let client = BootstrapClient::bind(SecretKey::generate(), NetworkMode::Local)
            .await
            .unwrap();
        let response = client.inspect(&ticket).await.unwrap();
        assert!(matches!(response, BootstrapResponse::Invitation { .. }));
        client.close().await;
        server.shutdown().await.unwrap();
    }
}
