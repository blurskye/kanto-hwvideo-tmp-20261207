//! Navigable page schemes. Authorized browser work includes local development and
//! private network sites. Scheme validation does not pretend to be a network sandbox.
use url::Url;

pub(super) fn parse(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    (address == "about:blank" || (matches!(url.scheme(), "http" | "https") && url.has_host()))
        .then_some(url)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn web_addresses_include_local_development_and_private_sites() {
        let allowed = |address: &str| parse(address).is_some();
        assert_eq!(
            parse("https:example.com").unwrap().as_str(),
            "https://example.com/"
        );
        assert!(allowed("https://example.com/path?q=1"));
        assert!(allowed("http://8.8.8.8/"));
        assert!(allowed("about:blank"));
        assert!(!allowed("file:///etc/passwd"));
        assert!(!allowed("chrome://settings"));
        assert!(allowed("http://localhost:3000/"));
        assert!(allowed("http://printer.local/"));
        assert!(allowed("http://127.0.0.1:3000/"));
        assert!(allowed("http://10.1.2.3/"));
        assert!(allowed("http://192.168.1.1/"));
        assert!(allowed("http://100.64.0.1/"));
        assert!(allowed("https://[::1]/"));
        assert!(!allowed("not a url"));
    }
}
