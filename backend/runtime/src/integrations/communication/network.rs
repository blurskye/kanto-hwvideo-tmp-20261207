//! The actual adapter transport retains one egress capture and one sealed
//! connector effect guard. No ambient client or split WebSocket-policy check.
use super::{AdmissionFuture, BindingCapture, ConnectorHttp, ConnectorRuntime};
use crate::configuration::network::{
    CapturedHttpClient, CapturedRequest, EgressPlan, HttpDispatchGuard, NetworkSettings,
    NetworkTarget,
};
use crate::storage::db::queries::connectors as db;
use kanto_contracts::network_settings::NetworkScope;
use std::sync::{atomic::Ordering, Arc};

pub struct SettingsConnectorHttp {
    settings: NetworkSettings,
}
#[derive(Clone)]
pub struct ConnectorTransport {
    captured: TransportClient,
    guard: Arc<dyn HttpDispatchGuard>,
}
#[derive(Clone)]
enum TransportClient {
    Settings(CapturedHttpClient),
    #[cfg(test)]
    Fixture(reqwest::Client, Option<reqwest::Url>),
}
/// No Debug/raw request extraction: Telegram URLs and auth headers are secrets.
pub struct ConnectorRequest {
    request: TransportRequest,
}
enum TransportRequest {
    Settings(CapturedRequest),
    #[cfg(test)]
    Fixture(reqwest::RequestBuilder, Arc<dyn HttpDispatchGuard>),
}
impl SettingsConnectorHttp {
    pub fn new(settings: NetworkSettings) -> Self {
        Self { settings }
    }
    pub async fn capture(
        &self,
        owner: &str,
        connection: &str,
        guard: Arc<dyn HttpDispatchGuard>,
    ) -> anyhow::Result<ConnectorTransport> {
        super::validate_id(connection)?;
        guard.authorize().await?;
        let target = NetworkTarget {
            consumer: Some(NetworkScope::Connector(connection.to_owned())),
            ..Default::default()
        };
        let captured = self
            .settings
            .http_client(owner, None, &target, super::now()?)
            .await?;
        // Credential/proxy capture can wait. The same guard is retained, not
        // replaced by a new Principal/current binding after that wait.
        guard.authorize().await?;
        Ok(ConnectorTransport {
            captured: TransportClient::Settings(captured),
            guard,
        })
    }
}
impl ConnectorHttp for SettingsConnectorHttp {
    fn capture<'a>(
        &'a self,
        owner: &'a str,
        connection: &'a str,
        guard: Arc<dyn HttpDispatchGuard>,
    ) -> AdmissionFuture<'a, ConnectorTransport> {
        Box::pin(SettingsConnectorHttp::capture(
            self, owner, connection, guard,
        ))
    }
}
impl ConnectorTransport {
    pub fn plan(&self) -> Option<&EgressPlan> {
        match &self.captured {
            TransportClient::Settings(client) => Some(client.plan()),
            #[cfg(test)]
            TransportClient::Fixture(..) => None,
        }
    }
    pub fn request(&self, method: reqwest::Method, url: impl reqwest::IntoUrl) -> ConnectorRequest {
        ConnectorRequest {
            request: match &self.captured {
                TransportClient::Settings(client) => TransportRequest::Settings(
                    client.request(method, url).guarded(self.guard.clone()),
                ),
                #[cfg(test)]
                TransportClient::Fixture(client, origin) => {
                    let mut url = url.into_url().expect("fixture connector URL");
                    if let Some(origin) = origin {
                        // Platform URLs are fixed; a test points them at a local peer.
                        url.set_scheme(origin.scheme()).expect("fixture scheme");
                        url.set_host(origin.host_str()).expect("fixture host");
                        url.set_port(origin.port()).expect("fixture port");
                    }
                    TransportRequest::Fixture(client.request(method, url), self.guard.clone())
                }
            },
        }
    }
    pub fn get(&self, url: impl reqwest::IntoUrl) -> ConnectorRequest {
        self.request(reqwest::Method::GET, url)
    }
    pub fn post(&self, url: impl reqwest::IntoUrl) -> ConnectorRequest {
        self.request(reqwest::Method::POST, url)
    }
    /// Called after socket-pool/Hello/resource waits on each connect AND frame.
    /// A proxy-required session cannot silently reconnect via direct TLS.
    pub async fn websocket_headers(
        &self,
        mut headers: reqwest::header::HeaderMap,
    ) -> anyhow::Result<reqwest::header::HeaderMap> {
        match &self.captured {
            TransportClient::Settings(client) => {
                client.websocket_support().map_err(|_| anyhow::anyhow!("Configured connector WebSocket egress is unsupported; no socket/frame was sent."))?;
                client.apply_user_agent_headers(&mut headers);
                client.for_dispatch(super::now()?).await.map_err(|_| {
                    anyhow::anyhow!(
                        "Captured connector egress authority changed; no socket/frame was sent."
                    )
                })?;
            }
            #[cfg(test)]
            TransportClient::Fixture(..) => {}
        }
        self.guard.authorize().await?;
        Ok(headers)
    }
    pub(crate) async fn socket_effect(&self) -> anyhow::Result<()> {
        self.websocket_headers(Default::default()).await.map(|_| ())
    }
}
impl ConnectorRequest {
    pub fn header(self, key: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        Self {
            request: match self.request {
                TransportRequest::Settings(r) => TransportRequest::Settings(r.header(key, value)),
                #[cfg(test)]
                TransportRequest::Fixture(r, g) => {
                    TransportRequest::Fixture(r.header(key.as_ref(), value.as_ref()), g)
                }
            },
        }
    }
    pub fn bearer_auth(self, token: &str) -> Self {
        Self {
            request: match self.request {
                TransportRequest::Settings(r) => TransportRequest::Settings(r.bearer_auth(token)),
                #[cfg(test)]
                TransportRequest::Fixture(r, g) => {
                    TransportRequest::Fixture(r.bearer_auth(token), g)
                }
            },
        }
    }
    pub fn json<T: serde::Serialize + ?Sized>(self, value: &T) -> Self {
        Self {
            request: match self.request {
                TransportRequest::Settings(r) => TransportRequest::Settings(r.json(value)),
                #[cfg(test)]
                TransportRequest::Fixture(r, g) => TransportRequest::Fixture(r.json(value), g),
            },
        }
    }
    pub fn body(self, value: impl Into<reqwest::Body>) -> Self {
        Self {
            request: match self.request {
                TransportRequest::Settings(r) => TransportRequest::Settings(r.body(value)),
                #[cfg(test)]
                TransportRequest::Fixture(r, g) => TransportRequest::Fixture(r.body(value), g),
            },
        }
    }
    pub fn timeout(self, value: std::time::Duration) -> Self {
        Self {
            request: match self.request {
                TransportRequest::Settings(r) => TransportRequest::Settings(r.timeout(value)),
                #[cfg(test)]
                TransportRequest::Fixture(r, g) => TransportRequest::Fixture(r.timeout(value), g),
            },
        }
    }
    pub async fn send(self) -> anyhow::Result<reqwest::Response> {
        match self.request {
            TransportRequest::Settings(r) => r.send().await,
            #[cfg(test)]
            TransportRequest::Fixture(r, g) => {
                g.authorize().await?;
                let (client, request) = r.build_split();
                let request =
                    request.map_err(|_| anyhow::anyhow!("Connector HTTP request is invalid."))?;
                client
                    .execute(request)
                    .await
                    .map_err(|_| crate::configuration::network::RequestOutcomeUnknown.into())
            }
        }
    }
}

