//! `tool_search`: pages a tool catalog for exec or an MCP run, and loads a
//! deferred tool a model calls by name.
#[cfg(test)]
mod tests;
use crate::{credentials::CredentialCustody, resources::RuntimeHandles, storage::db::Database};
use kanto_contracts::providers::wire::ToolDefinition;
use serde::{Deserialize, Serialize};

const MAX_MATCHES: usize = 25;
const DEFINITION_PAGE_SIZE: usize = 8;
tokio::task_local! {
    static CAPTURED: (std::sync::Arc<Vec<ToolDefinition>>, usize);
}
/// The exact immutable catalog retained by an MCP run, never a fresh grant or
/// provider history.
pub(crate) fn scope_captured<T>(
    catalog: std::sync::Arc<Vec<ToolDefinition>>,
    text_limit: usize,
    future: impl std::future::Future<Output = T>,
) -> impl std::future::Future<Output = T> {
    CAPTURED.scope((catalog, text_limit), future)
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    #[serde(default)]
    offset: usize,
}

impl Search {
    fn parse(arguments: &serde_json::Value) -> anyhow::Result<Self> {
        let mut search = Self::deserialize(arguments)?;
        anyhow::ensure!(
            search.query.len() <= 256,
            "Tool-search query exceeds its bound."
        );
        search.query = search.query.to_lowercase();
        Ok(search)
    }
}
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn schema_search_text(schema: &serde_json::Value, text: &mut String) {
    if let Some(description) = schema["description"].as_str() {
        text.push(' ');
        text.push_str(description);
    }
    if let Some(properties) = schema["properties"].as_object() {
        for (name, property) in properties {
            text.push(' ');
            text.push_str(name);
            schema_search_text(property, text);
        }
    }
    if let Some(items) = schema.get("items") {
        schema_search_text(items, text);
    }
    if let Some(variants) = schema["anyOf"].as_array() {
        for variant in variants {
            schema_search_text(variant, text);
        }
    }
}

/// Standard BM25, with document frequency measured over the searchable catalog.
fn bm25(documents: &[Vec<String>], query: &str) -> Vec<f64> {
    let mut terms = words(query);
    terms.sort_unstable();
    terms.dedup();
    let count = documents.len() as f64;
    let average = documents.iter().map(Vec::len).sum::<usize>() as f64 / count.max(1.0);
    let mut scores = vec![0.0; documents.len()];
    for term in terms {
        let frequencies = documents
            .iter()
            .map(|document| document.iter().filter(|word| **word == term).count() as f64)
            .collect::<Vec<_>>();
        let frequency = frequencies.iter().filter(|&&n| n > 0.0).count() as f64;
        let idf = (1.0 + (count - frequency + 0.5) / (frequency + 0.5)).ln();
        for ((score, document), frequency) in scores.iter_mut().zip(documents).zip(frequencies) {
            if frequency > 0.0 {
                *score += idf * frequency * 2.2
                    / (frequency + 1.2 * (0.25 + 0.75 * document.len() as f64 / average));
            }
        }
    }
    scores
}

