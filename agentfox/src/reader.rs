//! Direct HTTP text fetching for `read <url>`.

use std::time::Duration;

use serde_json::{json, Value};

use crate::url_tools::normalize_url;

/// Minimal HTML→text extraction with the same semantics as the Python
/// html.parser-based TextExtractor: skip script/style/noscript/svg content,
/// insert newlines around block elements, collapse runs of whitespace per
/// line, and drop empty lines.
pub struct TextExtractor {
    chunks: Vec<String>,
    skip_depth: usize,
}

const SKIP_TAGS: &[&str] = &["script", "style", "noscript", "svg"];
const BLOCK_TAGS: &[&str] = &[
    "p", "br", "div", "section", "article", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6",
];

impl TextExtractor {
    pub fn new() -> Self {
        Self {
            chunks: Vec::new(),
            skip_depth: 0,
        }
    }

    pub fn feed(&mut self, html: &str) {
        let bytes = html.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'<' {
                // Only treat as a tag when the next char can start one;
                // "< 2" inside script text must stay text.
                let next = bytes.get(i + 1).copied().unwrap_or(0);
                let looks_like_tag =
                    next.is_ascii_alphabetic() || next == b'/' || next == b'!' || next == b'?';
                if looks_like_tag && find_gt(bytes, i).is_some() {
                    let gt = find_gt(bytes, i).unwrap();
                    let tag_slice = &html[i + 1..gt];
                    let tag_slice = tag_slice.trim();
                    if let Some(rest) = tag_slice.strip_prefix('/') {
                        // end tag
                        let name = rest
                            .split(|c: char| c.is_whitespace() || c == '>')
                            .next()
                            .unwrap_or("")
                            .to_lowercase();
                        self.handle_end_tag(&name);
                    } else if let Some(rest) = tag_slice.strip_prefix('!') {
                        // comment or doctype — skip
                        let _ = rest;
                    } else {
                        let name = tag_slice
                            .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
                            .next()
                            .unwrap_or("")
                            .to_lowercase();
                        let self_closing = tag_slice.ends_with('/');
                        self.handle_start_tag(&name, self_closing);
                    }
                    i = gt + 1;
                    continue;
                }
            }
            // text run until next '<'; a '<' that is not a tag start is
            // literal text (e.g. "1 < 2" inside script content).
            let next_lt = bytes[i..]
                .iter()
                .position(|&b| b == b'<')
                .map(|p| i + p)
                .unwrap_or(bytes.len());
            if next_lt == i {
                if self.skip_depth == 0 {
                    self.chunks.push("<".to_string());
                }
                i += 1;
                continue;
            }
            let data = &html[i..next_lt];
            if self.skip_depth == 0 {
                self.chunks.push(decode_entities(data));
            }
            i = next_lt;
        }
    }

    fn handle_start_tag(&mut self, tag: &str, self_closing: bool) {
        if SKIP_TAGS.contains(&tag) {
            self.skip_depth += 1;
        }
        if !self_closing && BLOCK_TAGS.contains(&tag) {
            self.chunks.push("\n".into());
        }
    }

    fn handle_end_tag(&mut self, tag: &str) {
        if SKIP_TAGS.contains(&tag) && self.skip_depth > 0 {
            self.skip_depth -= 1;
        }
        if BLOCK_TAGS.contains(&tag) {
            self.chunks.push("\n".into());
        }
    }

    pub fn text(&self) -> String {
        let raw: String = self.chunks.concat();
        let mut out = String::new();
        for line in raw.split('\n') {
            let collapsed: String = collapse_whitespace(line);
            let trimmed = collapsed.trim();
            if !trimmed.is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(trimmed);
            }
        }
        out
    }
}

fn find_gt(bytes: &[u8], from: usize) -> Option<usize> {
    bytes[from + 1..]
        .iter()
        .position(|&b| b == b'>')
        .map(|p| from + 1 + p)
}

fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        if c == ' ' || c == '\t' {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        if let Some(semi) = after.find(';') {
            if semi <= 12 {
                let entity = &after[1..semi];
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some('\u{00a0}'),
                    _ => {
                        if let Some(num) = entity
                            .strip_prefix("#x")
                            .or_else(|| entity.strip_prefix("#X"))
                        {
                            u32::from_str_radix(num, 16).ok().and_then(char::from_u32)
                        } else if let Some(num) = entity.strip_prefix('#') {
                            num.parse::<u32>().ok().and_then(char::from_u32)
                        } else {
                            None
                        }
                    }
                };
                if let Some(c) = decoded {
                    out.push(c);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

/// Fetch a URL and return page text (or raw body).
pub async fn fetch_agent_text(url: &str, raw: bool, timeout_ms: u64) -> Result<Value, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(normalize_url(url))
        .header(
            "Accept",
            "text/markdown,text/plain,text/html;q=0.8,*/*;q=0.5",
        )
        .send()
        .await
        .map_err(|e| format!("fetch failed: {e}"))?;
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let final_url = response.url().to_string();
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("read failed: {e}"))?;
    let charset = charset_from_content_type(&content_type);
    let text = decode_lossy(&bytes, &charset);

    if raw || content_type.contains("markdown") || content_type.contains("text/plain") {
        return Ok(
            json!({"success": true, "source": final_url, "content_type": content_type, "text": text}),
        );
    }
    let mut extractor = TextExtractor::new();
    extractor.feed(&text);
    Ok(
        json!({"success": true, "source": final_url, "content_type": content_type, "text": extractor.text()}),
    )
}

fn charset_from_content_type(content_type: &str) -> String {
    let lower = content_type.to_lowercase();
    if let Some(pos) = lower.find("charset=") {
        let value = content_type[pos + 8..]
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    "utf-8".into()
}

fn decode_lossy(bytes: &[u8], charset: &str) -> String {
    match charset.to_lowercase().as_str() {
        "utf-8" | "utf8" => String::from_utf8_lossy(bytes).into_owned(),
        "iso-8859-1" | "latin1" | "latin-1" => bytes.iter().map(|&b| b as char).collect(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_text_from_html() {
        let html = r#"<html><head><title>X</title><style>.a{}</style></head>
            <body><script>var x=1;</script><h1>Hello</h1><p>World  <b>bold</b></p><div>Line1</div><ul><li>Item</li></ul></body></html>"#;
        let mut ex = TextExtractor::new();
        ex.feed(html);
        let text = ex.text();
        // title text is kept (html.parser parity)
        assert_eq!(text, "X\nHello\nWorld bold\nLine1\nItem");
    }

    #[test]
    fn skips_nested_scripts_and_svg() {
        let html = "<div>a<script>if (1 < 2) {}</script>b<svg><text>t</text></svg>c</div>";
        let mut ex = TextExtractor::new();
        ex.feed(html);
        // parity with the Python TextExtractor: script/svg content skipped,
        // no newline between a/b/c (script is not a block tag)
        assert_eq!(ex.text(), "abc");
    }

    #[test]
    fn decodes_entities() {
        let mut ex = TextExtractor::new();
        ex.feed("<p>AT&amp;T &lt;b&gt; &#65; &#x42; &nbsp;x</p>");
        assert_eq!(ex.text(), "AT&T <b> A B \u{00a0}x");
    }
}
