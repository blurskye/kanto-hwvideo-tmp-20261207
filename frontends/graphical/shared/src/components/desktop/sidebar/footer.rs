//! The wide sidebar footer: machine picker, Dashboard (with the glowing dot
//! while anything needs you), Usage, and Settings.
use super::icons::Icon;
use crate::models::{AppState, ModalView};
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_contracts::attention::AttentionFeed;
use kanto_frontend_shared::commands::shortcuts::ShortcutAction;

/// How many things need you, waiting bot copies included; None at zero and
/// while the list is unknown. Dashboard shows a dot, never the number.
pub(super) fn needs_count(feed: Option<&AttentionFeed>) -> Option<u32> {
    crate::features::attention::badge(feed)
}

#[component]
pub(super) fn Footer(
    app: Signal<AppState>,
    attention: Memo<Option<AttentionFeed>>,
    dashboard: bool,
    on_open_modal: EventHandler<ModalView>,
) -> Element {
    let needs = needs_count(attention.read().as_ref()).is_some();
    let dashboard_label = if needs {
        "Dashboard, needs you"
    } else {
        "Dashboard"
    };
    let router = use_hook(|| try_consume_context::<dioxus_router::RouterContext>());
    let navigator = router.map(|_| dioxus_router::use_navigator());
    let settings = super::shortcut(ShortcutAction::OpenSettings)
        .map_or_else(|| "Settings".to_owned(), |keys| format!("Settings {keys}"));
    let focused = crate::features::workspace::tabs::showing(&app.read());
    let dashboard_title =
        crate::features::shortcuts::hint(ShortcutAction::OpenDashboard, "Dashboard");
    rsx! {
        Div { class: "sidebar-footer",
            crate::components::shared::sidebar::MachineRow {}
            if dashboard {
                Button { class: if focused { "sidebar-tool sidebar-dashboard active" } else { "sidebar-tool sidebar-dashboard" }, r#type: "button",
                    aria_label: dashboard_label, aria_pressed: focused.to_string(), title: dashboard_title,
                    onclick: move |_| crate::features::workspace::tabs::open_dashboard(app),
                    Icon { name: "dashboard" }
                    if needs { i { class: "sidebar-bot-needs", aria_hidden: "true" } }
                }
            }
            Button { class: "sidebar-tool", r#type: "button", aria_label: "Usage", title: "Usage",
                disabled: navigator.is_none(),
                onclick: move |_| {
                    if let Some(navigator) = navigator {
                        navigator.push(crate::routes::AppRoute::SettingsSection {
                            section: crate::features::settings::SettingsTab::QuotaUsage.slug().into(),
                        });
                    }
                },
                Icon { name: "usage" }
            }
            Button { class: "sidebar-tool", r#type: "button", aria_label: "Settings", title: settings,
                onclick: move |_| on_open_modal.call(ModalView::Settings),
                Icon { name: "settings" }
            }
        }
    }
}
