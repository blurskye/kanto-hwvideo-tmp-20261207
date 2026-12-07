//! App-level workspace tabs for chats, editors and Dashboard, drawn like a
//! browser's (the mock's title bar): each tab is its title alone, sized to it,
//! the open one outlined and joined to the panel below. A bot's chat leads with
//! its face. Crowded tabs shrink to a minimum, then the strip scrolls sideways
//! (a mouse wheel scrolls it too) and the open tab is kept in view. Tabs drag
//! to reorder. A new tab grows in from nothing and a closed one shrinks away,
//! so its neighbours and the + slide instead of jumping.
use super::EditorOwner;
use crate::{
    components::shared::avatar::BotMark,
    features::attention::{sidebar_status, Live},
    features::projects::editor as ide,
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::html::geometry::PixelsVector2D;
use dioxus::html::{ScrollBehavior, ScrollLogicalPosition, ScrollToOptions};
use dioxus::prelude::*;
use kanto_frontend_shared::presentation::row_status::RowStatus;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

/// How long a new tab takes to grow in, and a closed one to shrink away.
const OPEN_MS: u64 = 220;
const CLOSE_MS: u64 = 180;

/// One entry in the strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Strip {
    Chat(EditorOwner),
    Editor(u64),
    Dashboard,
    Scheduled,
}

impl Strip {
    fn dom_id(self) -> String {
        match self {
            Strip::Chat(owner) => format!("chat-tab-{owner}"),
            Strip::Editor(id) => format!("editor-tab-{id}"),
            Strip::Dashboard => "dashboard-tab".into(),
            Strip::Scheduled => "scheduled-tab".into(),
        }
    }
}

/// Everything one strip entry shows, computed before the rsx loop.
struct Entry {
    strip: Strip,
    dom_id: String,
    title: String,
    selected: bool,
    /// The bots in a bot or group chat: their face leads the title.
    bots: Vec<String>,
    /// A run is producing in this chat: a gloss sweeps the tab.
    working: bool,
    close_label: String,
}

/// What a tab looked like, kept so it can shrink away after it closes.
#[derive(Clone, PartialEq)]
struct Look {
    strip: Strip,
    title: String,
    selected: bool,
    bots: Vec<String>,
}

/// A closed tab on its way out, where it stood.
#[derive(Clone, PartialEq)]
struct Leaving {
    id: u64,
    at: usize,
    look: Look,
    width: Option<f64>,
}

/// The strip as last drawn, outside rendering: which tabs it had, their
/// widths, and the tabs still opening or leaving.
#[derive(Default)]
struct Motion {
    last: Vec<Look>,
    shown: bool,
    widths: BTreeMap<Strip, f64>,
    opening: BTreeSet<Strip>,
    leaving: Vec<Leaving>,
    next: u64,
}

/// One place in the strip: a live tab, or a closed one shrinking away. Both
/// are one keyed element, so a tab never remounts when a neighbour leaves.
struct Slot {
    key: String,
    leaving: bool,
    index: usize,
    entry: Entry,
    width: Option<f64>,
}

/// Compare the strip with the last one drawn: new tabs start growing, closed
/// ones start shrinking. The first strip after loading holds still, and so
/// does everything under reduced motion.
fn track(memory: &Rc<RefCell<Motion>>, now: Vec<Look>, tick: Signal<u64>) {
    let mut state = memory.borrow_mut();
    let keys: Vec<Strip> = now.iter().map(|look| look.strip).collect();
    if state.shown && !crate::features::appearance::motion_reduced() {
        let gone: Vec<(usize, Look)> = state
            .last
            .iter()
            .enumerate()
            .filter(|(_, look)| !keys.contains(&look.strip))
            .map(|(at, look)| (at, look.clone()))
            .collect();
        for (at, look) in gone {
            state.next += 1;
            let id = state.next;
            let width = state.widths.get(&look.strip).copied();
            state.leaving.push(Leaving {
                id,
                at,
                look,
                width,
            });
            settle(memory, CLOSE_MS, tick, move |state| {
                state.leaving.retain(|leaving| leaving.id != id)
            });
        }
        let new: Vec<Strip> = keys
            .iter()
            .copied()
            .filter(|strip| !state.last.iter().any(|look| look.strip == *strip))
            .collect();
        for strip in new {
            state.opening.insert(strip);
            settle(memory, OPEN_MS, tick, move |state| {
                state.opening.remove(&strip);
            });
        }
    }
    state
        .leaving
        .retain(|leaving| !keys.contains(&leaving.look.strip));
    let kept: BTreeSet<Strip> = keys
        .iter()
        .copied()
        .chain(state.leaving.iter().map(|leaving| leaving.look.strip))
        .collect();
    state.widths.retain(|strip, _| kept.contains(strip));
    state.shown |= !now.is_empty();
    state.last = now;
}

