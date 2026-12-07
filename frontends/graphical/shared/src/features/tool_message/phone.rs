//! Phone code actions use the captured source, never a fresh file read.
use super::*;

#[component]
pub(super) fn FileActions(
    content: String,
    path: String,
    #[props(default)] can_expand: bool,
    #[props(default)] expanded: bool,
    #[props(default)] on_toggle: EventHandler<()>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut trigger = use_signal(|| None::<MountedEvent>);
    let mut close = move |_: ()| {
        open.set(false);
        if let Some(node) = trigger() {
            spawn(async move {
                let _ = node.set_focus(true).await;
            });
        }
    };
    crate::features::back::use_back_handler(move || {
        if !open() {
            return false;
        }
        close(());
        true
    });
    // Captured edits carry a relative path, not the directory it was resolved in.
    let filename = path.rsplit(['/', '\\']).next().unwrap_or(&path);
    rsx! {
        Div { class: "phone-file-actions hidden",
            Button { class: "phone-file-actions-trigger", aria_label: "Code actions", aria_haspopup: "dialog", aria_expanded: open(),
                onmounted: move |node| trigger.set(Some(node)), onclick: move |_| open.set(true),
                svg { view_box: "0 0 24 24", width: "20", height: "20", fill: "currentColor", "aria-hidden": "true",
                    circle { cx: "5", cy: "12", r: "1.5" } circle { cx: "12", cy: "12", r: "1.5" } circle { cx: "19", cy: "12", r: "1.5" }
                }
            }
            if open() {
                Div { class: "phone-code-actions-layer",
                    Button { class: "phone-code-actions-backdrop", aria_label: "Close code actions", tabindex: "-1", onclick: move |_| close(()) }
                    Div { class: "phone-code-actions-sheet", role: "dialog", aria_modal: "true", aria_label: "Code actions", tabindex: "-1", autofocus: true,
                        onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && !event.is_composing() {
                            event.prevent_default(); event.stop_propagation(); close(());
                        },
                        Div { class: "phone-code-actions-heading", h2 { "{filename}" }
                            Button { aria_label: "Close code actions", onclick: move |_| close(()), crate::components::shared::icons::LineIcon { size: 14, stroke: 1.8, path { d: "M18 6 6 18" } path { d: "m6 6 12 12" } } }
                        }
                        if can_expand { Button { aria_expanded: expanded, onclick: move |_| { on_toggle.call(()); close(()); },
                            if expanded { "Changes only" } else { "Full file" }
                        } }
                        CopyButton { content, label: "Copy written file", copied_label: "Copied written file", show_label: true, class: "phone-code-copy" }
                        Button { onclick: move |_| close(()), "Cancel" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_code_actions_have_a_dialog_trigger_without_exposing_closed_content() {
        fn fixture() -> Element {
            rsx! { FileActions { content: "captured source".to_owned(), path: "src/main.rs".to_owned() } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("aria-label=\"Code actions\""));
        assert!(html.contains("aria-haspopup=\"dialog\""));
        assert!(!html.contains("captured source"));
        assert!(!html.contains("phone-code-actions-sheet"));
    }
}
