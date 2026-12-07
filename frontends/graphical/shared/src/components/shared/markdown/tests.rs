use super::*;

fn markdown(content: String) -> Element {
    render(&content)
}

#[test]
fn markdown_images_never_fetch_before_explicit_load() {
    for url in [
        "https://images.example.test/private?text=secret",
        "http://images.example.test/photo.png",
    ] {
        let mut dom = VirtualDom::new_with_props(markdown, format!("![Example]({url})"));
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(!html.contains("<img"), "{html}");
        assert!(!html.contains("src="), "{html}");
        assert!(html.contains("Example"), "{html}");
        assert!(html.contains("Load external image"), "{html}");
        assert!(html.contains("Loading this image contacts"), "{html}");
    }
}

#[test]
fn markdown_images_reject_dangerous_and_implicit_schemes() {
    for url in [
        "javascript:alert(1)",
        "data:image/svg+xml;base64,PHN2Zz4=",
        "file:///etc/passwd",
        "//images.example.test/tracker.png",
        "/api/private/image",
        "https://user:password@images.example.test/tracker.png",
        "https://images.example.test\\@other.example.test/tracker.png",
    ] {
        let mut dom = VirtualDom::new_with_props(markdown, format!("![Example](<{url}>)"));
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(!html.contains("<img"), "{url}: {html}");
        assert!(!html.contains("src="), "{url}: {html}");
        assert!(!html.contains("Load external image"), "{url}: {html}");
        assert!(html.contains("image unavailable"), "{url}: {html}");
    }
}
