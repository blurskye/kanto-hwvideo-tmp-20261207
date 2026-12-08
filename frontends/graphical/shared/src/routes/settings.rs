//! Keep the routed settings surface alive until its exit finishes. This also
//! covers browser history, not just a particular close button.
use crate::primitives::controls::Div;
use dioxus::prelude::*;

#[component]
pub(super) fn SettingsPresentation(
    destination: Option<(String, Option<String>, bool, Option<String>)>,
    mut presented: Signal<bool>,
) -> Element {
    let open = destination.is_some();
    let mut previous = use_signal(|| destination.clone().unwrap_or_default());
    let reduced = try_consume_context::<crate::features::appearance::Appearance>()
        .is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    use_effect(use_reactive!(|(destination)| {
        if let Some(next) = destination {
            previous.set(next);
            presented.set(true);
        }
    }));
    // Cancellation on reopen is owned by use_resource. The deadline covers an
    // interrupted first paint or renderer that doesn't deliver transitionend.
    use_resource(use_reactive!(|open, reduced| async move {
        if !open {
            if !reduced {
                futures_timer::Delay::new(std::time::Duration::from_millis(260)).await;
            }
            if *presented.peek() {
                presented.set(false);
            }
        }
    }));
    let (section, item, mobile_section_route, skills_project) =
        destination.unwrap_or_else(|| previous());
    rsx! {
        if presented() {
            Div {
                class: "native-settings-presentation",
                "data-open": open.to_string(),
                "data-reduced": reduced.to_string(),
                inert: if open { None } else { Some("") },
                aria_hidden: (!open).to_string(),
                ontransitionend: move |event: TransitionEvent| {
                    event.stop_propagation();
                    // Both shell properties finish together; child events stop
                    // at the inner boundary (Dioxus exposes no property getter).
                    if !open { presented.set(false); }
                },
                div { class: "h-full", ontransitionend: move |event: TransitionEvent| event.stop_propagation(),
                    super::SettingsDestination { section, item, skills_project, mobile_section_route, active: open }
                }
            }
        }
    }
}
