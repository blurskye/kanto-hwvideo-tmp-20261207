//! AgentFox MCP server: stdio and stateless Streamable HTTP JSON-RPC.

use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

use serde_json::{json, Value};

use crate::client::{AsyncDaemonClient, MAX_RESPONSE_BYTES};

mod stdio;
pub use stdio::run_mcp;

pub const PROTOCOL_VERSION: &str = "2026-07-28";
const MAX_MCP_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
const INITIALIZE_VERSION: &str = "2025-06-18";
pub const SUPPORTED_VERSIONS: &[&str] = &[
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    PROTOCOL_VERSION,
];

const INSTRUCTIONS: &str = "Use AgentFox browser.run to open and snapshot in one call, then act on @eN refs. Use an explicit session for parallel work; default is shared within your tenant. On open, launch_options.account selects persistent login state. Close one browser with browser.state op=session action=close (op=tab-close closes a tab). Read browser.state op=skill action=get section=core or agentfox://skill/agentfox for workflows. For exact command payloads use op=capabilities topic=COMMAND.";

pub(crate) const MAX_REQUEST_BYTES: usize = 1_000_000;
pub(crate) const HTTP_VERSIONS: &[&str] = &[PROTOCOL_VERSION];

pub(crate) fn version_of(msg: &Value) -> Option<&str> {
    msg.get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
        .and_then(|v| v.as_str())
}

pub(crate) fn shape_result(result: &mut Value, version: Option<&str>) {
    if version == Some(PROTOCOL_VERSION) {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": PROTOCOL_VERSION,
            "io.modelcontextprotocol/serverInfo": server_info(),
        });
    }
}

fn server_info() -> Value {
    json!({"name":"agentfox","title":"AgentFox","version":env!("CARGO_PKG_VERSION")})
}

pub(crate) fn capped_response(output: &Value) -> Vec<u8> {
    let bytes = serde_json::to_vec(output).expect("JSON response");
    if bytes.len() <= MAX_RESPONSE_BYTES {
        return bytes;
    }
    let id = output.get("id").cloned();
    let result = &output["result"];
    if result["isError"] == true {
        if let Some(mut summary) = result["content"][0]["text"]
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .filter(Value::is_object)
        {
            summary["truncated"] = json!(true);
            let mut result = structured_content(summary, true);
            if let Some(metadata) = output["result"].get("_meta") {
                result["_meta"] = metadata.clone();
                result["resultType"] = json!("complete");
            }
            return serde_json::to_vec(&response(id, result)).expect("JSON failure");
        }
    }
    serde_json::to_vec(&error_response(
        id,
        -32000,
        "AgentFox response exceeds 32 MiB; narrow the request or split the run",
    ))
    .expect("JSON error")
}

