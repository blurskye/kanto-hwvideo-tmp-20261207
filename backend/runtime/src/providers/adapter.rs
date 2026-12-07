//! The provider adapter contract and the shared request/response envelopes.
//! Adapters own provider-specific protocol details; this module owns what every
//! caller may rely on.
use crate::configuration::media_settings::Failure;
pub use crate::providers::adapters::openai::embeddings::EmbeddingInput;
use crate::providers::data::AdapterClient;
use crate::providers::operations::media::video::{VideoFile, VideoJob, VideoPoll};
use crate::providers::operations::media::{OutputFile, RefreshLocks};
use crate::providers::protocols::{IncompatibleWindow, ProviderStreamParser};
use crate::providers::{payg, quota};
use kanto_contracts::media_settings::{
    ImageOptions, MediaUsage, SpeechOptions, TranscriptionOptions, TranscriptionResult,
    VideoOptions,
};
use kanto_contracts::providers::accounts::OAuthFlow;
use kanto_contracts::providers::metadata::{
    Model, Provider, ProviderCapability, ProviderExportedTool,
};
use kanto_contracts::providers::operations::ProviderOperation;
use kanto_contracts::providers::wire::{ChatMessage, ChatRequest, ChatResponse, ToolDefinition};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedToolContext {
    pub models: Vec<Model>,
    pub chat_id: i64,
    pub account_id: String,
    pub tool_call_id: String,
}

/// A provider's dynamic tools and whether discovery stopped at the deadline.
#[derive(Debug, Default)]
pub struct ExportedToolDiscovery {
    pub tools: Vec<ProviderExportedTool>,
    pub timed_out: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ExportedToolResult {
    pub ok: bool,
    pub output: String,
    pub updated_credential: Option<String>,
    pub sources: Option<kanto_contracts::tools::ToolSources>,
}

impl ExportedToolResult {
    /// Mask the actual request credential before returning external text or citations.
    pub(crate) fn redact_credential(mut self, credential: &str) -> Self {
        if credential.is_empty() {
            return self;
        }
        let values = crate::credentials::scrub::provider_values(credential);
        let scrub = crate::credentials::scrub::Scrubber::for_consumer(
            values.iter().map(|value| ("", value.as_str())),
        );
        self = self.scrub_output(&scrub);
        self
    }

    pub(crate) fn scrub_output(mut self, scrub: &crate::credentials::scrub::Scrubber) -> Self {
        let redact = |text: &str| scrub.redact_output(text);
        self.output = redact(&self.output);
        if let Some(sources) = &mut self.sources {
            for link in &mut sources.links {
                link.title = redact(&link.title);
                link.url = redact(&link.url);
                link.excerpt = link.excerpt.as_deref().map(redact);
            }
        }
        self
    }
}

pub(crate) fn redact_exported_text(text: &str, credential: &str) -> String {
    crate::credentials::scrub::Scrubber::for_consumer([("", credential)]).redact_output(text)
}

pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>>;

/// A pending browser or device-code authorization returned by a provider OAuth flow.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthDeviceAuthorization {
    pub verification_uri: String,
    pub user_code: String,
    pub expires_in_seconds: u64,
    pub poll_interval_seconds: u64,
    /// Provider-owned opaque state. It is kept in memory and never returned by an API route.
    pub state: String,
    pub enterprise_domain: Option<String>,
}

/// Read bounded device-code metadata before publishing the sign-in attempt.
pub(super) fn device_code_field<'a>(
    raw: &'a Value,
    field: &str,
    max_bytes: usize,
) -> anyhow::Result<&'a str> {
    raw.get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty() && value.len() <= max_bytes)
        .ok_or_else(|| anyhow::anyhow!("Invalid device authorization field: {field}"))
}

pub(super) fn device_verification_uri(raw: &Value, host: &str) -> anyhow::Result<String> {
    let value = device_code_field(raw, "verification_uri", 2048)?;
    let url =
        url::Url::parse(value).map_err(|_| anyhow::anyhow!("Invalid device verification URL"))?;
    anyhow::ensure!(
        url.scheme() == "https"
            && url.host_str() == Some(host)
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none(),
        "Invalid device verification URL"
    );
    Ok(url.into())
}

pub(super) fn device_code_timing(raw: &Value) -> anyhow::Result<(u64, u64)> {
    fn seconds(raw: &Value, field: &str, default: u64, max: u64) -> anyhow::Result<u64> {
        match raw.get(field) {
            None => Ok(default),
            Some(value) => value
                .as_u64()
                .filter(|seconds| (1..=max).contains(seconds))
                .ok_or_else(|| anyhow::anyhow!("Invalid device authorization field: {field}")),
        }
    }

    // One approval window, not an indefinitely retained background sign-in.
    let lifetime = seconds(raw, "expires_in", 900, 60 * 60)?;
    let interval = seconds(raw, "interval", 5, 60)?;
    Ok((lifetime, interval))
}