/// After `ms`, apply `done` and draw again.
fn settle(
    memory: &Rc<RefCell<Motion>>,
    ms: u64,
    tick: Signal<u64>,
    done: impl FnOnce(&mut Motion) + 'static,
) {
    let memory = memory.clone();
    spawn(async move {
        futures_timer::Delay::new(std::time::Duration::from_millis(ms)).await;
        done(&mut memory.borrow_mut());
        let mut tick = tick;
        tick += 1;
    });
}

#[component]
pub(crate) fn ChatTabs(app: Signal<AppState>) -> Element {
    let snapshot = app.read();
    let live = try_consume_context::<Live>();
    let feed = live.as_ref().map(|live| live.feed.read());
    let feed = feed.as_deref().and_then(Option::as_ref);
    let mut tabs: Vec<(Strip, String, RowStatus, Vec<String>)> = snapshot
        .auth
        .owner_identity()
        .as_ref()
        .map(|binding| {
            snapshot
                .chat_sessions
                .entries
                .iter()
                .filter(|e| e.open && e.key.belongs_to(binding))
                .map(|entry| {
                    let label = snapshot
                        .projects
                        .chats
                        .iter()
                        .find(|c| c.id == entry.key.chat)
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| entry.title.clone());
                    let raw = sidebar_status(&snapshot, live, feed, entry.key.chat, None);
                    let bots = snapshot
                        .projects
                        .chat_activity
                        .get(&entry.key.chat)
                        .map(|activity| activity.bot_ids.clone())
                        .unwrap_or_default();
                    (Strip::Chat(entry.owner), label, raw, bots)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    tabs.extend(snapshot.projects.editor_tabs.items.iter().map(|tab| {
        (
            Strip::Editor(tab.id),
            tab.label.clone(),
            RowStatus::Idle,
            Vec::new(),
        )
    }));
    for (at, page) in pages(&snapshot) {
        let title = if page == Strip::Dashboard {
            "Dashboard"
        } else {
            "Scheduled"
        };
        tabs.insert(
            at.min(tabs.len()),
            (page, title.into(), RowStatus::Idle, Vec::new()),
        );
    }
    let active = selected(&snapshot);
    let blocked = super::state::blocker(&snapshot).is_some();
    drop(snapshot);
    let entries: Vec<Entry> = tabs
        .into_iter()
        .map(|(strip, title, raw, bots)| {
            let close_label = match strip {
                Strip::Chat(_) => format!("Close {title} tab; keep draft"),
                Strip::Editor(_) => format!("Close {title} editor tab"),
                Strip::Dashboard => "Close Dashboard tab".into(),
                Strip::Scheduled => "Close Scheduled tab".into(),
            };
            Entry {
                strip,
                dom_id: strip.dom_id(),
                title,
                selected: active == Some(strip),
                bots,
                working: raw == RowStatus::Working,
                close_label,
            }
        })
        .collect();
    let keys: Vec<Strip> = entries.iter().map(|entry| entry.strip).collect();
    let motion = use_hook(|| Rc::new(RefCell::new(Motion::default())));
    let tick = use_signal(|| 0_u64);
    let _ = tick();
    let looks = entries
        .iter()
        .map(|entry| Look {
            strip: entry.strip,
            title: entry.title.clone(),
            selected: entry.selected,
            bots: entry.bots.clone(),
        })
        .collect();
    track(&motion, looks, tick);
    let (opening, leaving) = {
        let state = motion.borrow();
        (state.opening.clone(), state.leaving.clone())
    };
    let moving = !opening.is_empty() || !leaving.is_empty();
    let mut slots: Vec<Slot> = entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| Slot {
            key: entry.dom_id.clone(),
            leaving: false,
            index,
            entry,
            width: None,
        })
        .collect();
    let mut leaving = leaving;
    leaving.sort_by_key(|leaving| leaving.at);
    for Leaving {
        id,
        at,
        look,
        width,
    } in leaving
    {
        let entry = Entry {
            strip: look.strip,
            dom_id: String::new(),
            title: look.title,
            selected: look.selected,
            bots: look.bots,
            working: false,
            close_label: String::new(),
        };
        let at = at.min(slots.len());
        slots.insert(
            at,
            Slot {
                key: format!("leaving-{id}"),
                leaving: true,
                index: usize::MAX,
                entry,
                width,
            },
        );
    }
    let mut scroller = use_signal(|| None::<Rc<MountedData>>);
    let mut nodes = use_signal(BTreeMap::<Strip, Rc<MountedData>>::new);
    let mut dragged = use_signal(|| None::<Strip>);
    // The open tab is always scrolled into view; switching glides to it.
    let shown = active;
    use_effect(use_reactive!(|shown| {
        let Some(node) = shown.and_then(|strip| nodes.peek().get(&strip).cloned()) else {
            return;
        };
        let behavior = if crate::features::appearance::motion_reduced() {
            ScrollBehavior::Instant
        } else {
            ScrollBehavior::Smooth
        };
        spawn(async move {
            let _ = node
                .scroll_to_with_options(ScrollToOptions {
                    behavior,
                    vertical: ScrollLogicalPosition::Nearest,
                    horizontal: ScrollLogicalPosition::Nearest,
                })
                .await;
        });
    }));
    rsx! {
        style { dangerous_inner_html: include_str!("../../../assets/chat-sessions.css") }
        style { dangerous_inner_html: crate::components::shared::avatar::STYLE }
        Div { class: "chat-app-tabs",
            // Like Chrome: tabs shrink toward their minimum, then this row scrolls sideways; + stays in view after it.
            // While tabs grow or shrink, titles clip instead of re-ellipsizing every frame.
            Div { class: "chat-app-tab-scroller", role: "tablist", aria_label: "Chat tabs", "data-moving": moving.to_string(),
                onmounted: move |event: MountedEvent| scroller.set(Some(event.data())),
                onwheel: move |event: WheelEvent| {
                    let delta = event.delta().strip_units();
                    if delta.y.abs() <= delta.x.abs() { return; }
                    let Some(node) = scroller.peek().clone() else { return };
                    event.prevent_default();
                    spawn(async move {
                        let (Ok(offset), Ok(size), Ok(view)) = (node.get_scroll_offset().await, node.get_scroll_size().await, node.get_client_rect().await) else { return };
                        if size.width <= view.width() { return; }
                        let _ = node.scroll(PixelsVector2D::new(offset.x + delta.y, offset.y), ScrollBehavior::Instant).await;
                    });
                },
                for Slot { key, leaving, index, entry: Entry { strip, dom_id, title, selected, bots, working, close_label }, width } in slots {
                    Div { key: "{key}",
                        class: match (selected, leaving, opening.contains(&strip)) {
                            (true, true, _) => "chat-app-tab selected leaving",
                            (false, true, _) => "chat-app-tab leaving",
                            (true, false, true) => "chat-app-tab selected opening",
                            (false, false, true) => "chat-app-tab opening",
                            (true, false, false) => "chat-app-tab selected",
                            (false, false, false) => "chat-app-tab",
                        },
                        role: "presentation",
                        aria_hidden: leaving.then_some("true"),
                        inert: leaving.then_some("true"),
                        style: width.filter(|_| leaving).map(|width| format!("--tab-width:{width}px")),
                        draggable: (!blocked && !leaving).to_string(),
                        onmounted: move |event: MountedEvent| if !leaving { nodes.write().insert(strip, event.data()); },
                        onresize: {
                            let motion = motion.clone();
                            move |event: ResizeEvent| {
                                if leaving { return; }
                                if let Ok(size) = event.data().get_border_box_size() {
                                    motion.borrow_mut().widths.insert(strip, size.width);
                                }
                            }
                        },
                        ondragstart: move |_| if !leaving { dragged.set(Some(strip)) },
                        ondragend: move |_| dragged.set(None),
                        ondragover: move |event: DragEvent| event.prevent_default(),
                        ondrop: { let keys = keys.clone(); move |event: DragEvent| {
                            event.prevent_default();
                            if leaving { return; }
                            let Some(from) = dragged.take() else { return };
                            reorder(app, &place(&keys, from, index));
                        } },
                        if leaving {
                            span { class: "chat-app-tab-select",
                                if !bots.is_empty() {
                                    span { class: "chat-app-tab-mark", BotMark { bots, size: 16 } }
                                }
                                span { class: "chat-app-tab-label", "{title}" }
                            }
                            span { class: "chat-app-tab-close", crate::components::shared::icons::IconClose {} }
                        } else {
                            Button { class: "chat-app-tab-select", r#type: "button", role: "tab",
                                id: "{dom_id}", aria_selected: selected.to_string(), title: "{title}",
                                tabindex: if selected || (active.is_none() && index == 0) { "0" } else { "-1" },
                                aria_controls: "chat-session-panel", disabled: blocked,
                                onclick: move |_| activate(app, strip),
                                onkeydown: { let keys = keys.clone(); move |event: KeyboardEvent| tab_key(app, &keys, index, event) },
                                if !bots.is_empty() {
                                    span { class: "chat-app-tab-mark", BotMark { bots, size: 16 } }
                                }
                                span { class: "chat-app-tab-label", "{title}" }
                            }
                            Button { class: "chat-app-tab-close", r#type: "button", aria_label: "{close_label}", disabled: blocked,
                                onclick: move |_| close(app, strip), crate::components::shared::icons::IconClose {} }
                            if working { span { class: "chat-app-tab-gloss", aria_hidden: "true" } }
                        }
                    }
                }
            }
            Button { class: "chat-app-new-tab", r#type: "button", aria_label: "New chat tab", title: "New chat", disabled: blocked,
                onclick: move |_| {
                    let mut app = app;
                    ide::show_chat(app);
                    app.write().ui.desktop_scheduled = false;
                    crate::features::conversations::start_new_chat(app);
                }, crate::components::shared::icons::IconPlus {} }
        }
    }
}

/// The strip after dragging `from` onto the tab at `to`.
fn place(order: &[Strip], from: Strip, to: usize) -> Vec<Strip> {
    let mut next: Vec<Strip> = order.to_vec();
    let Some(at) = next.iter().position(|tab| *tab == from) else {
        return next;
    };
    let moved = next.remove(at);
    next.insert(to.min(next.len()), moved);
    next
}

/// Store a dragged strip order: chats keep their slots among the sessions,
/// editors among the editor tabs, and Dashboard and Scheduled their positions. Chats lead
/// editors, so a chat dropped among editors lands after the last chat.
fn reorder(mut app: Signal<AppState>, order: &[Strip]) {
    if super::state::blocker(&app.peek()).is_some() {
        return;
    }
    let chats: Vec<EditorOwner> = order
        .iter()
        .filter_map(|tab| match tab {
            Strip::Chat(owner) => Some(*owner),
            _ => None,
        })
        .collect();
    let editors: Vec<u64> = order
        .iter()
        .filter_map(|tab| match tab {
            Strip::Editor(id) => Some(*id),
            _ => None,
        })
        .collect();
    let dashboard = order.iter().position(|tab| *tab == Strip::Dashboard);
    let scheduled = order.iter().position(|tab| *tab == Strip::Scheduled);
    let mut state = app.write();
    let mut next = chats.iter();
    let slots: Vec<usize> = state
        .chat_sessions
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| chats.contains(&entry.owner))
        .map(|(at, _)| at)
        .collect();
    let mut placed: Vec<Option<super::state::Entry>> =
        std::mem::take(&mut state.chat_sessions.entries)
            .into_iter()
            .map(Some)
            .collect();
    let mut taken: BTreeMap<EditorOwner, super::state::Entry> = BTreeMap::new();
    for at in &slots {
        if let Some(entry) = placed[*at].take() {
            taken.insert(entry.owner, entry);
        }
    }
    for at in slots {
        if let Some(entry) = next.next().and_then(|owner| taken.remove(owner)) {
            placed[at] = Some(entry);
        }
    }
    state.chat_sessions.entries = placed.into_iter().flatten().collect();
    state.projects.editor_tabs.items.sort_by_key(|tab| {
        editors
            .iter()
            .position(|id| *id == tab.id)
            .unwrap_or(usize::MAX)
    });
    if let (Some(at), Some(tab)) = (dashboard, state.ui.dashboard_tab.as_mut()) {
        tab.position = at;
    }
    if let (Some(at), Some(slot)) = (scheduled, state.ui.scheduled_tab.as_mut()) {
        *slot = at;
    }
}

fn other_tabs(state: &AppState) -> impl Iterator<Item = Strip> + '_ {
    let binding = state.auth.owner_identity();
    state
        .chat_sessions
        .entries
        .iter()
        .filter(move |entry| {
            entry.open
                && binding
                    .as_ref()
                    .is_some_and(|binding| entry.key.belongs_to(binding))
        })
        .map(|entry| Strip::Chat(entry.owner))
        .chain(
            state
                .projects
                .editor_tabs
                .items
                .iter()
                .map(|tab| Strip::Editor(tab.id)),
        )
}

