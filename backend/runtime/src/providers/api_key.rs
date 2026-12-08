//! Reusable adapter for API-key providers using supported wire protocols.

use crate::providers::adapter::{
    unsupported_media, EmbeddingInput, HeaderPair, MediaCall, MediaFuture, PreparedRequest,
    ProviderAdapter, ProviderFuture, ProviderRemoteState,
};
use crate::providers::discovery::{
    discover_openai_catalog, fetch_authenticated_json, merge_capabilities,
    set_reasoning_wire_format,
};
use crate::providers::operations::media::OutputFile;
use crate::providers::protocols::{
    body_for_model, normalize_response, ProtocolStreamParser, ProviderStreamParser,
};
use kanto_contracts::media_settings::{
    ImageOptions, MediaUsage, SpeechOptions, TranscriptionOptions, TranscriptionResult,
};
use kanto_contracts::providers::catalog::{ModelProtocol, ReasoningWireFormat};
use kanto_contracts::providers::metadata::{Model, Provider, ProviderCapability};
use kanto_contracts::providers::operations::ProviderOperation;
use kanto_contracts::providers::wire::{ChatRequest, ChatResponse, ToolDefinition};
use serde_json::Value;
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeAuthorization {
    Bearer,
    Raw,
}

#[derive(Debug, Clone, Copy)]
pub struct SubscriptionQuotaProbe {
    endpoint: &'static str,
    authorization: ProbeAuthorization,
    parse: fn(&Value) -> anyhow::Result<super::quota::Snapshot>,
}

impl SubscriptionQuotaProbe {
    /// The same probe against another endpoint, such as a region's own host.
    const fn at(self, endpoint: &'static str) -> Self {
        Self { endpoint, ..self }
    }

    pub const fn bearer(
        endpoint: &'static str,
        parse: fn(&Value) -> anyhow::Result<super::quota::Snapshot>,
    ) -> Self {
        Self {
            endpoint,
            authorization: ProbeAuthorization::Bearer,
            parse,
        }
    }

