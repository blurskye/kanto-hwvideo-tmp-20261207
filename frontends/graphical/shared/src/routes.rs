//! The application route table, its mount components and the adaptive layout.
use crate::components::responsive::ResponsiveShell;
use crate::components::shared::command_picker::{CommandPicker, ShortcutListener};
use crate::components::shared::modals::ModalLayer;
use crate::features::conversations::{load_chat_by_id, open_listed_chat, try_start_new_chat};
use crate::features::shortcuts::dispatch_app_action;
use crate::models::AppState;
use crate::models::ModalView;
use crate::primitives::controls::Div;
use dioxus::prelude::*;

mod settings;

#[derive(Clone, Debug, PartialEq, Routable)]
pub(crate) enum AppRoute {
    #[layout(ApplicationSurface)]
    #[route("/")]
    Chat {},
    #[route("/settings")]
    Settings {},
    #[route("/settings/:section")]
    SettingsSection { section: String },
    /// One item of a settings list opened as its own page (wide layout).
    #[route("/settings/:section/:item")]
    SettingsDetail { section: String, item: String },
    #[route("/settings/skills/project/:project")]
    ProjectSkills { project: String },
    #[route("/settings/skills/project/:project/:item")]
    ProjectSkillDetail { project: String, item: String },
    #[end_layout]
    #[route("/:..route")]
    NotFound { route: Vec<String> },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdaptiveLayout {
    Desktop,
    Mobile,
}

/// Route changes never replace the chat's editors, scroll owner or draft.
#[component]
fn ApplicationSurface() -> Element {
    let app = use_context::<Signal<AppState>>();
    crate::features::chat_sessions::provide(app);
    crate::features::conversations::navigation::provide();
    let layout = use_adaptive_layout();
    let navigator = use_navigator();
    let destination = match use_route::<AppRoute>() {
        AppRoute::Settings {} => Some((String::new(), None, false, None)),
        AppRoute::SettingsSection { section } => Some((section, None, true, None)),
        AppRoute::SettingsDetail { section, item } => Some((section, Some(item), true, None)),
        AppRoute::ProjectSkills { project } => Some(("skills".into(), None, true, Some(project))),
        AppRoute::ProjectSkillDetail { project, item } => {
            Some(("skills".into(), Some(item), true, Some(project)))
        }
        _ => None,
    };
    let presented = use_signal(|| destination.is_some());
    let live = crate::features::attention::provide(app);
    crate::features::conversations::subagent_bar::provide(app, live, true);
    crate::features::work::jobs::provide(app);
    let phone = layout() == AdaptiveLayout::Mobile;
    let mobile = phone || layout() == AdaptiveLayout::Mobile;
    let on_shortcut = move |action| dispatch_app_action(action, app, navigator, mobile);
    rsx! {
        Div { class: "application-chat-surface h-full w-full", inert: if presented() { Some("") } else { None }, aria_hidden: presented().to_string(),
            ChatSurface { active: !presented() }
        }
        // Root layer: Git forms must not inherit either workspace clipping or
        // the phone navigation transform. Both Git/Diff use this single host.
        crate::features::workspace::OperationHost { app, suspended: presented(), phone }
        if !phone { crate::features::browser::WarmBrowser { app } }
        settings::SettingsPresentation { destination, presented }
        ShortcutListener { app, on_action: on_shortcut, mobile_sidebar: mobile }
        CommandPicker { app, on_action: on_shortcut, mobile }
        crate::features::notice::NoticeHost { app, phone }
        Outlet::<AppRoute> {}
    }
}

#[component]
pub(crate) fn Chat() -> Element {
    VNode::empty()
}

#[component]
fn ChatSurface(active: bool) -> Element {
    let mut app = use_context::<Signal<AppState>>();
    let layout = use_adaptive_layout();
    let navigator = use_navigator();
    crate::features::chat_sessions::prepare(app);
    let app_snapshot = app.read();
    let has_messages = !app_snapshot.chat.messages.is_empty();
    let shell_class =
        "flex h-[var(--kanto-viewport-height,100dvh)] w-full overflow-hidden bg-kanto-canvas";

    let on_send = move |_| {
        let running = {
            let state = app.peek();
            state.chat.pending_run_chat_id == Some(state.chat.selected_chat as i64)
        };
        if running {
            crate::features::conversations::run::cancel_current_run(app);
        } else {
            crate::features::conversations::run::send_message(app);
        }
    };
    let on_new_chat = move |_| {
        let accepted = try_start_new_chat(app);
        if accepted && layout() == AdaptiveLayout::Mobile {
            app.write().ui.sidebar_open = false;
        }
        accepted
    };
    let on_load_chat = move |chat_id| {
        let phone = layout() == AdaptiveLayout::Mobile;
        // The wide tab strip lets a listed chat take an untouched New chat's place.
        let accepted = if phone {
            load_chat_by_id(app, chat_id)
        } else {
            open_listed_chat(app, chat_id)
        };
        if accepted && phone {
            app.write().ui.sidebar_open = false;
        }
        accepted
    };
    let on_open_modal = move |modal| match modal {
        ModalView::Settings => {
            app.write().ui.active_modal = None;
            navigator.push(AppRoute::Settings {});
        }
        ModalView::Search => crate::components::shared::modals::open_search(app),
        modal => app.write().ui.active_modal = Some(modal),
    };
    let on_close_modal = move |_| app.write().ui.active_modal = None;
    let on_toggle_sidebar = move |_| {
        let open = app.read().ui.sidebar_open;
        app.write().ui.sidebar_open = !open;
    };
    let on_close_sidebar = move |_| app.write().ui.sidebar_open = false;
    rsx! {
        Div { class: "h-full w-full bg-kanto-canvas text-kanto-primary",
            Div { class: "{shell_class}",
                RetainedShell { app, active, compact: layout() == AdaptiveLayout::Mobile,
                    has_messages, on_send, on_new_chat, on_load_chat, on_open_modal,
                    on_close_sidebar, on_toggle_sidebar }

                if active {
                    ModalLayer {
                        app,
                        on_close: on_close_modal,
                        on_load_chat: move |chat_id| {
                            crate::features::conversations::try_load_chat_by_id(app, chat_id)?;
                            app.with_mut(|state| {
                                state.ui.active_modal = None;
                                state.ui.sidebar_open = false;
                            });
                            Ok(())
                        },
                    }
                }
            }
        }
    }
}

/// One responsive family: width changes only chrome and styles around its one
/// content/editor/reader owner, never auth custody.
#[component]
pub(crate) fn RetainedShell(
    app: Signal<AppState>,
    active: bool,
    compact: bool,
    has_messages: bool,
    on_send: EventHandler<()>,
    on_new_chat: Callback<(), bool>,
    on_load_chat: Callback<usize, bool>,
    on_open_modal: EventHandler<ModalView>,
    on_close_sidebar: EventHandler<()>,
    on_toggle_sidebar: EventHandler<()>,
) -> Element {
    crate::features::workspace::FrameWidth::provide();
    // One attention list and event stream for every surface below.
    crate::features::attention::use_live(app);
    rsx! {
        ResponsiveShell { app, active, phone: compact, has_messages, on_send, on_new_chat,
            on_load_chat, on_open_modal, on_close_sidebar, on_toggle_sidebar }
    }
}

#[component]
pub(crate) fn Settings() -> Element {
    VNode::empty()
}

#[component]
pub(crate) fn SettingsSection(section: String) -> Element {
    VNode::empty()
}

#[component]
pub(crate) fn SettingsDetail(section: String, item: String) -> Element {
    VNode::empty()
}

#[component]
fn ProjectSkills(project: String) -> Element {
    VNode::empty()
}

#[component]
fn ProjectSkillDetail(project: String, item: String) -> Element {
    VNode::empty()
}

#[component]
pub(crate) fn SettingsDestination(
    section: String,
    #[props(default)] item: Option<String>,
    #[props(default)] skills_project: Option<String>,
    mobile_section_route: bool,
    active: bool,
) -> Element {
    let app = use_context::<Signal<AppState>>();
    let layout = use_adaptive_layout();
    let navigator = use_navigator();
    let phone = layout() == AdaptiveLayout::Mobile;
    rsx! {
        crate::components::shared::modals::SettingsPage {
            app, active,
            initial_section: section,
            initial_item: item,
            skills_project,
            mobile_section_route,
            mobile_layout: phone,
            on_close: move |_| { navigator.replace(AppRoute::Chat {}); },
        }
    }
}

#[component]
pub(crate) fn NotFound(route: Vec<String>) -> Element {
    let navigator = use_navigator();
    use_effect(move || {
        let _ = &route;
        navigator.replace(AppRoute::Chat {});
    });
    rsx! { Div { class: "h-[var(--kanto-viewport-height,_100dvh)] bg-kanto-canvas" } }
}

pub(crate) fn adaptive_layout(viewport: Option<crate::Viewport>) -> AdaptiveLayout {
    // Components rendered outside a platform composition (tests, SSR fixtures)
    // have no measured viewport; they get the deterministic desktop layout.
    match viewport {
        Some(viewport) if viewport.0().0 <= 768.0 => AdaptiveLayout::Mobile,
        _ => AdaptiveLayout::Desktop,
    }
}

pub(crate) fn use_adaptive_layout() -> Memo<AdaptiveLayout> {
    let viewport = try_use_context::<crate::Viewport>();
    use_memo(move || adaptive_layout(viewport))
}

/// The wide desktop layout: a window wider than 768px.
pub(crate) fn use_wide_layout() -> bool {
    let layout = use_adaptive_layout();
    layout() == AdaptiveLayout::Desktop
}

/// The wide layout, followed across resizes only while `watch` is set. A
/// settled row that draws the same at every width reads it without
/// subscribing, so a resize never re-renders it.
pub(crate) fn use_wide_layout_when(watch: bool) -> bool {
    let layout = use_adaptive_layout();
    let current = if watch { layout() } else { *layout.peek() };
    current == AdaptiveLayout::Desktop
}

#[cfg(test)]
mod tests {
    use super::*;

    #[component]
    fn LayoutProbe() -> Element {
        let layout = use_adaptive_layout();
        rsx! {
            span { if layout() == AdaptiveLayout::Mobile { "mobile" } else { "desktop" } }
        }
    }

    fn fixture(width: f64) -> Element {
        let size = Signal::new((width, 844.0));
        use_context_provider(|| crate::Viewport(size.into()));
        rsx! { LayoutProbe {} }
    }

    #[test]
    fn unmeasured_initial_layout_is_deterministically_wide() {
        fn fixture() -> Element {
            rsx! { LayoutProbe {} }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        assert!(dioxus::ssr::render(&dom).contains("desktop"));
        dom.render_immediate_to_vec();
        assert!(dioxus::ssr::render(&dom).contains("desktop"));
    }

    #[test]
    fn only_phone_widths_select_the_mobile_layout() {
        for (width, expected) in [
            (320.0, "mobile"),
            (360.0, "mobile"),
            (390.0, "mobile"),
            (768.0, "mobile"),
            (769.0, "desktop"),
            (1366.0, "desktop"),
        ] {
            let mut dom = VirtualDom::new_with_props(fixture, width);
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            assert!(html.contains(expected), "width {width}: {html}");
        }
    }
}
