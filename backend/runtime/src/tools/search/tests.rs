use super::*;
use serde_json::json;

#[test]
fn query_bound_and_whole_words() {
    assert_eq!(
        Search::parse(&json!({"query": "A".repeat(256)}))
            .unwrap()
            .query,
        "a".repeat(256)
    );
    for accepted in ["雪".repeat(85), "İ".repeat(128), String::new()] {
        Search::parse(&json!({"query": accepted})).unwrap();
    }
    for invalid in [
        json!({}),
        json!({"query": 42}),
        json!({"query": "", "offset": -1}),
    ] {
        assert!(Search::parse(&invalid).is_err());
    }
    for oversized in ["a".repeat(257), "é".repeat(129)] {
        let args = json!({"query": oversized});
        assert_eq!(
            Search::parse(&args).unwrap_err().to_string(),
            "Tool-search query exceeds its bound."
        );
    }
    assert_eq!(
        words("Read_read FILE-file,雪2!"),
        ["read", "read", "file", "file", "雪2"]
    );
    let documents = vec![words("read file"), words("profile")];
    assert_eq!(
        bm25(&documents, "read file"),
        bm25(&documents, "Read read FILE file")
    );
}

fn request() -> crate::runs::context::AdmittedRunRequest {
    serde_json::from_value(json!({"chat_id":1,"prompt":"search","execution_principal":"owner"}))
        .unwrap()
}

fn tool(name: &str, description: &str) -> ToolDefinition {
    crate::tools::registry::tool(name, description, json!({"type":"object"}))
}

fn installed(
    name: &str,
    label: &str,
    description: Option<&str>,
    extension: bool,
) -> crate::tools::installed::BoundInstalledTool {
    let kind = if extension { "Extension" } else { "Mcp" };
    serde_json::from_value(json!({
        "definition": tool(name, "Tool"),
        "policy_key": name,
        "target": {kind: {"reference":{"id":label,"revision":1},"tool":"search"}},
        "source": format!("{label}: search"),
        "source_description": description,
    }))
    .unwrap()
}

#[test]
fn ranking_uses_whole_words_and_parameter_metadata() {
    let request = request();
    let mut parameter = tool("lookup", "Look up an entry");
    parameter.parameters = json!({"type":"object","properties":{
        "filename":{"type":"string","description":"Document location"},
        "options":{"type":"object","properties":{"recursive":{"type":"boolean"}}},
        "entries":{"type":"array","items":{"type":"object","properties":{"checksum":{"description":"Integrity digest"}}}},
        "choice":{"anyOf":[{"type":"object","properties":{"revision":{"description":"Version identifier"}}}]}
    }});
    let tools = vec![tool("profile", "User profiles"), parameter];
    assert!(ranked(&tools, &request, "file").is_empty());
    for query in [
        "filename",
        "location",
        "recursive",
        "checksum",
        "digest",
        "revision",
        "identifier",
    ] {
        assert_eq!(ranked(&tools, &request, query)[0].name, "lookup", "{query}");
    }
    assert!(ranked(&tools, &request, "missing").is_empty());
}

#[test]
fn exact_name_is_first_and_bm25_beats_name_order() {
    let request = request();
    let tools = vec![
        tool(
            "a_weak",
            "File plus unrelated words to dilute its relevance",
        ),
        tool("z_strong", "File file file file file"),
        tool(
            "file",
            "Exact identity with a long description about unrelated things",
        ),
    ];
    let names = ranked(&tools, &request, "file")
        .into_iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["file", "z_strong", "a_weak"]);
    assert_eq!(
        bm25(&[words("file file"), words("profile")], "file")[1],
        0.0
    );
    assert!(bm25(&[], "file").is_empty());
}

