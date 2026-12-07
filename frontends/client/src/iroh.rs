//! Iroh transport for saved machines: the application RPC carries the same
//! method/path/JSON envelopes the HTTP transport uses, so every typed operation
//! works identically over a paired remote machine.
use crate::connection::ClientError;
use crate::identity::valid_paired_principal;
use crate::service::{check_response_body, Body, Deadline, ServiceConnection, Transport};
use kanto_iroh_transport::{
    application::{ApplicationReply, ApplicationRequest, RequestError},
    ControlRequest, EndpointAddr,
};
use serde_json::Value;

pub type IrohConnection = ServiceConnection<IrohTransport>;

/// The authenticated identity of a paired device on the selected peer.
///
/// A paired device authenticates every application request with the device
/// credential saved by [`crate::machines_client`]; there is no cookie session
/// to install over this transport, and no `SessionBinding` is fabricated here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDeviceIdentity {
    /// The host installation id reported by the peer (32 hex digits).
    pub runtime_id: String,
    /// The principal this device credential was accepted as.
    pub principal_id: String,
    pub username: Option<String>,
}

/// Validate an authenticated paired-device reply against the persisted
/// expectation for this pairing.
///
/// `expected_principal` is the principal stored with the machine record when
/// the device was paired. A reply for another principal, an unauthenticated
/// reply, a reply carrying a cookie binding, or a reply with a malformed host
/// runtime id is refused. Peer binding comes from the saved `EndpointAddr`
/// (the transport refuses a connection whose `remote_id` is not that endpoint
/// id, and the host authorizes the device credential for that peer); the
/// runtime id here is validated for shape only, not compared against a second
/// expected runtime.
pub fn paired_device_identity(
    status: kanto_contracts::identity::AuthStatus,
    expected_principal: &str,
) -> Result<PairedDeviceIdentity, ClientError> {
    if !valid_paired_principal(expected_principal) {
        return Err(ClientError::InvalidRequest);
    }
    if !status.authenticated {
        return Err(ClientError::Unauthorized);
    }
    if status.binding.is_some() {
        return Err(ClientError::InvalidResponse);
    }
    if !kanto_contracts::identity::valid_runtime_id(&status.runtime_id) {
        return Err(ClientError::InvalidResponse);
    }
    let principal_id = status.principal_id.ok_or(ClientError::InvalidResponse)?;
    if !valid_paired_principal(&principal_id) {
        return Err(ClientError::InvalidResponse);
    }
    if principal_id != expected_principal {
        return Err(ClientError::StaleContext);
    }
    Ok(PairedDeviceIdentity {
        runtime_id: status.runtime_id,
        principal_id,
        username: status.username,
    })
}

#[derive(Clone)]
pub struct IrohTransport {
    pub(crate) profile_id: String,
    address: EndpointAddr,
    auth: ControlRequest,
    principal_id: String,
}

impl IrohConnection {
    /// Construct from protected pairing state without binding a network endpoint.
    pub(crate) fn saved(
        profile_id: String,
        address: EndpointAddr,
        auth: ControlRequest,
        principal_id: String,
    ) -> Self {
        ServiceConnection(IrohTransport {
            profile_id,
            address,
            auth,
            principal_id,
        })
    }

    /// Verify the paired device session with the selected peer before any
    /// feature mounts. The persisted principal for this pairing is required;
    /// callers must not discard the verified identity.
    pub async fn verify_paired_device(
        &self,
        expected_principal: &str,
    ) -> Result<PairedDeviceIdentity, ClientError> {
        use crate::identity::IdentityConnection;
        paired_device_identity(self.auth_status().await?, expected_principal)
    }
}

impl IrohTransport {
    pub(crate) fn endpoint_id(&self) -> String {
        self.address.id.to_string()
    }

    pub(crate) fn same_pairing(&self, other: &Self) -> bool {
        self.address.id == other.address.id
            && self.auth.device_id == other.auth.device_id
            && self.auth.device_secret == other.auth.device_secret
            && self.auth.protocol_version == other.auth.protocol_version
    }
}

impl Transport for IrohTransport {
    type Body = IrohBody;

