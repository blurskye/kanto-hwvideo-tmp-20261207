//! Selected-machine tool presentation. Execution remains backend-owned.
use crate::{models::AppState, primitives::controls::Select};
use dioxus::prelude::*;
use kanto_contracts::configuration::Codemode;

const MODES: [(Codemode, &str, &str); 3] = [
    (Codemode::Off, "off", "Off"),
    (Codemode::On, "on", "On"),
    (Codemode::Only, "only", "Only"),
];

fn change_mode(app: Signal<AppState>, value: &str) {
    if let Some((mode, _, _)) = MODES.into_iter().find(|(_, key, _)| *key == value) {
        super::configuration::set_codemode(app, mode);
    }
}

#[component]
pub(crate) fn ToolCallingSettings(
    app: Signal<AppState>,
    #[props(default = true)] compact: bool,
    #[props(default)] on_models: Option<EventHandler<()>>,
) -> Element {
    let mut open = use_signal(|| false);
    let disabled = {
        let state = app.read();
        state.configuration_pending
            || state.configuration_edit.composing
            || state.configuration.is_none()
    };
    rsx! {
        crate::primitives::controls::Button {class:"kanto-setting-row mt-7 w-full rounded-xl border border-kanto-border bg-kanto-panel px-3 text-left",disabled,onclick:move |_|if let Some(on_models)=on_models {on_models.call(())}else{open.set(true)},
            span {class:"flex items-center gap-3",
                span {class:"grid size-7 place-items-center rounded-md bg-kanto-raised",crate::features::settings_controls::SettingsMenuIcon {name:"code"}}
                span {span {class:"block text-[13px] font-medium","Codemode"}small {class:"text-xs text-kanto-muted","How the model calls tools"}}
            }
            span {aria_hidden:"true",crate::features::settings_controls::SettingsChevronIcon {}}
        }
        if open() {
            crate::features::dialogs::SettingsDialog {title:"Codemode",desktop:!compact,on_close:move |_|open.set(false),ToolCallingOptions {app}}
        }
    }
}
#[component]
pub(crate) fn ToolCallingOptions(
    app: Signal<AppState>,
    /// Wide layout: the shared dropdown instead of the phone's select.
    #[props(default)]
    desktop: bool,
) -> Element {
    let (mode, disabled) = {
        let state = app.read();
        (
            state.preferences.model_rules.all.codemode(),
            state.configuration_pending
                || state.configuration_edit.composing
                || state.configuration.is_none(),
        )
    };
    let (_, value, _) = MODES
        .into_iter()
        .find(|(choice, _, _)| *choice == mode)
        .expect("every Codemode has an option");
    if desktop {
        let options = MODES
            .into_iter()
            .map(
                |(_, value, label)| crate::components::shared::dropdown::DropdownOption {
                    value: value.into(),
                    label: label.into(),
                },
            )
            .collect::<Vec<_>>();
        return rsx! {
            div { class: "sk-form", aria_label: "Codemode",
                div { class: "sk-field", span { "Codemode" }
                    div { inert: disabled.then_some(""),
                        crate::components::shared::dropdown::Dropdown { value: value.to_owned(), options, aria_label: "Codemode",
                            on_change: move |next: String| change_mode(app, &next) }
                    }
                    small { "Only: every tool runs through one JavaScript exec. On: exec plus the usual tools. Off: the usual tools." }
                }
            }
        };
    }
    rsx! {
        section {aria_label:"Codemode",
            label {class:"grid gap-1 text-sm","Codemode",
                Select {class:"kanto-input",value,disabled,onchange:move |event:FormEvent| change_mode(app, &event.value()),
                    // Dioxus does not select an option from the select's value; mark it.
                    for (_, key, label) in MODES {
                        option { key: "{key}", value: key, selected: value == key, "{label}" }
                    }
                }
            }
            p {class:"mt-2 text-xs leading-relaxed text-kanto-muted","Only: every tool runs through one JavaScript exec. On: exec plus the usual tools. Off: the usual tools."}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_offer_off_on_and_only() {
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            rsx! {ToolCallingOptions {app}}
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::pre_render(&dom);
        assert!(html.contains("Codemode") && html.contains("JavaScript exec"));
        // The default is Only, and that option is the selected one.
        assert!(html.contains("<option value=\"only\" selected"), "{html}");
        for option in ["off", "on", "only"] {
            assert!(html.contains(&format!("value=\"{option}\"")));
        }
        assert!(html.contains("disabled"));
        assert!(!html.contains("Hybrid"));
    }

    #[test]
    fn wide_layout_uses_the_shared_dropdown_with_only_as_default() {
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            rsx! {ToolCallingOptions {app, desktop: true}}
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(!html.contains("<select"), "{html}");
        assert!(
            html.contains("Only") && html.contains("JavaScript exec"),
            "{html}"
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
            rsx! { ToolCallingSettings { app } }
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
