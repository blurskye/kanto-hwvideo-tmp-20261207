use crate::primitives::controls::Section;
use dioxus::prelude::*;

use crate::components::mobile::sidebar::MobileNavigationDrawer;

mod composer_motion;
mod drag;
pub(crate) use crate::components::mobile::top_bar::MobileTopBar;
use crate::models::AppState;
use crate::models::ModalView;
pub(super) use composer_motion::ComposerGesture;
pub(super) use drag::ClickGate;

/// Web uses these same gesture owners without replacing the retained children.
/// At wide widths gestures are disabled; responsive composition supplies genuine
/// desktop chrome and neutralizes only the phone wrapper geometry.
#[component]
pub(crate) fn WebPresentationMotion(
    phone: bool,
    navigation_open: bool,
    drawer_width: f64,
    composer_open: bool,
    composer_height: f64,
    at_bottom: bool,
    navigation_blocked: bool,
    composer_blocked: bool,
    reduced: bool,
    on_navigation: EventHandler<bool>,
    on_composer: EventHandler<bool>,
    children: Element,
) -> Element {
    rsx! {
        drag::DrawerMotion {
            open: phone && navigation_open, width: drawer_width,
            blocked: !phone || navigation_blocked, reduced,
            on_change: on_navigation,
            composer_motion::ComposerMotion {
                open: phone && composer_open, height: composer_height, at_bottom: phone && at_bottom,
                blocked: !phone || composer_blocked, reduced, on_change: on_composer,
                {children}
            }
        }
    }
}

pub(crate) fn web_drawer_width(width: f64) -> f64 {
    super::sidebar::mobile_drawer_width(width)
}

#[component]
pub(crate) fn PhoneNavigation(
    app: Signal<AppState>,
    open: bool,
    width: Signal<f64>,
    on_new_chat: Callback<(), bool>,
    on_load_chat: Callback<usize, bool>,
    on_open_modal: EventHandler<ModalView>,
    on_close: EventHandler<()>,
) -> Element {
    let snapshot = app.read();
    rsx! {
        MobileNavigationDrawer {
            app, open, width,
            projects: crate::features::projects::catalog(&snapshot),
            selected_chat: snapshot.chat.selected_chat,
            on_new_chat, on_load_chat, on_open_modal, on_close,
        }
    }
}

/// The phone's empty chat: the project it works in, or an open question.
#[component]
pub(crate) fn MobileGreeting() -> Element {
    let app = try_consume_context::<Signal<AppState>>();
    let bot = app.and_then(|app| crate::features::conversations::botchat::intro_bot(&app.read()));
    let project = app.and_then(|app| crate::features::projects::selected_title(&app.read()));
    let locked = app.is_some_and(|app| {
        let state = app.read();
        crate::features::projects::directory_locked(&state) || state.projects.pending.is_some()
    });
    rsx! {
        Section { class: "mobile-greeting flex flex-1 flex-col items-center justify-center px-5 py-8 text-center",
            if let (Some(app), Some(bot)) = (app, bot) {
                crate::features::conversations::botchat::Intro { app, bot }
            } else if let Some(project) = project {
                h1 { "What’s next in " strong { "{project}" } "?" }
                if let Some(app) = app {
                    crate::primitives::controls::Button {
                        class: "mobile-greeting-skip",
                        r#type: "button", disabled: locked,
                        onclick: move |_| crate::features::projects::select_value(app, String::new(), || {}),
                        "or just chat"
                    }
                }
            } else {
                h1 { "What’s on your mind?" }
            }
        }
    }
}
