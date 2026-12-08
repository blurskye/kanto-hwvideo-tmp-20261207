//! Bounded display records supplied by the tool adapter, not inferred by the UI.
use kanto_contracts::tools::{ToolSource, ToolSources};
use serde_json::Value;

pub(crate) const MAX_URL_BYTES: usize = 2048;

pub fn from_results(results: &[Value]) -> ToolSources {
    inline_preview(collect_results(results, 32).0)
}

pub(super) fn collect_results(results: &[Value], limit: usize) -> (ToolSources, Vec<&Value>) {
    let mut sources = ToolSources::default();
    let mut accepted = Vec::new();
    for result in results {
        let Some(record) = result.get("url").and_then(Value::as_str).and_then(|url| {
            source(
                url,
                result.get("title").and_then(Value::as_str),
                result.get("snippet").and_then(Value::as_str),
            )
        }) else {
            continue;
        };
        if sources.links.contains(&record) {
            continue;
        }
        if sources.links.len() == limit {
            sources.more = true;
            break;
        }
        sources.links.push(record);
        accepted.push(result);
    }
    (sources, accepted)
}

pub(super) fn inline_preview(mut sources: ToolSources) -> ToolSources {
    // The preview may omit records without changing the textual source list.
    while !sources.links.is_empty()
        && serde_json::to_vec(&sources).map_or(true, |json| json.len() > 10 * 1024)
    {
        sources.links.pop();
        sources.more = true;
    }
    sources
}

pub(crate) fn source(url: &str, title: Option<&str>, snippet: Option<&str>) -> Option<ToolSource> {
    http_url(url)?;
    Some(ToolSource {
        title: excerpt(title.unwrap_or(url), 256),
        url: url.to_owned(),
        excerpt: snippet
            .filter(|s| !s.trim().is_empty())
            .map(|s| excerpt(s, 320)),
    })
}

pub(crate) fn bounded_sources(records: impl IntoIterator<Item = ToolSource>) -> ToolSources {
    let mut sources = ToolSources::default();
    for record in records {
        if sources.links.contains(&record) {
            continue;
        }
        if sources.links.len() == 32 {
            sources.more = true;
            break;
        }
        sources.links.push(record);
        // Keep search metadata within the inline transcript budget, independently
        // of the size of the source response.
        if serde_json::to_vec(&sources).map_or(true, |json| json.len() > 10 * 1024) {
            sources.links.pop();
            sources.more = true;
            break;
        }
    }
    sources
}

pub(crate) fn http_url(raw: &str) -> Option<url::Url> {
    if raw.len() > MAX_URL_BYTES || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url)
}

fn excerpt(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut preview: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn sources_are_returned_records_not_urls_embedded_in_prose() {
        let sources = from_results(&[
            json!({"title":"<actual title>","url":"https://example.com/real","snippet":"See https://not-a-result.example"}),
            json!({"title":"<actual title>","url":"https://example.com/real","snippet":"See https://not-a-result.example"}),
            json!({"url":"javascript:alert(1)"}),
            json!({"url":"https://user:secret@example.com"}),
            json!({"snippet":"https://not-a-result.example"}),
        ]);
        assert_eq!(sources.links.len(), 1);
        assert_eq!(sources.links[0].url, "https://example.com/real");
        assert_eq!(sources.links[0].title, "<actual title>");
        assert!(!sources.more);
    }
    #[test]
    fn large_results_have_an_explicit_bounded_preview() {
        let results = (0..100).map(|n| json!({"title":"字".repeat(400),"url":format!("https://example.com/{n}"),"snippet":"文".repeat(1000)})).collect::<Vec<_>>();
        let sources = from_results(&results);
        assert!(sources.more);
        assert!(!sources.links.is_empty());
        assert!(serde_json::to_vec(&sources).unwrap().len() <= 10 * 1024);
        assert!(sources.links[0].excerpt.as_ref().unwrap().ends_with('…'));
    }
}