/// Live provider metadata fetched with the account credential.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct ProviderRemoteState {
    pub models: Vec<Model>,
    pub subscription_quota: quota::Status,
    pub payg: payg::Status,
    /// Optional provider-owned account label discovered beside account state.
    #[serde(default)]
    pub account_label: Option<String>,
    /// Rotated OAuth material produced while refreshing discovery metadata.
    #[serde(default)]
    pub updated_credential: Option<String>,
    /// Time of the Codex usage read, independent of catalog enrichment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) codex_usage: Option<CodexUsage>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CodexUsage {
    pub observed_at_millis: i64,
    pub verified: Option<VerifiedAllowance>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct VerifiedAllowance {
    pub subject: String,
    pub allowed: bool,
}

/// Result of a completed OAuth login. Only the backend persists `credential`.
#[derive(Clone, PartialEq)]
pub struct OAuthConnection {
    pub credential: String,
    pub account_label: String,
    pub remote: ProviderRemoteState,
}

/// Fully authenticated outbound request. OAuth adapters may exchange or refresh credentials here.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthenticatedRequest {
    pub endpoint: String,
    pub body: Value,
    pub headers: Vec<HeaderPair>,
    /// Rotated OAuth material that the server must persist before returning.
    pub updated_credential: Option<String>,
}

/// Provider behavior. Adapters own provider-specific protocol details.
pub trait ProviderAdapter: Sync {
    fn spec(&self) -> &'static Provider;