/// Backend-only physical dispatch evidence, minted from the same runtime and
/// committed record. Current roles alone cannot revive captured A-B-A epochs.
pub(crate) struct CurrentConnector {
    runtime: ConnectorRuntime,
    record: db::ConnectionRecord,
    epochs: (i64, i64),
    binding: Option<i64>,
    stop: Option<tokio::sync::watch::Receiver<bool>>,
    stopped: std::sync::atomic::AtomicBool,
    work: Option<BindingCapture>,
    invocation: Option<String>,
}
impl CurrentConnector {
    pub(crate) async fn capture(
        runtime: &ConnectorRuntime,
        record: &db::ConnectionRecord,
        binding: Option<i64>,
        stop: Option<tokio::sync::watch::Receiver<bool>>,
        work: Option<(BindingCapture, Option<String>, (i64, i64))>,
    ) -> anyhow::Result<Arc<Self>> {
        let mut tx = runtime.database.transaction().await?;
        let epochs = db::transport::epochs(
            &mut tx,
            &record.principal_id,
            &record.definition.draft.bot_id,
        )
        .await?;
        tx.commit().await?;
        if let Some((_, _, accepted_epochs)) = &work {
            anyhow::ensure!(
                epochs == *accepted_epochs,
                "Original delivery owner/Bot epochs changed before transport capture."
            );
        }
        let (work, invocation) = work.map(|(w, i, _)| (Some(w), i)).unwrap_or((None, None));
        let guard = Arc::new(Self {
            runtime: runtime.clone(),
            record: record.clone(),
            epochs,
            binding,
            stop,
            stopped: std::sync::atomic::AtomicBool::new(false),
            work,
            invocation,
        });
        guard.authorize().await?;
        Ok(guard)
    }
    pub(super) fn check_running(&self) -> anyhow::Result<()> {
        if self.runtime.lifecycle.is_stopping()
            || self.runtime.owner_stopping.load(Ordering::SeqCst)
            || self
                .stop
                .as_ref()
                .is_some_and(|s| *s.borrow() || s.has_changed().is_err())
        {
            self.stopped.store(true, Ordering::SeqCst);
        }
        anyhow::ensure!(
            !self.stopped.load(Ordering::SeqCst),
            "Connector transport stopped; no new dispatch was started."
        );
        Ok(())
    }
    pub(super) fn epochs(&self) -> (i64, i64) {
        self.epochs
    }

