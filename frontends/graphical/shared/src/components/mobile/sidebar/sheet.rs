//! A bot's options as a bottom sheet, opened by holding its row: Edit and
//! Remove under its name. It is the shared phone sheet (`mobile::sheet`) and
//! wears the chat sheet's classes so both sheets look the same.
use crate::components::desktop::sidebar::icons::Icon;
use crate::components::mobile::sheet::{use_sheet_gate, Sheet};
use crate::primitives::controls::Button;
use crate::primitives::hold::HoldPoint;
use dioxus::prelude::*;
use kanto_contracts::bots::Bot;

#[derive(Clone, PartialEq)]
pub(super) struct BotSheet {
    pub bot: Bot,
    /// The finger that opened it is still down: options ignore it until it lifts.
    pub held: bool,
}

impl BotSheet {
    pub fn new(bot: Bot, point: HoldPoint) -> Self {
        Self {
            bot,
            held: point.held,
        }
    }
}

#[component]
pub(super) fn BotOptions(
    sheet: BotSheet,
    on_close: EventHandler<()>,
    /// The finger that opened the sheet lifted.
    on_release: EventHandler<()>,
    on_edit: EventHandler<Bot>,
    on_remove: EventHandler<Bot>,
) -> Element {
    let gate = use_sheet_gate();
    let held = sheet.held;
    let name = sheet.bot.name.clone();
    let edit = sheet.bot.clone();
    let remove = sheet.bot;
    rsx! {
        Sheet { label: "Bot options", gate, held, on_close, on_release,
            h2 { "{name}" }
            Button { class: "chat-actions-option", r#type: "button", disabled: held, autofocus: !held,
                onclick: move |_| if !gate.swallowed() { on_close.call(()); on_edit.call(edit.clone()); },
                Icon { name: "edit" }
                "Edit"
            }
            Button { class: "chat-actions-option sheet-danger", r#type: "button", disabled: held,
                onclick: move |_| if !gate.swallowed() { on_close.call(()); on_remove.call(remove.clone()); },
                svg { view_box: "0 0 24 24", "aria-hidden": "true", style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                    path { d: "M3 6h18M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2M5 6l1 14a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1l1-14M10 10v7M14 10v7" }
                }
                "Remove"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sheet_names_the_bot_and_has_no_cancel_row() {
        fn fixture(held: bool) -> Element {
            let bot: Bot = serde_json::from_value(serde_json::json!({
                "id": "b1", "name": "Researcher", "icon": "", "instructions": "",
                "agent_id": "a", "provider": "p", "model": "m",
                "thinking_variant": "Default", "created_at": 1,
            }))
            .unwrap();
            rsx! { BotOptions { sheet: BotSheet { bot, held }, on_close: |_| {}, on_release: |_| {}, on_edit: |_| {}, on_remove: |_| {} } }
        }
        for held in [false, true] {
            let mut dom = VirtualDom::new_with_props(fixture, held);
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            for expected in [
                "data-sheet=\"true\"",
                "aria-label=\"Bot options\"",
                "sheet-grabber",
                "<h2>Researcher</h2>",
                "Edit",
                "Remove",
            ] {
                assert!(html.contains(expected), "{expected}: {html}");
            }
            assert!(!html.contains("Cancel"));
            assert_eq!(html.contains("disabled"), held, "{html}");
        }
    }
}
