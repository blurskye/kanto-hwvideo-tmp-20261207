use super::*;

#[test]
fn web_fetch_rejects_unsupported_encodings_instead_of_corrupting_text() {
    let url = Url::parse("https://example.com").unwrap();
    let convert = |body, content_type| super::convert(body, content_type, &url, || Ok(()));
    assert_eq!(
        convert("日本語 café".as_bytes(), "text/html; charset=\"utf-8\"").unwrap(),
        "日本語 café"
    );
    assert!(convert(&[0xcf, 0xf0], "text/html; charset=windows-1251").is_err());
    assert!(convert(&[0x82, 0xa0], "text/html").is_err());
    for metadata in [
        "<meta charset='shift_jis'>",
        "<meta http-equiv='Content-Type' content='text/html; charset=windows-1251'>",
    ] {
        let page = format!("{metadata}<p>日本語 café</p>");
        assert!(super::convert(page.as_bytes(), "text/html", &url, || Ok(())).is_err());
        assert_eq!(
            super::convert(page.as_bytes(), "text/html; charset=utf-8", &url, || Ok(())).unwrap(),
            "日本語 café"
        );
    }
    let page = "<meta name='description' content='example; charset=shift_jis'><meta charset='utf-8'><p>日本語 café</p>";
    assert_eq!(
        convert(page.as_bytes(), "text/html").unwrap(),
        "日本語 café"
    );
}

#[test]
fn web_fetch_public_addresses_only() {
    for address in [
        "0.0.0.0",
        "10.2.3.4",
        "100.64.0.1",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.1.1",
        "192.0.0.8",
        "192.0.2.1",
        "192.88.99.1",
        "198.18.0.1",
        "198.51.100.2",
        "203.0.113.2",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "64:ff9b::a00:1",
        "fc00::1",
        "fe80::1",
        "ff02::1",
        "2001:db8::1",
        "2002:7f00:1::1",
        "2001::1",
        "3fff::1",
    ] {
        assert!(!public_only(address.parse().unwrap()), "{address}");
    }
    for address in [
        "1.1.1.1",
        "8.8.8.8",
        "93.184.216.34",
        "2606:4700:4700::1111",
    ] {
        assert!(public_only(address.parse().unwrap()), "{address}");
    }
}

#[tokio::test]
async fn web_fetch_resolves_and_denies_private_and_invalid_urls() {
    for url in [
        "http://localhost/",
        "http://127.1/",
        "http://2130706433/",
        "http://[::ffff:127.0.0.1]/",
        "http://10.0.0.1/",
        "file:///etc/passwd",
        "http://user:secret@example.com/",
    ] {
        assert!(
            resolve(&Url::parse(url).unwrap(), public_only)
                .await
                .is_err(),
            "{url}"
        );
    }
}

#[test]
fn web_fetch_html_preserves_structure_links_code_and_entities() {
    let input = "<h2>Hi &amp; 世界</h2><p>Read <a href='/next?a=1&amp;b=2'>this</a>.</p><ul><li>one<li>two</ul><pre><code> a &lt; b\n  c()</code></pre><script>if (a < b) { bad(); }</script><style>x { bad: 1 }</style><p>end</p>";
    let output = html::text(
        input,
        &Url::parse("https://example.com/base").unwrap(),
        || Ok(()),
    )
    .unwrap()
    .0;
    assert_eq!(output, "## Hi & 世界\nRead this (https://example.com/next?a=1&b=2).\n- one\n- two\n```\n a < b\n  c()\n```\nend");
}