fn ranked<'a>(
    tools: &'a [ToolDefinition],
    request: &crate::runs::context::AdmittedRunRequest,
    query: &str,
) -> Vec<&'a ToolDefinition> {
    let tools = tools
        .iter()
        .filter(|tool| !matches!(tool.name.as_str(), "exec" | "tool_search"))
        .collect::<Vec<_>>();
    let documents = tools
        .iter()
        .map(|tool| {
            let mut text = format!(
                "{} {} {} {}",
                tool.name,
                tool.name.replace('_', " "),
                source(request, tool),
                tool.description
            );
            if let Some(method) = super::namespaces::METHODS
                .iter()
                .find(|m| m.tool == tool.name)
            {
                text.push_str(&format!(" {} {}", method.namespace, method.method));
            }
            schema_search_text(&tool.parameters, &mut text);
            words(&text)
        })
        .collect::<Vec<_>>();
    let mut matches = tools
        .into_iter()
        .zip(bm25(&documents, query))
        .filter(|(tool, score)| {
            query.trim().is_empty() || *score > 0.0 || tool.name.to_lowercase() == query
        })
        .collect::<Vec<_>>();
    matches.sort_by(|(a, a_score), (b, b_score)| {
        (a.name.to_lowercase() != query)
            .cmp(&(b.name.to_lowercase() != query))
            .then_with(|| b_score.total_cmp(a_score))
            .then_with(|| a.name.cmp(&b.name))
    });
    matches.into_iter().map(|(tool, _)| tool).collect()
}
pub(crate) fn captured_definition(
    mode: kanto_contracts::configuration::Codemode,
) -> ToolDefinition {
    use kanto_contracts::configuration::Codemode;
    let description = match mode {
        Codemode::Off => "Find tools in this session's fixed list. Returns schemas (or schema_omitted for oversized definitions) and next_offset for more matches. All matches are already available.",
        Codemode::On => "Find tools in this session's fixed catalog. Returns schemas (or schema_omitted for oversized definitions) and next_offset for more matches. Use exec for tools not listed directly.",
        Codemode::Only => "Find tools available inside exec. Returns up to 25 matching call signatures and next_offset for more matches.",
    };
    super::registry::tool(
        "tool_search",
        description,
        serde_json::json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "maxLength": 256},
                "offset": {"type": "integer", "minimum": 0, "default": 0}
            },
            "required": ["query"],
            "additionalProperties": false
        }),
    )
}

fn search_captured(
    tools: &[ToolDefinition],
    offset: usize,
    request: &crate::runs::context::AdmittedRunRequest,
    query: &str,
    in_script: bool,
    text_limit: usize,
) -> anyhow::Result<String> {
    use serde_json::json;
    let matching = ranked(tools, request, query);
    if in_script {
        return catalog_page(matching, offset, MAX_MATCHES, super::namespaces::call_line);
    }
    let total = matching.len();
    // The page is JSON inside an MCP text block, so count the second layer of
    // escaping too. Reserve space for the page fields, counts, and text quotes.
    const PAGE_OVERHEAD: usize = 128;
    let entry_bytes = |entry: &serde_json::Value| -> serde_json::Result<usize> {
        // Exclude the two string quotes and leave a byte for a comma.
        Ok(serde_json::to_vec(&serde_json::to_string(entry)?)?.len() - 1)
    };
    let mut bytes = PAGE_OVERHEAD;
    let mut page = Vec::new();
    for tool in matching.into_iter().skip(offset).take(DEFINITION_PAGE_SIZE) {
        let mut entry = serde_json::to_value(tool)?;
        let mut size = entry_bytes(&entry)?;
        if PAGE_OVERHEAD + size >= text_limit {
            entry = json!({"name": tool.name, "schema_omitted": true});
            size = entry_bytes(&entry)?;
        }
        if bytes + size >= text_limit {
            break;
        }
        bytes += size;
        page.push(entry);
    }
    let next = offset.saturating_add(page.len());
    Ok(serde_json::to_string(&json!({
        "tools": page,
        "total": total,
        "next_offset": (next < total).then_some(next),
    }))?)
}

fn catalog_page<'a, T: Serialize>(
    matching: Vec<&'a ToolDefinition>,
    offset: usize,
    size: usize,
    render: impl FnMut(&'a ToolDefinition) -> T,
) -> anyhow::Result<String> {
    let total = matching.len();
    let tools: Vec<_> = matching
        .into_iter()
        .skip(offset)
        .take(size)
        .map(render)
        .collect();
    let next = offset.saturating_add(tools.len());
    Ok(serde_json::to_string(&serde_json::json!({
        "tools": tools,
        "total": total,
        "next_offset": (next < total).then_some(next),
    }))?)
}

pub(crate) async fn run(
    request: &crate::runs::context::AdmittedRunRequest,
    arguments: &serde_json::Value,
    declared: &[ToolDefinition],
) -> anyhow::Result<String> {
    let Search { query, offset } = Search::parse(arguments)?;
    let script = super::codemode::inner();
    if let Ok((catalog, text_limit)) = CAPTURED.try_with(Clone::clone) {
        return search_captured(&catalog, offset, request, &query, script, text_limit);
    }
    // A native chat's tool list is fixed, so there is no top-level search that
    // loads tools. Nested dispatch receives the exact catalog exec can call.
    anyhow::ensure!(script, "Tool was not declared for this run.");
    catalog_page(
        ranked(declared, request, &query),
        offset,
        MAX_MATCHES,
        super::namespaces::call_line,
    )
}

