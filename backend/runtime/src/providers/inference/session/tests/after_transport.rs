use super::*;
use crate::configuration::network::{HttpDispatchEffect, HttpDispatchGuard};

/// Revoke the real originating session after its dispatch claim passes.
struct RevokeAfterCheck {
    accepted: crate::providers::inference::admission::AcceptedOperation,
    resources: crate::resources::RuntimeResources,
    token: String,
}
impl HttpDispatchGuard for RevokeAfterCheck {
    fn authorize(&self) -> futures_util::future::BoxFuture<'_, anyhow::Result<()>> {
        self.authorize_effect(HttpDispatchEffect::Current)
    }
    fn authorize_effect(
        &self,
        effect: HttpDispatchEffect,
    ) -> futures_util::future::BoxFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            self.accepted.authorize_effect(effect).await?;
            if matches!(effect, HttpDispatchEffect::TransportProbe) {
                self.resources
                    .store
                    .identity()
                    .revoke_session(&self.token)
                    .await?;
            }
            Ok(())
        })
    }
    fn authorize_after_transport(&self) -> futures_util::future::BoxFuture<'_, anyhow::Result<()>> {
        self.accepted.authorize_after_transport()
    }
}

#[tokio::test]
async fn websocket_dispatch_rechecks_the_original_session_after_transport_validation() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let (fixture, request) = super::dispatch::setup(&endpoint).await;
    let (accepted, _slot) = crate::providers::inference::admission::accept(
        &fixture.resources,
        &fixture.caller,
        crate::providers::inference::admission::IntentBounds::new("revoked-after-check", 120)
            .unwrap(),
        &request,
    )
    .await
    .unwrap();
    let network = crate::providers::inference::network::capture(
        &fixture.resources.store.database,
        &fixture.resources.credentials,
        &fixture.resources.store.provider_operations,
        "owner",
        "openai",
        Some("openai-session"),
    )
    .await
    .unwrap();
    let guard = RevokeAfterCheck {
        accepted: accepted.clone(),
        resources: fixture.resources.clone(),
        token: fixture.token.clone(),
    };
    let authenticated = super::request(&endpoint);
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let result = super::super::exchange(
        entry().session.clone(),
        &authenticated,
        crate::providers::adapters::find_adapter("openai", "").unwrap(),
        &model(&endpoint),
        &[],
        &tx,
        &mut VecDeque::new(),
        wire_body(&authenticated.body).unwrap(),
        &Default::default(),
        &network,
        Arc::new(guard),
    )
    .await;
    assert!(result
        .err()
        .expect("the revoked session must refuse the socket")
        .is::<crate::identity::caller::CallerRevoked>());
    assert!(
        fixture.caller.verify().await.is_err(),
        "the upgrade claim reached revocation"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
    accepted.settle(false).await.unwrap();
}
