//! AgentFox CLI output formatting.

use serde_json::Value;

pub fn json_dumps(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".into())
}

fn push_snapshot_elements(lines: &mut Vec<String>, elements: &[Value]) {
    for item in elements {
        if !item.is_object() {
            continue;
        }
        let ref_id = item.get("ref").and_then(Value::as_str).unwrap_or("");
        let role = item
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("element");
        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
        let mut attrs = Vec::new();
        if let Some(t) = item.get("type").and_then(Value::as_str) {
            attrs.push(format!("type={t:?}"));
        }
        if let Some(p) = item.get("placeholder").and_then(Value::as_str) {
            attrs.push(format!("placeholder={p:?}"));
        }
        if let Some(h) = item.get("href").and_then(Value::as_str) {
            attrs.push(format!("href={h:?}"));
        }
        if let Some(context) = item.get("context").and_then(Value::as_str) {
            attrs.push(format!("context={context:?}"));
        }
        let suffix = if attrs.is_empty() {
            String::new()
        } else {
            format!(" {}", attrs.join(" "))
        };
        let quote = if name.is_empty() {
            String::new()
        } else {
            format!(" \"{name}\"")
        };
        lines.push(format!("{ref_id} [{role}]{quote}{suffix}"));
    }
}

pub fn format_snapshot(snapshot: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    let title = snapshot
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let url = snapshot
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if !title.is_empty() {
        lines.push(format!("Page: {title}"));
    }
    if !url.is_empty() {
        lines.push(format!("URL: {url}"));
    }
    if !lines.is_empty() {
        lines.push(String::new());
    }
    if let Some(elements) = snapshot.get("elements").and_then(Value::as_array) {
        push_snapshot_elements(&mut lines, elements);
    }
    if let Some(frames) = snapshot.get("frames").and_then(Value::as_array) {
        for frame in frames {
            let context = frame.get("context").and_then(Value::as_str).unwrap_or("");
            let title = frame.get("title").and_then(Value::as_str).unwrap_or("");
            let url = frame.get("url").and_then(Value::as_str).unwrap_or("");
            let count = frame.get("actionableCount").and_then(Value::as_u64);
            lines.push(String::new());
            lines.push(format!(
                "Frame: {title} context={context} url={url}{}",
                count
                    .map(|value| format!(" actions={value}"))
                    .unwrap_or_default()
            ));
            lines.push(format!(
                "Switch path: {}",
                frame
                    .get("switch")
                    .and_then(Value::as_str)
                    .unwrap_or("frame top")
            ));
            if let Some(elements) = frame.get("elements").and_then(Value::as_array) {
                push_snapshot_elements(&mut lines, elements);
            }
        }
    }
    if let Some(elements) = snapshot
        .get("shadowElements")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    {
        lines.push(String::new());
        lines.push("Shadow roots:".into());
        push_snapshot_elements(&mut lines, elements);
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Format a command result payload the way the agentfox CLI prints it.
pub fn format_result(command: &str, payload: &Value) -> String {
    match command {
        "snapshot" => format_snapshot(payload),
        "events" | "tab-resource" => json_dumps(payload) + "\n",
        "read" => {
            let text = payload.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if text.is_empty() {
                String::new()
            } else {
                format!("{text}\n")
            }
        }
        "screenshot" => {
            if let Some(path) = payload.get("path").and_then(|v| v.as_str()) {
                return format!("Screenshot saved to {path}\n");
            }
            String::new()
        }
        "website-scroll-snapshot" => {
            let paths: Vec<String> = payload
                .get("paths")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| p.as_str())
                        .map(|s| s.to_string())
                        .collect()
                })
                .unwrap_or_else(|| {
                    payload
                        .get("path")
                        .and_then(|v| v.as_str())
                        .map(|s| vec![s.to_string()])
                        .unwrap_or_default()
                });
            let frame_count = payload
                .get("frame_count")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let frame_dir = payload
                .get("frame_dir")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let manifest = payload
                .get("manifest")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let overview = payload
                .get("overview")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let stop_reason = payload
                .get("stop_reason")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let mut lines = vec![format!(
                "Scroll snapshot saved to {} sheet(s) ({frame_count} frames)",
                paths.len()
            )];
            for path in &paths {
                lines.push(format!("  {path}"));
            }
            if let Some(overview) = overview {
                lines.push(format!("Single-image overview: {overview}"));
            }
            if let Some(manifest) = manifest {
                lines.push(format!("Manifest: {manifest}"));
            }
            if let Some(frame_dir) = frame_dir {
                lines.push(format!("Individual frames: {frame_dir}"));
            }
            if let Some(stop_reason) = stop_reason {
                lines.push(format!("Stopped: {stop_reason}"));
            }
            if let Some(warnings) = payload.get("asset_warnings").and_then(|v| v.as_object()) {
                if warnings
                    .get("has_warnings")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    let pending = warnings
                        .get("pending_frame_indices")
                        .and_then(|v| v.as_array())
                        .map(|a| a.len())
                        .unwrap_or(0);
                    let failed = warnings
                        .get("failed_media")
                        .and_then(|v| v.as_array())
                        .map(|a| a.len())
                        .unwrap_or(0);
                    lines.push(format!("WARNING: unresolved media/assets (pending frames: {pending}, failed media: {failed})"));
                }
            }
            format!("{}\n", lines.join("\n"))
        }
        "get" => match payload.get("value") {
            None => format!("{}\n", json_dumps(payload)),
            Some(Value::Null) => "null\n".into(),
            Some(Value::Object(_)) | Some(Value::Array(_)) => {
                format!(
                    "{}\n",
                    serde_json::to_string_pretty(payload.get("value").unwrap()).unwrap_or_default()
                )
            }
            Some(v) => match v.as_str() {
                Some(s) => format!("{s}\n"),
                None => format!("{v}\n"),
            },
        },
        "is" => {
            let value = payload
                .get("value")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            format!("{}\n", value.to_string().to_lowercase())
        }
        "session" => {
            format!(
                "{}\n",
                payload
                    .get("session")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
            )
        }
        "sessions" => {
            let sessions = payload.get("sessions").and_then(|v| v.as_array());
            let Some(sessions) = sessions else {
                return "\n".into();
            };
            let mut out = String::new();
            for item in sessions {
                if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                    out.push_str(id);
                    out.push('\n');
                }
            }
            out
        }
        "open" | "goto" | "navigate" => {
            if let Some(url) = payload.get("url").and_then(|v| v.as_str()) {
                return format!("{url}\n");
            }
            if let Some(message) = payload.get("message").and_then(|v| v.as_str()) {
                return format!("{message}\n");
            }
            "OK\n".into()
        }
        _ => {
            if let Some(message) = payload.get("message").and_then(|v| v.as_str()) {
                return format!("{message}\n");
            }
            if let Some(url) = payload.get("url").and_then(|v| v.as_str()) {
                return format!("{url}\n");
            }
            format!("{}\n", json_dumps(payload))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn snapshot_formatting() {
        let snap = json!({
            "title": "Example",
            "url": "https://example.com",
            "elements": [
                {"ref": "@e1", "role": "link", "name": "About", "href": "/about"},
                {"ref": "@e2", "role": "textbox", "name": "", "type": "email", "placeholder": "Email"}
            ]
        });
        let out = format_result("snapshot", &snap);
        assert!(out.contains("Page: Example"));
        assert!(out.contains("URL: https://example.com"));
        assert!(out.contains("@e1 [link] \"About\" href=\"/about\""));
        assert!(out.contains("@e2 [textbox] type=\"email\" placeholder=\"Email\""));
    }

    #[test]
    fn get_formatting() {
        assert_eq!(format_result("get", &json!({"value": "hello"})), "hello\n");
        assert_eq!(format_result("get", &json!({"value": null})), "null\n");
        assert_eq!(
            format_result(
                "get",
                &json!({"records":[{"request":"r1","bodies":{"request":"posted-body"}}]})
            ),
            "{\"records\":[{\"bodies\":{\"request\":\"posted-body\"},\"request\":\"r1\"}]}\n"
        );
        assert_eq!(format_result("is", &json!({"value": true})), "true\n");
        assert_eq!(format_result("is", &json!({"value": false})), "false\n");
        let obj = format_result("get", &json!({"value": {"a": 1}}));
        assert!(obj.contains("\"a\": 1"));
    }

    #[test]
    fn scroll_snapshot_formatting() {
        let result = json!({
            "paths": ["/tmp/out.png"],
            "frame_count": 3,
            "frame_dir": "/tmp/out-frames",
            "manifest": "/tmp/out-manifest.json",
            "overview": "/tmp/out-overview.jpg",
            "stop_reason": "document-scroll-boundary-after-8-tail-frames",
            "asset_warnings": {"has_warnings": false}
        });
        let out = format_result("website-scroll-snapshot", &result);
        assert!(out.contains("1 sheet(s) (3 frames)"));
        assert!(out.contains("/tmp/out.png"));
        assert!(out.contains("overview: /tmp/out-overview.jpg"));
    }
}
