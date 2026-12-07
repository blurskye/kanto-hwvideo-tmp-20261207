use super::panels::SettingsFeedback;
use crate::models::AppState;
use dioxus::prelude::*;

fn fixture(pending: bool) -> Element {
    crate::primitives::focus::provide();
    let app = use_signal(move || {
        let mut state = AppState::default();
        state.configuration_pending = pending;
        state.settings.error =
            Some("https://reader:private-token@example.test/?credential=private-token".into());
        state
    });
    rsx! { SettingsFeedback { app } }
}

#[test]
fn background_read_error_does_not_render_save_feedback() {
    for pending in [false, true] {
        let mut dom = VirtualDom::new_with_props(fixture, pending);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("role=\"status\"").count(), 0, "{html}");
        assert_eq!(html.matches("role=\"alert\"").count(), 0, "{html}");
        assert!(!html.contains("Updating machine settings"), "{html}");
        assert!(!html.contains("private-token"));
        assert!(!html.contains("example.test"));
    }
}