pub(crate) fn response(id: Option<Value>, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub(crate) fn error_response(id: Option<Value>, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

pub(crate) fn tools_list(available: bool) -> Value {
    if available {
        crate::capabilities::mcp_tools()
    } else {
        json!([])
    }
}

fn resources_list() -> Value {
    json!([{
        "uri":crate::skill::AGENTFOX_SKILL_URI,
        "name":"AgentFox MCP skill index",
        "description":"Paginated MCP workflows; use browser.state op=skill or read a section URI.",
        "mimeType":"application/json"
    }])
}

fn read_resource(uri: &str) -> Option<Value> {
    crate::skill::read_mcp_skill_uri(uri).map(|page| {
        json!({
            "contents":[{
                "uri":uri,
                "mimeType":"application/json",
                "text":serde_json::to_string(&page).unwrap_or_default()
            }]
        })
    })
}

fn health_has_native_surface(info: &Value) -> bool {
    info.get("backend").and_then(Value::as_str) == Some("native-bidi-v2")
        && info.get("surfaceGeneration").and_then(Value::as_str) == Some("native-contract-v3")
        && info.get("nativeCommandCount").and_then(Value::as_u64)
            == Some(crate::capabilities::NATIVE_COMMAND_COUNT as u64)
        && info.get("mcpToolCount").and_then(Value::as_u64) == Some(6)
        && info.get("toolCount").and_then(Value::as_u64) == Some(6)
}

// ---------------------------------------------------------------------------
// tool dispatch: all schema selection, field mapping, merge precedence, and
// admission live in capabilities::normalize_mcp_call.
// ---------------------------------------------------------------------------

pub(crate) fn structured_content(value: Value, error: bool) -> Value {
    let encoded = serde_json::to_string(&value).unwrap_or_default();
    let text = if error {
        let step = value["failedStep"].as_u64();
        let failure = step
            .and_then(|index| value["steps"].get(index as usize))
            .unwrap_or(&value);
        let error = &failure["error"];
        let code = error["code"].as_str().unwrap_or("tool_error");
        let message = error["message"]
            .as_str()
            .or_else(|| error.as_str())
            .unwrap_or("AgentFox tool failed; see structuredContent for details");
        // Bound after JSON escaping as well (control characters use up to six bytes).
        let bounded_code: String = code.chars().take(64).collect();
        let bounded_message: String = message.chars().take(480).collect();
        json!({
            "failedStep":step,
            "error":{"code":bounded_code,"message":bounded_message},
            "truncated":encoded.len() > 4096 || code.len() != bounded_code.len()
                || message.len() != bounded_message.len() || failure["truncated"] == true,
        })
        .to_string()
    } else if encoded.len() <= 4096 {
        encoded
    } else {
        format!(
            "AgentFox result ({} bytes); read structuredContent.",
            encoded.len()
        )
    };
    json!({"content":[{"type":"text","text":text}],"structuredContent":value,"isError":error})
}
fn image_content(data: String, mime_type: &str) -> Value {
    json!({"content": [{"type":"image","data":data,"mimeType":mime_type}], "isError":false})
}

pub(crate) fn read_mcp_image(path: &str, temporary: bool) -> Result<String, String> {
    read_mcp_image_with(path, temporary, |path| std::fs::remove_file(path))
}

fn read_mcp_image_with<F>(path: &str, temporary: bool, remove: F) -> Result<String, String>
where
    F: FnOnce(&str) -> std::io::Result<()>,
{
    let image = (|| {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|error| format!("screenshot read failed: {error}"))?;
        let metadata = file
            .metadata()
            .map_err(|error| format!("screenshot inspection failed: {error}"))?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.permissions().mode() & 0o777 != 0o600
        {
            return Err("screenshot must be a mode-0600 regular file owned by this user".into());
        }
        if metadata.len() > MAX_MCP_IMAGE_BYTES {
            return Err("screenshot exceeded 16 MiB".into());
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.take(MAX_MCP_IMAGE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("screenshot read failed: {error}"))?;
        if bytes.len() as u64 > MAX_MCP_IMAGE_BYTES {
            return Err("screenshot exceeded 16 MiB".into());
        }
        Ok(base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            bytes,
        ))
    })();
    if temporary {
        if let Err(error) = remove(path) {
            return Err(match image {
                Ok(_) => format!("temporary screenshot cleanup failed: {error}"),
                Err(read_error) => {
                    format!("{read_error}; temporary screenshot cleanup failed: {error}")
                }
            });
        }
    }
    image
}
fn err_content(message: String) -> Value {
    structured_content(json!({"error":message}), true)
}

pub(crate) fn local_tool(call: &crate::capabilities::NormalizedMcpCall) -> Option<Value> {
    use crate::capabilities::McpTerminal;
    match call.terminal {
        Some(McpTerminal::Capabilities) => {
            let topic = call.payload["topic"].as_str();
            Some(structured_content(
                crate::capabilities::discover(topic),
                false,
            ))
        }
        Some(McpTerminal::Skill) => {
            let action = call.payload["action"].as_str().unwrap_or("list");
            let section = call.payload["section"].as_str();
            Some(
                match crate::skill::skill_response(crate::skill::SkillSurface::Mcp, action, section)
                {
                    Ok(result) => structured_content(result, false),
                    Err(error) => err_content(error),
                },
            )
        }
        _ => None,
    }
}

pub(crate) fn tool_result(
    call: &crate::capabilities::NormalizedMcpCall,
    result: Result<Value, crate::errors::DaemonError>,
) -> Value {
    match result {
        Ok(result) if call.vision => {
            let Some(path) = result.get("path").and_then(Value::as_str) else {
                return err_content("screenshot returned no path".into());
            };
            let temporary = call.payload["path"].as_str().is_none();
            let mime = match call.payload["format"].as_str() {
                Some("jpg" | "jpeg") => "image/jpeg",
                _ => "image/png",
            };
            match read_mcp_image(path, temporary) {
                Ok(data) => image_content(data, mime),
                Err(error) => err_content(error),
            }
        }
        Ok(result) => structured_content(result, false),
        Err(error) => structured_content(error.to_response(), true),
    }
}

async fn execute_one(
    client: &AsyncDaemonClient,
    call: &crate::capabilities::NormalizedMcpCall,
) -> Value {
    if let Some(result) = local_tool(call) {
        return result;
    }
    let result = if call.terminal == Some(crate::capabilities::McpTerminal::CloseAll) {
        client.close_all().await
    } else if let Some(command) = call.command {
        client.execute(&call.session, command, &call.payload).await
    } else {
        return err_content("AgentFox could not dispatch the normalized command".into());
    };
    tool_result(call, result.map_err(crate::client::to_daemon_error))
}

#[derive(Default)]
pub(crate) struct RunResults {
    steps: Vec<Value>,
    bytes: usize,
    failed_step: Option<usize>,
}

impl RunResults {
    /// Returns true when no further steps should run.
    pub(crate) fn push(&mut self, mut outcome: Value) -> bool {
        let mut failed = outcome["isError"].as_bool() == Some(true);
        let mut value = outcome["structuredContent"].take();
        let bytes = value.to_string().len();
        if self.bytes + bytes > MAX_RESPONSE_BYTES - 8192 {
            value = if failed {
                // Preserve the actual failure even when its details do not fit.
                outcome["content"][0]["text"]
                    .as_str()
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    .unwrap_or_else(
                        || json!({"error":{"code":"tool_error","message":"AgentFox step failed"}}),
                    )
            } else {
                json!({"error":{"code":"response_too_large","message":"Run output budget exceeded; this step ran, but its output was omitted. Split the run."}})
            };
            value["truncated"] = json!(true);
            failed = true;
        } else {
            self.bytes += bytes;
        }
        if failed {
            self.failed_step = Some(self.steps.len());
        }
        self.steps.push(value);
        failed
    }

    pub(crate) fn finish(self) -> Value {
        if let Some(index) = self.failed_step {
            structured_content(json!({"failedStep":index,"steps":self.steps}), true)
        } else {
            structured_content(json!({"steps":self.steps}), false)
        }
    }
}

pub(crate) fn progress_token(msg: &Value) -> Option<&Value> {
    msg.pointer("/params/_meta/progressToken")
        .filter(|token| request_key(token).is_some())
}

pub(crate) fn progress_message(token: &Value, done: usize, total: usize) -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/progress",
        "params":{"progressToken":token,"progress":done,"total":total,
                  "message":format!("Completed {done} of {total} AgentFox steps")}})
}

