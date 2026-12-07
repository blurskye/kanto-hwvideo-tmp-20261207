//! The phone tools frame, after the design mock's PhoneTools: where you are on
//! top (a website's address pill, or a plain title), one bottom bar, and bottom
//! sheets for the open tools and the rare actions. Tool readers stay in Pane;
//! the browser draws its own address pill.
use super::*;
use crate::primitives::controls::Nav;

mod icons;
mod sheets;

pub(super) use icons::PhoneIcon;

/// Actions lent by the exact browser pane/tab on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WebAction {
    Back,
    Forward,
    Keyboard,
    Settings,
    TakeControl,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct WebMenu {
    pub(crate) pane: u64,
    pub(crate) tab: u64,
    pub(crate) running: bool,
    pub(crate) needs_take: bool,
}

/// The browser on screen lends the bottom bar navigation and More actions.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Web {
    /// The browser tab whose page takes keys now.
    pub(crate) ready: Signal<Option<(u64, u64)>>,
    pub(crate) menu: Signal<Option<WebMenu>>,
    /// An action asked of that pane and tab.
    pub(crate) asked: Signal<Option<(u64, u64, WebAction)>>,
}

impl Web {
    /// Recheck the captured selection at the click, not just when the menu rendered.
    pub(crate) fn request(
        mut self,
        app: &AppState,
        scope: &Scope,
        pane: u64,
        tab: u64,
        action: WebAction,
    ) -> bool {
        if !scope.current(app)
            || !app.workspace.get(scope).is_some_and(|entry| {
                entry.open
                    && entry.id == pane
                    && entry.active == tab
                    && entry.tool() == Some(Tool::Browser)
            })
        {
            return false;
        }
        self.asked.set(Some((pane, tab, action)));
        true
    }
}

pub(super) fn use_web() -> Web {
    use_context_provider(|| Web {
        ready: Signal::new(None),
        menu: Signal::new(None),
        asked: Signal::new(None),
    })
}

/// What a tab is called on the phone: a website without an address is a New tab.
fn tab_name(tab: &state::Tab) -> String {
    match tab.tool {
        Tool::Browser if tab.browser.url.is_empty() || tab.browser.url == "about:blank" => {
            "New tab".into()
        }
        _ => tab.label(),
    }
}

/// An address as the phone shows it: no `https://`, no trailing slash.
pub(crate) fn shown_url(url: &str) -> &str {
    let short = url.strip_prefix("https://").unwrap_or(url);
    short.strip_suffix('/').unwrap_or(short)
}

/// The top of every tool but a website and the Editor: its name, and on a
/// terminal what it may do on its computer.
#[component]
pub(super) fn Top(
    entry: state::Entry,
    /// A group's or a started chat's bot: its face at the bar's end.
    #[props(default)]
    face: Option<String>,
    #[props(default)] on_terminal_controls: EventHandler<()>,
) -> Element {
    // A command's output is titled by its command.
    if let Some(job) = entry.shown_command() {
        let command = job.command.clone();
        return rsx! {
            header { class: "phone-tool-top phone-tool-title",
                h2 { class: "phone-tool-command", "{command}" }
            }
        };
    }
    let tab = entry.tab(entry.active).cloned();
    if tab
        .as_ref()
        .is_some_and(|tab| matches!(tab.tool, Tool::Browser | Tool::Editor))
    {
        return rsx! {};
    }
    let title = tab.as_ref().map_or_else(|| "Open a tool".into(), tab_name);
    rsx! {
        header { class: "phone-tool-top phone-tool-title",
            h2 { "{title}" }
            if let Some(id) = face {
                {
                    let name = try_consume_context::<Signal<AppState>>()
                        .and_then(|app| app.read().bots.by_id(&id).map(|bot| bot.name.clone()))
                        .unwrap_or_else(|| id.clone());
                    rsx! {
                        span { class: "workbench-who-phone", role: "img", aria_label: "{name}", title: "{name}",
                            crate::components::shared::avatar::BotAvatar { id: id.clone(), size: 20, badge: false }
                        }
                    }
                }
            }
            if entry.tool() == Some(Tool::Terminal) {
                // The mock has no access badge; this is only the way into the controls.
                Button { class: "phone-tool-badge", r#type: "button", aria_label: "Terminal controls",
                    title: "Terminal controls",
                    onclick: move |_| on_terminal_controls.call(()),
                    PhoneIcon { name: "more" }
                }
            }
        }
    }
}

