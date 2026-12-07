//! The desktop +: a click opens the system file picker; holding it (or the
//! context menu) opens Saved files. The attachment feature keeps acquisition.
use super::*;
use dioxus::html::input_data::MouseButton;

/// How long + is held before Saved files opens; the button sinks over the same time.
const HOLD_MS: u64 = 450;

#[component]
pub(super) fn AddFiles(app: Signal<AppState>) -> Element {
    let mut pressing = use_signal(|| false);
    // The click that ends a hold (or follows the context menu) must not also pick files.
    let mut held = use_signal(|| false);
    let mut press = use_signal(|| 0_u64);
    let loading_chat = app.read().chat.loading_chat;
    let mut saved = move || {
        pressing.set(false);
        held.set(true);
        crate::features::attachments::open_library(app);
    };
    rsx! {
        Div { class: "composer-files text-xs", inert: if loading_chat { Some("true") } else { None },
            onpointerdown: move |event: PointerEvent| {
                if event.trigger_button() != Some(MouseButton::Primary) { return; }
                held.set(false);
                pressing.set(true);
                let id = press.peek().wrapping_add(1);
                press.set(id);
                spawn(async move {
                    futures_timer::Delay::new(std::time::Duration::from_millis(HOLD_MS)).await;
                    if *press.peek() == id && *pressing.peek() {
                        saved();
                    }
                });
            },
            onpointerup: move |_| pressing.set(false),
            onpointerleave: move |_| pressing.set(false),
            onpointercancel: move |_| pressing.set(false),
            oncontextmenu: move |event: MouseEvent| {
                event.prevent_default();
                saved();
            },
            onkeydown: move |_| held.set(false),
            onclick: move |event: MouseEvent| {
                if *held.peek() {
                    held.set(false);
                    event.prevent_default();
                    event.stop_propagation();
                }
            },
            crate::features::attachments::FilePicker { app,
                id: "desktop-add-files",
                label: "Add files",
                title: "Add files (hold for Saved files)",
                class: if pressing() { "composer-add pressing" } else { "composer-add" },
                crate::components::shared::icons::IconPlus {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_is_the_file_picker_with_saved_files_on_hold() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            rsx! { AddFiles { app } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains("title=\"Add files (hold for Saved files)\""),
            "{html}"
        );
        assert!(html.contains("class=\"composer-add\""), "{html}");
        let input = html
            .split("<input")
            .find(|part| part.contains("type=\"file\""))
            .unwrap();
        assert!(input.contains("id=\"desktop-add-files\""), "{input}");
        assert!(input.contains("aria-label=\"Add files\""), "{input}");
        assert!(input.contains("multiple"), "{input}");
        // No menu: the picker opens straight away.
        assert!(!html.contains("role=\"dialog\""));
        assert!(!html.contains("Upload files"));
        assert!(!html.contains(">Saved files<"));
    }
}
