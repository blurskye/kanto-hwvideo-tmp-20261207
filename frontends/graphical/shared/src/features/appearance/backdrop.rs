//! The wide main pane's plain backdrop.
use dioxus::prelude::*;

/// Sits under every main-pane view; only an empty chat draws its dotted field.
#[component]
pub(crate) fn WideBackdrop(empty: bool) -> Element {
    rsx! {
        style { dangerous_inner_html: include_str!("backdrop.css") }
        if empty { div { class: "kanto-empty-backdrop", aria_hidden: "true" } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_empty_chat_shows_the_dotted_field() {
        fn fixture(props: WideBackdropProps) -> Element {
            rsx! { WideBackdrop { empty: props.empty } }
        }
        let render = |empty| {
            let mut dom = VirtualDom::new_with_props(fixture, WideBackdropProps { empty });
            dom.rebuild_in_place();
            dioxus::ssr::render(&dom)
        };
        assert!(render(true).contains("class=\"kanto-empty-backdrop\""));
        assert!(!render(false).contains("kanto-empty-backdrop\""));
        let css = include_str!("backdrop.css");
        assert!(!css.contains('#'), "colours come from tokens");
        for rule in css.split('}') {
            let selector = rule
                .rsplit("*/")
                .next()
                .unwrap()
                .split('{')
                .next()
                .unwrap()
                .trim();
            if !selector.is_empty() {
                assert!(
                    selector.starts_with(".kanto-app[data-phone=false] "),
                    "{selector}"
                );
            }
        }
    }
}