/// Every tab in the strip, so a page tab added now lands at the end.
pub(crate) fn strip_len(state: &AppState) -> usize {
    other_tabs(state).count() + pages(state).len()
}

/// Dashboard and Scheduled with their places in the strip, leftmost first.
fn pages(state: &AppState) -> Vec<(usize, Strip)> {
    let mut pages: Vec<(usize, Strip)> = state
        .ui
        .dashboard_tab
        .as_ref()
        .map(|tab| (tab.position, Strip::Dashboard))
        .into_iter()
        .chain(state.ui.scheduled_tab.map(|at| (at, Strip::Scheduled)))
        .collect();
    pages.sort();
    pages
}

fn strip_order(state: &AppState) -> Vec<Strip> {
    let mut tabs: Vec<_> = other_tabs(state).collect();
    for (at, page) in pages(state) {
        tabs.insert(at.min(tabs.len()), page);
    }
    tabs
}

fn selected(state: &AppState) -> Option<Strip> {
    if crate::features::workspace::tabs::showing_scheduled(state) {
        return Some(Strip::Scheduled);
    }
    if crate::features::workspace::tabs::showing(state) {
        return Some(Strip::Dashboard);
    }
    ide::showing(state)
        .map(Strip::Editor)
        .or_else(|| super::active_owner(state).map(Strip::Chat))
}

