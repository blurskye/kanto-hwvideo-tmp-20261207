//! Claude-specific private directories, input blocks and SDK result metadata.
use anyhow::{ensure, Result};
use std::path::{Path, PathBuf};
use kanto_contracts::providers::wire::{ChatContentPart, ChatMessage, ChatRole};
use serde_json::{json, Value};

#[cfg(unix)]
pub(crate) fn private_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    ensure!(
        path.is_absolute(),
        "SDK private data directory must be absolute."
    );
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let mut ancestor = PathBuf::new();
    for component in path.components() {
        ensure!(
            matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            ),
            "SDK private data path is not canonical."
        );
        ancestor.push(component.as_os_str());
        ensure!(!std::fs::symlink_metadata(&ancestor)?.file_type().is_symlink(), "SDK private data path contains a symlink; no Claude login/configuration was inherited.");
    }
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "SDK data path is not a private directory."
    );
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}
pub(crate) fn sdk_environment(
    network: &crate::configuration::network::CapturedHttpClient,
) -> Result<Vec<(&'static str, String)>> {
    use crate::configuration::network::EffectiveEgress;
    ensure!(network.user_agent().and_then(|v| v.to_str().ok()) == Some(crate::configuration::network::user_agent::kanto_default().as_str()), "Claude SDK cannot apply Kanto's custom HTTP identity policy. Remove that override or use the direct Claude API provider.");
    match &network.plan().egress {
        EffectiveEgress::Direct => Ok(vec![]),
        EffectiveEgress::Ambient => {
            ensure!(["HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","http_proxy","https_proxy","all_proxy"].iter().all(|k| std::env::var_os(k).is_none()), "Claude SDK cannot safely inherit ambient proxy semantics. Configure explicit direct egress or use direct Claude API.");
            Ok(vec![])
        },
        EffectiveEgress::Proxy(_) => anyhow::bail!("Claude SDK cannot enforce Kanto's exact proxy/auth/bypass policy inside its internal requests. Use explicit direct egress or direct Claude API; no silent proxy bypass was attempted."),
    }
}

pub(crate) fn content(messages: &[ChatMessage]) -> Result<Value> {
    let mut blocks = Vec::new();
    for message in messages {
        if message.role == ChatRole::System {
            continue;
        }
        if !message.content.is_empty() {
            blocks.push(json!({"type":"text","text":format!("Kanto {role} message:\n{content}",role=message.role.as_str(),content=message.content)}));
        }
        for part in &message.content_parts {
            blocks.push(match part {
                ChatContentPart::VoiceInput { duration_ms, .. } => json!({"type":"text","text":format!("Voice message ({} ms); audio was not sent to this provider.",duration_ms)}),
                ChatContentPart::Text { text } => json!({"type":"text","text":text}),
                ChatContentPart::Image { media_type, data } => json!({"type":"image","source":{"type":"base64","media_type":media_type,"data":data}}),
                ChatContentPart::ImageUrl { .. } => anyhow::bail!("SDK attachment was not hydrated by the authorized attachment owner."),
            });
        }
        // Public history is portable. Provider-native payloads are deliberately
        // never serialized into the SDK's protected context.
        for call in &message.tool_calls {
            blocks.push(json!({"type":"text","text":format!("Prior Kanto tool request: {} {}",call.name,call.arguments)}));
        }
    }
    ensure!(
        !blocks.is_empty(),
        "Session input has no admitted public content."
    );
    Ok(Value::Array(blocks))
}