    fn expected_principal(&self) -> Option<&str> {
        Some(self.principal_id.as_str()).filter(|id| valid_paired_principal(id))
    }

    async fn post(
        &self,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> Result<IrohBody, ClientError> {
        self.request("POST", path, body, deadline).await
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> Result<IrohBody, ClientError> {
        let streaming = matches!(deadline, Deadline::Stream);
        let expires = tokio::time::Instant::now()
            + match deadline {
                Deadline::Unary(duration) => duration,
                Deadline::Stream => std::time::Duration::from_secs(30),
            };
        let encoded = serde_json::to_vec(&body).map_err(|_| ClientError::InvalidRequest)?;
        let request = ApplicationRequest {
            auth: self.auth.clone(),
            method: method.into(),
            path: path.to_owned(),
            content_type: "application/json".into(),
            body: encoded,
        }
        .prepare()
        .map_err(|error| match error {
            RequestError::TooLarge => ClientError::Rejected(413),
            RequestError::Invalid => ClientError::InvalidRequest,
        })?;
        let client = crate::machines_client::native_client()
            .await
            .map_err(|_| ClientError::Offline)?;
        let response_timeout = expires.saturating_duration_since(tokio::time::Instant::now());
        let reply = client
            .call_prepared(self.address.clone(), request, response_timeout)
            .await
            .map_err(|_| ClientError::Offline)?;
        let status = reply.head.status;
        let content_type = reply.head.content_type.clone();
        let expires = if matches!(status, 400 | 422) {
            // A heartbeat is not error-body progress. Bound the entire refusal
            // read even when the caller asked for a long-lived stream.
            let refusal_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            expires.min(refusal_deadline)
        } else {
            expires
        };
        let mut body = IrohBody {
            reply,
            expires: Some(expires),
        };
        check_response_body(status, Some(content_type.as_str()), streaming, &mut body).await?;
        if streaming {
            body.expires = None;
        }
        Ok(body)
    }
}

pub struct IrohBody {
    reply: ApplicationReply,
    expires: Option<tokio::time::Instant>,
}
impl Body for IrohBody {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        let read = self.reply.next_chunk();
        match self.expires {
            Some(expires) => tokio::time::timeout_at(expires, read)
                .await
                .map_err(|_| ClientError::Offline)?,
            None => read.await,
        }
        .map_err(|_| ClientError::Offline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNTIME: &str = "0123456789abcdef0123456789abcdef";

    #[derive(Clone)]
    struct SlowBody;

    impl kanto_iroh_transport::BootstrapService for SlowBody {
        async fn check_invitation(&self, _: &[u8; 16], _: &[u8; 32]) -> bool {
            unreachable!()
        }

        async fn handle(
            &self,
            _: kanto_iroh_transport::EndpointId,
            _: kanto_iroh_transport::BootstrapRequest,
        ) -> kanto_iroh_transport::BootstrapResponse {
            unreachable!()
        }
    }
    impl kanto_iroh_transport::ControlService for SlowBody {
        async fn is_active_endpoint(&self, _: kanto_iroh_transport::EndpointId) -> bool {
            unreachable!()
        }

        async fn authenticate(
            &self,
            _: kanto_iroh_transport::EndpointId,
            _: ControlRequest,
        ) -> kanto_iroh_transport::ControlResponse {
            unreachable!()
        }
    }
    impl kanto_iroh_transport::application::ApplicationService for SlowBody {
        async fn authorized(
            &self,
            _: kanto_iroh_transport::EndpointId,
            _: &ControlRequest,
        ) -> Result<(), u16> {
            Ok(())
        }
        async fn handle(
            &self,
            _: kanto_iroh_transport::EndpointId,
            _: ApplicationRequest,
        ) -> kanto_iroh_transport::application::ApplicationResponse {
            kanto_iroh_transport::application::ApplicationResponse {
                head: kanto_iroh_transport::application::ResponseHead {
                    status: 200,
                    content_type: "application/json".into(),
                },
                body: Box::pin(futures_util::stream::unfold((), |()| async {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    Some((Ok(b"x".to_vec()), ()))
                })),
            }
        }
    }

    #[tokio::test]
    async fn unary_body_expires_even_while_frames_keep_arriving() {
        use kanto_iroh_transport::{BootstrapClient, BootstrapServer, NetworkMode, SecretKey};
        let server = BootstrapServer::bind_with_application(
            SecretKey::generate(),
            NetworkMode::Local,
            SlowBody,
            SlowBody,
            SlowBody,
        )
        .await
        .unwrap();
        let client = BootstrapClient::bind(SecretKey::generate(), NetworkMode::Local)
            .await
            .unwrap();
        let reply = client
            .call(
                server.endpoint_addr(),
                ApplicationRequest {
                    auth: ControlRequest {
                        protocol_version: kanto_iroh_transport::PROTOCOL_VERSION,
                        device_id: "fixture".into(),
                        device_secret: [42; 32],
                    },
                    method: "POST".into(),
                    path: "/api/slow-body".into(),
                    content_type: "application/json".into(),
                    body: vec![],
                },
                std::time::Duration::from_secs(5),
            )
            .await
            .unwrap();
        let expires = tokio::time::Instant::now() + std::time::Duration::from_millis(150);
        let mut body = IrohBody {
            reply,
            expires: Some(expires),
        };
        assert_eq!(body.chunk().await.unwrap(), Some(b"x".to_vec()));
        let mut chunks = 1;
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while body.chunk().await.is_ok() {
                chunks += 1;
            }
        })
        .await
        .expect("Total deadline must not restart for each frame");
        assert!(chunks > 1);
        assert!(tokio::time::Instant::now() >= expires);
        drop(body);
        client.close().await;
        server.shutdown().await.unwrap();
    }

    fn status(principal: Option<&str>, binding: bool) -> kanto_contracts::identity::AuthStatus {
        kanto_contracts::identity::AuthStatus {
            has_password: false,
            setup_required: false,
            authenticated: principal.is_some(),
            principal_id: principal.map(str::to_owned),
            username: principal.map(|_| "alice".to_owned()),
            runtime_id: RUNTIME.to_owned(),
            binding: binding.then(|| kanto_contracts::identity::SessionBinding {
                runtime_id: RUNTIME.to_owned(),
                principal_id: "usr-a".into(),
                session_id: "ab".repeat(32),
            }),
        }
    }

    #[test]
    fn paired_device_identity_accepts_the_persisted_principal() {
        let identity = paired_device_identity(status(Some("usr-a"), false), "usr-a")
            .expect("the persisted principal is the device session");
        assert_eq!(identity.runtime_id, RUNTIME);
        assert_eq!(identity.principal_id, "usr-a");
        assert_eq!(identity.username.as_deref(), Some("alice"));
    }

    #[test]
    fn paired_device_identity_refuses_wrong_principal_and_unsupported_replies() {
        // Principal B's reply must never be adopted for the pairing bound to A.
        assert_eq!(
            paired_device_identity(status(Some("usr-b"), false), "usr-a"),
            Err(ClientError::StaleContext)
        );
        // Without a persisted device binding nothing is authorized.
        assert_eq!(
            paired_device_identity(status(Some("usr-a"), false), ""),
            Err(ClientError::InvalidRequest)
        );
        // Unauthenticated, anonymous and malformed runtime replies are refused.
        assert_eq!(
            paired_device_identity(status(None, false), "usr-a"),
            Err(ClientError::Unauthorized)
        );
        let mut anonymous = status(Some("usr-a"), false);
        anonymous.principal_id = None;
        assert_eq!(
            paired_device_identity(anonymous, "usr-a"),
            Err(ClientError::InvalidResponse)
        );
        let mut malformed_runtime = status(Some("usr-a"), false);
        malformed_runtime.runtime_id = "not-a-runtime".into();
        assert_eq!(
            paired_device_identity(malformed_runtime, "usr-a"),
            Err(ClientError::InvalidResponse)
        );
        // A cookie binding cannot be installed over this transport: refuse it
        // instead of returning success while discarding the credential.
        assert_eq!(
            paired_device_identity(status(Some("usr-a"), true), "usr-a"),
            Err(ClientError::InvalidResponse)
        );
    }
}
