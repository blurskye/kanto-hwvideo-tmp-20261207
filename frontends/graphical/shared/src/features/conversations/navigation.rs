//! Immediate chat headings. A title hint follows only an accepted navigation;
//! sidebar selection never measures, hides or animates the title.
use crate::{
    features::conversations::state::SidebarChat, models::AppState, primitives::controls::Div,
};
use dioxus::prelude::*;
use kanto_contracts::identity::SessionBinding;

#[derive(Clone, PartialEq)]
struct Heading {
    binding: Option<SessionBinding>,
    chat: usize,
    title: String,
}
impl Heading {
    fn current(&self, state: &AppState) -> bool {
        self.binding == state.auth.binding && self.chat == state.chat.selected_chat
    }
}
#[derive(Clone, Copy)]
struct Navigation(Signal<Option<Heading>>);
pub(crate) fn provide() {
    use_context_provider(|| Navigation(Signal::new(None)));
}

pub(crate) fn select(app: Signal<AppState>, chat: SidebarChat, action: EventHandler<usize>) {
    let heading = Heading {
        binding: app.peek().auth.binding.clone(),
        chat: chat.id,
        title: chat.title,
    };
    action.call(chat.id);
    // A refused navigation must not replace the current title.
    if heading.current(&app.peek()) {
        if let Some(mut nav) = try_consume_context::<Navigation>() {
            nav.0.set(Some(heading));
        }
    }
}

/// The open chat's title: the listed one, else the title of the chat just
/// opened while the list catches up.
pub(crate) fn title(state: &AppState) -> Option<String> {
    let hint = try_consume_context::<Navigation>()
        .and_then(|n| n.0.read().clone())
        .filter(|h| h.current(state));
    state
        .projects
        .chats
        .iter()
        .find(|c| c.id == state.chat.selected_chat)
        .map(|c| c.title.clone())
        .or_else(|| hint.map(|h| h.title))
}

#[component]
pub(crate) fn ChatHeading(app: Signal<AppState>) -> Element {
    let title = title(&app.read()).unwrap_or_else(|| "New chat".into());
    rsx! { Div { id: "chat-heading", class: "chat-heading", role: "heading", aria_level: "1",
        span { class: "chat-heading-title", "{title}" }
    } }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepted_selection_updates_immediately_and_refusal_keeps_the_title() {
        fn fixture() -> Element {
            let mut app = use_signal(AppState::default);
            provide();
            use_hook(move || {
                select(
                    app,
                    SidebarChat {
                        id: 8,
                        title: "Immediate title".into(),
                        project_id: None,
                    },
                    EventHandler::new(move |id| app.write().chat.selected_chat = id),
                );
                select(
                    app,
                    SidebarChat {
                        id: 9,
                        title: "Refused title".into(),
                        project_id: None,
                    },
                    EventHandler::new(|_| {}),
                );
            });
            rsx! { ChatHeading { app } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Immediate title"));
        assert!(!html.contains("Refused title"));
        assert!(!html.contains("data-flying"));
    }

    #[test]
    fn heading_cannot_cross_chat_or_authority() {
        let mut state = AppState::default();
        state.chat.selected_chat = 7;
        let heading = Heading {
            binding: None,
            chat: 7,
            title: "Fixture".into(),
        };
        assert!(heading.current(&state));
        state.chat.selected_chat = 8;
        assert!(!heading.current(&state));
        state.chat.selected_chat = 7;
        state.auth.binding = Some(SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "fixture".into(),
            session_id: "b".repeat(64),
        });
        assert!(!heading.current(&state));
    }
}