    pub(super) fn service(&self) -> super::ConnectorService {
        self.record.definition.draft.service
    }

    pub(super) async fn check_ingress(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> anyhow::Result<(db::ConnectionRecord, i64)> {
        let binding = self
            .binding
            .ok_or_else(|| anyhow::anyhow!("Listener is not bound."))?;
        self.check_running()?;
        let current = self.check_current(tx).await?;
        self.check_running()?;
        Ok((current, binding))
    }

    async fn check_current(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> anyhow::Result<db::ConnectionRecord> {
        anyhow::ensure!(
            db::transport::epochs(
                tx,
                &self.record.principal_id,
                &self.record.definition.draft.bot_id
            )
            .await?
                == self.epochs,
            "Connector owner/Bot authority changed; captured transport cannot revive it."
        );
        let current = if let Some(binding) = self.binding {
            db::capture_current(
                tx,
                &self.record.principal_id,
                &self.record.definition.id,
                self.record.definition.revision,
                binding,
            )
            .await?
        } else {
            db::get(tx, &self.record.principal_id, &self.record.definition.id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?
        };
        anyhow::ensure!(
            current.definition == self.record.definition
                && current.credentials.bot == self.record.credentials.bot
                && current.credentials.app == self.record.credentials.app
                && current.status != kanto_contracts::connectors::ConnectorStatus::Retired,
            "Connector credential/configuration changed; captured dispatch was denied."
        );
        Ok(current)
    }
}
impl HttpDispatchGuard for CurrentConnector {
    fn authorize_after_transport(&self) -> AdmissionFuture<'_, ()> {
        // These predicates are read-only: repeat them after the final transport wait.
        self.authorize()
    }
    fn authorize(&self) -> AdmissionFuture<'_, ()> {
        Box::pin(async move {
            self.check_running()?;
            if let Some(work) = &self.work {
                self.runtime.authorize_captured_work(work).await?;
            }
            let mut tx = self.runtime.database.transaction().await?;
            self.check_current(&mut tx).await?;
            if let Some(work) = &self.work {
                self.runtime
                    .authorize_delegated_claim(&mut tx, work)
                    .await?;
            }
            if let Some(invocation) = &self.invocation {
                self.runtime
                    .notification_claim_gate
                    .as_ref()
                    .ok_or_else(|| {
                        anyhow::anyhow!("Original notification claim guard is unavailable.")
                    })?(&mut tx, invocation)
                .await?;
            }
            tx.commit().await?;
            self.check_running()
        })
    }
}

/// Explicit disposable adapter only; production has no raw-client constructor.
#[cfg(test)]
pub struct CapturedConnectorHttp(pub reqwest::Client, pub Option<reqwest::Url>);
#[cfg(test)]
impl ConnectorHttp for CapturedConnectorHttp {
    fn capture<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        guard: Arc<dyn HttpDispatchGuard>,
    ) -> AdmissionFuture<'a, ConnectorTransport> {
        Box::pin(async move {
            guard.authorize().await?;
            Ok(ConnectorTransport {
                captured: TransportClient::Fixture(self.0.clone(), self.1.clone()),
                guard,
            })
        })
    }
}
#[cfg(test)]
pub(super) mod tests;