pub(crate) fn request_key(id: &Value) -> Option<String> {
    (id.as_str().is_some_and(|id| id.len() <= 256) || id.is_i64() || id.is_u64())
        .then(|| id.to_string())
}

/// Returns whether this is a notification. Invalid request envelopes have a
/// JSON-RPC error; a well-formed notification never gets a response.
pub(crate) fn validate_message(msg: &Value) -> Result<bool, Value> {
    let id = msg.get("id").cloned();
    if !msg.is_object()
        || msg["jsonrpc"].as_str() != Some("2.0")
        || msg["method"].as_str().is_none()
        || id.as_ref().is_some_and(|id| request_key(id).is_none())
    {
        return Err(error_response(
            None,
            -32600,
            "invalid JSON-RPC request (id must be an integer or string of at most 256 bytes)",
        ));
    }
    if id.is_none() {
        return Ok(true);
    }
    if msg.get("params").is_some_and(|params| !params.is_object()) {
        return Err(error_response(id, -32602, "MCP params must be an object"));
    }
    Ok(false)
}

pub(crate) fn normalize_tool(msg: &Value) -> Result<crate::capabilities::NormalizedMcpCall, Value> {
    let id = msg.get("id").cloned();
    let Some(name) = msg["params"]["name"].as_str() else {
        return Err(error_response(
            id,
            -32602,
            "tools/call requires a string name",
        ));
    };
    let empty = json!({});
    let arguments = msg["params"].get("arguments").unwrap_or(&empty);
    match crate::capabilities::normalize_mcp_call(name, arguments) {
        Ok(call) => Ok(call),
        Err(message) if message.starts_with("unknown tool") => {
            Err(error_response(id, -32602, &message))
        }
        Err(message) => Err(tool_response(msg, err_content(message))),
    }
}

