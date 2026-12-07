//! MCP handshake and tool discovery, independent of transport framing.
use anyhow::{ensure, Context};
use serde_json::{json, Value};

pub(super) enum Message {
    Request {
        method: String,
        id: Value,
    },
    Notification,
    Response {
        id: Value,
        outcome: Result<Value, ()>,
    },
}

pub(super) fn parse_message(mut value: Value) -> anyhow::Result<Message> {
    ensure!(value["jsonrpc"] == "2.0", "Invalid MCP JSON-RPC version");
    let fields = value
        .as_object_mut()
        .context("Invalid MCP JSON-RPC object")?;
    let id = fields.remove("id");
    if let Some(method) = fields.remove("method") {
        let Value::String(method) = method else {
            anyhow::bail!("Invalid MCP JSON-RPC method")
        };
        return match id {
            Some(id) if valid_id(&id) => Ok(Message::Request { method, id }),
            Some(_) => anyhow::bail!("Invalid MCP JSON-RPC request ID"),
            None => Ok(Message::Notification),
        };
    }
    let id = id.context("MCP response omitted ID")?;
    let outcome = match (fields.remove("result"), fields.remove("error")) {
        (Some(result), None) if valid_id(&id) => Ok(result),
        (None, Some(error))
            if (valid_id(&id) || id.is_null())
                && error["code"].as_i64().is_some()
                && error["message"].is_string() =>
        {
            Err(())
        }
        _ => anyhow::bail!("Invalid MCP JSON-RPC response"),
    };
    Ok(Message::Response { id, outcome })
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

pub(super) const INITIAL_VERSION: &str = "2025-03-26";
const MAX_TOOL_BYTES: usize = 64 * 1024;
const MAX_DISCOVERY_BYTES: usize = 4 * 1024 * 1024;
pub(super) fn initialize() -> Value {
    json!({"protocolVersion":INITIAL_VERSION,"capabilities":{},
        "clientInfo":{"name":"kanto-bot","version":env!("CARGO_PKG_VERSION")}})
}
pub(super) fn negotiated_version(result: &Value) -> anyhow::Result<&str> {
    let version = result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .context("MCP initialize omitted protocol version")?;
    ensure!(
        matches!(version, "2024-11-05" | "2025-03-26" | "2025-06-18"),
        "MCP negotiated unsupported protocol"
    );
    let tools = result
        .get("capabilities")
        .and_then(Value::as_object)
        .and_then(|capabilities| capabilities.get("tools"))
        .and_then(Value::as_object)
        .context("MCP server did not advertise tools")?;
    ensure!(
        tools.get("listChanged").is_none_or(Value::is_boolean),
        "Invalid MCP tools capability"
    );
    let info = result
        .get("serverInfo")
        .and_then(Value::as_object)
        .context("MCP initialize omitted server identity")?;
    ensure!(
        ["name", "version"].iter().all(|key| info
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())),
        "Invalid MCP server identity"
    );
    Ok(version)
}

#[derive(Debug)]
pub(crate) struct ListedTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Default)]
pub(super) struct ToolList {
    pub tools: Vec<ListedTool>,
    names: std::collections::BTreeSet<String>,
    bytes: usize,
    cursor: Option<String>,
    seen: std::collections::BTreeSet<String>,
    pages: usize,
}
impl ToolList {
    pub fn params(&self) -> Value {
        self.cursor
            .as_ref()
            .map(|c| json!({"cursor":c}))
            .unwrap_or_else(|| json!({}))
    }
    /// True when discovery is complete. Limits apply identically on both transports.
    pub fn push(&mut self, mut page: Value) -> anyhow::Result<bool> {
        self.pages += 1;
        let page = page
            .as_object_mut()
            .context("Invalid MCP tools/list result")?;
        let Some(Value::Array(items)) = page.remove("tools") else {
            anyhow::bail!("MCP tools/list omitted tools");
        };
        ensure!(
            self.tools.len() + items.len() <= 256,
            "MCP discovery exceeds 256 tools"
        );
        for mut item in items {
            let bytes = serde_json::to_vec(&item)?.len();
            ensure!(bytes <= MAX_TOOL_BYTES, "MCP tool metadata exceeds bound");
            self.add_bytes(bytes)?;
            let fields = item.as_object_mut().context("Invalid MCP tool metadata")?;
            let Some(Value::String(name)) = fields.remove("name") else {
                anyhow::bail!("MCP tool omitted identity");
            };
            ensure!(
                crate::policy::settings::safe_id(&name) && self.names.insert(name.clone()),
                "Invalid or duplicate MCP tool"
            );
            let Some(input_schema @ Value::Object(_)) = fields.remove("inputSchema") else {
                anyhow::bail!("MCP tool omitted object schema");
            };
            let description = match fields.remove("description") {
                Some(Value::String(description)) => description,
                None => String::new(),
                _ => anyhow::bail!("Invalid MCP tool description"),
            };
            self.tools.push(ListedTool {
                name,
                description,
                input_schema,
            });
        }
        self.cursor = match page.remove("nextCursor") {
            Some(Value::String(cursor)) => {
                self.add_bytes(2 * cursor.len())?;
                ensure!(
                    self.seen.insert(cursor.clone()),
                    "MCP discovery repeated cursor"
                );
                ensure!(self.pages < 16, "MCP discovery exceeds pagination limit");
                Some(cursor)
            }
            None => None,
            _ => anyhow::bail!("Invalid MCP discovery cursor"),
        };
        Ok(self.cursor.is_none())
    }

    fn add_bytes(&mut self, bytes: usize) -> anyhow::Result<()> {
        self.bytes += bytes;
        ensure!(
            self.bytes <= MAX_DISCOVERY_BYTES,
            "MCP discovery exceeds metadata byte limit"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_versions_and_discovery_limits() {
        for version in ["2024-11-05", "2025-03-26", "2025-06-18"] {
            assert_eq!(
                negotiated_version(&json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fixture", "version": "1"}
                }))
                .unwrap(),
                version
            );
        }
        let valid = json!({
            "protocolVersion": INITIAL_VERSION,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "fixture", "version": "1"}
        });
        for (field, invalid) in [
            ("protocolVersion", json!("unsupported")),
            ("capabilities", json!({"tools": true})),
            ("capabilities", json!({})),
            ("serverInfo", json!({"name": "fixture", "version": 1})),
        ] {
            let mut reply = valid.clone();
            reply[field] = invalid;
            assert!(negotiated_version(&reply).is_err());
        }
        assert!(negotiated_version(&json!({})).is_err());
        let mut list = ToolList::default();
        assert_eq!(list.params(), json!({}));
        assert!(!list.push(json!({"tools":[],"nextCursor":"a"})).unwrap());
        assert_eq!(list.params(), json!({"cursor":"a"}));
        assert!(list.push(json!({"tools":[],"nextCursor":"a"})).is_err());
        let mut list = ToolList::default();
        for n in 0..15 {
            assert!(!list
                .push(json!({"tools":[],"nextCursor":n.to_string()}))
                .unwrap());
        }
        assert!(list.push(json!({"tools":[],"nextCursor":"last"})).is_err());
        let mut list = ToolList::default();
        assert!(list.push(json!({"tools":vec![json!({});257]})).is_err());
        let mut list = ToolList::default();
        let tools: Vec<_> = (0..256)
            .map(|n| json!({"name": format!("tool_{n}"), "inputSchema": {}}))
            .collect();
        assert!(list.push(json!({"tools": tools})).unwrap());
    }
}