pub(crate) fn close_current_tab(app: Signal<AppState>) {
    let tab = selected(&app.peek());
    if let Some(tab) = tab {
        close(app, tab);
    }
}

pub(crate) fn move_current_tab(app: Signal<AppState>, previous: bool) {
    let state = app.peek();
    let tabs = strip_order(&state);
    let index = tabs
        .iter()
        .position(|tab| Some(*tab) == selected(&state))
        .unwrap_or(0);
    drop(state);
    if !tabs.is_empty() && super::state::blocker(&app.peek()).is_none() {
        let next = if previous {
            (index + tabs.len() - 1) % tabs.len()
        } else {
            (index + 1) % tabs.len()
        };
        move_focus(app, tabs[next]);
    }
}

fn activate(mut app: Signal<AppState>, strip: Strip) {
    if super::state::blocker(&app.peek()).is_some() {
        return;
    }
    app.write().ui.desktop_scheduled = false;
    match strip {
        Strip::Chat(owner) => {
            ide::show_chat(app);
            super::select(app, owner);
        }
        Strip::Editor(id) => ide::select_tab(app, id),
        Strip::Dashboard => crate::features::workspace::tabs::open_dashboard(app),
        Strip::Scheduled => app.with_mut(crate::features::workspace::tabs::show_scheduled),
    }
}

