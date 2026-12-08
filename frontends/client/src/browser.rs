//! Browser HTTP owns only same-origin cookie requests. Native tokens never enter
//! this adapter; the browser supplies Origin and HttpOnly session cookies.
use crate::connection::ClientError;
use crate::service::{check_response_body, Body, Deadline, ServiceConnection, Transport};
use futures_util::future::{select, Either};
use serde_json::Value;
use std::time::Duration;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    js_sys::{Promise, Reflect, Uint8Array},
    AbortController, Performance, ReadableStreamDefaultReader, Request, RequestCache,
    RequestCredentials, RequestInit, RequestMode, RequestRedirect, Response,
};

pub type BrowserConnection = ServiceConnection<BrowserTransport>;
#[derive(Clone)]
pub struct BrowserTransport {
    origin: String,
    runtime: Option<String>,
    binding: Option<kanto_contracts::identity::SessionBinding>,
}
impl BrowserConnection {
    pub fn same_origin() -> Result<Self, ClientError> {
        let origin = web_sys::window()
            .ok_or(ClientError::Offline)?
            .location()
            .origin()
            .map_err(|_| ClientError::InvalidRequest)?;
        let parsed = url::Url::parse(&origin).map_err(|_| ClientError::InvalidRequest)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ClientError::InvalidRequest);
        }
        Ok(ServiceConnection(BrowserTransport {
            origin,
            runtime: None,
            binding: None,
        }))
    }
    pub fn for_runtime(mut self, runtime: String) -> Result<Self, ClientError> {
        if !kanto_contracts::identity::valid_runtime_id(&runtime) {
            return Err(ClientError::Incompatible);
        }
        self.0.runtime = Some(runtime);
        Ok(self)
    }
    /// Capture the original login/bootstrap response; never refresh this binding
    /// to follow a replacement cookie. These labels cannot authenticate alone.
    pub fn for_session(
        mut self,
        binding: kanto_contracts::identity::SessionBinding,
    ) -> Result<Self, ClientError> {
        if !binding.is_valid() {
            return Err(ClientError::InvalidResponse);
        }
        if self
            .0
            .runtime
            .as_ref()
            .is_some_and(|id| id != &binding.runtime_id)
        {
            return Err(ClientError::StaleContext);
        }
        self.0.runtime = Some(binding.runtime_id.clone());
        self.0.binding = Some(binding);
        Ok(self)
    }
    pub(super) fn validate_login(
        &self,
        binding: kanto_contracts::identity::SessionBinding,
    ) -> Result<kanto_contracts::identity::SessionBinding, ClientError> {
        if !binding.is_valid() {
            return Err(ClientError::InvalidResponse);
        }
        if self.0.runtime.as_ref() != Some(&binding.runtime_id) {
            return Err(ClientError::StaleContext);
        }
        Ok(binding)
    }
    pub fn origin(&self) -> &str {
        &self.0.origin
    }
}
struct AbortOnDrop(AbortController);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn bounded(
    promise: Promise,
    abort: &AbortOnDrop,
    milliseconds: f64,
) -> Result<JsValue, ClientError> {
    if milliseconds <= 0.0 {
        abort.0.abort();
        return Err(ClientError::Offline);
    }
    match select(
        Box::pin(JsFuture::from(promise)),
        Box::pin(futures_timer::Delay::new(Duration::from_secs_f64(
            milliseconds / 1000.0,
        ))),
    )
    .await
    {
        Either::Left((Ok(value), _)) => Ok(value),
        _ => {
            abort.0.abort();
            Err(ClientError::Offline)
        }
    }
}
impl Transport for BrowserTransport {
    type Body = BrowserBody;

    fn expected_principal(&self) -> Option<&str> {
        self.binding
            .as_ref()
            .map(|binding| binding.principal_id.as_str())
    }

