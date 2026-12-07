use super::super::{ProviderExportedTool, ToolDefinition};
use kanto_contracts::tools::ToolPresentationKind;
use serde_json::{json, Value};

use super::super::{ExportedToolContext, ExportedToolDiscovery, ExportedToolResult};

const SERVICES: &[Service] = &[
    Service {
        id: "web_search",
        endpoint: "https://api.z.ai/api/mcp/web_search_prime/mcp",
        tools: &[Tool {
            remote_name: "webSearchPrime",
            public_name: "zai__web_search",
            label: "Z.AI web search",
            presentation: ToolPresentationKind::Search,
        }],
    },
    Service {
        id: "web_reader",
        endpoint: "https://api.z.ai/api/mcp/web_reader/mcp",
        tools: &[Tool {
            remote_name: "webReader",
            public_name: "zai__web_reader",
            label: "Z.AI web reader",
            presentation: ToolPresentationKind::Fetch,
        }],
    },
    Service {
        id: "zread",
        endpoint: "https://api.z.ai/api/mcp/zread/mcp",
        tools: &[
            Tool {
                remote_name: "search_doc",
                public_name: "zai__zread_search_doc",
                label: "Z.AI repository documentation search",
                presentation: ToolPresentationKind::Search,
            },
            Tool {
                remote_name: "get_repo_structure",
                public_name: "zai__zread_repo_structure",
                label: "Z.AI repository structure",
                presentation: ToolPresentationKind::List,
            },
            Tool {
                remote_name: "read_file",
                public_name: "zai__zread_file",
                label: "Z.AI repository file reader",
                presentation: ToolPresentationKind::Fetch,
            },
        ],
    },
];

#[derive(Clone, Copy)]
struct Service {
    id: &'static str,
    endpoint: &'static str,
    tools: &'static [Tool],
}

struct Tool {
    remote_name: &'static str,
    public_name: &'static str,
    label: &'static str,
    presentation: ToolPresentationKind,
}

pub(super) async fn discover(
    client: &crate::providers::data::AdapterClient,
    credential: &str,
    deadline: tokio::time::Instant,
) -> anyhow::Result<ExportedToolDiscovery> {
    let mut discovery = ExportedToolDiscovery::default();
    let mut failures = Vec::new();
    for service in SERVICES {
        if tokio::time::Instant::now() >= deadline {
            discovery.timed_out = true;
            failures.push("Discovery timed out.".to_owned());
            break;
        }
        match tokio::time::timeout_at(deadline, discover_service(client, credential, *service))
            .await
        {
            Ok(Ok(mut discovered)) => discovery.tools.append(&mut discovered),
            Ok(Err(error)) => failures.push(format!("{}: {error}", service.id)),
            Err(_) => {
                discovery.timed_out = true;
                failures.push(format!("{}: discovery timed out", service.id));
                break;
            }
        }
    }
    if discovery.tools.is_empty() && !failures.is_empty() {
        anyhow::bail!("Z.AI tool discovery failed ({})", failures.join("; "))
    }
    Ok(discovery)
}

pub(super) async fn execute(
    client: &crate::providers::data::AdapterClient,
    tool_name: &str,
    arguments: &Value,
    _context: ExportedToolContext,
    credential: &str,
) -> anyhow::Result<ExportedToolResult> {
    client.finish_authentication();
    if let Some((service, remote_name)) = remote_tool(tool_name) {
        let capture = client
            .capture()
            .ok_or_else(|| anyhow::anyhow!("Provider MCP transport capture is unavailable."))?;
        anyhow::ensure!(
            capture.refuses_redirects(),
            "Provider MCP requires the known no-redirect transport constructor."
        );
        let mut session = crate::integrations::mcp::streamable_http::Session::connect_captured(
            capture,
            service.endpoint,
            credential,
            client,
        )
        .await?;
        let result = session.call_tool(remote_name, arguments).await?;
        let failed = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if failed {
            // Provider failures may echo the protected request credential.
            anyhow::bail!("Z.AI tool `{tool_name}` failed.")
        }
        let sources = (service.id == "web_search").then(|| search_sources(&result));
        return Ok(ExportedToolResult {
            ok: true,
            sources,
            output: crate::integrations::mcp::stringify_mcp_response(result),
            updated_credential: None,
        }
        .redact_credential(credential));
    }
    anyhow::bail!("Z.AI tool `{tool_name}` is not available")
}

fn search_sources(response: &Value) -> kanto_contracts::tools::ToolSources {
    use crate::providers::tool_sources::{bounded_sources, source};
    use kanto_contracts::tools::ToolSource;

    fn records(value: &Value) -> impl Iterator<Item = ToolSource> + '_ {
        value
            .as_array()
            .or_else(|| value.get("search_result").and_then(Value::as_array))
            .into_iter()
            .flatten()
            .filter_map(|record| {
                source(
                    record
                        .get("url")
                        .and_then(Value::as_str)
                        .or_else(|| record.get("link").and_then(Value::as_str))?,
                    record.get("title").and_then(Value::as_str),
                    record
                        .get("content")
                        .and_then(Value::as_str)
                        .or_else(|| record.get("snippet").and_then(Value::as_str)),
                )
            })
    }

    if let Some(value) = response.get("structuredContent") {
        let sources = bounded_sources(records(value));
        if !sources.links.is_empty() {
            return sources;
        }
    }
    let mut sources = Vec::new();
    for item in response["content"].as_array().into_iter().flatten() {
        let Some(value) = item["text"]
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        else {
            continue;
        };
        sources.extend(records(&value).take(33 - sources.len()));
        if sources.len() == 33 {
            break;
        }
    }
    bounded_sources(sources)
}