fn close(mut app: Signal<AppState>, strip: Strip) {
    if super::state::blocker(&app.peek()).is_some() {
        return;
    }
    let before = strip_order(&app.peek());
    let focused = selected(&app.peek()) == Some(strip);
    match strip {
        Strip::Chat(owner) => {
            if !super::close(app, owner) {
                return;
            }
            ide::forget_owner(app, owner);
        }
        Strip::Editor(id) => ide::close_tab(app, id),
        Strip::Dashboard => app.write().ui.dashboard_tab = None,
        Strip::Scheduled => app.with_mut(|state| {
            state.ui.scheduled_tab = None;
            state.ui.desktop_scheduled = false;
        }),
    }
    // The page tabs keep their places among the tabs that remain.
    let state = app.peek();
    let remaining: Vec<Strip> = other_tabs(&state)
        .chain(pages(&state).into_iter().map(|(_, page)| page))
        .collect();
    drop(state);
    let place = |page: Strip| {
        before.iter().position(|tab| *tab == page).map(|at| {
            before[..at]
                .iter()
                .filter(|tab| remaining.contains(tab))
                .count()
        })
    };
    let (dashboard, scheduled) = (place(Strip::Dashboard), place(Strip::Scheduled));
    app.with_mut(|state| {
        if let (Some(at), Some(tab)) = (dashboard, state.ui.dashboard_tab.as_mut()) {
            tab.position = at;
        }
        if let (Some(at), Some(slot)) = (scheduled, state.ui.scheduled_tab.as_mut()) {
            *slot = at;
        }
    });
    if focused && matches!(strip, Strip::Dashboard | Strip::Scheduled) {
        if let Some(next) = neighbour(&before, strip) {
            move_focus(app, next);
        }
    }
}

