//! One Web content tree. Width changes chrome/styles, never editor/feed/Frame
//! parentage or the original authenticated platform/session context.
use super::{PhoneComposer, RetainedComposer};
use crate::{
    components::{
        desktop::{sidebar::Sidebar, top_bar::TitleRow},
        mobile::{
            page_height,
            shell::{
                web_drawer_width, MobileGreeting, MobileTopBar, PhoneNavigation,
                WebPresentationMotion,
            },
            ComposerDrawer, DrawerPage,
        },
    },
    features::conversations::transcript::{ChatLoadingState, ChatTranscript, TranscriptStyle},
    models::{AppState, ModalView},
    primitives::controls::{Div, Main},
};
use dioxus::prelude::*;

const WIDE_TRANSCRIPT: TranscriptStyle = TranscriptStyle {
    scroll_class: "flex-1 overflow-y-scroll pt-7 pb-6 [scrollbar-width:none] [overscroll-behavior:contain] [&::-webkit-scrollbar]:hidden",
    column_class: "mx-auto flex w-[min(840px,calc(100%_-_40px))] flex-col gap-[18px] px-0",
    scroll_style: "",
};
const PHONE_TRANSCRIPT: TranscriptStyle = TranscriptStyle {
    scroll_class: "flex-1 overflow-y-scroll pt-[calc(20px+env(safe-area-inset-top,0px))] pb-6 [scrollbar-width:none] [-webkit-overflow-scrolling:touch] [overscroll-behavior:contain] [&::-webkit-scrollbar]:hidden",
    column_class: "mx-auto flex w-full max-w-[816px] flex-col gap-[18px] px-3.5",
    scroll_style: "scroll-padding-bottom: calc(var(--mobile-composer-height, 0px) + 16px);",
};

