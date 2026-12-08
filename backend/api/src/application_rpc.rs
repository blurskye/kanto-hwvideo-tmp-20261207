//! Adapts authenticated Iroh application requests to the registered HTTP router.
//! `ApplicationRpc::new` supplies the router and machine service, while its
//! `ApplicationService::handle` implementation verifies the device and forwards the request.
//! It does not implement a second set of domain operations; HTTP handlers and
//! runtime modules perform the requested work.

use crate::{
    auth::http::{now, VerifiedDevice},
    machines::MachineIngress,
};
use dioxus::server::axum::{body::Body, http::Request, Router};
use futures_util::StreamExt;
use kanto_iroh_transport::{
    application::{ApplicationRequest, ApplicationResponse, ApplicationService, ResponseHead},
    ControlRequest, EndpointId,
};
use kanto_runtime::machines::MachineAccessError;
use tower::ServiceExt;

#[derive(Clone)]
pub(crate) struct ApplicationRpc {
    router: Router,
    machines: MachineIngress,
    origin: String,
    authority: String,
}

impl ApplicationRpc {
    pub fn new(router: Router, machines: MachineIngress, origin: &str) -> anyhow::Result<Self> {
        let url = url::Url::parse(origin)?;
        // HttpPolicy already validates this origin. Keep host/origin construction in ingress.
        let authority = url[url::Position::BeforeHost..url::Position::AfterPort].to_string();
        Ok(Self {
            router: router.layer(dioxus::server::axum::Extension(machines.clone())),
            machines,
            origin: url.origin().ascii_serialization(),
            authority,
        })
    }

    async fn verified(
        &self,
        peer: EndpointId,
        auth: &ControlRequest,
    ) -> Result<VerifiedDevice, u16> {
        if auth.protocol_version != kanto_iroh_transport::PROTOCOL_VERSION {
            return Err(400);
        }
        let authority = self
            .machines
            .service
            .authenticate_device_authority(
                &peer.to_string(),
                &auth.device_id,
                &auth.device_secret,
                now().map_err(|status| status.as_u16())?,
            )
            .await
            .map_err(verification_status)?;
        self.machines
            .service
            .require_admin(authority.principal())
            .await
            .map_err(verification_status)?;
        Ok(VerifiedDevice::from_device(authority))
    }
}

fn verification_status(error: anyhow::Error) -> u16 {
    match error.downcast_ref::<MachineAccessError>() {
        Some(MachineAccessError::DeviceProofRefused(_)) => 401,
        Some(MachineAccessError::AdminRequired) => 403,
        None => 500,
    }
}

impl ApplicationService for ApplicationRpc {
    fn cancel_on_disconnect(&self, request: &ApplicationRequest) -> bool {
        // Preview fetches a source without installing anything. Do not cancel
        // other handlers whose work may already be changing durable state.
        request.method == "POST"
            && request.path.split('?').next() == Some("/api/settings/skills/preview")
    }

    async fn authorized(&self, peer: EndpointId, auth: &ControlRequest) -> Result<(), u16> {
        self.verified(peer, auth).await.map(|_| ())
    }

    async fn handle(&self, peer: EndpointId, request: ApplicationRequest) -> ApplicationResponse {
        let verified = match self.verified(peer, &request.auth).await {
            Ok(verified) => verified,
            Err(status) => return ApplicationResponse::error(status),
        };
        use kanto_iroh_transport::application::RequestError;
        if let Err(error) = request.validate() {
            return ApplicationResponse::error(match error {
                RequestError::Invalid => 400,
                RequestError::TooLarge => 413,
            });
        }
        let device = crate::machines::VerifiedProfileDevice(request.auth.device_id.clone());
        let built = Request::builder()
            .method(request.method.as_str())
            .uri(&request.path)
            .header("host", &self.authority)
            .header("origin", &self.origin)
            .header("content-type", &request.content_type)
            .body(Body::from(request.body));
        let Ok(mut request) = built else {
            return ApplicationResponse::error(400);
        };
        request.extensions_mut().insert(verified);
        request.extensions_mut().insert(device);
        let response = match self.router.clone().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let status = response.status().as_u16();
        // Only a safe content type crosses back. Cookies, deployment headers and native
        // device proof are never serialized into a renderer's API response.
        let body = response
            .into_body()
            .into_data_stream()
            .map(|chunk| chunk.map(|c| c.to_vec()).map_err(Into::into));
        ApplicationResponse {
            head: ResponseHead {
                status,
                content_type,
            },
            body: Box::pin(body),
        }
    }
}