fn neighbour(tabs: &[Strip], closing: Strip) -> Option<Strip> {
    let index = tabs.iter().position(|tab| *tab == closing)?;
    tabs.get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|left| tabs.get(left)))
        .copied()
}

fn move_focus(app: Signal<AppState>, tab: Strip) {
    activate(app, tab);
    crate::primitives::focus::request(&tab.dom_id());
}

fn destination(key: &Key, index: usize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match key {
        Key::ArrowRight => Some((index + 1).min(len - 1)),
        Key::ArrowLeft => Some(index.saturating_sub(1)),
        Key::Home => Some(0),
        Key::End => Some(len - 1),
        _ => None,
    }
}
fn tab_key(app: Signal<AppState>, tabs: &[Strip], index: usize, event: KeyboardEvent) {
    if event.is_composing() || event.is_auto_repeating() || !event.modifiers().is_empty() {
        return;
    }
    let Some(next) = destination(&event.key(), index, tabs.len()) else {
        return;
    };
    if super::state::blocker(&app.peek()).is_some() {
        return;
    }
    event.prevent_default();
    event.stop_propagation();
    move_focus(app, tabs[next]);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn workspace() -> AppState {
        let mut state = AppState::default();
        state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        state.chat.selected_chat = 7;
        super::super::state::synchronize(&mut state);
        state
    }

    #[test]
    fn dashboard_opens_as_the_selected_tab() {
        fn fixture() -> Element {
            let app = use_signal(workspace);
            let chat = selected(&app.peek()).unwrap();
            crate::features::workspace::tabs::open_dashboard(app);
            assert_eq!(strip_order(&app.peek()), [chat, Strip::Dashboard]);
            assert_eq!(selected(&app.peek()), Some(Strip::Dashboard));
            rsx! { ChatTabs { app } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        let tab = html
            .split('<')
            .filter_map(|element| element.split('>').next())
            .find(|attrs| attrs.contains("id=\"dashboard-tab\""))
            .expect("Dashboard tab");
        assert!(tab.contains("aria-selected=\"true\""));
        assert!(html.contains("aria-label=\"Close Dashboard tab\""));
    }

    #[test]
    fn dashboard_reuses_its_slot() {
        fn fixture() -> Element {
            let mut app = use_signal(workspace);
            crate::features::workspace::tabs::open_dashboard(app);
            app.with_mut(|state| {
                super::super::state::activate(state, 9).unwrap();
                crate::features::workspace::tabs::show_chat(state);
            });
            let order = strip_order(&app.peek());
            crate::features::workspace::tabs::open_dashboard(app);
            crate::features::workspace::tabs::open_dashboard(app);
            assert_eq!(strip_order(&app.peek()), order);
            assert_eq!(selected(&app.peek()), Some(Strip::Dashboard));
            rsx! {}
        }
        VirtualDom::new(fixture).rebuild_in_place();
    }

    #[test]
    fn closing_dashboard_focuses_the_neighbour() {
        fn fixture() -> Element {
            let app = use_signal(workspace);
            let chat = selected(&app.peek()).unwrap();
            crate::features::workspace::tabs::open_dashboard(app);
            close_current_tab(app);
            assert_eq!(strip_order(&app.peek()), [chat]);
            assert_eq!(selected(&app.peek()), Some(chat));
            rsx! {}
        }
        VirtualDom::new(fixture).rebuild_in_place();
    }

    #[test]
    fn remount_restores_dashboard_in_its_original_slot() {
        fn initial(saved: std::rc::Rc<std::cell::RefCell<AppState>>) -> Element {
            let mut app = use_signal(|| saved.borrow().clone());
            crate::features::workspace::tabs::open_dashboard(app);
            app.with_mut(|state| {
                super::super::state::activate(state, 9).unwrap();
            });
            *saved.borrow_mut() = app.peek().clone();
            rsx! {}
        }
        fn restored(saved: std::rc::Rc<std::cell::RefCell<AppState>>) -> Element {
            let app = use_signal(|| saved.borrow().clone());
            rsx! { ChatTabs { app } }
        }
        let saved = std::rc::Rc::new(std::cell::RefCell::new(workspace()));
        VirtualDom::new_with_props(initial, saved.clone()).rebuild_in_place();
        let mut dom = VirtualDom::new_with_props(restored, saved);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        let dashboard = html.find("id=\"dashboard-tab\"").unwrap();
        assert!(html[..dashboard].contains("id=\"chat-tab-"));
        assert!(html[dashboard..].contains("id=\"chat-tab-"));
    }

    #[test]
    fn scheduled_is_a_page_tab_like_dashboard() {
        fn fixture() -> Element {
            let mut app = use_signal(workspace);
            let chat = selected(&app.peek()).unwrap();
            crate::features::workspace::tabs::open_dashboard(app);
            app.with_mut(crate::features::workspace::tabs::show_scheduled);
            assert_eq!(
                strip_order(&app.peek()),
                [chat, Strip::Dashboard, Strip::Scheduled]
            );
            assert_eq!(selected(&app.peek()), Some(Strip::Scheduled));
            // Showing it again focuses the same tab.
            activate(app, Strip::Dashboard);
            app.with_mut(crate::features::workspace::tabs::show_scheduled);
            assert_eq!(strip_order(&app.peek()).len(), 3);
            assert_eq!(selected(&app.peek()), Some(Strip::Scheduled));
            // Dragged to the front, it keeps that place when Dashboard closes.
            reorder(app, &[Strip::Scheduled, chat, Strip::Dashboard]);
            close(app, Strip::Dashboard);
            assert_eq!(strip_order(&app.peek()), [Strip::Scheduled, chat]);
            assert_eq!(selected(&app.peek()), Some(Strip::Scheduled));
            close_current_tab(app);
            assert_eq!(strip_order(&app.peek()), [chat]);
            assert_eq!(selected(&app.peek()), Some(chat));
            assert!(!app.peek().ui.desktop_scheduled);
            app.with_mut(crate::features::workspace::tabs::show_scheduled);
            rsx! { ChatTabs { app } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        let tab = html
            .split('<')
            .filter_map(|element| element.split('>').next())
            .find(|attrs| attrs.contains("id=\"scheduled-tab\""))
            .expect("Scheduled tab");
        assert!(tab.contains("aria-selected=\"true\""));
        assert!(html.contains("aria-label=\"Close Scheduled tab\""));
        assert_eq!(html.matches("aria-selected=\"true\"").count(), 1);
    }

    #[test]
    fn roving_keys_clamp_and_do_not_replace_semantic_shortcuts() {
        assert_eq!(destination(&Key::ArrowLeft, 0, 3), Some(0));
        assert_eq!(destination(&Key::ArrowRight, 2, 3), Some(2));
        assert_eq!(destination(&Key::Home, 2, 3), Some(0));
        assert_eq!(destination(&Key::End, 0, 3), Some(2));
        assert_eq!(destination(&Key::Enter, 0, 3), None);
    }
}