pub(crate) fn tool_response(msg: &Value, mut result: Value) -> Value {
    shape_result(&mut result, version_of(msg));
    response(msg.get("id").cloned(), result)
}

/// Process a validated, non-tool message. HTTP already knows its own surface;
/// stdio obtains readiness from the configured daemon.
pub(crate) fn process_message(available: bool, msg: &Value, versions: &[&str]) -> Option<Value> {
    match validate_message(msg) {
        Ok(false) => {}
        Ok(true) => return None,
        Err(error) => return Some(error),
    }
    let id = msg.get("id").cloned();
    let method = msg["method"].as_str().expect("validated method");
    let params = &msg["params"];
    let version = version_of(msg);
    if let Some(requested) = version.filter(|requested| !versions.contains(requested)) {
        let mut error = error_response(id, -32022, "unsupported MCP protocol version");
        error["error"]["data"] = json!({"requested":requested,"supported":versions});
        return Some(error);
    }
    if method.starts_with("notifications/") {
        return Some(error_response(
            id,
            -32601,
            "notification methods do not accept an id",
        ));
    }
    if matches!(
        method,
        "tools/list" | "resources/list" | "resources/templates/list" | "prompts/list"
    ) && params.get("cursor").is_some()
    {
        return Some(error_response(
            id,
            -32602,
            "invalid cursor; this list has a single page",
        ));
    }
    let surface = json!({
        "nativeSurfaceAvailable":available,"mcpToolCount":if available {6}else{0},
        "toolCount":if available {6}else{0},
        "nativeCommandCount":if available {crate::capabilities::NATIVE_COMMAND_COUNT}else{0}
    });
    let capabilities =
        json!({"tools":{"listChanged":false},"resources":{"subscribe":false,"listChanged":false}});
    let instructions = if available {
        INSTRUCTIONS
    } else {
        "AgentFox browser tools are unavailable until a compatible native-contract-v3 daemon is running."
    };
    let mut result = match method {
        "initialize" => {
            let mut agentfox = surface;
            agentfox["surfaceGeneration"] = json!(available.then_some("native-contract-v3"));
            agentfox["fullParityTool"] = json!(available.then_some("browser.command"));
            json!({
                "protocolVersion": params["protocolVersion"].as_str()
                    .filter(|value| versions.contains(value))
                    .unwrap_or(if versions.len() == 1 { PROTOCOL_VERSION } else { INITIALIZE_VERSION }),
                "capabilities":capabilities,
                "serverInfo":server_info(),"agentfox":agentfox,"instructions":instructions,
            })
        }
        "server/discover" => {
            let mut agentfox = surface;
            agentfox["surfaceGeneration"] = json!(available.then_some("native-contract-v3"));
            if available {
                agentfox["nativeDaemonCommands"] =
                    json!(crate::capabilities::native_daemon_commands());
                agentfox["parity"] =
                    json!({"cli":"command","http":"POST /command","mcp":"browser.command"});
            }
            json!({
                "supportedVersions": versions,
                "ttlMs": if available { 3_600_000 } else { 0 },
                "cacheScope":"public",
                "capabilities":capabilities,
                "instructions":instructions,
                "agentfox":agentfox,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools_list(available),"agentfox":surface}),
        "tools/call" => return Some(tool_response(msg, err_content(instructions.into()))),
        "resources/list" => json!({"resources":resources_list()}),
        "resources/templates/list" => json!({"resourceTemplates":[]}),
        "resources/read" => {
            let uri = params["uri"].as_str().unwrap_or("");
            match read_resource(uri) {
                Some(resource) => resource,
                None => return Some(error_response(id, -32602, "unknown AgentFox resource URI")),
            }
        }
        "prompts/list" => json!({"prompts":[]}),
        other => {
            return Some(error_response(
                id,
                -32601,
                &format!("method not found: {other}"),
            ))
        }
    };
    shape_result(&mut result, version);
    Some(response(id, result))
}

async fn stdio_request(
    client: &AsyncDaemonClient,
    msg: &Value,
    progress: impl Fn(Value),
) -> Option<Value> {
    let method = msg["method"].as_str()?;
    if let Some(version) = version_of(msg) {
        if !SUPPORTED_VERSIONS.contains(&version) {
            return process_message(false, msg, SUPPORTED_VERSIONS);
        }
    }
    let available = if matches!(
        method,
        "tools/call" | "tools/list" | "initialize" | "server/discover"
    ) {
        client
            .health_info()
            .await
            .as_ref()
            .is_some_and(health_has_native_surface)
    } else {
        false
    };
    if method != "tools/call" || !available {
        return process_message(available, msg, SUPPORTED_VERSIONS);
    }
    let call = match normalize_tool(msg) {
        Ok(call) => call,
        Err(error) => return Some(error),
    };
    let result = if call.run.is_empty() {
        execute_one(client, &call).await
    } else {
        let total = call.run.len();
        let mut results = RunResults::default();
        for (index, step) in call.run.iter().enumerate() {
            if results.push(execute_one(client, step).await) {
                break;
            }
            if let Some(token) = progress_token(msg) {
                progress(progress_message(token, index + 1, total));
            }
        }
        results.finish()
    };
    Some(tool_response(msg, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_rpc_validation_and_notification_silence() {
        for message in [
            json!({"jsonrpc":"2.0","method":"unknown/notification","params":{}}),
            json!({"jsonrpc":"2.0","method":"ping","params":{}}),
        ] {
            assert!(process_message(false, &message, SUPPORTED_VERSIONS).is_none());
        }
        for (message, code) in [
            (
                json!({"jsonrpc":"1.0","id":1,"method":"ping","params":{}}),
                -32600,
            ),
            (
                json!({"jsonrpc":"2.0","id":{},"method":"ping","params":{}}),
                -32600,
            ),
            (
                json!({"jsonrpc":"2.0","id":2,"method":"ping","params":[]}),
                -32602,
            ),
        ] {
            assert_eq!(
                process_message(false, &message, SUPPORTED_VERSIONS).unwrap()["error"]["code"],
                code
            );
        }
    }

    #[test]
    fn modern_ping_has_identity_and_lists_reject_foreign_cursors() {
        let ping = process_message(
            true,
            &json!({"jsonrpc":"2.0","id":1,"method":"ping",
                "params":{"_meta":{"io.modelcontextprotocol/protocolVersion":PROTOCOL_VERSION}}
            }),
            HTTP_VERSIONS,
        )
        .unwrap();
        assert_eq!(
            ping["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "agentfox"
        );
        assert_eq!(ping["result"]["resultType"], "complete");
        let bad = process_message(
            true,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list",
                "params":{"cursor":"fake"}
            }),
            HTTP_VERSIONS,
        )
        .unwrap();
        assert_eq!(bad["error"]["code"], -32602);
        let notification = json!({"jsonrpc":"2.0","method":"tools/call","params":"invalid"});
        assert!(process_message(true, &notification, HTTP_VERSIONS).is_none());
    }

    #[test]
    fn paginated_mcp_skill_is_available_without_a_browser_call() {
        let call = crate::capabilities::normalize_mcp_call(
            "browser.state",
            &json!({"op":"skill","action":"get","section":"interaction"}),
        )
        .unwrap();
        let result = local_tool(&call).unwrap();
        assert_eq!(result["isError"], false);
        assert_eq!(result["structuredContent"]["surface"], "mcp");
        assert_eq!(result["structuredContent"]["section"], "interaction");
        assert!(result["structuredContent"]["text"]
            .as_str()
            .unwrap()
            .contains("Verified results"));
    }

    #[test]
    fn large_structured_results_are_not_duplicated_as_text() {
        let value = json!({"data":"x".repeat(5000)});
        let result = structured_content(value.clone(), false);
        assert_eq!(result["structuredContent"], value);
        assert!(result["content"][0]["text"].as_str().unwrap().len() < 100);
        let small = structured_content(json!({"ok":true}), false);
        assert_eq!(small["content"][0]["text"], "{\"ok\":true}");
    }

    #[test]
    fn content_preserves_a_bounded_failure_summary_even_for_large_runs() {
        let outcome = structured_content(
            json!({
                "failedStep":1,
                "steps":[{"data":"x".repeat(6000)},{"error":{"code":"timeout","message":"y".repeat(8000)}}],
            }),
            true,
        );
        let text = outcome["content"][0]["text"].as_str().unwrap();
        assert!(text.len() < 4096);
        let summary: Value = serde_json::from_str(text).unwrap();
        assert_eq!(summary["failedStep"], 1);
        assert_eq!(summary["error"]["code"], "timeout");
        assert!(summary["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with('y'));
        assert_eq!(summary["truncated"], true);
    }

    #[test]
    fn native_surface_requires_the_complete_health_contract() {
        let complete = json!({
            "backend":"native-bidi-v2",
            "surfaceGeneration":"native-contract-v3",
            "nativeCommandCount":61,
            "mcpToolCount":6,
            "toolCount":6,
        });
        assert!(health_has_native_surface(&complete));
        for field in [
            "backend",
            "surfaceGeneration",
            "nativeCommandCount",
            "mcpToolCount",
            "toolCount",
        ] {
            let mut mismatched = complete.clone();
            mismatched.as_object_mut().unwrap().remove(field);
            assert!(!health_has_native_surface(&mismatched), "{field}");
        }
        for field in ["mcpToolCount", "toolCount"] {
            let mut mismatched = complete.clone();
            mismatched[field] = json!(5);
            assert!(!health_has_native_surface(&mismatched), "{field}");
        }
    }

    #[test]
    fn unavailable_native_surface_fails_closed() {
        let response = process_message(
            false,
            &json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"tools/call",
                "params":{"name":"browser.command","arguments":{"command":"reload"}}
            }),
            SUPPORTED_VERSIONS,
        )
        .unwrap();
        assert_eq!(response["result"]["isError"], true);
        assert!(response["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("native-contract-v3"));
        let initialized = process_message(
            false,
            &json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":PROTOCOL_VERSION}}),
            SUPPORTED_VERSIONS,
        )
        .unwrap();
        assert_eq!(
            initialized["result"]["capabilities"]["tools"]["listChanged"],
            false
        );
        assert_eq!(
            initialized["result"]["agentfox"]["nativeSurfaceAvailable"],
            false
        );
        assert_eq!(initialized["result"]["agentfox"]["mcpToolCount"], 0);
        assert_eq!(initialized["result"]["agentfox"]["toolCount"], 0);
        assert_eq!(initialized["result"]["agentfox"]["nativeCommandCount"], 0);
        let discovered = process_message(
            false,
            &json!({"jsonrpc":"2.0","id":1,"method":"server/discover"}),
            SUPPORTED_VERSIONS,
        )
        .unwrap();
        assert_eq!(
            discovered["result"]["capabilities"]["tools"]["listChanged"],
            false
        );
        assert_eq!(
            discovered["result"]["agentfox"]["nativeSurfaceAvailable"],
            false
        );
        assert_eq!(discovered["result"]["agentfox"]["mcpToolCount"], 0);
        assert_eq!(discovered["result"]["agentfox"]["toolCount"], 0);
        assert_eq!(discovered["result"]["agentfox"]["nativeCommandCount"], 0);
        let listed = process_message(
            false,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            SUPPORTED_VERSIONS,
        )
        .unwrap();
        assert_eq!(listed["result"]["tools"], json!([]));
        assert_eq!(listed["result"]["agentfox"]["mcpToolCount"], 0);
        assert_eq!(listed["result"]["agentfox"]["toolCount"], 0);
        assert_eq!(listed["result"]["agentfox"]["nativeCommandCount"], 0);
        assert_eq!(
            listed["result"]["agentfox"]["nativeSurfaceAvailable"],
            false
        );
    }

    #[test]
    fn six_tools_and_schemas_come_from_canonical_registry() {
        let tools = tools_list(true);
        let tools = tools.as_array().unwrap();
        assert_eq!(tools.len(), 6);
        assert_eq!(
            tools_list(true),
            crate::capabilities::manifest()["mcpToolSchemas"]
        );
        let run = tools
            .iter()
            .find(|tool| tool["name"] == "browser.run")
            .unwrap();
        assert_eq!(run["inputSchema"]["properties"]["steps"]["minItems"], 1);
        assert_eq!(run["inputSchema"]["properties"]["steps"]["maxItems"], 64);
        let command = tools
            .iter()
            .find(|tool| tool["name"] == "browser.command")
            .unwrap();
        assert_eq!(
            command["inputSchema"]["properties"]["command"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            61
        );
        assert_eq!(tools_list(false), json!([]));
    }

    #[test]
    fn bundled_skill_is_a_readable_mcp_resource() {
        let listed = process_message(
            false,
            &json!({"jsonrpc":"2.0","id":1,"method":"resources/list","params":{}}),
            SUPPORTED_VERSIONS,
        )
        .unwrap();
        assert_eq!(
            listed["result"]["resources"][0]["uri"],
            crate::skill::AGENTFOX_SKILL_URI
        );
        let read = process_message(
            false,
            &json!({"jsonrpc":"2.0","id":2,"method":"resources/read","params":{"uri":crate::skill::AGENTFOX_SKILL_URI}}),
            SUPPORTED_VERSIONS,
        )
        .unwrap();
        let index: Value =
            serde_json::from_str(read["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(index["surface"], "mcp");
        assert_eq!(index["start"], "core");
        let core_uri = crate::skill::skill_uri(crate::skill::SkillSurface::Mcp, "core");
        let core = process_message(
            false,
            &json!({"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":core_uri}}),
            SUPPORTED_VERSIONS,
        )
        .unwrap();
        let core: Value =
            serde_json::from_str(core["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert!(core["text"].as_str().unwrap().contains("six MCP tools"));
        let unknown = process_message(
            false,
            &json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"agentfox://skill/missing"}}),
            SUPPORTED_VERSIONS,
        )
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32602);
    }

    #[test]
    fn image_reader_reports_cleanup_failure_after_a_successful_read() {
        let root = std::env::temp_dir().join(format!(
            "agentfox-mcp-image-cleanup-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(root.join("image.png"), b"png").unwrap();
        std::fs::set_permissions(
            root.join("image.png"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        let error = read_mcp_image_with(root.join("image.png").to_str().unwrap(), true, |_| {
            Err(std::io::Error::other("injected unlink failure"))
        })
        .unwrap_err();
        assert!(error.contains("temporary screenshot cleanup failed"));
        assert!(root.join("image.png").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn image_reader_cleans_only_implicit_outputs() {
        let root = std::env::temp_dir().join(format!(
            "agentfox-mcp-image-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let explicit = root.join("explicit.png");
        let temporary = root.join("temporary.png");
        std::fs::create_dir_all(&root).unwrap();
        for path in [&explicit, &temporary] {
            std::fs::write(path, b"png").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(
            read_mcp_image(explicit.to_str().unwrap(), false).unwrap(),
            "cG5n"
        );
        assert!(explicit.exists());
        assert_eq!(
            read_mcp_image(temporary.to_str().unwrap(), true).unwrap(),
            "cG5n"
        );
        assert!(!temporary.exists());
        assert!(read_mcp_image(temporary.to_str().unwrap(), true).is_err());
        std::fs::remove_file(explicit).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
