//! Phone service choices; the connector feature owns drafts and credentials.
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_contracts::connectors::ConnectorService;

#[component]
pub(crate) fn PhoneConnectorServices(
    disabled: bool,
    on_select: EventHandler<ConnectorService>,
) -> Element {
    rsx! {
        Div { class: "phone-connector-services",
            for (service, tagline) in [
                (ConnectorService::Telegram, "Chat with your bots from Telegram"),
                (ConnectorService::Discord, "Bring a bot into your server"),
                (ConnectorService::Slack, "Add a bot to your workspace"),
            ] {
                Button { key: "{service.key()}", class: "phone-connector-service", disabled,
                    onclick: move |_| on_select.call(service),
                    span { class: "phone-connector-mark", "data-service": service.key(), aria_hidden: "true",
                        svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round", stroke_linejoin: "round",
                            match service {
                                ConnectorService::Telegram => rsx! { path { d: "m22 2-7 20-4-9-9-4 20-7ZM22 2 11 13" } },
                                ConnectorService::Discord => rsx! {
                                    path { d: "m8 5-3 1C3 10 2 14 3 18l4 2 2-3h6l2 3 4-2c1-4 0-8-2-12l-3-1M8 5l1 2h6l1-2" }
                                    path { d: "M8 11v2m8-2v2" }
                                },
                                ConnectorService::Slack => rsx! { path { d: "m10 3-4 18M18 3l-4 18M3 10l18-4M3 18l18-4" } },
                            }
                        }
                    }
                    strong { "{service.label()}" }
                    small { "{tagline}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(disabled: bool) -> Element {
        rsx! { PhoneConnectorServices { disabled, on_select: |_| {} } }
    }

    #[test]
    fn phone_settings_offer_only_supported_services_in_reference_order() {
        let mut dom = VirtualDom::new_with_props(scene, false);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("class=\"phone-connector-service\"").count(), 3);
        assert!(html.find(">Telegram<").unwrap() < html.find(">Discord<").unwrap());
        assert!(html.find(">Discord<").unwrap() < html.find(">Slack<").unwrap());
        for tagline in [
            "Chat with your bots from Telegram",
            "Bring a bot into your server",
            "Add a bot to your workspace",
        ] {
            assert!(html.contains(tagline));
        }
        assert!(!html.contains("WhatsApp") && !html.contains("Connected"));
    }

    #[test]
    fn unavailable_settings_disable_every_service_choice() {
        let mut dom = VirtualDom::new_with_props(scene, true);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("disabled").count(), 3);
    }
}