    pub const fn raw(
        endpoint: &'static str,
        parse: fn(&Value) -> anyhow::Result<super::quota::Snapshot>,
    ) -> Self {
        Self {
            endpoint,
            authorization: ProbeAuthorization::Raw,
            parse,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PaygProbe {
    endpoint: &'static str,
    authorization: ProbeAuthorization,
    parse: PaygParser,
    regional_parse: Option<(&'static str, PaygParser)>,
}

type PaygParser = fn(&Value) -> anyhow::Result<super::payg::Snapshot>;

impl PaygProbe {
    fn for_region(self, region: &kanto_contracts::providers::metadata::Region) -> Self {
        Self {
            endpoint: region.usage_url.unwrap_or(self.endpoint),
            parse: self
                .regional_parse
                .filter(|(id, _)| *id == region.id)
                .map_or(self.parse, |(_, parse)| parse),
            ..self
        }
    }

    pub const fn bearer(
        endpoint: &'static str,
        parse: fn(&Value) -> anyhow::Result<super::payg::Snapshot>,
    ) -> Self {
        Self {
            endpoint,
            authorization: ProbeAuthorization::Bearer,
            parse,
            regional_parse: None,
        }
    }

    pub(crate) const fn with_region_parser(
        mut self,
        region: &'static str,
        parse: PaygParser,
    ) -> Self {
        self.regional_parse = Some((region, parse));
        self
    }
}

pub struct NativeCompaction {
    pub prepare: fn(
        &ApiKeyProtocolAdapter,
        &Model,
        &kanto_contracts::providers::wire::ChatRequest,
    ) -> anyhow::Result<Option<PreparedRequest>>,
    pub parse: fn(
        &Model,
        &kanto_contracts::providers::wire::ChatRequest,
        &Value,
    ) -> anyhow::Result<crate::providers::adapter::CompactionResponse>,
}

pub struct ApiKeyProtocolAdapter {
    compaction: Option<&'static NativeCompaction>,
    spec: &'static Provider,
    /// The connection method this adapter serves; empty for the default method.
    method: &'static str,
    subscription_quota: Option<SubscriptionQuotaProbe>,
    payg: Option<PaygProbe>,
    model_metadata: Option<ModelMetadataSource>,
    reasoning_wire_override: Option<ReasoningWireFormat>,
    capability_override: Option<fn(&mut [Model])>,
    cache_policy: Option<fn(&kanto_contracts::providers::wire::ChatRequest, &mut Value)>,
    request_headers: Option<fn(&ChatRequest) -> Vec<HeaderPair>>,
    /// Refines the operations of each discovered model.
    model_operations: Option<fn(&Model) -> Vec<ProviderOperation>>,
    media: Option<&'static MediaHooks>,
    session_websocket: bool,
}

/// Media request functions an adapter implements. Each receives the adapter
/// that owns the request, so it authenticates through the adapter's own path.
/// An unset hook refuses the operation before any request is sent.
pub struct MediaHooks {
    pub embed: Option<
        for<'a> fn(
            &'a ApiKeyProtocolAdapter,
            MediaCall<'a>,
            EmbeddingInput<'a>,
        ) -> MediaFuture<'a, crate::providers::adapter::EmbeddingOutput>,
    >,
    pub generate_image: Option<
        for<'a> fn(
            &'a ApiKeyProtocolAdapter,
            MediaCall<'a>,
            &'a str,
            &'a ImageOptions,
        ) -> MediaFuture<'a, OutputFile>,
    >,
    pub edit_image: Option<
        for<'a> fn(
            &'a ApiKeyProtocolAdapter,
            MediaCall<'a>,
            &'a str,
            (&'a str, &'a [u8]),
            Option<(&'a str, &'a [u8])>,
            &'a ImageOptions,
        ) -> MediaFuture<'a, OutputFile>,
    >,
    pub transcribe: Option<
        for<'a> fn(
            &'a ApiKeyProtocolAdapter,
            MediaCall<'a>,
            &'a str,
            &'a [u8],
            &'a TranscriptionOptions,
        ) -> MediaFuture<'a, (TranscriptionResult, MediaUsage)>,
    >,
    pub speak: Option<
        for<'a> fn(
            &'a ApiKeyProtocolAdapter,
            MediaCall<'a>,
            &'a str,
            &'a SpeechOptions,
        ) -> MediaFuture<'a, OutputFile>,
    >,
}

#[derive(Debug, Clone, Copy)]
pub struct ModelMetadataSource {
    endpoint: &'static str,
    provider_id: &'static str,
}

impl ModelMetadataSource {
    pub const fn new(endpoint: &'static str, provider_id: &'static str) -> Self {
        Self {
            endpoint,
            provider_id,
        }
    }
}

impl ApiKeyProtocolAdapter {
    const MODELS_DEV_ENDPOINT: &'static str = "https://models.dev/api.json";

    pub const fn new(spec: &'static Provider) -> Self {
        Self {
            spec,
            method: "",
            subscription_quota: None,
            compaction: None,
            payg: None,
            request_headers: None,
            session_websocket: false,
            model_metadata: Some(ModelMetadataSource::new(Self::MODELS_DEV_ENDPOINT, spec.id)),
            reasoning_wire_override: None,
            capability_override: None,
            cache_policy: None,
            model_operations: None,
            media: None,
        }
    }

    /// Serves one connection method of a company that has several.
    pub const fn for_method(mut self, method: &'static str) -> Self {
        self.method = method;
        self
    }

