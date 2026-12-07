//! Captured tool catalogs are checked before a provider session serves them.
use crate::providers::ToolDefinition;
use anyhow::{ensure, Result};
use serde_json::Value;

/// No $ref network/file access: references can only resolve within this schema.
pub(crate) fn validate_schema(schema: &Value) -> Result<()> {
    jsonschema::validator_for(schema).map_err(|_| {
        anyhow::anyhow!("Captured tool schema is invalid or needs unsupported external references.")
    })?;
    Ok(())
}
pub(crate) fn validate_catalog<'a>(
    tools: impl IntoIterator<Item = &'a ToolDefinition>,
) -> Result<()> {
    let mut names = std::collections::BTreeSet::new();
    for tool in tools {
        crate::providers::validate_tool_name(&tool.name)?;
        ensure!(
            tool.parameters.is_object(),
            "Captured tool schema must be an object."
        );
        ensure!(
            !tool.name.is_empty()
                && tool.name.len() <= 128
                && tool
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                && names.insert(tool.name.as_str()),
            "Captured tool name is invalid or repeated."
        );
        ensure!(
            tool.parameters.is_object(),
            "Captured tool schema must be an object."
        );
        validate_schema(&tool.parameters)?;
    }
    Ok(())
}