    /// The connection method this adapter serves. Empty means the company's default
    /// method, so single-method adapters need not repeat it.
    fn connection_method(&self) -> &'static str {
        ""
    }

    /// The inventory entry for this adapter's connection method.
    fn method_spec(
        &self,
    ) -> Option<&'static kanto_contracts::providers::metadata::ConnectionMethod> {
        self.spec().method(self.connection_method())
    }

    /// Whether this connection method signs in through an OAuth flow.
    fn uses_oauth(&self) -> bool {
        self.method_spec().is_some_and(|method| {
            matches!(
                method.auth,
                kanto_contracts::providers::metadata::AuthType::OAuth { .. }
            )
        })
    }

    /// A provider-owned model/tool/context cycle, with independent control and
    /// event custody. This is the capability, not an HTTP transport hint.
    fn session_provider(&self) -> Option<&dyn crate::providers::session::SessionProvider> {
        None
    }

    /// Opt-in only for adapters implementing the Responses WebSocket protocol.
    fn session_websocket(&self, _model: &Model) -> bool {
        false
    }

    /// Whether inference requires protected account credential material.
    fn requires_credential(&self) -> bool {
        true
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[]
    }

    /// Optional text embeddings capability. No conversation or local fallback.
    fn embed<'a>(
        &'a self,
        _call: MediaCall<'a>,
        _input: EmbeddingInput<'a>,
    ) -> MediaFuture<'a, EmbeddingOutput> {
        unsupported_media()
    }

    /// Image generation from a prompt. Each media method is implemented only by
    /// adapters that declare the matching operation on their models; the default
    /// refuses before any request is sent.
    fn generate_image<'a>(
        &'a self,
        _call: MediaCall<'a>,
        _prompt: &'a str,
        _options: &'a ImageOptions,
    ) -> MediaFuture<'a, OutputFile> {
        unsupported_media()
    }

    /// Generation support alone does not imply support for editing an input image.
    fn supports_image_edit(&self) -> bool {
        false
    }

    /// Image editing shares the image generation operation.
    fn edit_image<'a>(
        &'a self,
        _call: MediaCall<'a>,
        _prompt: &'a str,
        _input: (&'a str, &'a [u8]),
        _mask: Option<(&'a str, &'a [u8])>,
        _options: &'a ImageOptions,
    ) -> MediaFuture<'a, OutputFile> {
        unsupported_media()
    }

    fn transcribe<'a>(
        &'a self,
        _call: MediaCall<'a>,
        _mime: &'a str,
        _bytes: &'a [u8],
        _options: &'a TranscriptionOptions,
    ) -> MediaFuture<'a, (TranscriptionResult, MediaUsage)> {
        unsupported_media()
    }

    fn speak<'a>(
        &'a self,
        _call: MediaCall<'a>,
        _text: &'a str,
        _options: &'a SpeechOptions,
    ) -> MediaFuture<'a, OutputFile> {
        unsupported_media()
    }

    /// Starts one long-running video job and returns the name the provider gave it.
    /// Returns only once the provider acknowledged the job, so the caller can record it.
    fn submit_video<'a>(
        &'a self,
        _call: MediaCall<'a>,
        _prompt: &'a str,
        _options: &'a VideoOptions,
        _reference: Option<(&'a str, &'a [u8])>,
    ) -> MediaFuture<'a, VideoJob> {
        unsupported_media()
    }

    /// Asks the provider where an acknowledged job stands. Only the job name is used.
    fn poll_video<'a>(
        &'a self,
        _call: MediaCall<'a>,
        _job: &'a VideoJob,
    ) -> MediaFuture<'a, VideoPoll> {
        unsupported_media()
    }

    /// Downloads a finished job's video from the location its poll reported.
    fn download_video<'a>(
        &'a self,
        _call: MediaCall<'a>,
        _file: &'a VideoFile,
    ) -> MediaFuture<'a, OutputFile> {
        unsupported_media()
    }

    /// Redacted adapter-owned notice shown before a model is selected.
    fn model_selection_notice(&self, _model: &Model) -> Option<&'static str> {
        None
    }

    fn exported_tools(&self) -> Vec<ProviderExportedTool> {
        Vec::new()
    }

    fn has_dynamic_exported_tools(&self) -> bool {
        false
    }

    /// Stop remote discovery at the catalog deadline, retaining completed services.
    fn discover_exported_tools<'a>(
        &'a self,
        _client: &'a crate::providers::data::AdapterClient,
        _stored_credential: &'a str,
        _deadline: tokio::time::Instant,
    ) -> ProviderFuture<'a, ExportedToolDiscovery> {
        Box::pin(async { Ok(ExportedToolDiscovery::default()) })
    }

    fn execute_exported_tool<'a>(
        &'a self,
        _client: &'a crate::providers::data::AdapterClient,
        _tool_name: &'a str,
        _arguments: &'a Value,
        _context: ExportedToolContext,
        _stored_credential: &'a str,
    ) -> ProviderFuture<'a, ExportedToolResult> {
        Box::pin(async move { anyhow::bail!("{} does not export that tool", self.spec().label) })
    }

    fn start_oauth<'a>(
        &'a self,
        _client: &'a crate::providers::data::AdapterClient,
        _enterprise_domain: Option<&'a str>,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        Box::pin(
            async move { anyhow::bail!("{} does not implement OAuth setup", self.spec().label) },
        )
    }

    /// Starts a flow already checked against inventory by `accounts::service::oauth::start_oauth`.
    fn start_oauth_flow<'a>(
        &'a self,
        client: &'a crate::providers::data::AdapterClient,
        enterprise_domain: Option<&'a str>,
        _flow: OAuthFlow,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        self.start_oauth(client, enterprise_domain)
    }

    fn finish_oauth<'a>(
        &'a self,
        _client: &'a crate::providers::data::AdapterClient,
        _authorization: OAuthDeviceAuthorization,
    ) -> ProviderFuture<'a, OAuthConnection> {
        Box::pin(
            async move { anyhow::bail!("{} does not implement OAuth setup", self.spec().label) },
        )
    }

    /// Frees what the adapter holds for a started sign-in that will never be
    /// finished, such as a callback listener. Most flows hold nothing to free.
    fn abandon_oauth_flow(&self, _authorization: &OAuthDeviceAuthorization) {}

    /// Refreshes supplemental capability metadata for an already persisted
    /// provider catalog without requiring inference credentials.
    fn enrich_cached_models<'a>(
        &'a self,
        _client: &'a crate::providers::data::AdapterClient,
        _models: &'a mut [Model],
        _region: &'a str,
    ) -> ProviderFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    /// Discovery for one account. `region` is the account's region id, empty when
    /// the method has none; the adapter picks that region's catalog and probes.
    fn refresh_remote<'a>(
        &'a self,
        _client: &'a crate::providers::data::AdapterClient,
        _stored_credential: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            anyhow::bail!("{} does not implement remote discovery", self.spec().label)
        })
    }

    fn authenticate<'a>(
        &'a self,
        _client: &'a crate::providers::data::AdapterClient,
        model: &'a Model,
        prepared: PreparedRequest,
        stored_credential: &'a str,
    ) -> ProviderFuture<'a, AuthenticatedRequest> {
        Box::pin(async move {
            Ok(AuthenticatedRequest {
                endpoint: prepared.endpoint,
                body: prepared.body,
                headers: self.auth_headers(model, stored_credential)?,
                updated_credential: None,
            })
        })
    }

    /// Enforceable per-request reply cap. SDK-owned sessions leave this absent.
    fn output_limit_field(&self, _model: &Model) -> Option<&'static str> {
        None
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        let _ = (model, request, stream);
        anyhow::bail!("This provider requires the Kanto session runner.")
    }

    /// None means unsupported: the harness may summarize without native delivery.
    fn prepare_compaction(
        &self,
        _model: &Model,
        _request: &ChatRequest,
    ) -> anyhow::Result<Option<PreparedRequest>> {
        Ok(None)
    }

    fn parse_compaction(
        &self,
        _model: &Model,
        _request: &ChatRequest,
        _raw: &Value,
    ) -> anyhow::Result<CompactionResponse> {
        anyhow::bail!("Adapter did not implement native compaction response decoding.")
    }

    fn auth_headers(&self, _model: &Model, _api_key: &str) -> anyhow::Result<Vec<HeaderPair>> {
        anyhow::bail!("This provider has no direct HTTP inference capability.")
    }

    /// Headers that depend on the request rather than the credential: session
    /// affinity and client identity for providers that route on them.
    fn request_headers(&self, _request: &ChatRequest) -> Vec<HeaderPair> {
        Vec::new()
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        let _ = (model, raw, tools);
        anyhow::bail!("This provider has no direct HTTP response shape.")
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        let _ = (model, tools);
        Box::new(crate::providers::session::NoHttpParser)
    }

    fn public_error(&self, status: u16) -> String {
        let label = self.spec().label;
        match status {
            401 => format!(
                "{label} rejected the credential (401). Reconnect the account with a valid API key."
            ),
            403 => format!("{label} denied access (403). Check the account plan and permissions."),
            404 => format!("{label} has no route or model for this request (404)."),
            429 => format!("{label} rate limited the request (429). Wait before retrying."),
            500..=504 => format!("{label} is unavailable (status {status})."),
            status => format!("{label} request failed with status {status}."),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct HeaderPair {
    pub name: String,
    pub value: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PreparedRequest {
    pub endpoint: String,
    pub body: Value,
}

// These envelopes contain credentials, OAuth codes, headers or protected
// provider bodies. Derived Debug must never turn them into diagnostic leaks.
macro_rules! protected_debug {
    ($($ty:ty),+ $(,)?) => { $(impl std::fmt::Debug for $ty {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(concat!(stringify!($ty), "([PROTECTED])"))
        }
    })+ };
}
protected_debug!(
    ExportedToolResult,
    OAuthDeviceAuthorization,
    ProviderRemoteState,
    OAuthConnection,
    AuthenticatedRequest,
    HeaderPair,
    PreparedRequest
);

/// Rejects an operation the model does not declare before any request is
/// prepared or credential is read. Unknown support is never enough.
pub fn require_model_operation(model: &Model, operation: ProviderOperation) -> anyhow::Result<()> {
    anyhow::ensure!(
        model.supports(operation),
        "model {} does not support the {} provider operation",
        model.id,
        operation.label()
    );
    Ok(())
}

/// Authority for one media request: the adapter's client over the captured
/// egress, the discovered model that declared the operation, the stored
/// credential that authenticates it, and the credential locks that
/// `authorized_request` releases once authentication is done.
#[derive(Clone, Copy)]
pub struct MediaCall<'a> {
    pub client: &'a AdapterClient,
    pub model: &'a Model,
    pub credential: &'a str,
    pub locks: &'a RefreshLocks,
}

pub type MediaFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Failure>> + Send + 'a>>;

/// The refusal for a media operation the adapter does not implement. It is
/// returned before any request is sent.
pub fn unsupported_media<'a, T: Send + 'a>() -> MediaFuture<'a, T> {
    Box::pin(async { Err(Failure::Unsupported) })
}

pub fn validate_compaction_scope(model: &Model, request: &ChatRequest) -> anyhow::Result<()> {
    for native in request
        .messages
        .iter()
        .filter_map(|m| m.native.as_ref())
        .filter(|n| n.checkpoint.is_some())
    {
        if request.cache_key.as_deref() != Some(native.scope.as_str())
            || request.model_id != native.model_id
            || model.endpoint != native.endpoint
            || model.protocol != native.protocol
        {
            return Err(IncompatibleWindow.into());
        }
    }
    Ok(())
}

/// Adapter-validated opaque window and normalized usage. No public/UI projection.
pub struct CompactionResponse {
    pub continuation: Vec<ChatMessage>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}

/// Validated vectors in input order and provider-reported usage. No text echo.
pub struct EmbeddingOutput {
    pub vectors: Vec<Vec<f32>>,
    pub prompt_tokens: u64,
    pub total_tokens: u64,
}
