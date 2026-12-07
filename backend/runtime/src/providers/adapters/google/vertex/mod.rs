//! Google Vertex adapter with account/project-scoped publisher model discovery.
//! Credential JSON: `{ "access_token": "...", "project_id": "...", "location": "us-central1" }`.
pub(super) use super::*;

use super::{
    google, CatalogPages, ChatResponse, HeaderPair, Model, PreparedRequest, Provider,
    ProviderAdapter, ProviderCapability, ProviderStreamParser, ToolDefinition,
};
use serde_json::Value;

use super::{
    api_key::{enrich_model_metadata, ModelMetadataSource},
    discovery::{capabilities_from_metadata, read_bounded_json},
    ProviderFuture, ProviderRemoteState, ThinkingVariant,
};

pub use kanto_contracts::providers::inventory::GOOGLE as CONFIG;
pub static ADAPTER: VertexAdapter = VertexAdapter;

pub struct VertexAdapter;
impl ProviderAdapter for VertexAdapter {
    fn connection_method(&self) -> &'static str {
        "vertex"
    }

    fn spec(&self) -> &'static Provider {
        &CONFIG
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[
            ProviderCapability::ModelCatalog,
            ProviderCapability::ToolCalling,
            ProviderCapability::Vision,
        ]
    }

    fn output_limit_field(&self, model: &Model) -> Option<&'static str> {
        google::ADAPTER.output_limit_field(model)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &super::ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        google::ADAPTER.prepare_request(model, request, stream)
    }

    fn auth_headers(&self, model: &Model, credential: &str) -> anyhow::Result<Vec<HeaderPair>> {
        let config = parse_credential(credential)?;
        let endpoint = url::Url::parse(&model.endpoint)
            .map_err(|_| anyhow::anyhow!("Vertex model endpoint is invalid"))?;
        anyhow::ensure!(
            endpoint.scheme() == "https"
                && endpoint.host_str() == Some(config.host.as_str())
                && endpoint.port_or_known_default() == Some(443)
                && endpoint.username().is_empty()
                && endpoint.password().is_none(),
            "Vertex model endpoint does not match the account location"
        );
        Ok(vec![
            header("content-type", "application/json"),
            header("authorization", format!("Bearer {}", config.access_token)),
        ])
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        google::ADAPTER.parse_response(model, raw, tools)
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        google::ADAPTER.stream_parser(model, tools)
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        stored_credential: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let config = parse_credential(stored_credential)?;
            let endpoint = format!("https://{}/v1beta1/publishers/google/models", config.host);
            let mut pages = CatalogPages::default();
            let mut next: Option<String> = None;
            loop {
                let mut url = url::Url::parse(&endpoint)?;
                if let Some(token) = next.as_deref() {
                    url.query_pairs_mut().append_pair("pageToken", token);
                }
                let response = client
                    .get(url)
                    .header("accept", "application/json")
                    .bearer_auth(&config.access_token)
                    .send()
                    .await?;
                let status = response.status();
                anyhow::ensure!(
                    status.is_success(),
                    "Google Vertex model discovery returned HTTP {status}"
                );
                let raw = read_bounded_json(response).await?;
                next = pages.append(raw, "publisherModels", publisher_model_id)?;
                if next.is_none() {
                    break;
                }
            }
            let mut models = parse_models(pages.entries, &config)?;
            enrich_model_metadata(
                client,
                &mut models,
                ModelMetadataSource::new("https://models.dev/api.json", "google-vertex"),
            )
            .await;
            for model in &mut models {
                google::configure_model(model);
            }
            Ok(ProviderRemoteState {
                models,
                subscription_quota: super::quota::Status::Unavailable,
                payg: super::payg::Status::Unavailable,
                account_label: None,
                updated_credential: None,
                codex_usage: None,
            })
        })
    }
}

fn header(name: impl Into<String>, value: impl Into<String>) -> HeaderPair {
    HeaderPair {
        name: name.into(),
        value: value.into(),
    }
}

struct VertexCredential {
    access_token: String,
    project_id: String,
    location: String,
    host: String,
}

