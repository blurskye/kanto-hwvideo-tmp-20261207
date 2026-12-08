//! Single-range media requests shared by HTTP and the native WebView.

/// Returns the requested start and length, independent of the per-read limit.
pub fn byte_range(header: Option<&str>, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let (start, end) = match header {
        None => (0, total - 1),
        Some(value) => {
            let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
            if start.is_empty() {
                let suffix = end.parse::<u64>().ok()?;
                if suffix == 0 {
                    return None;
                }
                (total.saturating_sub(suffix), total - 1)
            } else {
                let start = start.parse::<u64>().ok()?;
                let end = if end.is_empty() {
                    total - 1
                } else {
                    end.parse::<u64>().ok()?.min(total - 1)
                };
                (start, end)
            }
        }
    };
    if start >= total || end < start {
        return None;
    }
    Some((start, end - start + 1))
}

pub fn encode_segment(value: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            result.push(b as char);
        } else {
            let _ = write!(result, "%{b:02X}");
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_include_suffix_seek_and_malformed_requests() {
        assert_eq!(byte_range(Some("bytes=0-1"), 500), Some((0, 2)));
        assert_eq!(byte_range(Some("bytes=400-"), 500), Some((400, 100)));
        assert_eq!(byte_range(Some("bytes=-50"), 500), Some((450, 50)));
        assert_eq!(byte_range(Some("bytes=0-"), u64::MAX), Some((0, u64::MAX)));
        for h in [
            "bytes=500-",
            "bytes=5-2",
            "bytes=-0",
            "bytes=1-2,4-5",
            "items=0-1",
        ] {
            assert_eq!(byte_range(Some(h), 500), None, "{h}");
        }
        assert_eq!(byte_range(None, 0), None);
        assert_eq!(encode_segment("a/b?c ü"), "a%2Fb%3Fc%20%C3%BC");
    }
}