/// An empty panel lists what to open. Nothing starts until a choice is made.
#[component]
pub(super) fn Surfaces(
    app: Signal<AppState>,
    scope: Scope,
    active: bool,
    composing: bool,
) -> Element {
    rsx! {
        Div { class: "phone-surfaces", role: "group", aria_labelledby: "phone-surfaces-title",
            h2 { id: "phone-surfaces-title", "New tab" }
            for (index, choice) in offered(&app.read()).into_iter().enumerate() {
                {
                    let scope = scope.clone();
                    let note = launch_blocker(&app.read(), &scope, choice, true);
                    let divider = choice.place() && index == Tool::ALL.len();
                    rsx! {
                        if divider { div { key: "divider-{index}", class: "phone-tool-divider", role: "separator" } }
                        Button { key: "{choice.label()}", r#type: "button", disabled: !active || composing || note.is_some(), title: note,
                            onclick: move |_| {
                                if active && !composing && scope.current(&app.peek()) { sheets::open(app, &scope, choice, false); }
                            },
                            PhoneIcon { name: sheets::icon(choice) }
                            span { "{choice.label()}" }
                                if let Some(hint) = note { small { class: "workspace-launch-hint", "{hint}" } }
                        }
                    }
                }
            }
        }
    }
}

/// The phone's bottom bar on every tool, in fixed places: the chat, Back and
/// Forward on a website, the open tools with their count, and More.
#[component]
pub(super) fn Bar(
    app: Signal<AppState>,
    entry: state::Entry,
    active: bool,
    composing: bool,
    /// Drawn under the Editor, which is its own screen on a phone.
    #[props(default)]
    editor: bool,
) -> Element {
    let mut tools = use_signal(|| false);
    let mut more = use_signal(|| false);
    let web = try_use_context::<Web>();
    let switch_id = format!("phone-tools-switch-{}", entry.id);
    let more_id = format!("phone-tools-more-{}", entry.id);
    use_effect(use_reactive!(|active| {
        if !active {
            tools.set(false);
            more.set(false);
        }
    }));
    let busy = use_busy_tabs(&entry);
    let rows = sheets::rows(&app.read(), &entry, editor);
    let count = rows.len();
    let browser = (!editor && entry.tool() == Some(Tool::Browser)).then_some(entry.active);
    let ready =
        browser.is_some_and(|tab| web.is_some_and(|web| (web.ready)() == Some((entry.id, tab))));
    let back_scope = entry.scope.clone();
    let disabled = !active || composing;
    let nav_scope = entry.scope.clone();
    let pane = entry.id;
    let nav = use_callback(move |forward: bool| {
        if let (Some(tab), Some(web)) = (browser, web) {
            web.request(
                &app.peek(),
                &nav_scope,
                pane,
                tab,
                if forward {
                    WebAction::Forward
                } else {
                    WebAction::Back
                },
            );
        }
    });
    rsx! {
        style { dangerous_inner_html: include_str!("phone.css") }
        Nav { class: "phone-tool-bar", aria_label: "Tools panel",
            Button { r#type: "button", aria_label: "Back to chat", disabled,
                onclick: move |_| {
                    if editor { crate::features::projects::editor::show_chat(app); }
                    close(app, &back_scope);
                },
                PhoneIcon { name: "chat" }
            }
            if browser.is_some() {
                Button { r#type: "button", aria_label: "Back", disabled: disabled || !ready, onclick: move |_| nav.call(false),
                    PhoneIcon { name: "back" }
                }
                Button { r#type: "button", aria_label: "Forward", disabled: disabled || !ready, onclick: move |_| nav.call(true),
                    PhoneIcon { name: "forward" }
                }
            } else {
                span {}
                span {}
            }
            if count > 0 {
                Button { id: switch_id.clone(), r#type: "button", aria_label: if count == 1 { "Tools, 1 open".to_string() } else { format!("Tools, {count} open") },
                    aria_haspopup: "dialog", aria_expanded: tools().to_string(), disabled,
                    onclick: move |_| tools.set(true),
                    span { class: "phone-tool-count", if count > 99 { "99+" } else { "{count}" } }
                }
                Button { id: more_id.clone(), r#type: "button", aria_label: "More", aria_haspopup: "dialog", aria_expanded: more().to_string(), disabled,
                    onclick: move |_| more.set(true),
                    PhoneIcon { name: "more" }
                }
            }
        }
        if tools() {
            sheets::ToolsSheet { app, entry: entry.clone(), rows, busy: busy(), active, editor,
                on_close: move |_| {
                    tools.set(false);
                    crate::primitives::focus::request(&switch_id);
                },
            }
        }
        if more() {
            sheets::MoreSheet { app, entry: entry.clone(), busy: busy(), editor,
                on_close: move |_| {
                    more.set(false);
                    crate::primitives::focus::request(&more_id);
                },
            }
        }
    }
}

#[component]
pub(super) fn EditorBackBar(app: Signal<AppState>) -> Element {
    rsx! {
        style { dangerous_inner_html: include_str!("phone.css") }
        Nav { class: "phone-tool-bar", aria_label: "Tools panel",
            Button { r#type: "button", aria_label: "Back to chat",
                onclick: move |_| crate::features::projects::editor::show_chat(app),
                PhoneIcon { name: "chat" }
            }
        }
    }
}