/// A model that calls a deferred tool by name, without searching first, gets
/// the call; the tool is then loaded for the rest of the chat. The call still
/// passes the same checks as any other.
pub(crate) async fn load_on_call(
    database: &Database,
    credentials: &CredentialCustody,
    handles: &RuntimeHandles,
    request: &crate::runs::context::AdmittedRunRequest,
    chat_id: i64,
    name: &str,
) -> anyhow::Result<bool> {
    let deferred = crate::tools::registry::declared_tools(
        database,
        credentials,
        &handles.provider_operations,
        request,
    )
    .await?
    .deferred;
    if !deferred.iter().any(|tool| tool.name == name) {
        return Ok(false);
    }
    if chat_id > 0 {
        crate::storage::db::queries::conversations::chat_tools::load_tools(
            database,
            chat_id,
            &[name.to_owned()],
        )
        .await?;
    }
    Ok(true)
}

const MAX_SOURCES: usize = 12;

fn short_line(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = line.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

pub(super) fn source_description_preview(text: &str) -> Option<String> {
    let preview = short_line(text, 160);
    (!preview.is_empty()).then_some(preview)
}

/// Describe only sources with tools deferred in this run, after policy filtering.
pub(crate) fn source_list(
    request: &crate::runs::context::AdmittedRunRequest,
    deferred: &[ToolDefinition],
) -> String {
    let mut sources = std::collections::BTreeMap::<_, (String, Option<&str>, usize)>::new();
    let source_descriptions: std::collections::BTreeMap<_, _> = request
        .installed_tools
        .iter()
        .filter_map(|tool| {
            let (key, _, description) = tool.discovery_source();
            Some((key, description?))
        })
        .collect();
    for tool in deferred {
        let (key, name, description) = if let Some(installed) = request
            .installed_tools
            .iter()
            .find(|installed| installed.definition().name == tool.name)
        {
            let ((kind, id), name, _) = installed.discovery_source();
            (
                (kind.to_owned(), id.to_owned()),
                format!("{kind}: {name}"),
                source_descriptions.get(&(kind, id)).copied(),
            )
        } else {
            let group = match tool.name.as_str() {
                "glob" | "grep" => "File search",
                "web_fetch" => "Web fetch",
                "browser" => "Browser",
                "generate_media" => "Media",
                "subagent_list" | "subagent_stop" | "subagent_message" => "Workers",
                "list_workflows" | "load_workflow" | "save_workflow" | "start_workflow" => {
                    "Workflows"
                }
                "list_projects" | "create_project" | "project_list" | "project_open"
                | "project_diff" => "Projects",
                "create_task" => "Tasks",
                _ => tool
                    .name
                    .split_once("__")
                    .map_or("Built-in tools", |(provider, _)| provider),
            };
            (
                ("Tools".to_owned(), group.to_owned()),
                group.to_owned(),
                None,
            )
        };
        let entry = sources.entry(key).or_insert((name, description, 0));
        entry.2 += 1;
    }
    if sources.is_empty() {
        return String::new();
    }
    let mut lines = vec!["\n\nYou have access to tools from the following sources:".to_owned()];
    for (name, description, count) in sources.values().take(MAX_SOURCES) {
        let summary = description
            .and_then(source_description_preview)
            .unwrap_or_else(|| {
                format!(
                    "{count} deferred tool{}",
                    if *count == 1 { "" } else { "s" }
                )
            });
        lines.push(format!("- {}: {summary}", short_line(name, 80)));
    }
    if sources.len() > MAX_SOURCES {
        lines.push(format!("- and {} more", sources.len() - MAX_SOURCES));
    }
    lines.join("\n")
}

/// The MCP server or extension an installed tool comes from.
fn source<'a>(
    request: &'a crate::runs::context::AdmittedRunRequest,
    tool: &ToolDefinition,
) -> &'a str {
    request
        .installed_tools
        .iter()
        .find(|installed| installed.definition().name == tool.name)
        .map_or("", |installed| installed.source())
}
