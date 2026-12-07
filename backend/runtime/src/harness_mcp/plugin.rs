//! The prebuilt, bounded MCP tool pages a provider session sees.
use anyhow::{ensure, Result};
use kanto_contracts::providers::wire::ToolDefinition;
use serde_json::{json, Value};

// Leave room for the JSON-RPC envelope, maximum escaped request ID and cursor.
const PAGE_LIMIT: usize = super::http::RPC_FRAME_LIMIT - 1024;

pub(crate) fn pages(declared: &[ToolDefinition]) -> Result<Vec<Value>> {
    let mut pages = Vec::new();
    let mut tools = Vec::new();
    let mut size = 0;
    for definition in declared {
        let tool = json!({
            "name": definition.name,
            "description": definition.description,
            "inputSchema": definition.parameters,
        });
        let bytes = serde_json::to_vec(&tool)?.len() + 1;
        ensure!(
            bytes <= PAGE_LIMIT,
            "One MCP tool definition exceeds the protected frame bound."
        );
        if size + bytes > PAGE_LIMIT {
            let cursor = (pages.len() + 1).to_string();
            pages.push(json!({"tools":std::mem::take(&mut tools),"nextCursor":cursor}));
            size = 0;
        }
        size += bytes;
        tools.push(tool);
    }
    pages.push(json!({"tools":tools}));
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(name: &str) -> ToolDefinition {
        ToolDefinition {
            name: name.into(),
            description: "exact 雪\r\n".into(),
            parameters: json!({"type":"object","additionalProperties":false}),
        }
    }
    #[test]
    fn normal_features_keep_actual_schemas_and_delegation() {
        let catalog = pages(&[
            definition("file_read"),
            definition("todo_write"),
            definition("subagent_start"),
        ])
        .unwrap();
        let catalog = &catalog[0];
        assert_eq!(catalog["tools"].as_array().unwrap().len(), 3);
        assert_eq!(catalog["tools"][0]["description"], "exact 雪\r\n");
        assert_eq!(
            catalog["tools"][1]["inputSchema"],
            json!({"type":"object","additionalProperties":false})
        );
        assert_eq!(catalog["tools"][2]["name"], "subagent_start");
        use crate::providers::session::tools::validate_catalog;
        assert!(validate_catalog(&[definition("x"), definition("x")]).is_err());
        assert!(validate_catalog(&[definition("../unsafe")]).is_err());

        let large: Vec<_> = (0..6)
            .map(|i| ToolDefinition {
                description: "a".repeat(60 * 1024),
                ..definition(&format!("page_tool_{i}"))
            })
            .collect();
        let catalog = pages(&large).unwrap();
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[0]["nextCursor"], "1");
        assert!(catalog[1].get("nextCursor").is_none());
        for page in &catalog {
            assert!(serde_json::to_vec(page).unwrap().len() < super::super::http::RPC_FRAME_LIMIT);
        }
        let names: Vec<_> = catalog
            .iter()
            .flat_map(|page| page["tools"].as_array().unwrap())
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert!(names
            .iter()
            .copied()
            .eq(large.iter().map(|tool| tool.name.as_str())));
    }
}