#[component]
pub(crate) fn ResponsiveShell(
    mut app: Signal<AppState>,
    active: bool,
    phone: bool,
    has_messages: bool,
    on_send: EventHandler<()>,
    on_new_chat: Callback<(), bool>,
    on_load_chat: Callback<usize, bool>,
    on_open_modal: EventHandler<ModalView>,
    on_close_sidebar: EventHandler<()>,
    on_toggle_sidebar: EventHandler<()>,
) -> Element {
    let mut sheet_open = use_signal(|| false);
    let mut sheet_page = use_signal(|| DrawerPage::Actions);
    let sheet_height = use_signal(|| None::<(DrawerPage, f64)>);
    let actions_height = use_signal(|| 378.0_f64);
    let composer_height = use_signal(|| 0.0_f64);
    let mut space_above_composer = use_signal(|| None::<f64>);
    let mut chat_edge = use_signal(|| None::<(usize, bool)>);
    let viewport = try_consume_context::<crate::Viewport>();
    let drawer_width =
        use_signal(|| web_drawer_width(viewport.map(|v| (v.0)().0).unwrap_or(390.0)));
    let reduced = try_consume_context::<crate::features::appearance::Appearance>()
        .is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    use_effect(use_reactive!(|phone, active| {
        if !phone || !active {
            sheet_open.set(false);
        }
    }));
    crate::features::back::use_back_handler(move || {
        if !phone || !active {
            return false;
        }
        let snapshot = app.peek();
        let picker = snapshot.runtime.picker.is_some();
        let modal = snapshot.ui.active_modal.is_some();
        let navigation = snapshot.ui.sidebar_open;
        drop(snapshot);
        if picker {
            app.write().runtime.picker = None;
        } else if modal {
            app.write().ui.active_modal = None;
        } else if navigation {
            app.write().ui.sidebar_open = false;
        }
        picker || modal || navigation
    });
    let load_chat = use_callback(move |id| {
        on_load_chat.call(id);
    });
    crate::features::workspace::dashboard::use_startup(app, active && !phone, load_chat);
    let mut visited_schedules = use_signal(|| false);
    // Scheduled stays mounted while its tab is open; closing the tab drops it.
    use_effect(move || {
        let state = app.read();
        let (front, open) = (state.ui.desktop_scheduled, state.ui.scheduled_tab.is_some());
        drop(state);
        if !phone && (front || !open) {
            visited_schedules.set(front);
        }
    });
    let snapshot = app.read();
    // A message still sending is part of the chat: no empty-chat view behind it.
    let has_messages = has_messages
        || crate::features::chat_sessions::pending_send::pending_message(&snapshot).is_some();
    let scheduled = !phone && snapshot.ui.desktop_scheduled;
    let showing_dashboard = !phone && crate::features::workspace::tabs::showing(&snapshot);
    let dashboard_open = !phone && snapshot.ui.dashboard_tab.is_some();
    let chat_hidden = scheduled || showing_dashboard;
    let blocked =
        !active || snapshot.ui.active_modal.is_some() || snapshot.runtime.picker.is_some();
    let workspace_open = crate::features::workspace::is_open(&snapshot);
    let at_bottom = !snapshot.chat.loading_chat
        && (!has_messages || chat_edge() == Some((snapshot.chat.selected_chat, true)));
    let shown_sheet = phone && active && sheet_open();
    let collapsed = snapshot.ui.desktop_sidebar_collapsed;
    let selected_chat = snapshot.chat.selected_chat;
    let editor_tab = crate::features::projects::editor::showing(&snapshot);
    let backdrop_scene = crate::features::appearance::background::scene(
        chat_hidden || editor_tab.is_some(),
        has_messages || snapshot.chat.loading_chat,
    );
    let pane_style = format!("--mobile-composer-height:{}px;", composer_height());
    let loading_class = if phone {
        "chat-loading-state flex min-w-0 flex-1 items-start justify-center px-5 pt-10"
    } else {
        "chat-loading-state flex min-w-0 flex-1 items-start justify-center px-5 pt-7"
    };
    rsx! {
        style { dangerous_inner_html: include_str!("layout.css") }
        style { dangerous_inner_html: include_str!("../mobile/shell/phone.css") }
        style { dangerous_inner_html: include_str!("../mobile/chat/phone.css") }
        Div { class: "responsive-web-shell h-full w-full min-h-0", "data-phone": phone.to_string(),
            WebPresentationMotion {
                phone, navigation_open: snapshot.ui.sidebar_open, drawer_width: drawer_width(),
                composer_open: shown_sheet,
                composer_height: page_height(sheet_page(), actions_height(), sheet_height()), at_bottom,
                navigation_blocked: blocked || shown_sheet || workspace_open,
                composer_blocked: blocked || snapshot.ui.sidebar_open || workspace_open, reduced,
                on_navigation: move |open| { app.write().ui.sidebar_open = open; },
                on_composer: move |open| {
                    if open { sheet_page.set(DrawerPage::Actions); }
                    sheet_open.set(open);
                    crate::primitives::focus::request(if open { "mobile-composer-drawer" } else { "mobile-composer-trigger" });
                },
                if !phone { TitleRow { app } }
                if phone {
                    PhoneNavigation { app, open: active && snapshot.ui.sidebar_open, width: drawer_width,
                        on_new_chat, on_load_chat, on_open_modal, on_close: on_close_sidebar }
                } else {
                    Div { class: "desktop-sidebar-motion", "data-collapsed": collapsed.to_string(),
                        "data-compact": "false", "data-reduced": reduced.to_string(),
                        inert: (collapsed || !active).then_some(""), aria_hidden: collapsed.to_string(),
                        Sidebar { app, active_modal: snapshot.ui.active_modal,
                            projects: crate::features::projects::catalog(&snapshot),
                            selected_chat: snapshot.chat.selected_chat,
                            selected_project: crate::features::projects::selected_value(&snapshot),
                            on_new_chat: move |_| { on_new_chat.call(()); },
                            on_load_chat: load_chat,
                            on_open_modal,
                            dashboard: true }
                    }
                }
                // Main, Frame and content are outside the chrome branch. No
                // width-specific key, parallel shell, textarea or hidden reader.
                Main { id: (!phone).then_some("chat-session-panel"), role: (!phone).then_some("tabpanel"),
                    class: if phone { "mobile-main-pane min-h-0 overflow-clip relative flex flex-1 flex-col" }
                        else { "kanto-main-pane relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-kanto-canvas" },
                    style: pane_style,
                    if !phone { crate::features::appearance::background::WideBackdrop { scene: backdrop_scene } }
                    // A phone's editor replaces the whole pane. On desktop the notices stay
                    // above it, and only the chat content gives way.
                    if let (true, Some(tab)) = (phone, editor_tab) { crate::features::projects::editor::EditorTabView { app, tab, phone } }
                    crate::features::workspace::dashboard::MainTrack { app, dashboard_open, showing: showing_dashboard, scheduled,
                        schedules: visited_schedules(), active, panels: !phone, reduced, on_load_chat: load_chat,
                    Div { class: if phone { "desktop-chat-view flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden" } else { "kanto-main-panel kanto-main-chat desktop-chat-view flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden" },
                        hidden: (phone && chat_hidden) || (phone && editor_tab.is_some()), "data-dashboard-focused": showing_dashboard.to_string(), aria_hidden: (!phone).then(|| chat_hidden.to_string()), inert: (!active || chat_hidden).then_some(""),
                    crate::features::workspace::Frame { app, on_load_chat: load_chat, phone, suspended: !active || shown_sheet || chat_hidden, corner: !phone,
                        Div { class: if phone { "mobile-pane-heading shrink-0 z-50" } else { "shrink-0" },
                            if phone {
                                MobileTopBar { app, on_toggle_sidebar: move |_| {
                                    on_toggle_sidebar.call(());
                                    crate::primitives::focus::request("mobile-navigation-drawer");
                                } }
                            }
                            if let Some(message) = snapshot.ui.project_load_error.as_deref() {
                                Div { class: "shrink-0 border-b border-kanto-border bg-kanto-panel px-4 py-2 text-xs leading-5 text-kanto-danger", role: "alert", "{message}" }
                            }
                        }
                        if let (false, Some(tab)) = (phone, editor_tab) { crate::features::projects::editor::EditorTabView { app, tab } }
                        Div { class: if phone { "responsive-conversation-content contents" } else { "responsive-conversation-content composer-layout relative flex min-h-0 flex-1 flex-col overflow-hidden" }, hidden: editor_tab.is_some(),
                            style: if phone { None } else { space_above_composer().map(|height| format!("--composer-space-above:{height}px")) },
                            Div { class: if phone { "mobile-chat-layer min-h-0 overflow-clip [background:var(--bg-main)] relative flex flex-1 flex-col" }
                                    else { "responsive-transcript relative flex min-h-0 w-full flex-1 flex-col overflow-hidden" },
                                onresize: move |event: ResizeEvent| {
                                    if !phone {
                                        if let Ok(size) = event.data().get_border_box_size() {
                                            let height = size.height.floor();
                                            if height.is_finite() && Some(height) != *space_above_composer.peek() {
                                                space_above_composer.set(Some(height));
                                            }
                                        }
                                    }
                                },
                                if snapshot.chat.loading_chat {
                                    ChatLoadingState { class: loading_class }
                                } else if has_messages {
                                    // Same component and reading_scope across resize.
                                    ChatTranscript { app, messages: snapshot.chat.messages.clone(),
                                        style: if phone { PHONE_TRANSCRIPT } else { WIDE_TRANSCRIPT },
                                        on_scroll_edge: move |at_bottom| {
                                            let next = Some((selected_chat, at_bottom));
                                            if *chat_edge.peek() != next { chat_edge.set(next); }
                                        },
                                    }
                                } else if phone { MobileGreeting {} }
                            }
                            RetainedComposer { app, on_send, has_messages: has_messages || snapshot.chat.loading_chat,
                                shell_sheet: true,
                                phone: phone.then_some(PhoneComposer { height: composer_height, open: sheet_open, page: sheet_page }),
                            }
                            // Wide layouts show the stats in the composer's project row.
                            if phone { crate::features::developer::MetricsFooter { app } }
                        }
                    }
                    }
                    }
                }
                ComposerDrawer { app, open: shown_sheet, page: sheet_page, sheet_height, actions_height,
                    on_close: move |_| {
                        sheet_open.set(false);
                        crate::primitives::focus::request("mobile-composer-trigger");
                    },
                }
            }
        }
    }
}