/// SDK counters are cumulative across the retained session. Missing counters
/// stay unknown, including when the preceding observation omitted a counter.
pub(crate) fn usage_delta(
    current: &Value,
    previous: Option<&Value>,
    observed_at: i64,
) -> Result<(kanto_contracts::providers::usage::reporting::Tokens, Vec<kanto_contracts::providers::usage::reporting::Cost>)> {
    use kanto_contracts::providers::usage::reporting::{Cost, CostBasis, Subset, Tokens};
    let delta = |key: &str| {
        current[key]
            .as_u64()?
            .checked_sub(match previous {
                Some(previous) => previous[key].as_u64()?,
                None => 0,
            })
            .and_then(crate::providers::usage_reporting::bounded_token_count)
    };
    let source = current["source"].as_str().unwrap_or("Claude Agent SDK result");
    let tokens = Tokens {
        input: delta("input_tokens"),
        output: delta("output_tokens"),
        cached_input: delta("cache_read_tokens"),
        cache_write: delta("cache_write_tokens"),
        cached_input_semantics: Subset::Additional,
        cache_write_semantics: Subset::Additional,
        source: source.into(),
        ..Default::default()
    };
    // Subtract rounded cumulative millionths, avoiding per-turn rounding drift.
    let cost = |value: &Value| -> Result<Option<u64>> {
        let Some(usd) = value["estimated_api_cost_usd_cumulative_session"].as_f64() else {
            return Ok(None);
        };
        ensure!(usd.is_finite() && (0.0..=1_000_000.0).contains(&usd), "Invalid SDK estimated cost.");
        Ok(Some((usd * 1_000_000.0).round() as u64))
    };
    let previous_cost = match previous {
        Some(previous) => cost(previous)?,
        None => Some(0),
    };
    let costs = cost(current)?.zip(previous_cost)
        .and_then(|(current, previous)| current.checked_sub(previous))
        .map(|millionths| Cost {
            millionths,
            currency: "USD".into(),
            basis: CostBasis::EstimatedApi,
            source: source.into(),
            price_version: Some(source.into()),
            priced_at: Some(observed_at),
        }).into_iter().collect();
    Ok((tokens, costs))
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    #[test]
    fn missing_or_decreasing_cumulative_measurements_stay_unknown() {
        let previous = json!({"input_tokens":100,"output_tokens":20});
        let current = json!({"input_tokens":90,"output_tokens":30,"cache_read_tokens":5,
            "estimated_api_cost_usd_cumulative_session":0.1});
        let (tokens, costs) = usage_delta(&current, Some(&previous), 1).unwrap();
        assert_eq!(tokens.input, None);
        assert_eq!(tokens.output, Some(10));
        assert_eq!(tokens.cached_input, None);
        assert_eq!(tokens.cache_write, None);
        assert!(costs.is_empty());
        let (tokens, costs) = usage_delta(&json!({}), None, 1).unwrap();
        assert_eq!(tokens.input, None);
        assert_eq!(tokens.output, None);
        assert!(costs.is_empty());
    }

    #[test]
    fn cost_deltas_preserve_cumulative_rounding_and_reject_invalid_values() {
        let first = json!({"estimated_api_cost_usd_cumulative_session":0.0000006});
        let second = json!({"estimated_api_cost_usd_cumulative_session":0.0000012});
        let (_, a) = usage_delta(&first, None, 1).unwrap();
        let (_, b) = usage_delta(&second, Some(&first), 2).unwrap();
        assert_eq!(a[0].millionths, 1);
        assert_eq!(b[0].millionths, 0);
        assert!(usage_delta(&json!({"estimated_api_cost_usd_cumulative_session":-1}), None, 1).is_err());
    }
}

pub(crate) fn result_metadata(prompt: usize, result: &crate::providers::session::SessionCompletion) -> Value {
    let (sdk, cli) = super::packaging::versions();
    json!({"source":format!("claude-agent-sdk/{sdk} result; CLI/{cli}"),"prompt":prompt,
        "sdk_turns_reported":result.turns,"terminal":result.code,"success":result.success,
        "input_tokens":result.input_tokens,"output_tokens":result.output_tokens,
        "cache_read_tokens":result.cache_read_tokens,"cache_write_tokens":result.cache_write_tokens,
        "estimated_api_cost_usd_cumulative_session":result.estimated_cost_usd,
        "accounting":"SDK aggregate result, not an HTTP request count or context occupancy; API-equivalent cost is an estimate, not a bill. max_turns resets per prompt; SDK budget/cost accumulates across the conversation."})
}