    /// The method this adapter serves, resolved against the company's inventory entry.
    fn method_spec(
        &self,
    ) -> anyhow::Result<&'static kanto_contracts::providers::metadata::ConnectionMethod> {
        self.spec.method(self.method).ok_or_else(|| {
            anyhow::anyhow!(
                "{} has no connection method {}",
                self.spec.label,
                self.method
            )
        })
    }

    /// The region entry for this account, or None when the method has no regions.
    fn region_spec(
        &self,
        region: &str,
    ) -> Option<&'static kanto_contracts::providers::metadata::Region> {
        self.method_spec().ok()?.region(region)
    }

    pub const fn with_subscription_quota(
        spec: &'static Provider,
        probe: SubscriptionQuotaProbe,
    ) -> Self {
        Self {
            spec,
            method: "",
            subscription_quota: Some(probe),
            request_headers: None,
            compaction: None,
            payg: None,
            session_websocket: false,
            model_metadata: Some(ModelMetadataSource::new(Self::MODELS_DEV_ENDPOINT, spec.id)),
            reasoning_wire_override: None,
            capability_override: None,
            cache_policy: None,
            model_operations: None,
            media: None,
        }
    }

    pub const fn with_payg(spec: &'static Provider, probe: PaygProbe) -> Self {
        Self {
            spec,
            method: "",
            subscription_quota: None,
            payg: Some(probe),
            request_headers: None,
            compaction: None,
            session_websocket: false,
            model_metadata: Some(ModelMetadataSource::new(Self::MODELS_DEV_ENDPOINT, spec.id)),
            reasoning_wire_override: None,
            capability_override: None,
            cache_policy: None,
            model_operations: None,
            media: None,
        }
    }

    pub const fn with_compaction(mut self, compaction: &'static NativeCompaction) -> Self {
        self.compaction = Some(compaction);
        self
    }

    pub const fn with_session_websocket(mut self) -> Self {
        self.session_websocket = true;
        self
    }

    pub const fn with_request_headers(
        mut self,
        headers: fn(&ChatRequest) -> Vec<HeaderPair>,
    ) -> Self {
        self.request_headers = Some(headers);
        self
    }

    pub const fn with_cache_policy(
        mut self,
        apply: fn(&kanto_contracts::providers::wire::ChatRequest, &mut Value),
    ) -> Self {
        self.cache_policy = Some(apply);
        self
    }

    pub const fn with_model_metadata(mut self, source: ModelMetadataSource) -> Self {
        self.model_metadata = Some(source);
        self
    }

    pub const fn with_reasoning_wire_format(mut self, wire_format: ReasoningWireFormat) -> Self {
        self.reasoning_wire_override = Some(wire_format);
        self
    }

    pub const fn with_capability_override(mut self, apply: fn(&mut [Model])) -> Self {
        self.capability_override = Some(apply);
        self
    }

    pub const fn with_model_operations(
        mut self,
        classify: fn(&Model) -> Vec<ProviderOperation>,
    ) -> Self {
        self.model_operations = Some(classify);
        self
    }

    fn apply_model_operations(&self, models: &mut [Model]) {
        if let Some(classify) = self.model_operations {
            for model in models {
                let conversation_supported = model.supports(ProviderOperation::Conversation);
                let mut operations = classify(model);
                operations.retain(|operation| {
                    *operation != ProviderOperation::Conversation || conversation_supported
                });
                model.operations = operations;
            }
        }
    }

    pub const fn with_media(mut self, hooks: &'static MediaHooks) -> Self {
        self.media = Some(hooks);
        self
    }
}

struct ModelMetadataCache {
    fetched_at: Instant,
    value: Arc<Value>,
}

impl ModelMetadataCache {
    fn fresh(&self) -> bool {
        self.fetched_at.elapsed() < Duration::from_secs(3600)
    }
}