#[test]
fn captured_search_ranks_and_pages_without_returning_reserved_tools() {
    let request = request();
    let text_limit = 255 * 1024;
    let mut tools = vec![
        tool("a_weak", "File and many unrelated words"),
        tool("z_strong", "File file file"),
    ];
    tools.extend((0..8).map(|n| tool(&format!("other_{n}"), "File")));
    tools.push(tool("profile", "Profile"));
    tools.push(tool("exec", "Run a script"));
    tools.push(crate::tools::registry::tool_search_definition(""));
    let page = |offset, query| {
        let text = search_captured(&tools, offset, &request, query, false, text_limit).unwrap();
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };
    let first = page(0, "file");
    assert_eq!(first["total"], 10);
    assert_eq!(first["tools"].as_array().unwrap().len(), 8);
    assert_eq!(first["tools"][0]["name"], "z_strong");
    assert_eq!(first["next_offset"], 8);
    let second = page(8, "file");
    assert_eq!(second["tools"].as_array().unwrap().len(), 2);
    assert_eq!(second["next_offset"], serde_json::Value::Null);
    assert_eq!(page(0, "")["total"], 11);
    assert_eq!(page(0, "profile")["tools"][0]["name"], "profile");

    // A schema that cannot fit on any page gets a marker. The inner JSON
    // fits the other four definitions, but MCP text encoding fits only two.
    let mut oversized = tool("large_0", "Oversized schema");
    oversized.parameters["description"] = json!("x".repeat(text_limit));
    let description = "\\".repeat(27 * 1024);
    let mut large = vec![oversized];
    large.extend((1..5).map(|n| tool(&format!("large_{n}"), &description)));
    let mut offset = 0;
    for expected_names in [["large_1", "large_2"], ["large_3", "large_4"]] {
        let text = search_captured(&large, offset, &request, "", false, text_limit).unwrap();
        assert!(serde_json::to_vec(&text).unwrap().len() < text_limit);
        let page: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(page["total"], 5);
        let mut matches = page["tools"].as_array().unwrap().as_slice();
        if offset == 0 {
            assert_eq!(
                matches[0],
                json!({"name": "large_0", "schema_omitted": true})
            );
            matches = &matches[1..];
        }
        assert_eq!(matches.len(), expected_names.len());
        for (tool, expected_name) in matches.iter().zip(expected_names) {
            assert_eq!(tool["name"], expected_name);
            assert_eq!(tool["description"].as_str(), Some(description.as_str()));
        }
        if offset == 0 {
            assert_eq!(page["next_offset"], 3);
            offset = page["next_offset"].as_u64().unwrap() as usize;
        } else {
            assert!(page["next_offset"].is_null());
        }
    }
    tools.extend((0..25).map(|n| tool(&format!("extra_{n}"), "File")));
    let script_page = |offset| {
        let output = catalog_page(
            ranked(&tools, &request, ""),
            offset,
            MAX_MATCHES,
            super::super::namespaces::call_line,
        )
        .unwrap();
        serde_json::from_str::<serde_json::Value>(&output).unwrap()
    };
    let first = script_page(0);
    assert_eq!(first["total"], 36);
    assert_eq!(first["tools"].as_array().unwrap().len(), MAX_MATCHES);
    assert_eq!(first["next_offset"], MAX_MATCHES);
    let second = script_page(MAX_MATCHES);
    assert_eq!(second["tools"].as_array().unwrap().len(), 11);
    assert!(second["next_offset"].is_null());
}

#[test]
fn description_lists_only_deferred_sources_and_sdk_uses_the_same_list() {
    let mut request = request();
    request.installed_tools = vec![
        installed("mcp_one", "Project: server", None, false),
        installed("mcp_two", "Project: server", None, false),
        installed(
            "wasm_one",
            "Formatter",
            Some("Format code.\n Keep it readable."),
            true,
        ),
        installed("not_deferred", "Hidden", None, false),
    ];
    let mut deferred = request.installed_tools[..3]
        .iter()
        .map(|tool| tool.definition().clone())
        .collect::<Vec<_>>();
    deferred.extend([
        tool("glob", "Find files"),
        tool("grep", "Search files"),
        tool("list_workflows", "List workflows"),
    ]);
    let list = source_list(&request, &deferred);
    assert!(list.contains("MCP server: Project: server: 2 deferred tools"));
    assert!(list.contains("Extension: Formatter: Format code. Keep it readable."));
    assert!(list.contains("File search: 2 deferred tools"));
    assert!(list.contains("Workflows: 1 deferred tool"));
    assert!(!list.contains("Hidden"));
    assert!(!list.contains("Browser"));
    let definition = crate::tools::registry::tool_search_definition(&list);
    assert!(definition
        .description
        .starts_with("Find more tools. Only the common tools are loaded at first."));
    assert!(definition.description.ends_with(&list));
    assert_eq!(
        definition.parameters["properties"]["offset"]["type"],
        "integer"
    );
    assert!(source_list(&request, &[]).is_empty());
    assert_eq!(ranked(&deferred, &request, "formatter")[0].name, "wasm_one");
}

#[test]
fn source_list_is_bounded_in_count_and_line_length() {
    let mut request = request();
    for n in 0..MAX_SOURCES + 3 {
        request.installed_tools.push(installed(
            &format!("mcp_{n}"),
            &format!("{n:02} {}", "雪".repeat(300)),
            Some(&"Long description\n".repeat(100)),
            false,
        ));
    }
    let deferred = request
        .installed_tools
        .iter()
        .map(|tool| tool.definition().clone())
        .collect::<Vec<_>>();
    let list = source_list(&request, &deferred);
    assert_eq!(
        list.lines().filter(|line| line.starts_with("- ")).count(),
        MAX_SOURCES + 1
    );
    assert!(list.ends_with("- and 3 more"));
    assert!(list.lines().all(|line| line.chars().count() <= 246));
}

#[tokio::test]
async fn oversized_query_is_rejected_before_any_search() {
    let request = serde_json::from_value(
        json!({"chat_id":1,"prompt":"search","execution_principal":"owner"}),
    )
    .unwrap();
    let arguments = json!({"query":"word ".repeat(52)});
    for captured in [false, true] {
        let search = run(&request, &arguments, &[]);
        let result = if captured {
            scope_captured(std::sync::Arc::new(Vec::new()), 255 * 1024, search).await
        } else {
            search.await
        };
        assert_eq!(
            result.unwrap_err().to_string(),
            "Tool-search query exceeds its bound."
        );
    }
}