#[test]
fn web_fetch_html_uses_first_valid_base() {
    let url = Url::parse("https://example.com/page").unwrap();
    for (base, expected) in [
        ("<base href='/docs/'>", "https://example.com/docs/guide"),
        (
            "<base href='https://other.example/docs/'>",
            "https://other.example/docs/guide",
        ),
        (
            "<base href='http://['><base href='/docs/'>",
            "https://example.com/docs/guide",
        ),
        (
            "<base href='javascript:alert(1)'>",
            "https://example.com/guide",
        ),
        (
            "<base href='/docs/'><base href='/wrong/'>",
            "https://example.com/docs/guide",
        ),
    ] {
        let output = html::text(
            &format!("{base}<a href='guide'>Guide</a><a href='javascript:bad()'>Bad</a>"),
            &url,
            || Ok(()),
        )
        .unwrap()
        .0;
        assert_eq!(output, format!("Guide ({expected})Bad"));
    }
}

#[test]
fn web_fetch_html_expansion_is_bounded_with_an_explicit_error() {
    // Each empty link adds the page URL to the converted text: about 14 MB in total.
    let input = "<a href=''>x</a>".repeat(500_000);
    let error = html::text(
        &input,
        &Url::parse("https://example.com/base").unwrap(),
        || Ok(()),
    )
    .unwrap_err();
    assert!(error.to_string().contains("exceeds 10 MiB"), "{error}");
}

#[test]
fn selected_provider_fetch_replaces_web_fetch_only_for_that_provider() {
    use crate::tools::registry::default_web_tools;
    use kanto_contracts::tools::ToolPresentationKind;
    let mut replacing = 0;
    for adapter in crate::providers::adapters::all_provider_adapters() {
        let provider = adapter.spec().id;
        let exported = adapter.exported_tools();
        let fetches = exported
            .iter()
            .any(|tool| tool.presentation == ToolPresentationKind::Fetch);
        let offered: Vec<_> = exported.into_iter().map(|tool| (adapter, tool)).collect();
        replacing += usize::from(fetches);
        assert_eq!(
            default_web_tools(Some(provider), &offered).is_empty(),
            !fetches,
            "{provider}"
        );
        assert!(default_web_tools(None, &offered).is_empty(), "{provider}");
        assert!(
            default_web_tools(Some(provider), &[]).is_empty(),
            "{provider}"
        );
    }
    assert!(
        replacing >= 2,
        "providers with their own fetch tool: {replacing}"
    );
}

#[test]
fn provider_searches_stay_backends_and_only_selected_reader_is_offered() {
    use crate::tools::registry::default_web_tools;
    use kanto_contracts::tools::ToolPresentationKind;
    let offered: Vec<_> = crate::providers::adapters::all_provider_adapters()
        .into_iter()
        .flat_map(|adapter| {
            adapter
                .exported_tools()
                .into_iter()
                .map(move |tool| (adapter, tool))
        })
        .collect();
    let kind = |name: &str| {
        offered
            .iter()
            .find(|(_, tool)| tool.definition.name == name)
            .map(|(_, tool)| tool.presentation)
    };
    let fallback = default_web_tools(None, &offered);
    assert!(fallback.is_empty(), "{fallback:?}");
    let mut readers = 0;
    for (adapter, _) in &offered {
        let web = default_web_tools(Some(adapter.spec().id), &offered);
        assert_eq!(
            web.iter()
                .filter(|name| kind(name) == Some(ToolPresentationKind::Search))
                .count(),
            0,
            "{web:?}"
        );
        assert!(web.len() <= 1, "{web:?}");
        readers += usize::from(!web.is_empty());
    }
    assert!(readers > 0, "provider page readers remain available");
    assert!(default_web_tools(None, &[]).is_empty());
}

#[test]
fn web_fetch_is_allowed_with_write_access() {
    use crate::policy::access::{permits, tool_effect};
    use kanto_contracts::runs::access::AccessScope;
    assert!(!permits(AccessScope::ReadOnly, tool_effect("web_fetch")));
    assert!(permits(
        AccessScope::WorkspaceWrite,
        tool_effect("web_fetch")
    ));
    assert!(permits(AccessScope::FullAccess, tool_effect("web_fetch")));
}
