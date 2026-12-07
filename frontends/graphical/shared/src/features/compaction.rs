//! Saved machine-wide compaction preference; adapters expose native capability.
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_present_a_provider_independent_preference() {
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            rsx! { CompactionSettings {app} }
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::pre_render(&dom);
        assert!(html.contains("Prefer native compaction"));
        assert!(html.contains("type=\"checkbox\""));
        assert!(
            !html.contains("OpenAI") && !html.contains("Codex") && !html.contains("type=\"radio\"")
        );
    }

    #[test]
    fn immediate_switch_does_not_repeat_global_status_or_offer_reload() {
        fn scene(status: String) -> Element {
            let app = use_signal(|| {
                let mut app = AppState::default();
                app.configuration_status = status;
                app.configuration = Some(Default::default());
                app
            });
            rsx! { CompactionSettings { app } }
        }
        for status in [
            "Saved settings loaded",
            "Saved selected settings",
            "Save not confirmed",
            "Saving machine configuration…",
        ] {
            let mut dom = VirtualDom::new_with_props(scene, status.to_owned());
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            assert!(!html.contains(status), "{html}");
            assert!(!html.contains("Reload saved"));
            assert!(!html.contains("role=\"status\""));
            assert!(!html.contains("role=\"alert\""));
        }
    }
}

use crate::{models::AppState, primitives::controls::Input};
use dioxus::prelude::*;
use kanto_contracts::configuration::CompactionMode;

#[component]
pub(crate) fn CompactionSettings(app: Signal<AppState>) -> Element {
    let (preferred, disabled) = {
        let state = app.read();
        (
            state.preferences.model_rules.all.compaction() == CompactionMode::Provider,
            state.configuration_pending
                || state.configuration_edit.composing
                || state.configuration.is_none(),
        )
    };
    rsx! {
        section { class:"mt-8", aria_label:"Compaction settings",
            h2 {class:"mb-2 text-[13px] font-medium text-kanto-primary","Compaction"}
            p {class:"mb-3 text-xs leading-relaxed text-kanto-muted","Summarizes older messages when the context reaches the limit set in Context. Uses extra model calls."}
            label {class:"flex min-h-11 cursor-pointer items-center gap-2 text-sm",
                Input {r#type:"checkbox",checked:preferred,disabled,onchange:move |_|super::configuration::set_compaction(app,if preferred {CompactionMode::Kanto} else {CompactionMode::Provider})}
                "Prefer native compaction"
            }
            p {class:"mt-1 text-xs leading-relaxed text-kanto-muted","Use native compaction when the selected adapter supports it; otherwise Kanto summarizes the history. Turning this off always uses harness compaction. Cancelled or failed native requests stop rather than risk duplicate inference."}
        }
    }
}