fn parse_credential(value: &str) -> anyhow::Result<VertexCredential> {
    let raw: Value = serde_json::from_str(value)
        .map_err(|_| anyhow::anyhow!("Vertex credential must be JSON"))?;
    anyhow::ensure!(
        raw.get("endpoint").is_none(),
        "Vertex credentials cannot specify an endpoint"
    );
    let required = |key: &str| {
        raw.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("Vertex credential omitted {key}"))
    };
    let access_token = required("access_token")?;
    let project_id = required("project_id")?;
    let location = required("location")?.to_ascii_lowercase();
    let valid_label = |value: &str| {
        value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && value
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    let valid_project_name = |value: &str| (6..=30).contains(&value.len()) && valid_label(value);
    let valid_project = match project_id.split_once(':') {
        Some((domain, name)) => {
            domain.len() <= 253
                && domain.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
                && valid_project_name(name)
        }
        None => {
            valid_project_name(&project_id)
                || (project_id.len() <= 30 && project_id.bytes().all(|b| b.is_ascii_digit()))
        }
    };
    anyhow::ensure!(valid_project, "Vertex project ID is invalid");
    let host = if location == "global" {
        "aiplatform.googleapis.com".to_owned()
    } else {
        anyhow::ensure!(
            location.len() <= 52
                && valid_label(&location)
                && location.as_bytes().last().is_some_and(u8::is_ascii_digit),
            "Vertex location is invalid"
        );
        format!("{location}-aiplatform.googleapis.com")
    };
    Ok(VertexCredential {
        access_token,
        project_id,
        location,
        host,
    })
}

fn publisher_model_id(entry: &Value) -> Option<&str> {
    let resource = entry.get("name")?.as_str()?;
    let id = resource.rsplit("/models/").next()?.trim();
    (!id.is_empty()).then_some(id)
}

fn parse_models(entries: Vec<Value>, config: &VertexCredential) -> anyhow::Result<Vec<Model>> {
    let mut publisher = url::Url::parse(&format!("https://{}", config.host))?;
    publisher
        .path_segments_mut()
        .map_err(|()| anyhow::anyhow!("Vertex model endpoint is invalid"))?
        .extend([
            "v1",
            "projects",
            config.project_id.as_str(),
            "locations",
            config.location.as_str(),
            "publishers",
            "google",
            "models",
        ]);
    let models = entries
        .into_iter()
        .filter_map(|entry| {
            let id = publisher_model_id(&entry)?;
            Some(Model {
                name: entry
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_owned(),
                id: id.to_owned(),
                endpoint: format!("{publisher}/{id}:generateContent"),
                protocol: super::ModelProtocol::OpenAiCompatible,
                thinking_variants: vec![ThinkingVariant::Default],
                supports_forced_tool_choice: false,
                operations: vec![
                    kanto_contracts::providers::operations::ProviderOperation::Conversation,
                ],
                capabilities: capabilities_from_metadata(
                    &entry,
                    super::ModelProtocol::OpenAiCompatible,
                ),
                metadata: entry,
            })
        })
        .collect::<Vec<_>>();
    if models.is_empty() {
        anyhow::bail!("Vertex catalog returned no usable models")
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_credentials_bind_the_bearer_to_the_location() {
        let credential =
            r#"{"access_token":"fake","project_id":" example.com:project-test ","location":" Global "}"#;
        let config = parse_credential(credential).unwrap();
        assert_eq!(config.host, "aiplatform.googleapis.com");
        assert_eq!(config.location, "global");
        assert_eq!(config.project_id, "example.com:project-test");
        let mut models = parse_models(
            vec![serde_json::json!({"name":"publishers/google/models/gemini-test"})],
            &config,
        )
        .unwrap();
        assert_eq!(
            models[0].endpoint,
            "https://aiplatform.googleapis.com/v1/projects/example.com:project-test/locations/global/publishers/google/models/gemini-test:generateContent"
        );
        assert!(ADAPTER.auth_headers(&models[0], credential).is_ok());
        models[0].endpoint =
            "https://example.invalid/models/gemini-test:generateContent".into();
        assert!(ADAPTER.auth_headers(&models[0], credential).is_err());

        let override_bundle = serde_json::json!({
            "access_token": "fake",
            "project_id": "project-test",
            "location": "global",
            "endpoint": "https://example.invalid",
        });
        assert!(parse_credential(&override_bundle.to_string()).is_err());
    }
}
