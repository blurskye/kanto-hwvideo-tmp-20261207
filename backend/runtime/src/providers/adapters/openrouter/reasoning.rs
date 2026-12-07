//! OpenRouter's ordered, signed reasoning details. Encrypted data is replay-only.
use serde_json::Value;

pub(crate) fn valid(detail: &Value) -> bool {
    let field = match detail["type"].as_str() {
        Some("reasoning.text") => "text",
        Some("reasoning.summary") => "summary",
        Some("reasoning.encrypted") => "data",
        _ => return false,
    };
    detail[field].is_string()
        && ["id", "format", "signature"].iter().all(|key| {
            detail.get(*key).is_none_or(|v| v.is_null() || v.is_string())
        })
        && detail.get("index").is_none_or(|v| v.is_u64())
}

pub(crate) fn public_text(details: &Value) -> String {
    details.as_array().into_iter().flatten().filter_map(|detail| {
        match detail["type"].as_str() {
            Some("reasoning.text") => detail["text"].as_str(),
            Some("reasoning.summary") => detail["summary"].as_str(),
            _ => None,
        }
    }).collect()
}

/// Consecutive public fragments belong to the same logical block only when
/// their received identity agrees. Encrypted entries remain discrete and exact.
pub(crate) fn append(details: &mut Vec<Value>, detail: &Value) -> anyhow::Result<()> {
    anyhow::ensure!(valid(detail), "Unsupported native reasoning detail.");
    let field = match detail["type"].as_str() {
        Some("reasoning.text") => Some("text"),
        Some("reasoning.summary") => Some("summary"),
        _ => None,
    };
    if let (Some(last), Some(field)) = (details.last_mut(), field) {
        if last.as_object().zip(detail.as_object()).is_some_and(|(left, right)| {
            left.iter().all(|(key, value)| key == field || value.is_null() || right.get(key).is_none_or(|other| other.is_null() || other == value))
        }) {
            let fragment = detail[field].as_str().unwrap_or_default();
            if let Some(Value::String(text)) = last.get_mut(field) {
                text.push_str(fragment);
            } else {
                last[field] = Value::String(fragment.to_owned());
            }
            for (key, value) in detail.as_object().unwrap() {
                if key != field && last.get(key).is_none_or(Value::is_null) {
                    last[key] = value.clone();
                }
            }
            return Ok(());
        }
    }
    anyhow::ensure!(details.len() < 1024, "Native replay contains too many items.");
    details.push(detail.clone());
    Ok(())
}