async fn discover_service(
    client: &crate::providers::data::AdapterClient,
    credential: &str,
    service: Service,
) -> anyhow::Result<Vec<ProviderExportedTool>> {
    let capture = client
        .capture()
        .ok_or_else(|| anyhow::anyhow!("Provider MCP transport capture is unavailable."))?;
    anyhow::ensure!(
        capture.refuses_redirects(),
        "Provider MCP requires the known no-redirect transport constructor."
    );
    let mut session = crate::integrations::mcp::streamable_http::Session::connect_captured(
        capture,
        service.endpoint,
        credential,
        client,
    )
    .await?;
    Ok(session
        .list_tools()
        .await?
        .into_iter()
        .filter_map(|tool| normalize_tool(service, tool))
        .collect())
}

fn normalize_tool(
    service: Service,
    tool: crate::integrations::mcp::ListedTool,
) -> Option<ProviderExportedTool> {
    let spec = service
        .tools
        .iter()
        .find(|spec| spec.remote_name == tool.name)?;
    let description = if tool.description.is_empty() {
        "Z.AI Coding Plan MCP tool".to_owned()
    } else {
        tool.description
    };
    Some(ProviderExportedTool {
        definition: ToolDefinition {
            name: spec.public_name.to_owned(),
            description,
            parameters: tool.input_schema,
        },
        label: spec.label.to_owned(),
        presentation: spec.presentation,
        cancellation: kanto_contracts::tools::ToolCancellation::Settle,
        experimental: false,
    })
}

fn remote_tool(public_name: &str) -> Option<(Service, &'static str)> {
    SERVICES.iter().copied().find_map(|service| {
        let tool = service
            .tools
            .iter()
            .find(|tool| tool.public_name == public_name)?;
        Some((service, tool.remote_name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn listed_tool(name: &str, description: &str) -> crate::integrations::mcp::ListedTool {
        crate::integrations::mcp::ListedTool {
            name: name.into(),
            description: description.into(),
            input_schema: serde_json::json!({"type":"object"}),
        }
    }

    #[test]
    fn maps_only_verified_zai_mcp_tools() {
        let service = SERVICES[0];
        let tool = normalize_tool(service, listed_tool("webSearchPrime", "Search")).unwrap();
        assert_eq!(tool.definition.name, "zai__web_search");
        assert!(normalize_tool(service, listed_tool("unknown", "")).is_none());

        let malformed = vec![json!({"link": 7}); 8];
        let sources = search_sources(&json!({"content": [
            {"text": json!({"search_result": malformed}).to_string()},
            {"text": json!({"search_result": [
                {"title": "One", "link": "https://example.com/one"}
            ]}).to_string()},
            {"text": json!([{"title": "Two", "link": "https://example.com/two"}]).to_string()}
        ]}));
        assert_eq!(sources.links.len(), 2);
        assert_eq!(sources.links[0].url, "https://example.com/one");
        assert_eq!(sources.links[1].url, "https://example.com/two");
    }

    /// A discovered web_reader is the provider's own fetch tool, so it must
    /// suppress the native web_fetch just like a static one would.
    #[test]
    fn discovered_web_reader_suppresses_native_fetch() {
        use crate::providers::adapter::ProviderAdapter;
        use crate::tools::registry::default_web_tools;
        let adapter: &dyn ProviderAdapter = &super::super::ADAPTER;
        let (service, remote) = remote_tool("zai__web_reader").unwrap();
        let discovered = normalize_tool(service, listed_tool(remote, "Read a web page")).unwrap();
        assert_eq!(
            discovered.presentation,
            kanto_contracts::tools::ToolPresentationKind::Fetch
        );
        let offered = [(adapter, discovered)];
        assert_eq!(
            default_web_tools(Some(adapter.spec().id), &offered),
            ["zai__web_reader"]
        );
        assert!(default_web_tools(Some("no-such-provider"), &offered).is_empty());
        let (service, remote) = remote_tool("zai__zread_file").unwrap();
        let repository_reader = normalize_tool(service, listed_tool(remote, "")).unwrap();
        assert!(
            default_web_tools(Some(adapter.spec().id), &[(adapter, repository_reader)])
                .is_empty()
        );
    }

    #[test]
    fn maps_public_names_back_to_provider_tools() {
        let (service, remote) = remote_tool("zai__zread_file").unwrap();
        assert_eq!(service.id, "zread");
        assert_eq!(remote, "read_file");
    }
}
