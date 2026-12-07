//! Provider inference transports: HTTP requests, streaming clients and websocket
//! sessions. Provider adapters own request/response lowering.
pub use crate::providers;
pub use crate::providers::adapter::PreparedRequest;
pub use crate::providers::{
    ChatContentPart, ChatMessage, ChatRequest, ChatResponse, ChatRole, ChatStreamEvent,
    FinishReason, ToolCall, ToolChoice, ToolDefinition,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::time::Duration;

/// Maximum wait for HTTP response headers; not a total generation deadline.
pub const PROVIDER_TTFT_TIMEOUT: Duration = Duration::from_secs(300);
pub const PROVIDER_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug)]
pub(crate) enum ProviderTimeout {
    Headers,
    FirstOutput,
    TransportIdle,
    OutputIdle,
}

impl std::fmt::Display for ProviderTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (message, duration) = match self {
            Self::Headers => ("provider did not start a response", PROVIDER_TTFT_TIMEOUT),
            Self::FirstOutput => ("provider produced no model output", PROVIDER_TTFT_TIMEOUT),
            Self::TransportIdle => (
                "provider sent no response data",
                PROVIDER_STREAM_IDLE_TIMEOUT,
            ),
            Self::OutputIdle => (
                "provider produced no further model output",
                PROVIDER_STREAM_IDLE_TIMEOUT,
            ),
        };
        write!(f, "{message} within {} seconds", duration.as_secs())
    }
}

impl std::error::Error for ProviderTimeout {}

pub(crate) mod errors;
pub use kanto_contracts::providers::ProviderFailureReason;

pub mod admission;
pub(crate) mod attempt;
pub mod client;
pub mod compaction;
pub mod direct;
pub mod framing;
pub(crate) mod network;
pub mod session;

#[cfg(test)]
async fn read_fixture_http_head(socket: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt;

    tokio::time::timeout(Duration::from_secs(5), async {
        let mut bytes = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            let remaining = 8192 - bytes.len();
            assert!(remaining > 0, "fixture HTTP header exceeded its byte limit");
            let count = socket
                .read(&mut chunk[..remaining.min(1024)])
                .await
                .unwrap();
            assert!(count > 0, "fixture peer closed before the HTTP header");
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(end) = bytes.windows(4).position(|tail| tail == b"\r\n\r\n") {
                return String::from_utf8(bytes[..end].to_vec()).unwrap();
            }
        }
    })
    .await
    .expect("timed out waiting for the fixture HTTP header")
}

pub async fn response_json_or_text(
    response: reqwest::Response,
) -> anyhow::Result<serde_json::Value> {
    const MAX_ERROR_DETAIL_BYTES: usize = 32 * 1024;

    let bytes = network::read_bounded_bytes(
        response,
        4 * 1024 * 1024,
        Some(PROVIDER_STREAM_IDLE_TIMEOUT),
    )
    .await?;
    if let Ok(raw) = serde_json::from_slice::<serde_json::Value>(&bytes) {
        return Ok(raw);
    }
    let end = bytes.len().min(MAX_ERROR_DETAIL_BYTES);
    let detail = String::from_utf8_lossy(&bytes[..end]).trim().to_owned();
    Ok(serde_json::json!({
        "message": if detail.is_empty() {
            "provider returned a non-JSON response"
        } else {
            detail.as_str()
        }
    }))
}

pub fn meaningful_stream_event(event: &ChatStreamEvent) -> bool {
    match event {
        ChatStreamEvent::Delta { text } | ChatStreamEvent::ThinkingDelta { text } => {
            !text.is_empty()
        }
        ChatStreamEvent::ToolCallStart { .. }
        | ChatStreamEvent::ToolCallArgumentsDelta { .. }
        | ChatStreamEvent::ToolCall { .. }
        | ChatStreamEvent::Error { .. } => true,
        ChatStreamEvent::NativeReplay { .. }
        | ChatStreamEvent::Usage { .. }
        | ChatStreamEvent::Finish { .. }
        | ChatStreamEvent::Done => false,
    }
}

pub fn headers_from_pairs(pairs: Vec<providers::HeaderPair>) -> anyhow::Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for pair in pairs {
        headers.insert(
            HeaderName::from_bytes(pair.name.as_bytes())?,
            HeaderValue::from_str(&pair.value)?,
        );
    }
    Ok(headers)
}

#[derive(Clone, Debug)]
pub struct ProviderHttpError {
    pub message: String,
    pub retryable: bool,
    /// A definite HTTP rejection before any model output, not an interrupted stream.
    pub context_too_long: bool,
    pub reason: ProviderFailureReason,
    pub status: Option<u16>,
    pub retry_after: Option<Duration>,
    pub(crate) authentication_rejected: bool,
}

impl std::fmt::Display for ProviderHttpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ProviderHttpError {}

/// The provider's own error message, cut to two lines and 300 characters,
/// with anything that looks like a credential replaced. Only the usual
/// message fields are read; the rest of the body is never shown.
pub(crate) fn provider_error_detail(raw: &serde_json::Value) -> Option<String> {
    provider_error_detail_for_request(raw, &[])
}

pub(crate) fn provider_error_detail_for_request(
    raw: &serde_json::Value,
    headers: &[providers::HeaderPair],
) -> Option<String> {
    provider_error_detail_scrubbed(raw, headers, &Default::default())
}

