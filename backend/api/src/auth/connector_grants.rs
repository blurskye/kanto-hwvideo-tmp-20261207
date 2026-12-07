//! GrantSession injection shared by authenticated HTTP, ApplicationRpc/Iroh and
//! SSR ingress. Caller proof is established here, never decoded from intent.
use super::http::Credential;
use dioxus::server::axum::{extract::Request, http::StatusCode};
use kanto_runtime::{
    identity::Principal,
    integrations::communication::{ConnectorRuntime, GrantSession},
    machines::DeviceAuthority,
};

pub(crate) fn is_grant_request(path: &str) -> bool {
    matches!(
        path,
        "/api/connectors/grants/list"
            | "/api/connectors/grants/save"
            | "/api/connectors/grants/revoke"
    )
}
/// Parent auth/http gate calls AFTER its origin/runtime/session/principal checks
/// and BEFORE next.run. Device is cloned only from VerifiedDevice's opaque
/// authenticated authority; SSR Principal-only extensions are not device proof.
pub(super) async fn inject(
    request: &mut Request,
    runtime: &ConnectorRuntime,
    principal: &Principal,
    device: Option<DeviceAuthority>,
    credential: Option<&Credential>,
) -> Result<(), StatusCode> {
    // Never reuse an extension captured by a previous request/session/runtime.
    request.extensions_mut().remove::<GrantSession>();
    if !is_grant_request(request.uri().path()) {
        return Ok(());
    }
    let session = if let Some(device) = device {
        runtime.grant_device(principal, device).await
    } else {
        let credential = credential.ok_or(StatusCode::UNAUTHORIZED)?;
        // Verify AGAIN against this supplied connector runtime. A caller from a
        // sibling installation, fingerprint or Principal-only SSR cannot grant.
        runtime.grant_session(principal, credential.token()).await
    }
    .map_err(|_| StatusCode::UNAUTHORIZED)?;
    request.extensions_mut().insert(session);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::http::Request as HttpRequest;
    use kanto_runtime::integrations::communication::{
        AdmissionFuture, AdmissionOutcome, ConnectorAdmission,
    };
    use std::sync::Arc;

    pub struct UnavailableAdmission;
    impl ConnectorAdmission for UnavailableAdmission {
        fn support(&self) -> Result<(), &'static str> {
            Err("External sender-scoped normal work admission is not installed. Existing admission requires administrator authority; connector input must not inherit it.")
        }
        fn admit<'a>(&'a self, _: &'a str) -> AdmissionFuture<'a, AdmissionOutcome> {
            Box::pin(async { anyhow::bail!("External sender-scoped admission is unavailable.") })
        }
        fn reconcile<'a>(&'a self, _: &'a str) -> AdmissionFuture<'a, Option<AdmissionOutcome>> {
            Box::pin(async { Ok(None) })
        }
    }
    async fn inject_from_headers(
        request: &mut Request,
        runtime: &ConnectorRuntime,
        principal: &Principal,
    ) -> Result<(), StatusCode> {
        let credential = super::super::http::credential(request.headers())?;
        inject(request, runtime, principal, None, credential.as_ref()).await
    }

    #[tokio::test]
    async fn grant_ingress_rejects_principal_only_fingerprint_and_conflicting_credentials() {
        let root =
            std::env::temp_dir().join(format!("kanto-grant-ingress-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let resources = kanto_runtime::resources::RuntimeResources::from_store(
            kanto_runtime::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
                .await
                .unwrap(),
            &root,
        )
        .unwrap();
        resources
            .store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let now = super::super::http::now().unwrap();
        let session = resources
            .store
            .identity()
            .issue_session("owner", now)
            .await
            .unwrap();
        let principal = resources
            .store
            .identity()
            .authenticate(&session.token, now)
            .await
            .unwrap()
            .unwrap();
        let http = kanto_runtime::integrations::communication::SettingsConnectorHttp::new(
            kanto_runtime::configuration::network::NetworkSettings::new(
                resources.store.database.clone(),
                resources.credentials.clone(),
            ),
        );
        let runtime = ConnectorRuntime::new(
            resources.store.database.clone(),
            resources.credentials.clone(),
            resources.handles.lifecycle.clone(),
            Arc::new(http),
            Arc::new(UnavailableAdmission),
        );
        for headers in [
            vec![],
            vec![("x-kanto-session", "not-an-authentication-proof")],
            vec![
                ("authorization", "Bearer fake"),
                ("cookie", "kanto_session=other"),
            ],
        ] {
            let mut builder = HttpRequest::builder()
                .uri("/api/connectors/grants/save")
                .method("POST");
            for (key, value) in headers {
                builder = builder.header(key, value);
            }
            let mut request = builder
                .body(dioxus::server::axum::body::Body::empty())
                .unwrap();
            assert_eq!(
                inject_from_headers(&mut request, &runtime, &principal).await,
                Err(StatusCode::UNAUTHORIZED)
            );
            assert!(request.extensions().get::<GrantSession>().is_none());
        }
        let mut request = HttpRequest::builder()
            .uri("/api/connectors/grants/list")
            .method("POST")
            .header("authorization", format!("Bearer {}", session.token))
            .body(dioxus::server::axum::body::Body::empty())
            .unwrap();
        inject_from_headers(&mut request, &runtime, &principal)
            .await
            .unwrap();
        assert!(request.extensions().get::<GrantSession>().is_some());
        resources
            .store
            .identity()
            .revoke_session(&session.token)
            .await
            .unwrap();
        assert_eq!(
            inject_from_headers(&mut request, &runtime, &principal).await,
            Err(StatusCode::UNAUTHORIZED)
        );
        assert!(request.extensions().get::<GrantSession>().is_none());
        resources.handles.lifecycle.request_stop();
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn grant_routing_does_not_accept_prefix_or_wire_authority_routes() {
        assert!(is_grant_request("/api/connectors/grants/save"));
        for path in [
            "/api/connectors/grants",
            "/api/connectors/grants/save/anything",
            "/api/connectors/save",
        ] {
            assert!(!is_grant_request(path));
        }
    }
}