static MODELS_DEV_CACHE: OnceLock<tokio::sync::Mutex<Option<ModelMetadataCache>>> = OnceLock::new();
const MAX_MODEL_METADATA_BYTES: usize = 8 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn authenticated_probe_rejections_are_not_optional_usage_failures() {
        use kanto_contracts::providers::metadata::ModelCatalog;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let root = std::env::temp_dir().join(format!("kanto-probe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
        for status in [401, 403, 500] {
            for subscription in [false, true] {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let base = format!("http://{}", listener.local_addr().unwrap());
                let endpoint: &'static str = Box::leak(format!("{base}/key").into_boxed_str());
                let method: &'static kanto_contracts::providers::metadata::ConnectionMethod =
                    Box::leak(Box::new(
                        kanto_contracts::providers::metadata::ConnectionMethod {
                            catalog: ModelCatalog::OpenAi {
                                models_endpoint: Box::leak(
                                    format!("{base}/models").into_boxed_str(),
                                ),
                                inference_endpoint: "https://fixture.invalid/chat/completions",
                                protocol: ModelProtocol::OpenAiCompatible,
                            },
                            ..*kanto_contracts::providers::inventory::OPENROUTER.default_method()
                        },
                    ));
                let spec = Box::leak(Box::new(Provider {
                    methods: std::slice::from_ref(method),
                    ..kanto_contracts::providers::inventory::OPENROUTER.clone()
                }));
                let mut adapter = if subscription {
                    ApiKeyProtocolAdapter::with_subscription_quota(
                        spec,
                        SubscriptionQuotaProbe::bearer(endpoint, |_| {
                            anyhow::bail!("unusable usage")
                        }),
                    )
                } else {
                    ApiKeyProtocolAdapter::with_payg(
                        spec,
                        PaygProbe::bearer(endpoint, |_| anyhow::bail!("unusable usage")),
                    )
                };
                adapter.model_metadata = None;
                let server = tokio::spawn(async move {
                    for catalog in [true, false] {
                        let (mut socket, _) = listener.accept().await.unwrap();
                        let mut bytes = Vec::new();
                        let mut chunk = [0; 4096];
                        while !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                            let n = socket.read(&mut chunk).await.unwrap();
                            assert!(n > 0);
                            bytes.extend_from_slice(&chunk[..n]);
                        }
                        let request = std::str::from_utf8(&bytes).unwrap();
                        assert!(request.starts_with(if catalog {
                            "GET /models "
                        } else {
                            "GET /key "
                        }));
                        assert!(request
                            .to_ascii_lowercase()
                            .contains("authorization: bearer fixture-key"));
                        let (status, body) = if catalog {
                            (200, r#"{"data":[{"id":"chat"}]}"#)
                        } else {
                            (status, "not JSON")
                        };
                        socket.write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
                    }
                });
                let capture = crate::configuration::network::NetworkSettings::new(
                    resources.store.database.clone(),
                    resources.credentials.clone(),
                )
                .http_client(
                    "owner",
                    None,
                    &crate::configuration::network::NetworkTarget {
                        provider_id: Some("openrouter".into()),
                        account_id: None,
                        consumer: None,
                    },
                    crate::storage::unix_timestamp().unwrap() as i64,
                )
                .await
                .unwrap();
                let client = crate::providers::data::AdapterClient::from_captured(
                    capture,
                    resources.store.database.clone(),
                    &adapter,
                );
                let result = adapter.refresh_remote(&client, "fixture-key", "").await;
                if status == 500 {
                    let remote = result.unwrap();
                    assert!(matches!(
                        remote.subscription_quota,
                        super::super::quota::Status::Unavailable
                    ));
                    assert!(matches!(
                        remote.payg,
                        super::super::payg::Status::Unavailable
                    ));
                } else {
                    assert!(result
                        .err()
                        .unwrap()
                        .is::<crate::providers::discovery::CredentialRejected>());
                }
                server.await.unwrap();
            }
        }
        drop(resources);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pv1b_nvidia_metadata_keeps_the_wire_id() {
        let mut models = crate::providers::discovery::parse_openai_catalog(
            &serde_json::json!({"data":[{"id":"NVIDIA/Model_3"}]}),
            "https://example.test/chat/completions",
            ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        apply_model_metadata(
            &mut models,
            &serde_json::json!({"nvidia":{"models":{
                "nvidia/model.3":{"limit":{"context":8192}}
            }}}),
            "nvidia",
        );
        assert_eq!(models[0].id, "NVIDIA/Model_3");
        assert_eq!(models[0].capabilities.context_window.value(), Some(&8192));
        let ambiguous = serde_json::json!({"nvidia/model.3":{}, "NVIDIA/MODEL_3":{}});
        assert!(super::super::adapters::nvidia::model_metadata(
            ambiguous.as_object().unwrap(),
            "Nvidia/model_3"
        )
        .is_none());
        assert!(super::super::adapters::nvidia::model_metadata(
            ambiguous.as_object().unwrap(),
            "nvidia/model.3"
        )
        .is_some());
    }

    #[test]
    fn pv1b_adapter_classification_preserves_non_chat_exclusions() {
        for adapter in [
            &super::super::adapters::openai::ADAPTER,
            &super::super::adapters::groq::ADAPTER,
        ] {
            let mut models = crate::providers::discovery::parse_openai_catalog(
                &serde_json::json!({"data":[{"id":"chat-id","type":"embedding"}, {"id":"whisper-large-v3"}, {"id":"unknown"}]}),
                "https://example.test/chat/completions", ModelProtocol::OpenAiCompatible,
            ).unwrap();
            adapter.apply_model_operations(&mut models);
            assert!(!models[0]
                .operations
                .contains(&ProviderOperation::Conversation));
            assert!(!models[1]
                .operations
                .contains(&ProviderOperation::Conversation));
            if adapter.spec.id == "openai" {
                assert_eq!(models[1].operations, [ProviderOperation::Transcription]);
            }
            assert_eq!(models[2].operations, [ProviderOperation::Conversation]);
        }
    }

    #[test]
    fn pv1b_supplemental_non_text_models_are_not_conversations() {
        let mut models = crate::providers::discovery::parse_openai_catalog(
            &serde_json::json!({"data":[{"id":"audio"}, {"id":"unknown"}]}),
            "https://example.test/chat/completions",
            ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        apply_model_metadata(
            &mut models,
            &serde_json::json!({"togetherai":{"models":{
                "audio":{"modalities":{"input":["text"],"output":["audio"]}}
            }}}),
            "togetherai",
        );
        assert!(!models[0]
            .operations
            .contains(&ProviderOperation::Conversation));
        super::super::adapters::together::ADAPTER.apply_model_operations(&mut models);
        assert!(!models[0]
            .operations
            .contains(&ProviderOperation::Conversation));
        assert_eq!(models[1].operations, [ProviderOperation::Conversation]);
    }

    #[test]
    fn supplemental_metadata_expires_without_losing_the_cached_value() {
        let value = Arc::new(serde_json::json!({"anthropic":{"models":{"new-model":{}}}}));
        let mut cache = ModelMetadataCache {
            fetched_at: Instant::now(),
            value: value.clone(),
        };
        assert!(cache.fresh());
        cache.fetched_at -= Duration::from_secs(3600);
        assert!(!cache.fresh());
        assert_eq!(cache.value, value);
    }
}

pub async fn enrich_model_metadata(
    client: &crate::providers::data::AdapterClient,
    models: &mut [Model],
    source: ModelMetadataSource,
) {
    if source.endpoint != ApiKeyProtocolAdapter::MODELS_DEV_ENDPOINT {
        return;
    }
    let mut cache = MODELS_DEV_CACHE.get_or_init(Default::default).lock().await;
    if !cache.as_ref().is_some_and(ModelMetadataCache::fresh) {
        let fetched = async {
            let response = client
                .public_metadata_get(source.endpoint)
                .header("accept", "application/json")
                .send()
                .await?;
            anyhow::ensure!(
                response.status().is_success(),
                "Model metadata request failed"
            );
            let bytes = crate::providers::inference::network::read_bounded_bytes(
                response,
                MAX_MODEL_METADATA_BYTES,
                None,
            )
            .await?;
            serde_json::from_slice::<Value>(&bytes).map_err(anyhow::Error::from)
        }
        .await;
        // A temporary metadata outage must not erase a usable cached document.
        if let Ok(value) = fetched {
            *cache = Some(ModelMetadataCache {
                fetched_at: Instant::now(),
                value: Arc::new(value),
            });
        }
    }
    let Some(raw) = cache.as_ref().map(|cache| Arc::clone(&cache.value)) else {
        return;
    };
    drop(cache);
    apply_model_metadata(models, &raw, source.provider_id);
}

fn apply_model_metadata(models: &mut [Model], raw: &Value, supplemental_provider_id: &str) {
    let Some(remote_models) = raw
        .get(supplemental_provider_id)
        .and_then(|provider| provider.get("models"))
        .and_then(Value::as_object)
    else {
        return;
    };
    for model in models {
        let remote = if supplemental_provider_id == "nvidia" {
            super::adapters::nvidia::model_metadata(remote_models, &model.id)
        } else {
            remote_models.get(&model.id)
        };
        let Some(remote) = remote else {
            continue;
        };
        let previous_source = model
            .metadata
            .pointer("/metadata_source/provider")
            .and_then(Value::as_str);
        if previous_source.is_some_and(|provider_id| provider_id != supplemental_provider_id) {
            model.capabilities = Default::default();
        }
        merge_capabilities(&mut model.capabilities, remote, model.protocol);
        if !super::discovery::advertises_conversation(&model.metadata, &model.capabilities)
            || !super::discovery::advertises_conversation(remote, &model.capabilities)
        {
            model
                .operations
                .retain(|operation| *operation != ProviderOperation::Conversation);
        }
        if let Some(reasoning) = model.capabilities.reasoning.value() {
            model.thinking_variants = vec![kanto_contracts::providers::ThinkingVariant::Default];
            model
                .thinking_variants
                .extend(reasoning.variants.iter().copied());
        }
        if let Some(name) = remote
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
        {
            model.name = name.to_owned();
        }
        if !model.metadata.is_object() {
            model.metadata = serde_json::json!({});
        }
        if let Some(metadata) = model.metadata.as_object_mut() {
            metadata.insert("models_dev".into(), remote.clone());
        }
    }
}

fn optional_usage_error<T>(error: anyhow::Error, unavailable: T) -> anyhow::Result<T> {
    if error.is::<crate::providers::discovery::CredentialRejected>() {
        Err(error)
    } else {
        Ok(unavailable)
    }
}

impl ProviderAdapter for ApiKeyProtocolAdapter {
    fn session_websocket(&self, model: &Model) -> bool {
        self.session_websocket && model.protocol == ModelProtocol::OpenAiResponses
    }

    fn spec(&self) -> &'static Provider {
        self.spec
    }

    fn connection_method(&self) -> &'static str {
        self.method
    }

    fn requires_credential(&self) -> bool {
        self.spec.requires_credential
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[
            ProviderCapability::ToolCalling,
            ProviderCapability::ModelCatalog,
        ]
    }

    fn embed<'a>(
        &'a self,
        call: MediaCall<'a>,
        input: EmbeddingInput<'a>,
    ) -> MediaFuture<'a, crate::providers::adapter::EmbeddingOutput> {
        match self.media.and_then(|hooks| hooks.embed) {
            Some(run) => run(self, call, input),
            None => unsupported_media(),
        }
    }

    fn generate_image<'a>(
        &'a self,
        call: MediaCall<'a>,
        prompt: &'a str,
        options: &'a ImageOptions,
    ) -> MediaFuture<'a, OutputFile> {
        match self.media.and_then(|hooks| hooks.generate_image) {
            Some(run) => run(self, call, prompt, options),
            None => unsupported_media(),
        }
    }

    fn supports_image_edit(&self) -> bool {
        self.media.is_some_and(|hooks| hooks.edit_image.is_some())
    }

    fn edit_image<'a>(
        &'a self,
        call: MediaCall<'a>,
        prompt: &'a str,
        input: (&'a str, &'a [u8]),
        mask: Option<(&'a str, &'a [u8])>,
        options: &'a ImageOptions,
    ) -> MediaFuture<'a, OutputFile> {
        match self.media.and_then(|hooks| hooks.edit_image) {
            Some(run) => run(self, call, prompt, input, mask, options),
            None => unsupported_media(),
        }
    }

    fn transcribe<'a>(
        &'a self,
        call: MediaCall<'a>,
        mime: &'a str,
        bytes: &'a [u8],
        options: &'a TranscriptionOptions,
    ) -> MediaFuture<'a, (TranscriptionResult, MediaUsage)> {
        match self.media.and_then(|hooks| hooks.transcribe) {
            Some(run) => run(self, call, mime, bytes, options),
            None => unsupported_media(),
        }
    }

    fn speak<'a>(
        &'a self,
        call: MediaCall<'a>,
        text: &'a str,
        options: &'a SpeechOptions,
    ) -> MediaFuture<'a, OutputFile> {
        match self.media.and_then(|hooks| hooks.speak) {
            Some(run) => run(self, call, text, options),
            None => unsupported_media(),
        }
    }

    fn output_limit_field(&self, model: &Model) -> Option<&'static str> {
        crate::providers::response_budget::protocol_output_field(self.spec().id, model.protocol)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &kanto_contracts::providers::wire::ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        let mut model = model.clone();
        if let Some(wire) = self.reasoning_wire_override {
            set_reasoning_wire_format(&mut model, wire);
        }
        if let Some(apply) = self.capability_override {
            apply(std::slice::from_mut(&mut model));
        }
        let mut body = body_for_model(&model, request, self.connection_method(), stream)?;
        if self.spec.id == crate::providers::adapters::mistral::CONFIG.id
            && model.protocol == ModelProtocol::OpenAiCompatible
        {
            crate::providers::adapters::mistral::lower_tool_history(request, &mut body)?;
        }
        if let Some(apply) = self.cache_policy {
            apply(request, &mut body);
        }
        Ok(PreparedRequest {
            endpoint: model.endpoint.clone(),
            body,
        })
    }

    fn prepare_compaction(
        &self,
        model: &Model,
        request: &kanto_contracts::providers::wire::ChatRequest,
    ) -> anyhow::Result<Option<PreparedRequest>> {
        self.compaction.map_or(Ok(None), |operation| {
            (operation.prepare)(self, model, request)
        })
    }

    fn parse_compaction(
        &self,
        model: &Model,
        request: &kanto_contracts::providers::wire::ChatRequest,
        raw: &Value,
    ) -> anyhow::Result<crate::providers::adapter::CompactionResponse> {
        (self
            .compaction
            .ok_or_else(|| anyhow::anyhow!("Adapter has no native compaction operation."))?
            .parse)(model, request, raw)
    }

    fn request_headers(&self, request: &ChatRequest) -> Vec<HeaderPair> {
        self.request_headers
            .map_or_else(Vec::new, |headers| headers(request))
    }

    fn auth_headers(&self, model: &Model, api_key: &str) -> anyhow::Result<Vec<HeaderPair>> {
        let mut headers = vec![HeaderPair {
            name: "content-type".to_owned(),
            value: "application/json".to_owned(),
        }];
        match model.protocol {
            ModelProtocol::ClaudeAgentSdk => {
                anyhow::bail!("Session credentials cannot authenticate HTTP inference.")
            }
            ModelProtocol::AnthropicMessages => {
                headers.push(HeaderPair {
                    name: "x-api-key".to_owned(),
                    value: api_key.to_owned(),
                });
                headers.push(HeaderPair {
                    name: "anthropic-version".to_owned(),
                    value: "2023-06-01".to_owned(),
                });
            }
            ModelProtocol::OpenAiCompatible
            | ModelProtocol::OpenAiResponses
            | ModelProtocol::AlibabaChatCompletions
            | ModelProtocol::RadiusMessages
                if self.spec.requires_credential =>
            {
                headers.push(HeaderPair {
                    name: "authorization".to_owned(),
                    value: format!("Bearer {api_key}"),
                })
            }
            ModelProtocol::OpenAiCompatible
            | ModelProtocol::OpenAiResponses
            | ModelProtocol::AlibabaChatCompletions
            | ModelProtocol::RadiusMessages => {}
        }
        Ok(headers)
    }

    fn enrich_cached_models<'a>(
        &'a self,
        client: &'a crate::providers::data::AdapterClient,
        models: &'a mut [Model],
        region: &'a str,
    ) -> ProviderFuture<'a, ()> {
        Box::pin(async move {
            if let Some(mut source) = self.model_metadata {
                if let Some(provider_id) = self.region_spec(region).and_then(|r| r.models_dev) {
                    source = ModelMetadataSource::new(source.endpoint, provider_id);
                }
                enrich_model_metadata(client, models, source).await;
            }
            if let Some(wire_format) = self.reasoning_wire_override {
                for model in &mut *models {
                    set_reasoning_wire_format(model, wire_format);
                }
            }
            if let Some(apply) = self.capability_override {
                apply(models);
            }
            self.apply_model_operations(models);
            Ok(())
        })
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        stored_credential: &'a str,
        region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let method = self.method_spec()?;
            let catalog = method
                .catalog_for(region)
                .ok_or_else(|| anyhow::anyhow!("Choose a region for this account."))?;
            let mut models =
                discover_openai_catalog(client, self.spec.label, catalog, stored_credential)
                    .await?;
            self.enrich_cached_models(client, &mut models, region)
                .await?;
            // A region may point its balance probe at its own host.
            let region_spec = self.region_spec(region);
            let usage_url = region_spec.and_then(|region| region.usage_url);
            let subscription_quota = match self
                .subscription_quota
                .map(|probe| usage_url.map_or(probe, |url| probe.at(url)))
            {
                Some(probe) => fetch_authenticated_json(
                    client,
                    probe.endpoint,
                    probe.authorization,
                    stored_credential,
                )
                .await
                .and_then(|raw| (probe.parse)(&raw))
                .map(super::quota::Status::Available)
                .or_else(|error| optional_usage_error(error, super::quota::Status::Unavailable))?,
                None => super::quota::Status::Unavailable,
            };
            let payg = match self
                .payg
                .map(|probe| region_spec.map_or(probe, |region| probe.for_region(region)))
            {
                Some(probe) => fetch_authenticated_json(
                    client,
                    probe.endpoint,
                    probe.authorization,
                    stored_credential,
                )
                .await
                .and_then(|raw| (probe.parse)(&raw))
                .map(super::payg::Status::Available)
                .or_else(|error| optional_usage_error(error, super::payg::Status::Unavailable))?,
                None => super::payg::Status::Unavailable,
            };
            Ok(ProviderRemoteState {
                models,
                subscription_quota,
                payg,
                account_label: None,
                updated_credential: None,
                codex_usage: None,
            })
        })
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        normalize_response(model.protocol, raw, tools).map_err(|error| {
            anyhow::anyhow!(
                "{error}: {}",
                format!(
                    "{} returned an unsupported response shape.",
                    self.spec.label
                )
            )
        })
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        Box::new(ProtocolStreamParser::new(model.protocol, tools))
    }
}
