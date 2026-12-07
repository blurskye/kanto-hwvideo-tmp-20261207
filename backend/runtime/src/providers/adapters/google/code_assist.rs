//! Shared Code Assist enrollment response handling.

use crate::providers::{data::AdapterClient, discovery::read_bounded_json, HeaderPair};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfferedTier {
    id: String,
    is_default: Option<bool>,
}

pub(super) fn offered_tier(load: &Value) -> anyhow::Result<String> {
    load.get("allowedTiers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| OfferedTier::deserialize(value).ok())
        .filter(|tier| !tier.id.trim().is_empty())
        .min_by_key(|tier| !tier.is_default.unwrap_or(false))
        .map(|tier| tier.id)
        .ok_or_else(|| anyhow::anyhow!("Code Assist returned no eligible subscription tier"))
}

pub(super) fn project_id(raw: &Value) -> Option<String> {
    ["cloudaicompanionProject", "projectId", "project"]
        .into_iter()
        .filter_map(|key| raw.get(key))
        .filter_map(|project| {
            project
                .as_str()
                .or_else(|| project.get("id").and_then(Value::as_str))
        })
        .map(str::trim)
        .find(|project| !project.is_empty())
        .map(str::to_owned)
}

pub(super) async fn wait_for_project(
    client: &AdapterClient,
    base: &str,
    headers: Vec<HeaderPair>,
    operation: Value,
    interval: Duration,
    timeout: Duration,
) -> anyhow::Result<String> {
    if let Some(project) = operation_project(&operation)? {
        return Ok(project);
    }
    let name = operation
        .get("name")
        .and_then(Value::as_str)
        .and_then(|name| name.strip_prefix("operations/"))
        .filter(|path| {
            path.split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && part.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
            })
        })
        .ok_or_else(|| anyhow::anyhow!("Code Assist returned an invalid onboarding operation"))?;
    let url = format!("{base}/operations/{name}");
    let headers = crate::providers::inference::headers_from_pairs(headers)?;
    tokio::time::timeout(timeout, async {
        loop {
            tokio::time::sleep(interval).await;
            let response = client
                .get(url.as_str())
                .headers(headers.clone())
                .send()
                .await?;
            let status = response.status();
            if !status.is_success() {
                anyhow::bail!("Code Assist onboarding poll returned HTTP {status}")
            }
            let operation = read_bounded_json(response).await?;
            if let Some(project) = operation_project(&operation)? {
                return Ok(project);
            }
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("Code Assist onboarding timed out"))?
}

fn operation_project(operation: &Value) -> anyhow::Result<Option<String>> {
    if operation.get("error").is_some_and(|error| !error.is_null()) {
        anyhow::bail!("Code Assist onboarding failed")
    }
    let done = operation.get("done").and_then(Value::as_bool);
    if done == Some(false) {
        return Ok(None);
    }
    let project = operation
        .get("response")
        .and_then(project_id)
        .or_else(|| project_id(operation));
    anyhow::ensure!(
        done != Some(true) || project.is_some(),
        "Code Assist onboarding returned no project"
    );
    Ok(project)
}
