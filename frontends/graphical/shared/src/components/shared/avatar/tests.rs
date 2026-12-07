use super::*;

const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==";

/// Renders `fixture` once and returns its HTML.
fn render(fixture: fn() -> Element) -> String {
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

/// Counts avatar roots, not their `bot-avatar-picture` or `bot-avatar-working` parts.
fn avatars(html: &str) -> usize {
    html.matches("class=\"bot-avatar\"").count() + html.matches("class=\"bot-avatar ").count()
}

fn with_bots(rows: &[(&str, &str)]) -> AppState {
    let mut state = AppState::default();
    for (id, icon) in rows {
        state.bots.items.push(
            serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "icon": icon, "avatar_seed": "",
                "instructions": "", "agent_id": "", "provider": "", "model": "",
                "thinking_variant": "", "created_at": 0
            }))
            .unwrap(),
        );
    }
    state
}

#[test]
fn a_bot_is_its_picture_or_its_face() {
    let html = render(|| {
        let app = use_signal(|| {
            with_bots(&[
                ("a", "agent"),
                ("b", PNG),
                ("c", ""),
                ("d", "data:image/svg+xml;base64,AAAA"),
            ])
        });
        use_context_provider(|| app);
        rsx! {
            BotAvatar { id: "a", size: 44 }
            BotAvatar { id: "b", size: 44, working: true }
            BotAvatar { id: "c", size: 16 }
            BotAvatar { id: "d", size: 44, row: true, attention: true }
        }
    });
    assert_eq!(avatars(&html), 4, "{html}");
    assert_eq!(
        html.matches("class=\"bot-avatar-picture\"").count(),
        1,
        "{html}"
    );
    assert!(
        html.contains(&format!(
            "<span class=\"bot-avatar-picture\"><img src=\"{PNG}\""
        )),
        "{html}"
    );
    assert!(html.contains("bot-avatar-working"), "{html}");
    // Three faces: felt grain only where there is room for it (20px and up).
    assert_eq!(html.matches("<svg").count(), 3, "{html}");
    assert_eq!(html.matches("-felt\"").count(), 2, "{html}");
    // A row face rests looking away, its eyes a little smaller; needing you lifts them.
    assert!(
        html.contains("class=\"bot-avatar row still attention\""),
        "{html}"
    );
    assert!(html.contains("data-look=\"rest\""), "{html}");
    assert!(html.contains("scale(0.88, 0.88)"), "{html}");
}

#[test]
fn a_group_shows_every_face_and_one_set_of_typing_dots() {
    assert_eq!(cluster_share(1), 1.0);
    assert_eq!(cluster_share(2), 0.62);
    assert_eq!(cluster_share(4), 0.54);
    assert_eq!(
        cluster_spots(2, 0.62),
        ["left:0.0%;top:0.0%", "left:38.0%;top:38.0%"]
    );
    let html = render(|| {
        let app = use_signal(|| with_bots(&[("a", PNG), ("b", ""), ("c", "")]));
        use_context_provider(|| app);
        rsx! {
            BotCluster { ids: vec!["a".into(), "b".into(), "c".into()], size: 44, working: true }
            BotMark { bots: vec!["b".into()], size: 16 }
        }
    });
    assert!(
        html.contains("data-count=\"3\" style=\"--size:44px\""),
        "{html}"
    );
    assert_eq!(
        html.matches("class=\"bot-cluster-spot\"").count(),
        3,
        "{html}"
    );
    assert_eq!(html.matches("bot-avatar-working").count(), 1, "{html}");
    assert!(html.contains("class=\"bot-mark\" title=\"b\""), "{html}");
}
