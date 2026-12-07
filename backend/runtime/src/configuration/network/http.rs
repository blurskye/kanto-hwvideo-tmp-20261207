//! One guarded physical HTTP dispatch. Builders never expose a raw request/client
//! or Debug implementation: protected headers and URLs remain backend-only.
use super::CapturedHttpClient;
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

/// The actual resource/effect owner supplies current cancellation, accepted
/// budgets and resource grants. Transport metadata cannot confer those grants.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HttpDispatchEffect {
    Current,
    TransportProbe,
    Generation,
}

pub trait HttpDispatchGuard: Send + Sync {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>>;
    /// Optional read-only proof after the final transport wait. This phase
    /// cannot reserve or record another effect; effect authorization runs once.
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
    fn authorize_effect(
        &self,
        _effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async {
            anyhow::bail!(
                "This effect owner cannot authorize typed provider dispatch; no request was sent."
            )
        })
    }
}

pub struct CapturedRequest {
    request: reqwest::RequestBuilder,
    capture: CapturedHttpClient,
    guard: Option<Arc<dyn HttpDispatchGuard>>,
    generation: bool,
    current: bool,
}
impl CapturedRequest {
    pub(super) fn new(request: reqwest::RequestBuilder, capture: CapturedHttpClient) -> Self {
        Self {
            request,
            capture,
            guard: None,
            generation: false,
            current: false,
        }
    }
    pub fn guarded(mut self, guard: Arc<dyn HttpDispatchGuard>) -> Self {
        self.guard = Some(guard);
        self
    }
    pub(crate) fn current(mut self) -> Self {
        self.current = true;
        self
    }
    pub fn generation(mut self) -> Self {
        self.generation = true;
        self
    }
    pub fn header(mut self, key: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        self.request = self.request.header(key.as_ref(), value.as_ref());
        self
    }
    pub fn headers(mut self, headers: reqwest::header::HeaderMap) -> Self {
        self.request = self.request.headers(headers);
        self
    }
    pub fn bearer_auth<T: std::fmt::Display>(mut self, token: T) -> Self {
        self.request = self.request.bearer_auth(token);
        self
    }
    pub fn basic_auth<U: std::fmt::Display, P: std::fmt::Display>(
        mut self,
        user: U,
        password: Option<P>,
    ) -> Self {
        self.request = self.request.basic_auth(user, password);
        self
    }
    pub fn json<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.request = self.request.json(value);
        self
    }
    pub fn form<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.request = self.request.form(value);
        self
    }
    pub fn query<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.request = self.request.query(value);
        self
    }
    pub fn body<T: Into<reqwest::Body>>(mut self, value: T) -> Self {
        self.request = self.request.body(value);
        self
    }
    pub fn timeout(mut self, duration: Duration) -> Self {
        self.request = self.request.timeout(duration);
        self
    }
    pub async fn send(self) -> anyhow::Result<reqwest::Response> {
        self.send_with_guard(|| async { Ok(()) }).await
    }
    /// Borrowed effect callback, consumed once before final transport validation.
    /// A later read-only proof belongs in `send_with_final_guard`.
    pub async fn send_with_guard<F, Fut>(self, guard: F) -> anyhow::Result<reqwest::Response>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = anyhow::Result<()>>,
    {
        self.send_with_final_guard(guard, || async { Ok(()) }).await
    }
    /// An effect writer can wait before committing. Its final read-only proof
    /// runs after transport preparation, with no further awaited preparation
    /// before the physical request. Neither callback is retried.
    pub async fn send_with_final_guard<F, Fut, G, Gut>(
        self,
        guard: F,
        final_guard: G,
    ) -> anyhow::Result<reqwest::Response>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = anyhow::Result<()>>,
        G: FnOnce() -> Gut,
        Gut: Future<Output = anyhow::Result<()>>,
    {
        let mut request = self.request.build().map_err(|_| {
            anyhow::anyhow!("Provider HTTP request is invalid; no request was sent.")
        })?;
        // Apply identity LAST. Adapter auth/protocol headers cannot overwrite the
        // saved identity, and a separate account's capture is never consulted.
        if let Some(identity) = self.capture.user_agent() {
            request
                .headers_mut()
                .insert(reqwest::header::USER_AGENT, identity.clone());
        }
        for value in request.headers_mut().values_mut() {
            value.set_sensitive(true);
        }
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        self.capture
            .for_dispatch(now)
            .await
            .map_err(|_| anyhow::anyhow!("Access was removed; nothing was sent."))?;
        if self.generation {
            let effect = self.guard.as_ref().ok_or_else(|| {
                anyhow::anyhow!(
                    "Provider generation requires its original effect owner; no request was sent."
                )
            })?;
            effect
                .authorize_effect(HttpDispatchEffect::Generation)
                .await?;
        } else if let Some(effect) = &self.guard {
            if self.current {
                effect.authorize_effect(HttpDispatchEffect::Current).await?;
            } else {
                effect.authorize().await?;
            }
        }
        guard().await?;
        // Effect/cancellation callbacks can wait. Recheck this SAME captured
        // egress and protected identity afterwards, never acquire a new client.
        let client = self
            .capture
            .for_dispatch(i64::try_from(crate::storage::unix_timestamp()?)?)
            .await
            .map_err(|_| anyhow::anyhow!("Access was removed; nothing was sent."))?;
        // No automatic redirect or retry exists in the known constructor.
        // A transport failure is ambiguous, never an authorization to resend.
        if let Some(effect) = &self.guard {
            effect.authorize_after_transport().await?;
        }
        final_guard().await?;
        client.execute(request).await.map_err(|error| {
            if error.is_timeout() {
                anyhow::Error::new(RequestTimedOut).context(RequestOutcomeUnknown)
            } else {
                RequestOutcomeUnknown.into()
            }
        })
    }
}

/// HTTP dispatch began; the transport cannot prove the request was not sent.
#[derive(Debug)]
pub(crate) struct RequestOutcomeUnknown;

impl std::fmt::Display for RequestOutcomeUnknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Couldn't confirm the request went through.")
    }
}

impl std::error::Error for RequestOutcomeUnknown {}

/// The transport gave up waiting. The request may still have gone through; the
/// cause carries no URL or transport detail.
#[derive(Debug)]
pub(crate) struct RequestTimedOut;

impl std::fmt::Display for RequestTimedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The request timed out.")
    }
}

impl std::error::Error for RequestTimedOut {}
