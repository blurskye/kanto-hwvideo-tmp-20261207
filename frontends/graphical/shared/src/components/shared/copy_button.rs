//! One copy interaction for responses, tool output and file contents.
use crate::platform::clipboard::Clipboard;
use crate::primitives::controls::Button;
use dioxus::prelude::*;

#[component]
pub(crate) fn CopyButton(
    content: String,
    label: &'static str,
    copied_label: &'static str,
    #[props(default)] copy_until_ms: Option<f64>,
    #[props(default)] show_label: bool,
    #[props(
        default = "grid size-7 cursor-pointer place-items-center rounded-md border-0 bg-transparent text-kanto-muted hover:bg-kanto-hover hover:text-kanto-primary focus-visible:outline-2 focus-visible:outline-kanto-accent max-[768px]:size-11"
    )]
    class: &'static str,
) -> Element {
    let clipboard = use_context::<Clipboard>();
    let mut busy = use_signal(|| false);
    let mut copied = use_signal(|| false);
    let notices = crate::features::notice::use_notices();
    let mut generation = use_signal(|| 0_u64);
    rsx! {
        Button {
            class: "{class} shrink-0",
            disabled: busy(),
            aria_label: if copied() { copied_label } else { label },
            title: if copied() { copied_label } else { label },
            onclick: move |_| {
                if *busy.peek() || copy_until_ms.is_some_and(|end| crate::platform::frame::now() >= end) {
                    return;
                }
                let operation = clipboard.write(content.clone());
                let request = generation.peek().wrapping_add(1);
                generation.set(request);
                busy.set(true);
                copied.set(false);
                spawn(async move {
                    let result = operation.await;
                    busy.set(false);
                    match result {
                        Ok(()) => {
                            copied.set(true);
                            // Feedback timeout, not a polling/lifecycle substitute.
                            futures_timer::Delay::new(std::time::Duration::from_millis(1600)).await;
                            if *generation.peek() == request { copied.set(false); }
                        }
                        Err(message) => notices.show(message),
                    }
                });
            },
            svg { style: super::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24",
                if copied() {
                    path { d: "m5 12 4 4L19 6" }
                } else {
                    rect { x: "8", y: "8", width: "11", height: "11", rx: "2" }
                    path { d: "M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" }
                }
            }
            if show_label { span { if copied() { "{copied_label}" } else { "{label}" } } }
        }
    }
}
