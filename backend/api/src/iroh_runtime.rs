//! Owns the backend Iroh listener and bootstrap tickets. Native clients verify
//! tickets and enroll with their own device identity; HTTP cannot enroll them.

/// Print a scannable QR of a pairing ticket so a phone can pair without typing.
#[cfg(feature = "iroh")]
pub fn print_ticket_qr(ticket: &str) {
    use qrcodegen::{QrCode, QrCodeEcc};
    let Ok(code) = QrCode::encode_text(ticket, QrCodeEcc::Medium) else {
        return;
    };
    let border = 2_i32;
    let size = code.size();
    let mut out = String::new();
    for y in (0..size + border * 2).step_by(2) {
        for x in 0..size + border * 2 {
            let top = module(&code, x - border, y - border);
            let bottom = module(&code, x - border, y + 1 - border);
            out.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push('\n');
    }
    eprintln!("{out}");
    fn module(code: &QrCode, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < code.size() && y < code.size() && code.get_module(x, y)
    }
}

#[cfg(all(feature = "server", feature = "iroh"))]
pub mod native {
    use std::{sync::Arc, time::Duration};

    use kanto_iroh_transport::{
        identity::{encode, load_or_create_secret, random_id},
        BootstrapRequest, BootstrapResponse, BootstrapServer, BootstrapService, ControlRequest,
        ControlResponse, ControlService, InvitationPurpose, KantoTicket, NetworkMode,
    };
    use kanto_platform::clock::unix_timestamp;
    use kanto_runtime::machines::secret_hash;

    use kanto_runtime::machines::IrohInvitation;
    use kanto_runtime::storage::installed::DurableStore;

    const DEFAULT_INVITATION_TTL_SECONDS: i64 = 15 * 60;
    pub struct RunningIrohServer {
        server: BootstrapServer,
        pub(crate) ingress: crate::machines::MachineIngress,
    }

    impl RunningIrohServer {
        pub fn endpoint_id(&self) -> String {
            self.server.endpoint_id().to_string()
        }

        /// Compose this server's machine ingress onto the shared host router so
        /// machine RPC handlers observe the verified transport context. The
        /// ingress type stays private to the API crate.
        pub fn with_machine_ingress(
            &self,
            router: dioxus::server::axum::Router,
        ) -> dioxus::server::axum::Router {
            router.layer(dioxus::server::axum::Extension(self.ingress.clone()))
        }

        /// Explicit local setup may wait briefly for a relay address in the
        /// ticket; normal service startup does not wait for relay availability.
        pub async fn create_setup_ticket(&self) -> anyhow::Result<String> {
            let _ = tokio::time::timeout(Duration::from_secs(10), self.server.endpoint().online())
                .await;
            self.ingress.create_bootstrap_ticket(unix_timestamp()).await
        }

        pub async fn shutdown(self) -> anyhow::Result<()> {
            self.server.shutdown().await
        }
    }

    /// Render a ticket for a local setup terminal. The API never logs its contents.
    pub fn render_ticket_qr(ticket: &str) -> Option<String> {
        use qrcodegen::{QrCode, QrCodeEcc};
        let code = QrCode::encode_text(ticket, QrCodeEcc::Medium).ok()?;
        let border = 4;
        let size = code.size();
        let module = |x, y| x >= 0 && y >= 0 && x < size && y < size && code.get_module(x, y);
        let mut out = String::new();
        for y in (0..size + border * 2).step_by(2) {
            for x in 0..size + border * 2 {
                let top = module(x - border, y - border);
                let bottom = module(x - border, y + 1 - border);
                out.push(match (top, bottom) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                });
            }
            out.push('\n');
        }
        Some(out)
    }

    impl crate::machines::MachineIngress {
        /// Mint for a private local socket or an explicit local setup launch.
        pub async fn create_bootstrap_ticket(&self, now: i64) -> anyhow::Result<String> {
            let endpoint = self
                .endpoint
                .get()
                .ok_or_else(|| anyhow::anyhow!("Machine endpoint is starting."))?;
            let expires_at = now
                .checked_add(DEFAULT_INVITATION_TTL_SECONDS)
                .ok_or_else(|| anyhow::anyhow!("Clock is invalid."))?;
            let ticket = KantoTicket::generate(endpoint.addr(), expires_at);
            self.service
                .create_bootstrap_invitation(
                    &encode(&ticket.invitation_id()),
                    &secret_hash(&ticket.invitation_secret()),
                    ticket.expires_at(),
                    now,
                )
                .await?;
            Ok(ticket.to_string())
        }
    }

    #[derive(Clone)]
    struct AuthorityBootstrapService {
        store: DurableStore,
        endpoint_id: Arc<str>,
    }

    impl BootstrapService for AuthorityBootstrapService {
        async fn check_invitation(
            &self,
            invitation_id: &[u8; 16],
            invitation_secret: &[u8; 32],
        ) -> bool {
            self.valid_invitation(invitation_id, invitation_secret, unix_timestamp())
                .await
                .is_some()
        }

        async fn handle(
            &self,
            remote_endpoint_id: kanto_iroh_transport::EndpointId,
            request: BootstrapRequest,
        ) -> BootstrapResponse {
            if let BootstrapRequest::PairWithSetupCode {
                code,
                device_id,
                device_name,
                device_secret,
            } = &request
            {
                return match self
                    .store
                    .machines()
                    .pair_device_by_setup_code(
                        code,
                        &remote_endpoint_id.to_string(),
                        device_id,
                        device_name,
                        device_secret,
                    )
                    .await
                {
                    Ok(principal) => BootstrapResponse::Claimed {
                        server_name: kanto_runtime::configuration::service::machine_name(
                            &self.store.database,
                        )
                        .await,
                        endpoint_id: self.endpoint_id.to_string(),
                        device_id: device_id.clone(),
                        user_id: principal.user_id().into(),
                        role: if principal.is_admin() {
                            "admin"
                        } else {
                            "user"
                        }
                        .into(),
                    },
                    Err(_) => BootstrapResponse::error(
                        "pairing_rejected",
                        "Invalid or expired setup code.",
                    ),
                };
            }
            let server_name =
                kanto_runtime::configuration::service::machine_name(&self.store.database).await;
            match request {
                BootstrapRequest::PairWithSetupCode { .. } => {
                    unreachable!("setup code handled above")
                }
                BootstrapRequest::PairDevice {
                    invitation_id,
                    invitation_secret,
                    device_id,
                    device_name,
                    device_secret,
                } => {
                    match self.store.machines().pair_device(
                        &encode(&invitation_id), &invitation_secret, &remote_endpoint_id.to_string(),
                        &device_id, &device_name, &device_secret, unix_timestamp(),
                    ).await {
                        Ok(principal) => BootstrapResponse::Claimed {
                            server_name, endpoint_id: self.endpoint_id.to_string(),
                            device_id, user_id: principal.user_id().into(),
                            role: if principal.is_admin() { "admin" } else { "user" }.into(),
                        },
                        Err(_) => BootstrapResponse::error("pairing_rejected", "Pairing was rejected. Check the invitation, expiry and device identity."),
                    }
                }
                BootstrapRequest::Inspect {
                    invitation_id,
                    invitation_secret,
                } => {
                    let Some(invitation) = self
                        .valid_invitation(&invitation_id, &invitation_secret, unix_timestamp())
                        .await
                    else {
                        return BootstrapResponse::error(
                            "invitation_invalid",
                            "The invitation is invalid, expired, or already used.",
                        );
                    };
                    let Ok(purpose) = invitation.purpose.parse::<InvitationPurpose>() else {
                        return BootstrapResponse::error(
                            "invitation_invalid",
                            "The invitation is invalid, expired, or already used.",
                        );
                    };
                    let Ok(owner_configured) = self.store.identity().owner_configured().await
                    else {
                        return BootstrapResponse::error(
                            "unavailable",
                            "Runtime identity is unavailable.",
                        );
                    };
                    BootstrapResponse::Invitation {
                        server_name,
                        endpoint_id: self.endpoint_id.to_string(),
                        purpose,
                        expires_at: invitation.expires_at,
                        owner_configured,
                    }
                }
                BootstrapRequest::ClaimOwner {
                    invitation_id,
                    invitation_secret,
                    username,
                    password,
                    device_id,
                    device_name,
                    device_secret,
                } => {
                    match self
                        .claim_owner(
                            remote_endpoint_id.to_string(),
                            invitation_id,
                            invitation_secret,
                            username,
                            password,
                            device_id,
                            device_name,
                            device_secret,
                        )
                        .await
                    {
                        Ok((device_id, user_id)) => BootstrapResponse::Claimed {
                            server_name,
                            endpoint_id: self.endpoint_id.to_string(),
                            device_id,
                            user_id,
                            role: "admin".into(),
                        },
                        Err(error) => {
                            BootstrapResponse::error("claim_failed", public_claim_error(&error))
                        }
                    }
                }
            }
        }
    }

    impl ControlService for AuthorityBootstrapService {
        async fn is_active_endpoint(&self, endpoint: kanto_iroh_transport::EndpointId) -> bool {
            self.store
                .machines()
                .has_active_iroh_endpoint(&endpoint.to_string())
                .await
                .unwrap_or(false)
        }

        async fn authenticate(
            &self,
            remote_endpoint_id: kanto_iroh_transport::EndpointId,
            request: ControlRequest,
        ) -> ControlResponse {
            let authenticated = self
                .store
                .machines()
                .authenticate_device(
                    &remote_endpoint_id.to_string(),
                    &request.device_id,
                    &request.device_secret,
                    unix_timestamp(),
                )
                .await;
            match authenticated {
                Ok(principal) => ControlResponse::Authenticated {
                    server_name: kanto_runtime::configuration::service::machine_name(
                        &self.store.database,
                    )
                    .await,
                    endpoint_id: self.endpoint_id.to_string(),
                    user_id: principal.user_id().into(),
                    role: if principal.is_admin() {
                        "admin"
                    } else {
                        "user"
                    }
                    .into(),
                },
                Err(_) => ControlResponse::unauthorized_device(),
            }
        }
    }

    impl AuthorityBootstrapService {
        async fn valid_invitation(
            &self,
            invitation_id: &[u8; 16],
            invitation_secret: &[u8; 32],
            now: i64,
        ) -> Option<IrohInvitation> {
            self.store
                .machines()
                .valid_invitation(&encode(invitation_id), invitation_secret, now)
                .await
                .ok()
        }

        #[allow(clippy::too_many_arguments)]
        async fn claim_owner(
            &self,
            endpoint_id: String,
            invitation_id: [u8; 16],
            invitation_secret: [u8; 32],
            username: String,
            password: String,
            device_id: String,
            device_name: String,
            device_secret: [u8; 32],
        ) -> anyhow::Result<(String, String)> {
            let user_id = self
                .store
                .machines()
                .claim_initial_admin_via_iroh(
                    &encode(&invitation_id),
                    &invitation_secret,
                    &endpoint_id,
                    &device_id,
                    &device_name,
                    &device_secret,
                    &username,
                    &password,
                    unix_timestamp(),
                )
                .await?;
            Ok((device_id, user_id))
        }
    }

    pub async fn start_server(
        resources: crate::resources::RuntimeResources,
        router: dioxus::server::axum::Router,
        origin: &str,
    ) -> anyhow::Result<RunningIrohServer> {
        start_server_with_network(resources, NetworkMode::N0, router, origin).await
    }

    async fn start_server_with_network(
        resources: crate::resources::RuntimeResources,
        network: NetworkMode,
        router: dioxus::server::axum::Router,
        origin: &str,
    ) -> anyhow::Result<RunningIrohServer> {
        let store = resources.store.clone();
        let data_dir = resources.data_dir.clone();
        let secret = load_or_create_secret(&data_dir.join("iroh-server-secret"))?;
        let endpoint_id = secret.public().to_string();
        let service = AuthorityBootstrapService {
            store: store.clone(),
            endpoint_id: endpoint_id.into(),
        };
        let ingress = crate::machines::MachineIngress {
            service: store.machines().clone(),
            endpoint: Arc::new(std::sync::OnceLock::new()),
        };
        let application =
            crate::application_rpc::ApplicationRpc::new(router, ingress.clone(), origin)?;
        let server = BootstrapServer::bind_with_application(
            secret,
            network,
            service.clone(),
            service,
            application,
        )
        .await?;
        // The endpoint connects to relays independently of local readiness.
        // Each pairing request reads the endpoint's current address.
        let _ = ingress.endpoint.set(server.endpoint().clone());
        Ok(RunningIrohServer { server, ingress })
    }

    fn public_claim_error(error: &anyhow::Error) -> String {
        let message = error.to_string();
        if message.contains("Username")
            || message.contains("Password")
            || message.contains("Device")
            || message.contains("invitation")
            || message.contains("already initialized")
        {
            message
        } else {
            "The server could not create the administrator.".into()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use kanto_iroh_transport::BootstrapClient;

        #[tokio::test]
        async fn invitation_initializes_exactly_the_pinned_node() {
            let store = DurableStore::connect("sqlite::memory:").await.unwrap();
            let data_dir = std::env::temp_dir().join(random_id("kanto-iroh-test"));
            let resources =
                crate::resources::RuntimeResources::from_store(store.clone(), &data_dir).unwrap();
            let router = crate::host::router(
                crate::host::headless_frontend(),
                resources.clone(),
                crate::auth::http::HttpState::new(&store, data_dir.clone(), "http://localhost")
                    .unwrap(),
            );
            let server = start_server_with_network(
                resources.clone(),
                NetworkMode::Local,
                router,
                "http://localhost",
            )
            .await
            .unwrap();
            // The host identity lives in the explicit custody file and reloads
            // bit-for-bit; it must never be rotated by a restart or decode path.
            let secret_path = data_dir.join("iroh-server-secret");
            let persisted = load_or_create_secret(&secret_path).unwrap();
            assert_eq!(persisted.public().to_string(), server.endpoint_id());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(&secret_path)
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o600,
                    "the host identity stays owner-only"
                );
            }
            let encoded = server
                .ingress
                .create_bootstrap_ticket(unix_timestamp())
                .await
                .unwrap();
            let ticket: KantoTicket = encoded.parse().unwrap();
            let client_secret = kanto_iroh_transport::SecretKey::generate();
            let client_endpoint = client_secret.public().to_string();
            let client = BootstrapClient::bind(client_secret, NetworkMode::Local)
                .await
                .unwrap();

            let inspected = kanto_iroh_transport::inspection::inspect_ticket(&client, &ticket)
                .await
                .unwrap();
            assert!(!inspected.owner_configured);
            assert_eq!(inspected.endpoint_id, server.endpoint_id());
            assert!(!store.identity().owner_configured().await.unwrap());
            assert!(store
                .machines()
                .list_iroh_devices()
                .await
                .unwrap()
                .is_empty());
            assert!(matches!(
                client.inspect(&ticket).await.unwrap(),
                BootstrapResponse::Invitation { .. }
            ));

            let response = client
                .request(
                    &ticket,
                    BootstrapRequest::claim_owner(
                        &ticket,
                        "owner".into(),
                        "correct horse battery staple".into(),
                        "dev_AAAAAAAAAAAAAAAAAAAAAA".into(),
                        "Test device".into(),
                        [7; 32],
                    ),
                )
                .await
                .unwrap();
            let device_id = match response {
                BootstrapResponse::Claimed { device_id, .. } => device_id,
                response => panic!("unexpected claim response: {response:?}"),
            };
            let authority = store
                .machines()
                .authenticate_device_authority(
                    &client_endpoint,
                    &device_id,
                    &[7; 32],
                    unix_timestamp() as i64,
                )
                .await
                .unwrap();
            let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_device(
                resources.clone(),
                authority,
            )
            .await
            .unwrap();
            let mut configuration =
                kanto_runtime::configuration::service::load(&store.database, caller.principal())
                    .await
                    .unwrap();
            let before = configuration.clone();
            configuration.machine_name = Some("Renamed remote".into());
            let renamed = kanto_runtime::configuration::service::save_verified(
                &resources,
                &caller,
                configuration,
            )
            .await
            .unwrap();
            let mut preserved = renamed;
            preserved.revision = before.revision;
            preserved.machine_name = before.machine_name.clone();
            assert_eq!(
                preserved, before,
                "paired rename preserves every unrelated saved field"
            );
            let now = unix_timestamp();
            let device_ticket = KantoTicket::generate(server.server.endpoint_addr(), now + 60);
            store
                .machines()
                .create_pairing_invitation(
                    &caller,
                    &encode(&device_ticket.invitation_id()),
                    &secret_hash(&device_ticket.invitation_secret()),
                    device_ticket.expires_at(),
                    now,
                )
                .await
                .unwrap();
            let inspected =
                kanto_iroh_transport::inspection::inspect_ticket(&client, &device_ticket)
                    .await
                    .unwrap();
            assert_eq!(inspected.server_name, "Renamed remote");
            let authenticated = client
                .authenticate(&ticket, device_id.clone(), [7; 32])
                .await
                .unwrap();
            assert!(matches!(
                authenticated,
                ControlResponse::Authenticated { server_name, .. } if server_name == "Renamed remote"
            ));
            assert!(store.identity().owner_configured().await.unwrap());
            assert_eq!(store.machines().list_iroh_devices().await.unwrap().len(), 1);

            let setup = store.machines().issue_setup_code(&caller).await.unwrap();
            let new_device = BootstrapClient::bind(
                kanto_iroh_transport::SecretKey::generate(),
                NetworkMode::Local,
            )
            .await
            .unwrap();
            let target = server.server.endpoint_addr();
            let redeem = BootstrapRequest::PairWithSetupCode {
                code: setup.code,
                device_id: "dev_BBBBBBBBBBBBBBBBBBBBBB".into(),
                device_name: "New device".into(),
                device_secret: [8; 32],
            };
            let claimed = new_device
                .request_endpoint(target.clone(), redeem.clone())
                .await
                .unwrap();
            assert!(
                matches!(claimed, BootstrapResponse::Claimed { endpoint_id, role, .. }
                if endpoint_id == server.endpoint_id() && role == "admin")
            );
            assert!(matches!(
                new_device
                    .request_endpoint(target.clone(), redeem)
                    .await
                    .unwrap(),
                BootstrapResponse::Error { .. }
            ));
            assert!(matches!(
                new_device
                    .authenticate_endpoint(target, "dev_BBBBBBBBBBBBBBBBBBBBBB".into(), [8; 32])
                    .await
                    .unwrap(),
                ControlResponse::Authenticated { .. }
            ));
            new_device.close().await;

            let replay = client
                .request(
                    &ticket,
                    BootstrapRequest::claim_owner(
                        &ticket,
                        "other".into(),
                        "correct horse battery staple".into(),
                        "dev_BBBBBBBBBBBBBBBBBBBBBB".into(),
                        "Other device".into(),
                        [8; 32],
                    ),
                )
                .await
                .unwrap();
            assert!(matches!(
                replay,
                BootstrapResponse::Error { code, .. } if code == "invitation_invalid"
            ));

            let rejected_secret = client
                .authenticate(&ticket, device_id.clone(), [9; 32])
                .await
                .unwrap();
            assert!(matches!(rejected_secret, ControlResponse::Error { .. }));
            assert!(store
                .machines()
                .revoke_device(&caller, &device_id)
                .await
                .unwrap());
            let rejected_revoked_device = client
                .authenticate(&ticket, device_id, [7; 32])
                .await
                .unwrap();
            assert!(matches!(
                rejected_revoked_device,
                ControlResponse::Error { code, .. } if code == "unauthorized_device"
            ));

            client.close().await;
            server.shutdown().await.unwrap();
            let _ = std::fs::remove_dir_all(data_dir);
        }
    }
}