pub(crate) fn provider_error_detail_scrubbed(
    raw: &serde_json::Value,
    headers: &[providers::HeaderPair],
    scrub: &crate::credentials::scrub::Scrubber,
) -> Option<String> {
    const MAX_CHARS: usize = 300;
    let text = [
        raw.pointer("/error/message"),
        raw.get("error"),
        raw.get("message"),
        raw.get("Message"),
        raw.get("detail"),
        raw.get("error_description"),
        raw.pointer("/errors/0/message"),
    ]
    .into_iter()
    .flatten()
    .filter_map(serde_json::Value::as_str)
    .find(|text| !text.trim().is_empty())?;
    // Remove exact request secrets before truncating or applying heuristic
    // cleanup. Opaque passwords need not resemble a recognizable API token.
    let headers = crate::credentials::scrub::Scrubber::for_consumer(
        headers
            .iter()
            .filter(|header| {
                let name = header.name.to_ascii_lowercase();
                name.contains("auth")
                    || name.contains("key")
                    || name.contains("token")
                    || name == "cookie"
            })
            .flat_map(|header| {
                std::iter::once(header.value.as_str())
                    .chain(header.value.split_once(' ').map(|(_, value)| value))
            })
            .map(|value| ("", value)),
    );
    let text = scrub.combined(&headers).redact_output(text);
    // An HTML error page says nothing useful in two lines.
    if text.trim_start().starts_with('<') {
        return None;
    }
    let lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(2)
        .collect::<Vec<_>>();
    let detail = redact_credentials(&lines.join(" "));
    if detail.is_empty() {
        return None;
    }
    if detail.chars().count() <= MAX_CHARS {
        return Some(detail);
    }
    let cut = detail.chars().take(MAX_CHARS).collect::<String>();
    Some(format!("{}…", cut.trim_end()))
}

/// Apply the HTTP error policy before a streamed error reaches any consumer
/// or durable run history. Use the actual request headers for opaque secrets.
pub(crate) fn public_stream_event(
    event: providers::wire::ChatStreamEvent,
    headers: &[providers::HeaderPair],
) -> providers::wire::ChatStreamEvent {
    use providers::wire::ChatStreamEvent;
    match event {
        ChatStreamEvent::Error { message, .. } => ChatStreamEvent::Error {
            message: provider_error_detail_for_request(
                &serde_json::json!({"message": message}),
                headers,
            )
            .unwrap_or_else(|| "Couldn't finish.".into()),
            retryable: false,
        },
        event => event,
    }
}

/// Only normalize the wire view after observers have distinguished invalid updates from omissions.
fn bounded_stream_usage(
    event: providers::wire::ChatStreamEvent,
) -> providers::wire::ChatStreamEvent {
    use super::usage_reporting::bounded_token_count;
    use providers::wire::ChatStreamEvent;
    match event {
        ChatStreamEvent::Usage {
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
        } => ChatStreamEvent::Usage {
            input_tokens: input_tokens.and_then(bounded_token_count),
            output_tokens: output_tokens.and_then(bounded_token_count),
            cache_read_tokens: cache_read_tokens.and_then(bounded_token_count),
            cache_write_tokens: cache_write_tokens.and_then(bounded_token_count),
        },
        event => event,
    }
}

/// Error bodies can echo keys, tokens or auth headers back.
fn redact_credentials(text: &str) -> String {
    const MARKERS: [&str; 6] = ["auth", "key", "token", "secret", "password", "cookie"];
    let named = |name: &str| {
        let name = name.to_ascii_lowercase();
        MARKERS.iter().any(|marker| name.contains(marker))
    };
    let mut redact_next = false;
    text.split_whitespace()
        .map(|word| {
            let bare = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if bare.eq_ignore_ascii_case("bearer")
                || bare.eq_ignore_ascii_case("basic")
                || (word.ends_with(':') && named(word))
            {
                redact_next = true;
                return word.to_owned();
            }
            if redact_next && matches!(word, "=" | ":") {
                return word.to_owned();
            }
            if std::mem::take(&mut redact_next) {
                return "[redacted]".to_owned();
            }
            if let Some(split) = word.find(['=', ':']) {
                if split + 1 < word.len() && named(&word[..split]) {
                    return format!("{}[redacted]", &word[..=split]);
                }
            }
            if looks_like_credential(word) {
                "[redacted]".to_owned()
            } else {
                word.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn looks_like_credential(word: &str) -> bool {
    const PREFIXES: [&str; 9] = [
        "sk-",
        "sk_",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "xox",
        "AIza",
        "eyJ",
    ];
    let bare = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if bare.len() >= 12 && PREFIXES.iter().any(|prefix| bare.starts_with(prefix)) {
        return true;
    }
    // Long unbroken runs with digits are keys, hashes or token bundles;
    // model names and ordinary words break up well before 20 characters.
    word.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_')))
        .any(|run| run.len() >= 20 && run.bytes().any(|byte| byte.is_ascii_digit()))
}

pub fn provider_error_retryable(error: &anyhow::Error) -> bool {
    if error.downcast_ref::<session::SessionFailure>().is_some() {
        return false;
    }
    if let Some(error) = error.downcast_ref::<ProviderHttpError>() {
        return error.retryable;
    }
    error.chain().any(|source| {
        source
            .downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_connect)
    })
}
