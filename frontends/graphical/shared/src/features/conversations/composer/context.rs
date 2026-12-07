//! Honest composer context presentation. A project directory is not a sandbox.
use super::access::{self, Store};
use crate::{
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::prelude::*;
use kanto_contracts::runs::access::AccessScope;

/// One plain line under each access level.
pub(crate) fn option_hint(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "Looks, doesn't change anything",
        AccessScope::WorkspaceWrite => "Edits this project",
        AccessScope::AutoReview => "A reviewer checks risky commands",
        AccessScope::FullAccess => "Anything, no asking",
    }
}

/// The access levels in the phone's sheet; a computer picks them in the place panel.
#[component]
pub(crate) fn AccessOptions(
    app: Signal<AppState>,
    #[props(default)] on_choose: Option<EventHandler<()>>,
) -> Element {
    let store = try_use_context::<Store>();
    let state = app.read();
    let (selected, pending, error) = store
        .map(|store| store.view(&state))
        .unwrap_or((None, false, None));
    let ready = store.is_some() && !state.chat.runtime_unread && (selected.is_some() || !pending);
    let locked = state.chat.loading_chat
        || state.chat.conversation_pending
        || state.chat.draft_activity.composing
        || state.chat.pending_submission.is_some()
        || state.chat.pending_run_chat_id.is_some()
        || state.projects.pending.is_some();
    let mut choosing = use_signal(|| false);
    let saved = ready && error.is_none();
    let new_chat = state.chat.selected_chat == 0;
    use_effect(use_reactive!(|(pending, saved)| {
        if choosing() && !pending {
            choosing.set(false);
            if saved {
                if let Some(on_choose) = on_choose {
                    on_choose.call(());
                }
            }
        }
    }));
    rsx! {
        Div { class: "composer-access-options", aria_busy: pending,
            for scope in [AccessScope::ReadOnly, AccessScope::WorkspaceWrite, AccessScope::AutoReview, AccessScope::FullAccess] {
                Button { class: "composer-access-option flex min-h-9 w-full items-center justify-between gap-2 rounded-lg border-0 bg-transparent px-2 py-1.5 text-left text-[13px] text-kanto-primary [line-height:inherit] aria-pressed:bg-kanto-selected enabled:hover:bg-kanto-hover aria-pressed:enabled:hover:bg-kanto-hover disabled:cursor-not-allowed disabled:text-kanto-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent", r#type: "button", disabled: !ready || locked || pending,
                    aria_pressed: ready && Some(scope) == selected,
                    onclick: move |_| {
                        access::select(app, scope);
                        if let Some(on_choose) = on_choose {
                            if new_chat { on_choose.call(()); } else { choosing.set(true); }
                        }
                    },
                    span { class: "composer-access-labels",
                        span { "{access::label(scope)}" }
                        small { "{option_hint(scope)}" }
                    }
                    if ready && Some(scope) == selected {
                        span { class: "text-kanto-muted", crate::components::shared::icons::LineIcon { size: 12, path { d: "M20 6 9 17l-5-5" } } }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_access_level_has_one_plain_line_and_no_long_paragraph() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            access::provide();
            rsx! { AccessOptions { app } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("doesn"));
        assert!(html.contains("Edits this project"));
        assert!(html.contains("A reviewer checks risky commands"));
        assert!(html.contains("Anything, no asking"));
        assert!(!html.contains("Applies from your next message"));
        assert_eq!(html.matches("class=\"composer-access-labels\"").count(), 4);
        assert!(html.contains(&format!(
            "<span>{}</span>",
            access::label(AccessScope::FullAccess)
        )));
        assert!(!html.contains("enforced by runtime admission"));
        assert!(!html.contains("role=\"status\""));
        assert!(!html.contains("Unavailable"));
        assert!(!html.contains("Wait for"));
        assert_eq!(html.matches("class=\"composer-access-option ").count(), 4);
    }
}
