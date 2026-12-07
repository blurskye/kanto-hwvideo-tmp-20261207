use crate::primitives::controls::{Button, Div, Main};
use dioxus::prelude::*;

use crate::components::desktop::chat::{DesktopChatArea, DesktopChatLoadingState};
use crate::components::desktop::composer::LandingView;
use crate::components::desktop::sidebar::Sidebar;
use crate::components::desktop::top_bar::{TitleRow, TopBar};
use crate::models::AppState;
use crate::models::ModalView;

#[component]
pub(crate) fn DesktopShell(
    app: Signal<AppState>,
    has_messages: bool,
    on_send: EventHandler<()>,
    on_new_chat: EventHandler<()>,
    on_load_chat: EventHandler<usize>,
    on_open_modal: EventHandler<ModalView>,
    #[props(default = true)] active: bool,
    #[props(default)] compact: bool,
) -> Element {
    crate::features::workspace::dashboard::use_startup(app, active && !compact, on_load_chat);
    let controls = crate::components::desktop::composer::compact::provide();
    use_context_provider(|| controls);
    let mut visited_schedules = use_signal(|| false);
    // Scheduled stays mounted while its tab is open; closing the tab drops it.
    use_effect(move || {
        let state = app.read();
        let (front, open) = (state.ui.desktop_scheduled, state.ui.scheduled_tab.is_some());
        drop(state);
        if front || !open {
            visited_schedules.set(front);
        }
    });
    let snapshot = app.read();
    // A message still sending is part of the chat: no empty-chat view behind it.
    let has_messages = has_messages
        || crate::features::chat_sessions::pending_send::pending_message(&snapshot).is_some();
    let scheduled = snapshot.ui.desktop_scheduled;
    let showing_dashboard = !compact && crate::features::workspace::tabs::showing(&snapshot);
    let dashboard_open = !compact && snapshot.ui.dashboard_tab.is_some();
    let chat_hidden = scheduled || showing_dashboard;
    let appearance = try_consume_context::<crate::features::appearance::Appearance>();
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    // The browser animates CSS spacers without remounting the editor.
    let composer_layout = "composer-layout";
    let collapsed = if compact {
        !snapshot.ui.sidebar_open
    } else {
        snapshot.ui.desktop_sidebar_collapsed
    };
    let editor_tab = crate::features::projects::editor::showing(&snapshot);
    let editor_title = editor_tab
        .and_then(|tab| snapshot.projects.editor_tabs.tab(tab))
        .map(|tab| tab.label.clone());
    rsx! {
        // The wide window is a grid: the title row over the sidebar and the inset
        // panel. A narrow window keeps the plain flex row of its parent.
        Div { class: "desktop-window", "data-compact": compact.to_string(),
        if !compact { TitleRow { app } }
        Div { class: "desktop-sidebar-motion", "data-collapsed": collapsed.to_string(),
            "data-compact": compact.to_string(),
            "data-reduced": reduced.to_string(), inert: if collapsed || !active { Some("") } else { None },
            aria_hidden: collapsed.to_string(),
            Sidebar {
                app,
                active_modal: snapshot.ui.active_modal,
                projects: crate::features::projects::catalog(&snapshot),
                selected_chat: snapshot.chat.selected_chat,
                selected_project: crate::features::projects::selected_value(&snapshot),
                on_new_chat,
                on_load_chat,
                on_open_modal,
                dashboard: !compact,
            }
        }
        if compact && !collapsed {
            Button { class: "kanto-compact-navigation-backdrop", aria_label: "Close navigation", tabindex: "-1",
                onclick: move |_| { let mut app = app; app.write().ui.sidebar_open = false; } }
        }
        Main { id: (!compact).then_some("chat-session-panel"), role: (!compact).then_some("tabpanel"),
            class: "kanto-main-pane relative flex min-w-0 flex-1 flex-col overflow-hidden bg-kanto-canvas",
            inert: if compact && !collapsed { Some("") } else { None },
            if !compact {
                crate::features::appearance::background::WideBackdrop {
                    scene: crate::features::appearance::background::scene(
                        chat_hidden || editor_tab.is_some(),
                        has_messages || snapshot.chat.loading_chat,
                    ),
                }
            }
            crate::features::workspace::dashboard::MainTrack { app, dashboard_open, showing: showing_dashboard, scheduled,
                schedules: visited_schedules(), active, panels: !compact, reduced, on_load_chat,
            Div { class: if compact { "desktop-chat-view flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden" } else { "kanto-main-panel kanto-main-chat desktop-chat-view flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden" },
                hidden: compact && chat_hidden, "data-dashboard-focused": showing_dashboard.to_string(), aria_hidden: (!compact).then(|| chat_hidden.to_string()), inert: (!active || chat_hidden).then_some(""),
            crate::features::workspace::Frame { app, on_load_chat, suspended: !active || chat_hidden, corner: !compact,
            // Only a narrow window has a header row; the wide one names the chat in its tab.
            if compact { TopBar { app, on_new_chat: Some(on_new_chat), editor_title } }
            if let Some(message) = snapshot.ui.project_load_error.as_deref() {
                Div { class: "shrink-0 border-b border-kanto-border bg-kanto-panel px-5 py-2 text-xs leading-5 text-kanto-danger", role: "alert", "{message}" }
            }
            // The editor takes the conversation place under the same header. The chat stays
            // mounted under it, so its drafts and editors survive.
            if let Some(tab) = editor_tab { crate::features::projects::editor::EditorTabView { app, tab } }
            Div { class: "{composer_layout} relative flex min-h-0 flex-1 flex-col overflow-hidden", hidden: editor_tab.is_some(),
                if snapshot.chat.loading_chat {
                    DesktopChatLoadingState {}
                } else if has_messages {
                    DesktopChatArea { app, messages: snapshot.chat.messages.clone() }
                }
                // Loading replaces only the transcript. Keep the same editor,
                // toolbar and docking state across an existing-chat switch.
                LandingView {
                    app,
                    has_messages: has_messages || snapshot.chat.loading_chat,
                    on_send,
                }
                // Wide layouts show the stats in the composer's project row.
                if compact { crate::features::developer::MetricsFooter { app } }
            }
            }
            }
            }
        }
        }
        // No conversation container, split transform, Main overflow or composer
        // stage may clip the keyboard-aware sheet. The shell stays mounted.
        crate::components::desktop::composer::compact::Sheet { app, controls, compact: compact && active }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    fn messages() -> Vec<crate::features::conversations::state::ChatMessage> {
        (1..=24).map(|id| crate::features::conversations::state::ChatMessage { plan_request: false,
            attachments: Vec::new(),
            id,
            role: if id % 2 == 1 { crate::features::conversations::state::MessageRole::User } else { crate::features::conversations::state::MessageRole::Assistant },
            content: if id % 2 == 1 { "hello".into() } else {
                "This is a populated conversation. The transcript must stay as wide as the composer, with normal wrapping and scrolling. ".repeat(4)
            },
            tool: None, persisted: true,
            reminder_names: Vec::new(),
        }).collect()
    }

    fn initialize_editor_owner(mut app: Signal<AppState>) {
        app.with_mut(|state| {
            state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            });
            crate::features::chat_sessions::state::synchronize(state);
        });
    }

    fn scene(control: Rc<RefCell<Option<Signal<AppState>>>>) -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.chat.selected_chat = 1;
            state.chat.messages = messages();
            state.chat.input = "retained fixture draft".into();
            state
        });
        use_hook(|| {
            initialize_editor_owner(app);
            *control.borrow_mut() = Some(app);
        });
        use_context_provider(|| app);
        crate::features::goal::provide(
            Err(kanto_client::connection::ClientError::Unauthorized),
            String::new(),
        );
        crate::features::conversations::transcript::provide(app);
        crate::platform::clipboard::provide();
        crate::features::workspace::provide(app);
        rsx! {
            div { style: "height:100dvh;display:flex",
                DesktopShell { app, has_messages: !app.read().chat.messages.is_empty(),
                    on_send: |_| {}, on_new_chat: |_| {}, on_load_chat: |_| {}, on_open_modal: |_| {},
                }
            }
        }
    }

    fn live_scene(
        control: (
            Rc<RefCell<Option<Signal<AppState>>>>,
            Rc<RefCell<Option<Signal<crate::features::live_run::LiveRun>>>>,
        ),
    ) -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.chat.selected_chat = 1;
            state.chat.messages = messages();
            state.chat.input = "retained fixture draft".into();
            state
        });
        let live = crate::features::live_run::provide();
        *control.1.borrow_mut() = Some(live);
        use_hook(|| {
            initialize_editor_owner(app);
            *control.0.borrow_mut() = Some(app);
        });
        use_context_provider(|| app);
        crate::features::goal::provide(
            Err(kanto_client::connection::ClientError::Unauthorized),
            String::new(),
        );
        crate::features::conversations::transcript::provide(app);
        crate::platform::clipboard::provide();
        crate::features::workspace::provide(app);
        rsx! {
            div { style: "height:100dvh;display:flex",
                DesktopShell { app, has_messages: true,
                    on_send: |_| {}, on_new_chat: |_| {}, on_load_chat: |_| {}, on_open_modal: |_| {},
                }
            }
        }
    }

    /// Regression guard for the streaming split: token deltas write only the
    /// `LiveRun` signal, so the durable transcript and every settled row must be
    /// untouched until the message settles into `AppState`.
    #[test]
    fn streaming_deltas_do_not_rebuild_the_durable_transcript() {
        let app_control = Rc::new(RefCell::new(None));
        let live_control = Rc::new(RefCell::new(None));
        let mut dom =
            VirtualDom::new_with_props(live_scene, (app_control.clone(), live_control.clone()));
        dom.rebuild_in_place();
        let mut app = app_control.borrow().unwrap();
        let mut live = live_control.borrow().unwrap();
        live.with_mut(|state| {
            state.message_id = 24;
            state.chat_id = 1;
            state.role = crate::features::conversations::state::MessageRole::Assistant;
        });
        let transcript_before = crate::features::conversations::transcript::transcript_renders();
        let messages_before = crate::features::conversations::transcript::message_renders();
        let durable_before = app.peek().chat.messages[23].content.clone();
        for _ in 0..40 {
            live.write().content.push('x');
            dom.render_immediate_to_vec();
        }
        assert_eq!(
            crate::features::conversations::transcript::transcript_renders(),
            transcript_before,
            "live deltas must not rebuild the durable transcript"
        );
        assert_eq!(
            crate::features::conversations::transcript::message_renders() - messages_before,
            40,
            "only the streaming row re-renders per delta"
        );
        assert_eq!(live.peek().content.len(), 40);
        assert_eq!(
            app.peek().chat.messages[23].content,
            durable_before,
            "the durable row is untouched while tokens stream"
        );
        // Settling appends the tail to AppState and rebuilds the transcript once.
        let settled = live.peek().content.clone();
        app.with_mut(|state| state.chat.messages[23].content.push_str(&settled));
        live.with_mut(|state| *state = crate::features::live_run::LiveRun::default());
        dom.render_immediate_to_vec();
        assert!(
            crate::features::conversations::transcript::transcript_renders() > transcript_before
        );
        assert_eq!(
            app.peek().chat.messages[23].content.len(),
            durable_before.len() + 40
        );
    }

    #[test]
    fn wide_window_has_one_title_row_and_no_chat_header() {
        let control = Rc::new(RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(scene, control.clone());
        dom.rebuild_in_place();
        dom.render_immediate_to_vec();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("class=\"desktop-title-row\"").count(), 1);
        let row = html
            .split("class=\"desktop-title-row\"")
            .nth(1)
            .unwrap()
            .split("</header>")
            .next()
            .unwrap();
        assert!(row.contains("aria-label=\"Hide sidebar\""));
        assert!(row.contains("role=\"tablist\""));
        assert!(row.contains("aria-label=\"New chat tab\""));
        // The title lives in the tab: no header row, heading or machine line.
        assert!(!html.contains("class=\"kanto-top-bar"));
        assert!(!html.contains("class=\"chat-heading"));
        assert!(!html.contains("class=\"desktop-brand"));
        // The side panel button is the panel's corner, once.
        assert_eq!(html.matches("class=\"kanto-workspace-toggle\"").count(), 1);
        let corner = html
            .split("class=\"kanto-workbench-corner\"")
            .nth(1)
            .unwrap();
        assert!(corner.contains("aria-label=\"Show side panel\""));
    }

    #[test]
    fn reopened_sidebar_removes_inert_attribute_without_remounting() {
        let control = Rc::new(RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(scene, control.clone());
        dom.rebuild_in_place();
        let mut app = control.borrow().unwrap();
        for collapsed in [true, false, true, false] {
            app.write().ui.desktop_sidebar_collapsed = collapsed;
            let mutations = dom.render_immediate_to_vec();
            let html = dioxus::ssr::render(&dom);
            let rail = html
                .split("desktop-sidebar-motion")
                .nth(1)
                .unwrap()
                .split('>')
                .next()
                .unwrap();
            assert_eq!(rail.contains(" inert="), collapsed, "{rail}");
            assert!(!mutations.edits.iter().any(|edit| matches!(edit, dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")));
        }
    }

    fn export(dom: &VirtualDom, name: &str) -> String {
        let html = dioxus::ssr::pre_render(dom);
        if let Ok(directory) = std::env::var("KANTO_TEST_TRANSCRIPT_DIR") {
            let css = include_str!("../../../assets/tailwind.css");
            let colors = include_str!("../../features/appearance/dark.css");
            std::fs::write(std::path::Path::new(&directory).join(name), format!("<!doctype html><meta charset=utf-8><style>{css}:root{{{colors}}}body{{margin:0;background:var(--kanto-canvas);color:var(--kanto-text-primary);font-family:system-ui}}</style>{html}")).unwrap();
        }
        html
    }

    /// Settled transcript rows must not re-render when the draft changes: they
    /// take plain props and memoize, so typing cost stays off the transcript.
    #[test]
    fn draft_keystrokes_do_not_rebuild_settled_rows() {
        let control = Rc::new(RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(scene, control.clone());
        dom.rebuild_in_place();
        let mut app = control.borrow().unwrap();
        let messages_before = crate::features::conversations::transcript::message_renders();
        let pages_before = crate::features::conversations::transcript::message_pages_renders();
        for index in 0..20u8 {
            app.write().chat.input.push((b'a' + index % 26) as char);
            dom.render_immediate_to_vec();
        }
        assert_eq!(
            crate::features::conversations::transcript::message_renders(),
            messages_before,
            "settled message rows memoize across draft writes"
        );
        assert_eq!(
            crate::features::conversations::transcript::message_pages_renders(),
            pages_before,
            "paged rows memoize across draft writes"
        );
    }

    #[test]
    fn populated_chat_keeps_the_composer_mounted_through_loading() {
        let control = Rc::new(RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(scene, control.clone());
        dom.rebuild_in_place();
        export(&dom, "populated.html");
        let mut app = control.borrow().unwrap();
        app.with_mut(|state| {
            state.chat.messages.truncate(2);
            state.chat.messages[0].content = "helloi".into();
            state.chat.messages[1].content = "This is a".into();
            state.chat.messages[1].persisted = false;
            state.chat.pending_run_chat_id = Some(1);
        });
        dom.render_immediate_to_vec();
        export(&dom, "streaming.html");
        app.with_mut(|state| {
            state.chat.selected_chat = 2;
            state.chat.messages.clear();
            state.chat.loading_chat = true;
        });
        dom.render_immediate_to_vec();
        let loading = export(&dom, "loading.html");
        app.with_mut(|state| {
            state.chat.loading_chat = false;
            state.chat.messages = messages();
        });
        let loaded = dom.render_immediate_to_vec();
        export(&dom, "loaded.html");
        assert!(
            loading.contains("<textarea"),
            "Loading must not remove the composer"
        );
        assert!(loading.contains("composer-stage-bottom"));
        assert!(!loaded.edits.iter().any(|edit| matches!(edit, dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")), "Loading must not create a replacement editor");
        assert_eq!(app.peek().chat.input, "retained fixture draft");
    }
}