    async fn post(
        &self,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> Result<Self::Body, ClientError> {
        self.request("POST", path, body, deadline).await
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> Result<Self::Body, ClientError> {
        let streaming = matches!(deadline, Deadline::Stream);
        let window = web_sys::window().ok_or(ClientError::Offline)?;
        // An old connection cannot follow a document to a new origin.
        if window
            .location()
            .origin()
            .map_err(|_| ClientError::Offline)?
            != self.origin
        {
            return Err(ClientError::StaleContext);
        }
        let abort = AbortOnDrop(AbortController::new().map_err(|_| ClientError::Offline)?);
        let init = RequestInit::new();
        init.set_method(method);
        init.set_mode(RequestMode::SameOrigin);
        init.set_credentials(RequestCredentials::SameOrigin);
        init.set_redirect(RequestRedirect::Error);
        init.set_cache(RequestCache::NoStore);
        init.set_signal(Some(&abort.0.signal()));
        init.set_body(&JsValue::from_str(
            &serde_json::to_string(&body).map_err(|_| ClientError::InvalidRequest)?,
        ));
        let request = Request::new_with_str_and_init(&format!("{}{path}", self.origin), &init)
            .map_err(|_| ClientError::InvalidRequest)?;
        request
            .headers()
            .set("content-type", "application/json")
            .map_err(|_| ClientError::InvalidRequest)?;
        if let Some(runtime) = &self.runtime {
            request
                .headers()
                .set("x-kanto-runtime", runtime)
                .map_err(|_| ClientError::InvalidRequest)?;
        }
        if let Some(binding) = &self.binding {
            request
                .headers()
                .set("x-kanto-principal", &binding.principal_id)
                .map_err(|_| ClientError::InvalidRequest)?;
            request
                .headers()
                .set("x-kanto-session", &binding.session_id)
                .map_err(|_| ClientError::InvalidRequest)?;
        } else if self.runtime.is_some()
            && matches!(path, "/api/auth/login" | "/api/provider/setup/complete")
        {
            request
                .headers()
                .set("x-kanto-session", "anonymous")
                .map_err(|_| ClientError::InvalidRequest)?;
        }
        // A unary call has one budget. Streams keep that budget until both the
        // response head and any refusal have been checked.
        let budget_ms = match deadline {
            Deadline::Unary(limit) => limit.as_secs_f64() * 1000.0,
            Deadline::Stream => 15_000.0,
        };
        let clock = window.performance().ok_or(ClientError::Offline)?;
        let expires_at = clock.now() + budget_ms;
        let response: Response = bounded(window.fetch_with_request(&request), &abort, budget_ms)
            .await?
            .dyn_into()
            .map_err(|_| ClientError::InvalidResponse)?;
        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .map_err(|_| ClientError::InvalidResponse)?;
        let reader: ReadableStreamDefaultReader = response
            .body()
            .ok_or(ClientError::InvalidResponse)?
            .get_reader()
            .dyn_into()
            .map_err(|_| ClientError::InvalidResponse)?;
        let mut body = BrowserBody {
            reader,
            abort,
            clock,
            deadline: Some(expires_at),
            ended: false,
        };
        check_response_body(status, content_type.as_deref(), streaming, &mut body).await?;
        if streaming {
            body.deadline = None;
        }
        Ok(body)
    }
}
pub struct BrowserBody {
    reader: ReadableStreamDefaultReader,
    abort: AbortOnDrop,
    clock: Performance,
    deadline: Option<f64>,
    ended: bool,
}
impl Drop for BrowserBody {
    fn drop(&mut self) {
        // Abort owns fetch cancellation; do not leave an ignored/rejected
        // reader.cancel() Promise behind during error/unmount cleanup.
        self.abort.0.abort();
        self.reader.release_lock();
    }
}
impl Body for BrowserBody {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        if self.ended {
            return Ok(None);
        }
        // A stream body has no deadline: a quiet run is not a dead connection.
        let result = match self.deadline {
            Some(deadline) => {
                bounded(self.reader.read(), &self.abort, deadline - self.clock.now()).await?
            }
            None => JsFuture::from(self.reader.read())
                .await
                .map_err(|_| ClientError::Offline)?,
        };
        if Reflect::get(&result, &JsValue::from_str("done"))
            .map_err(|_| ClientError::InvalidResponse)?
            .as_bool()
            == Some(true)
        {
            self.ended = true;
            return Ok(None);
        }
        let value = Reflect::get(&result, &JsValue::from_str("value"))
            .map_err(|_| ClientError::InvalidResponse)?;
        let bytes = value
            .dyn_into::<Uint8Array>()
            .map_err(|_| ClientError::InvalidResponse)?;
        Ok(Some(bytes.to_vec()))
    }
}
