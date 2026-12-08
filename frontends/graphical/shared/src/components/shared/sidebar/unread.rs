//! The unread count at the end of a bot row's second line, as the mock's
//! `sidebar/UnreadPill.svelte` draws it. It pops in, its number rolls up when
//! more arrive (with a small squash) and it shrinks away once read. Reduced
//! motion shows and hides it plainly. The count comes from the row's view
//! model; until the server sends one it stays 0 and the pill stays hidden.
use crate::primitives::motion::use_presence;
use dioxus::prelude::*;

/// What the pill reads: the count, or "99+" past 99.
pub(crate) fn pill_label(count: u32) -> String {
    if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    }
}

/// How long the old number takes to roll out.
const ROLL_OUT: std::time::Duration = std::time::Duration::from_millis(170);

#[component]
pub(crate) fn UnreadPill(count: u32) -> Element {
    let presence = use_presence(count > 0);
    // The last count shown, so the pill keeps its number while it leaves.
    let mut shown = use_signal(|| count);
    let mut leaving = use_signal(|| None::<(String, u64)>);
    let mut bump = use_signal(|| None::<bool>);
    let mut turns = use_signal(|| 0_u64);
    use_effect(use_reactive!(|count| {
        let before = *shown.peek();
        if count == 0 || count == before {
            return;
        }
        let quiet = crate::features::appearance::motion_reduced();
        if !quiet && before > 0 {
            let turn = *turns.peek() + 1;
            turns.set(turn);
            if pill_label(before) != pill_label(count) {
                leaving.set(Some((pill_label(before), turn)));
                spawn(async move {
                    futures_timer::Delay::new(ROLL_OUT).await;
                    if leaving.peek().as_ref().is_some_and(|(_, at)| *at == turn) {
                        leaving.set(None);
                    }
                });
            }
            if count > before {
                let flip = bump.peek().is_some_and(|a| a);
                bump.set(Some(!flip));
            }
        }
        shown.set(count);
    }));
    if !presence.mounted() {
        return VNode::empty();
    }
    let label = pill_label(if count > 0 { count } else { shown() });
    let bump = bump().map(|a| if a { "a" } else { "b" });
    rsx! {
        span { class: "unread-pill", "data-phase": presence.as_str(), "data-bump": bump, aria_hidden: "true",
            if let Some((old, turn)) = leaving() {
                span { key: "out-{turn}", class: "unread-number", "data-leaving": "", "{old}" }
            }
            span { key: "in-{label}", class: "unread-number", "{label}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_reads_its_count_and_hides_at_zero() {
        assert_eq!(pill_label(7), "7");
        assert_eq!(pill_label(99), "99");
        assert_eq!(pill_label(100), "99+");
        fn fixture() -> Element {
            rsx! { UnreadPill { count: 0 } UnreadPill { count: 3 } UnreadPill { count: 120 } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("unread-pill").count(), 2);
        assert!(html.contains(">3<"));
        assert!(html.contains(">99+<"));
    }
}
