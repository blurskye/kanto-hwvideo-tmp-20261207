//! The phone's bot page, over everything else: the same page as Settings ›
//! Bots / <name> on the wide layout, every section on one page.
use crate::features::settings::bots::Link;
use crate::models::AppState;
use crate::primitives::controls::Div;
use dioxus::prelude::*;

#[component]
pub(crate) fn BotPage(app: Signal<AppState>, on_close: EventHandler<()>) -> Element {
    let connections = crate::features::connectors::desktop::use_connections(app);
    let (epoch, label) = {
        let state = app.read();
        let label = state
            .bots
            .editing
            .as_deref()
            .and_then(|id| state.bots.by_id(id))
            .map_or_else(|| "New bot".to_owned(), |bot| bot.name.clone());
        (state.bots.draft_epoch, label)
    };
    rsx! {
        style { dangerous_inner_html: include_str!("../../../assets/settings-kit.css") }
        style { dangerous_inner_html: include_str!("../../../assets/settings-bots.css") }
        style { dangerous_inner_html: include_str!("../../../assets/settings-crisp.css") }
        style { dangerous_inner_html: include_str!("../mobile/settings/phone.css") }
        // A modal page of its own, so the open navigation drawer beneath goes
        // inert instead of this page (the mock's BotPage covers the drawer).
        Div { class: "settings-release kanto-bot-page", "data-compact": "true",
            role: "dialog", aria_modal: "true", aria_label: label, tabindex: "-1",
            crate::features::settings::bots::BotPage { key: "{epoch}", app, connections, compact: true, on_close,
                on_link: move |link: Link| {
                    on_close.call(());
                    link.open(app, dioxus::router::navigator());
                } }
            crate::features::connectors::desktop::ConnectionPage { app, connections }
        }
    }
}
