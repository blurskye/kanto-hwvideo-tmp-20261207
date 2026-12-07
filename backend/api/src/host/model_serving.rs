//! Bearer-only OpenAI-compatible text API. No application routes are mounted here.
use axum::{
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use kanto_contracts::providers::wire::{ChatMessage, ChatRole, FinishReason};
use kanto_runtime::{model_serving, resources::RuntimeResources};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone)]
struct Listener {
    runtime: RuntimeResources,
    address: std::net::SocketAddr,
}

pub fn router(runtime: RuntimeResources, address: std::net::SocketAddr) -> Router {
    Router::new()
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(complete))
        .layer(DefaultBodyLimit::max(512 * 1024))
        .with_state(Listener { runtime, address })
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers
        .get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?;
    (value.len() == 79 && value.starts_with("kanto_")).then_some(value)
}

fn error(status: StatusCode, message: &str) -> Response {
    (
        status,
        Json(json!({"error":{"message":message,"type":"model_serving_error"}})),
    )
        .into_response()
}

async fn models(State(listener): State<Listener>, headers: HeaderMap) -> Response {
    let Some(bearer) = bearer(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Use a model serving API key.");
    };
    let runtime = &listener.runtime;
    if model_serving::listen_address(runtime).await.ok().flatten() != Some(listener.address) {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "This model serving listener is no longer active.",
        );
    }
    match model_serving::available(runtime, bearer).await {
        Ok(Some(names)) => Json(json!({"object":"list","data":names.into_iter().map(|id|
            json!({"id":id,"object":"model","owned_by":"kanto"})
        ).collect::<Vec<_>>() }))
        .into_response(),
        Ok(None) => error(StatusCode::UNAUTHORIZED, "API key is unavailable."),
        Err(_) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Model serving is unavailable.",
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    model: String,
    messages: Vec<Message>,
    #[serde(default)]
    stream: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: InputRole,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum InputRole {
    System,
    User,
    Assistant,
}

fn text_finish(reason: Option<FinishReason>, has_tool_calls: bool) -> Option<&'static str> {
    if has_tool_calls {
        return None;
    }
    match reason? {
        FinishReason::Stop => Some("stop"),
        FinishReason::Length => Some("length"),
        FinishReason::ContentFilter => Some("content_filter"),
        FinishReason::ToolCalls | FinishReason::Error | FinishReason::Unknown => None,
    }
}

async fn complete(
    State(listener): State<Listener>,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> Response {
    let Some(bearer) = bearer(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Use a model serving API key.");
    };
    let runtime = &listener.runtime;
    if model_serving::listen_address(runtime).await.ok().flatten() != Some(listener.address) {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "This model serving listener is no longer active.",
        );
    }
    if input.stream
        || input.model.len() > 96
        || input.messages.is_empty()
        || input.messages.len() > 64
        || input.messages.iter().any(|m| m.content.len() > 64 * 1024)
        || input
            .messages
            .iter()
            .map(|m| m.content.len())
            .sum::<usize>()
            > 256 * 1024
    {
        return error(
            StatusCode::BAD_REQUEST,
            "Send a bounded non-streaming text chat request.",
        );
    }
    let Input {
        model, messages, ..
    } = input;
    let messages = messages
        .into_iter()
        .map(|message| {
            ChatMessage::text(
                match message.role {
                    InputRole::System => ChatRole::System,
                    InputRole::User => ChatRole::User,
                    InputRole::Assistant => ChatRole::Assistant,
                },
                message.content,
            )
        })
        .collect();
    match model_serving::complete(runtime, bearer, &model, messages).await {
        Ok(Some(reply)) => {
            let Some(finish) = text_finish(reply.finish_reason, !reply.tool_calls.is_empty())
            else {
                return error(
                    StatusCode::BAD_GATEWAY,
                    "The provider did not complete a text reply.",
                );
            };
            let usage = reply.usage.map(|usage| json!({
                "prompt_tokens": usage.input_tokens,
                "completion_tokens": usage.output_tokens,
                "total_tokens": usage.input_tokens.zip(usage.output_tokens).map(|(a,b)| a.saturating_add(b)),
            }));
            Json(json!({
                "id":format!("chatcmpl-{}",uuid::Uuid::new_v4()),
                "object":"chat.completion", "created":kanto_runtime::storage::unix_timestamp().unwrap_or_default(),
                "model":model, "choices":[{"index":0,"message":{"role":"assistant","content":reply.text},"finish_reason":finish}],
                "usage": usage,
            })).into_response()
        }
        Ok(None) => error(StatusCode::UNAUTHORIZED, "API key is unavailable."),
        Err(_) => error(
            StatusCode::BAD_GATEWAY,
            "The model is not served to this key or the provider did not complete.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_text_terminations_are_reported_as_success() {
        assert_eq!(text_finish(Some(FinishReason::Stop), false), Some("stop"));
        assert_eq!(
            text_finish(Some(FinishReason::Length), false),
            Some("length")
        );
        assert_eq!(
            text_finish(Some(FinishReason::ContentFilter), false),
            Some("content_filter")
        );
        for reason in [
            None,
            Some(FinishReason::Error),
            Some(FinishReason::Unknown),
            Some(FinishReason::ToolCalls),
        ] {
            assert_eq!(text_finish(reason, false), None);
        }
        assert_eq!(text_finish(Some(FinishReason::Stop), true), None);
    }
}