#[cfg(test)]
mod dismissal_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope {
            runtime_id: "runtime".into(),
            principal_id: "owner".into(),
            chat_id: 1,
            project_directory_id: None,
            owner: None,
        }
    }

    #[test]
    fn the_new_tab_page_offers_the_five_tools_in_design_order() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            rsx! { Surfaces { app, scope: scope(), active: true, composing: false } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        // The mock's new-tab choices (workbench/tabs.ts).
        let labels = ["Browser", "Terminal", "Editor", "Desktop", "Subagents"]
            .map(|label| html.find(&format!("<span>{label}</span>")).unwrap());
        assert!(labels.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(html.matches("<button").count(), 5);
        // Terminal and Editor need a project; Desktop needs the chat to exist.
        assert_eq!(html.matches("disabled").count(), 3, "{html}");
        assert!(!html.contains("Workflows"));
        assert!(!html.contains("Media"));
    }

    #[test]
    fn browser_actions_route_only_to_the_current_open_pane_and_tab() {
        fn fixture() -> Element {
            let mut state = AppState::default();
            state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            });
            let scope = Scope::capture(&state).unwrap();
            let entry = state.workspace.ensure(scope.clone());
            entry.open = true;
            let tab = entry.add(Tool::Browser).unwrap();
            let pane = entry.id;
            let mut web = use_web();
            for action in [
                WebAction::Keyboard,
                WebAction::Settings,
                WebAction::TakeControl,
            ] {
                assert!(web.request(&state, &scope, pane, tab, action));
                assert_eq!(*web.asked.peek(), Some((pane, tab, action)));
                web.asked.set(None);
                assert!(!web.request(&state, &scope, pane + 1, tab, action));
            }
            state.workspace.get_mut(&scope).unwrap().add(Tool::Browser);
            assert!(!web.request(&state, &scope, pane, tab, WebAction::TakeControl));
            assert!(web.asked.peek().is_none());
            rsx! {}
        }
        VirtualDom::new(fixture).rebuild_in_place();
    }

    #[test]
    fn addresses_drop_the_scheme_and_the_trailing_slash() {
        assert_eq!(
            shown_url("https://en.wikipedia.org/wiki/Web_browser"),
            "en.wikipedia.org/wiki/Web_browser"
        );
        assert_eq!(shown_url("https://example.com/"), "example.com");
        assert_eq!(shown_url("http://example.com/a"), "http://example.com/a");
    }

    fn frame(tool: Option<Tool>) -> String {
        fn fixture(tool: Option<Tool>) -> Element {
            crate::primitives::focus::provide();
            let mut app = use_signal(AppState::default);
            let editor = use_signal(EditorStore::default);
            let terminal = use_signal(TerminalStore::default);
            let epoch = use_memo(|| 0);
            use_context_provider(|| Stores {
                editor,
                terminal,
                epoch,
                next_epoch: Rc::new(Cell::new(0)),
            });
            use_web();
            let entry = {
                let mut state = app.write();
                let entry = state.workspace.ensure(scope());
                if let Some(tool) = tool {
                    entry.add(tool);
                }
                entry.clone()
            };
            rsx! {
                Top { entry: entry.clone() }
                Bar { app, entry, active: true, composing: false }
            }
        }
        let mut dom = VirtualDom::new_with_props(fixture, tool);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn one_frame_a_title_or_nothing_on_top_and_one_bottom_bar() {
        let terminal = frame(Some(Tool::Subagents));
        assert!(terminal.contains("<h2>Subagents</h2>"), "{terminal}");
        assert!(terminal.contains("aria-label=\"Back to chat\""));
        assert!(terminal.contains("aria-label=\"Tools, 1 open\""));
        assert!(terminal.contains("aria-label=\"More\""));
        // Back and Forward belong to a website only.
        assert!(!terminal.contains("aria-label=\"Back\""));
        for gone in ["← Back", "Switch tool", "Cancel"] {
            assert!(!terminal.contains(gone), "{gone}");
        }

        let web = frame(Some(Tool::Browser));
        assert!(
            !web.contains("class=\"phone-tool-top phone-tool-title\""),
            "the browser draws its own address pill"
        );
        assert!(web.contains("aria-label=\"Back\""));
        assert!(web.contains("aria-label=\"Forward\""));

        let editor = frame(Some(Tool::Editor));
        assert!(
            !editor.contains("class=\"phone-tool-top phone-tool-title\""),
            "the Editor draws its own top bar"
        );

        let empty = frame(None);
        assert!(empty.contains("<h2>Open a tool</h2>"));
        assert!(!empty.contains("aria-label=\"More\""), "no tools are open");
    }

    #[test]
    fn a_terminal_says_it_has_full_access() {
        fn fixture() -> Element {
            let mut app = use_signal(AppState::default);
            let entry = {
                let mut state = app.write();
                let entry = state.workspace.ensure(scope());
                entry.push(Tool::Terminal);
                let id = entry.tabs[0].id;
                entry.select(id);
                entry.clone()
            };
            rsx! { Top { entry } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("<h2>Terminal</h2>"));
        assert!(!html.contains("Full access"));
        assert!(html.contains("aria-label=\"Terminal controls\""));
    }
}
