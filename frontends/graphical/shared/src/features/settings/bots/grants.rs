//! A project or secret grant and its Open/Remove actions.
use crate::components::mobile::sheet::{use_sheet_gate, Sheet};
use crate::components::shared::avatar::BadgedIcon;
use crate::features::settings::kit::SkIcon;
use crate::primitives::controls::Button;
use dioxus::prelude::*;

#[component]
pub(crate) fn GrantRow(
    title: String,
    #[props(default)] icon: Option<&'static str>,
    /// A project a bot made: the folder with that bot's face as a corner badge.
    #[props(default)]
    made_by: Option<String>,
    #[props(default)] mono: bool,
    #[props(default)] sub: String,
    #[props(default)] on_open: Option<EventHandler<()>>,
    #[props(default = "Open".to_owned())] open_label: String,
    #[props(default)] on_remove: Option<EventHandler<()>>,
    #[props(default = "Remove".to_owned())] remove_label: String,
    #[props(default)] compact: bool,
    #[props(default)] disabled: bool,
) -> Element {
    let mut open = use_signal(|| false);
    let gate = use_sheet_gate();
    let has_access = on_remove.is_some();
    let title_class = if mono {
        "sk-row-title mono"
    } else {
        "sk-row-title"
    };
    let body = rsx! {
        if let Some(bot) = made_by.clone() {
            span { class: "sk-row-icon grant-lead", aria_hidden: "true", BadgedIcon { icon: "folder", size: 16, bot } }
        } else if let Some(icon) = icon { span { class: "sk-row-icon", aria_hidden: "true", SkIcon { name: icon, size: 16 } } }
        span { class: "sk-row-text",
            span { class: title_class, "{title}" }
            if !sub.is_empty() { span { class: "sk-row-meta", "{sub}" } }
        }
    };
    let mut run = move |action: Option<EventHandler<()>>| {
        open.set(false);
        if let Some(action) = action {
            action.call(());
        }
    };
    let popover = rsx! {
        div { class: "kanto-dropdown sk-menu grant-pop", role: "dialog", aria_label: "Access to {title}",
            if on_open.is_some() || on_remove.is_some() {
                div { class: "sk-menu-line", role: "separator" }
                if on_open.is_some() {
                    Button { r#type: "button", class: "kanto-dropdown-row", onclick: move |_| run(on_open),
                        span { class: "sk-menu-label", "{open_label}" } SkIcon { name: "right", size: 14 } }
                }
                if on_remove.is_some() {
                    Button { r#type: "button", class: "kanto-dropdown-row sk-danger", disabled, onclick: move |_| run(on_remove),
                        SkIcon { name: "x", size: 14 } span { class: "sk-menu-label", "{remove_label}" } }
                }
            }
        }
    };
    let sheet = rsx! {
        Sheet { label: title.clone(), gate, variant: "grant", on_close: move |_| open.set(false),
            div { class: "gs-head",
                if let Some(bot) = made_by.clone() {
                    span { class: "gs-lead", aria_hidden: "true", BadgedIcon { icon: "folder", size: 20, bot } }
                } else if let Some(icon) = icon { span { class: "gs-lead", aria_hidden: "true", SkIcon { name: icon, size: 20 } } }
                span { class: "gs-name", b { class: if mono { "mono" } else { "" }, "{title}" } if !sub.is_empty() { small { "{sub}" } } }
            }
            if on_open.is_some() || on_remove.is_some() {
                div { class: "gs-divider", role: "separator" }
                if on_open.is_some() {
                    Button { r#type: "button", class: "gs-row", onclick: move |_| { if !gate.swallowed() { run(on_open) } },
                        span { class: "gs-text", span { "{open_label}" } } SkIcon { name: "right", size: 18 } }
                }
                if on_remove.is_some() {
                    Button { r#type: "button", class: "gs-row gs-remove", disabled, onclick: move |_| { if !gate.swallowed() { run(on_remove) } },
                        SkIcon { name: "x", size: 18 } span { class: "gs-text", span { "{remove_label}" } } }
                }
            }
        }
    };
    let row_class = if on_open.is_some() {
        "sk-row grant-row clickable"
    } else {
        "sk-row grant-row"
    };
    rsx! {
        div { class: row_class,
            if let Some(on_open) = on_open {
                Button { r#type: "button", class: "sk-row-main", disabled, onclick: move |_| on_open.call(()), {body} }
            } else {
                div { class: "sk-row-main", {body} }
            }
            div { class: "sk-row-end",
                if has_access {
                    span { class: "grant-access-wrap",
                        onkeydown: move |event: KeyboardEvent| if open() && event.key() == Key::Escape {
                            event.prevent_default();
                            event.stop_propagation();
                            open.set(false);
                        },
                        if open() && !compact {
                            Button { r#type: "button", class: "sk-menu-veil", tabindex: "-1", aria_label: "Close", onclick: move |_| open.set(false) }
                        }
                        Button { r#type: "button", class: "sk-chip grant-access", disabled,
                            aria_haspopup: "dialog", aria_expanded: open().to_string(), aria_label: "Access to {title}: Can use",
                            onclick: move |_| open.set(!open()),
                            span { "Can use" } SkIcon { name: "chevron", size: 11 } }
                        if open() && !compact { {popover} }
                    }
                }
            }
        }
        if open() && compact { {sheet} }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_grants_have_a_remove_chip() {
        fn rows() -> Element {
            rsx! {
                GrantRow { title: "Made project", sub: "Lives in its home folder" }
                GrantRow { title: "Reached project", on_remove: move |_| {} }
            }
        }
        let mut dom = VirtualDom::new(rows);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Lives in its home folder"));
        assert!(!html.contains("Access to Made project"));
        assert!(html.contains("Access to Reached project: Can use"));
        assert!(!html.contains("Can resume your chats"));
    }
}
