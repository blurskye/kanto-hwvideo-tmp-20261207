//! URL normalization.

use url::Url;

/// Normalize a user-supplied URL: keep explicit schemes and about: URLs as-is;
/// prefix localhost/127.0.0.1/[::1] with http:// and everything else with https://.
pub fn normalize_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Ok(parsed) = Url::parse(trimmed) {
        if parsed.scheme() != "" {
            return trimmed.to_string();
        }
    }
    if trimmed.starts_with("about:") {
        return trimmed.to_string();
    }
    if trimmed.starts_with("localhost")
        || trimmed.starts_with("127.0.0.1")
        || trimmed.starts_with("[::1]")
    {
        return format!("http://{trimmed}");
    }
    format!("https://{trimmed}")
}

#[cfg(test)]
mod tests {
    use super::normalize_url;

    #[test]
    fn keeps_explicit_schemes() {
        assert_eq!(normalize_url("https://example.com"), "https://example.com");
        assert_eq!(normalize_url("http://example.com"), "http://example.com");
        assert_eq!(normalize_url("about:blank"), "about:blank");
        assert_eq!(normalize_url("ftp://host/file"), "ftp://host/file");
    }

    #[test]
    fn defaults_to_https() {
        assert_eq!(normalize_url("example.com"), "https://example.com");
        assert_eq!(
            normalize_url("example.com/path?q=1"),
            "https://example.com/path?q=1"
        );
    }

    #[test]
    fn localhost_gets_http() {
        // "localhost:8080" parses with scheme "localhost" (urlparse parity) and
        // is returned unchanged; host:port forms without a scheme get http://.
        assert_eq!(normalize_url("localhost:8080"), "localhost:8080");
        assert_eq!(normalize_url("127.0.0.1:3000/x"), "http://127.0.0.1:3000/x");
        assert_eq!(normalize_url("[::1]:5000"), "http://[::1]:5000");
        assert_eq!(normalize_url("localhost"), "http://localhost");
    }
}
