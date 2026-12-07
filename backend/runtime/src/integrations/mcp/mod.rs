//! Settings-owned HTTP and stdio MCP servers and shared response helpers.
use serde_json::Value;

mod protocol;
pub(crate) use protocol::ListedTool;
pub mod settings;
pub mod stdio;
pub mod streamable_http;

/// Recheck current grants, stop state and credential access before dispatch.
pub trait DispatchGuard: Send + Sync {
    fn before_dispatch(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>>;

    fn mark_tool_request_started(&self) {}

    /// The detached session cleanup needs its own copy of the live guard.
    fn http_dispatch_guard(
        &self,
    ) -> Option<std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>> {
        None
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

/// Core server requests do not authorize tools or other client-side effects.
fn server_response(method: &str, id: Value) -> Value {
    if method == "ping" {
        serde_json::json!({"jsonrpc":"2.0","id":id,"result":{}})
    } else {
        serde_json::json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Client method not found."}})
    }
}

pub fn stringify_mcp_response(mut response: Value) -> String {
    let Some(fields) = response.as_object_mut() else {
        return response.to_string();
    };
    let text_only = fields
        .keys()
        .all(|key| matches!(key.as_str(), "content" | "isError"));
    let Some(Value::Array(content)) = fields.get_mut("content") else {
        return response.to_string();
    };
    if text_only {
        let text = content
            .iter()
            .map(|item| {
                if item.get("type")?.as_str()? == "text" {
                    item.get("text")?.as_str()
                } else {
                    None
                }
            })
            .collect::<Option<Vec<_>>>();
        if let Some(text) = text {
            let text = text.join("\n");
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    let mut content = std::mem::take(content);
    fields.remove("content");
    for block in &mut content {
        match block.get("type").and_then(Value::as_str) {
            Some("image" | "audio") => {
                if let Some(fields) = block.as_object_mut() {
                    if fields.remove("data").is_some() {
                        fields.insert("dataOmitted".into(), Value::Bool(true));
                    }
                }
            }
            Some("resource") => {
                if let Some(fields) = block.get_mut("resource").and_then(Value::as_object_mut) {
                    if fields.remove("blob").is_some() {
                        fields.insert("blobOmitted".into(), Value::Bool(true));
                    }
                }
            }
            _ => {}
        }
    }
    // Model context is a prefix of this string. Keep structured data and captions
    // ahead of non-text descriptors, without serializing inline binary payloads.
    content.sort_by_key(|block| block.get("type").and_then(Value::as_str) != Some("text"));
    #[derive(serde::Serialize)]
    struct Output {
        #[serde(rename = "structuredContent", skip_serializing_if = "Option::is_none")]
        structured_content: Option<Value>,
        content: Vec<Value>,
        #[serde(flatten)]
        other: serde_json::Map<String, Value>,
    }
    serde_json::to_string(&Output {
        structured_content: fields.remove("structuredContent"),
        content,
        other: std::mem::take(fields),
    })
    .expect("MCP result contains only JSON values")
}
