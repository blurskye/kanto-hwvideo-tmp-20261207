//! Measured, single-axis whole-row dragging. Canonical placement stays in the
//! organizer; a cancelled gesture never writes. Touch scrolls until a hold.
use super::*;
use crate::features::conversations::menu::Anchor;
use crate::features::conversations::organize::{Organizer, Target};
use crate::primitives::motion::Rect;
use std::{collections::BTreeMap, rc::Rc};

mod scroll;
pub(crate) use scroll::DragScroll;

const SETTLE_MS: u64 = 500;

#[derive(Clone, Copy)]
pub(super) struct RowClicks(pub Signal<bool>);

#[derive(Clone, Default)]
struct Gesture {
    pointer: i32,
    epoch: u32,
    x: f64,
    pointer_x: f64,
    start: f64,
    y: f64,
    touch: bool,
    active: bool,
    travelled: bool,
    from: usize,
    to: usize,
    rects: Vec<Rect>,
    targets: Vec<(Target, ScopeId, Rect)>,
    over: Option<(Target, ScopeId)>,
    released: bool,
    settled: bool,
    released_at: f64,
    freezing: bool,
    rebase_ready: bool,
    ids: Vec<usize>,
    revision: i64,
    group: Option<usize>,
    scale: f64,
    ticket: crate::features::draft::Edit,
}
impl Gesture {
    fn placed_ids(&self) -> Vec<usize> {
        let mut ids = self.ids.clone();
        if self.from < ids.len() && self.to < ids.len() {
            let id = ids.remove(self.from);
            ids.insert(self.to, id);
        }
        ids
    }
    fn matches(&self, ids: &[usize], revision: i64, group: Option<usize>, scale: f64) -> bool {
        self.group == group
            && self.scale == scale
            && if self.released {
                ids.starts_with(&self.ids) || ids.starts_with(&self.placed_ids())
            } else {
                revision == self.revision && ids.starts_with(&self.ids)
            }
    }
    fn committed(&self, ids: &[usize]) -> bool {
        self.released && self.settled && ids.starts_with(&self.placed_ids())
    }
    fn transition_ended(&mut self, now: f64) {
        // A queued/bubbled transition from before release must not acknowledge
        // this spring (notably the first native focus/hover transition).
        if self.released && now - self.released_at >= SETTLE_MS as f64 {
            self.settled = true;
        }
    }
    fn scrolled(&mut self, delta: f64) {
        if !delta.is_finite() || self.released {
            return;
        }
        self.start -= delta;
        for rect in &mut self.rects {
            rect.y -= delta;
        }
        self.update(self.y);
    }
    fn moved(&mut self, x: f64, y: f64, slop: f64) -> bool {
        if !x.is_finite() || !y.is_finite() || self.released {
            return false;
        }
        self.pointer_x = x;
        let dx = (x - self.x).abs();
        let dy = (y - self.start).abs();
        self.travelled |= dx.max(dy) >= slop;
        if !self.active {
            if dx.max(dy) < slop {
                return true;
            }
            if self.touch || dx > dy {
                return false;
            }
            self.active = true;
        }
        // Horizontal movement never steers the lifted row or its drop target.
        self.over = self
            .targets
            .iter()
            .find(|(_, _, r)| self.x >= r.x && self.x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
            .map(|(target, scope, _)| (*target, *scope));
        self.update(y);
        true
    }
    fn update(&mut self, y: f64) {
        if !y.is_finite() || self.released {
            return;
        }
        self.y = y;
        let Some(row) = self.rects.get(self.from) else {
            return;
        };
        let delta = self.y - self.start;
        self.to = self.from;
        if delta > 0.0 {
            while self.to + 1 < self.rects.len()
                && row.y + row.h + delta > self.rects[self.to + 1].center().1
            {
                self.to += 1;
            }
        } else if delta < 0.0 {
            while self.to > 0 && row.y + delta < self.rects[self.to - 1].center().1 {
                self.to -= 1;
            }
        }
    }
    fn offset(&self, index: usize) -> f64 {
        if !self.active {
            return 0.0;
        }
        let Some(row) = self.rects.get(self.from) else {
            return 0.0;
        };
        if index == self.from {
            if self.released {
                let target = self.rects[self.to];
                return if self.to > self.from {
                    target.y + target.h - row.h - row.y
                } else {
                    target.y - row.y
                };
            }
            return (self.y - self.start).clamp(
                self.rects[0].y - row.y,
                self.rects.last().map_or(0.0, |r| r.y + r.h - row.y - row.h),
            );
        }
        if self.to > self.from && index > self.from && index <= self.to {
            return -(self.rects[self.from + 1].y - row.y);
        }
        if self.to < self.from && index >= self.to && index < self.from {
            let previous = self.rects[self.from - 1];
            return row.y + row.h - previous.y - previous.h;
        }
        0.0
    }
}

#[component]
pub(crate) fn ReorderList(
    rows: Vec<SidebarChat>,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
    #[props(default)] group: Option<usize>,
    #[props(default)] revision: Option<i64>,
    #[props(default)] refresh_failed: bool,
    #[props(default)] project_tree: bool,
    /// A project's Show all / Show less: rows from this index on (but the open
    /// chat) grow in or fold away.
    #[props(default)]
    fold: Option<(usize, &'static str)>,
) -> Element {
    let organizer = try_consume_context::<Organizer>();
    let menu = try_consume_context::<crate::features::conversations::menu::Menu>();
    let scroll_port = try_consume_context::<scroll::Port>();
    let app = try_consume_context::<Signal<crate::models::AppState>>();
    let revision =
        revision.unwrap_or_else(|| app.map_or(0, |a| a.read().projects.chat_order_revision));
    let mut gesture = use_signal(|| None::<Gesture>);
    let mut nodes = use_signal(BTreeMap::<usize, Rc<MountedData>>::new);
    let mut block_click = use_signal(|| false);
    // Retain the transition-free rebase until the next interaction. Clearing it
    // in an effect before paint would replay the old transform in its new slot.
    let mut rebased = use_signal(|| false);
    use_context_provider(|| RowClicks(block_click));
    let mut epoch = use_signal(|| 0_u32);
    let mut list_width = use_signal(|| None::<f64>);
    let appearance = try_consume_context::<crate::features::appearance::Appearance>();
    let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    let ids: Vec<_> = rows.iter().map(|r| r.id).collect();
    let mut scroll_ids = use_signal(|| ids.clone());
    use_effect(use_reactive!(|ids| scroll_ids.set(ids)));
    let pending = app.is_some_and(|a| a.read().chat.conversation_pending);
    let identity = (ids.clone(), revision, group, scale);
    let cancel_ids = ids.clone();
    let cancel = use_callback(move |()| {
        let current = gesture.peek().clone();
        if let Some(g) = current {
            if g.released && cancel_ids.starts_with(&g.placed_ids()) {
                rebased.set(true);
            }
            gesture.set(None);
            if let Some(organizer) = organizer {
                organizer.cancel();
            }
        }
    });
    use_effect(use_reactive!(|identity| {
        if gesture
            .peek()
            .as_ref()
            .is_some_and(|g| !g.matches(&identity.0, identity.1, identity.2, identity.3))
        {
            cancel.call(());
        }
        nodes.write().retain(|id, _| identity.0.contains(id));
    }));
    let completion_ids = ids.clone();
    use_effect(use_reactive!(|(completion_ids, refresh_failed)| {
        let Some(g) = gesture.read().clone().filter(|g| g.released) else {
            return;
        };
        let pending = app.is_some_and(|a| a.read().chat.conversation_pending);
        if g.committed(&completion_ids) {
            if g.rebase_ready {
                rebased.set(true);
                gesture.set(None);
            } else if !g.freezing {
                if let Some(current) = gesture.write().as_mut() {
                    current.freezing = true;
                }
                let node = nodes.peek().get(&g.ids[g.from]).cloned();
                let ticket = g.ticket.clone();
                spawn(async move {
                    // A typed layout read acknowledges the transition-free old
                    // layout before keyed movement. Native component mutations
                    // need not paint the ancestor flag and row styles together.
                    if let Some(node) = node {
                        let _ = node.get_client_rect().await;
                    }
                    if let Some(current) = gesture.write().as_mut().filter(|g| g.ticket == ticket) {
                        current.rebase_ready = true;
                    }
                });
            }
        } else if !pending
            && (refresh_failed
                || app.is_none_or(|a| {
                    let state = a.read();
                    state.ui.project_load_error.is_some()
                        || state.projects.chat_order_revision <= g.revision
                }))
        {
            cancel.call(());
        }
    }));
    use_drop(move || {
        if gesture.peek().is_some() {
            if let Some(organizer) = organizer {
                organizer.cancel();
            }
        }
    });
    crate::features::back::use_back_handler(move || {
        if !gesture
            .peek()
            .as_ref()
            .is_some_and(|g| g.active && !g.released)
        {
            return false;
        }
        cancel.call(());
        true
    });
    let move_point = use_callback(move |(pointer, x, y): (i32, f64, f64)| {
        let Some(mut g) = gesture
            .peek()
            .clone()
            .filter(|g| g.pointer == pointer && !g.released)
        else {
            return;
        };
        if !g.moved(x, y, 6.0 * scale) {
            block_click.set(true);
            cancel.call(());
            return;
        }
        if g.active {
            rebased.set(false);
            block_click.set(true);
            if let Some(organizer) = organizer {
                organizer.point(g.over);
            }
        }
        gesture.set(Some(g));
    });
    let moving = use_callback(move |event: PointerEvent| {
        if !gesture
            .peek()
            .as_ref()
            .is_some_and(|g| g.pointer == event.pointer_id() && !g.released)
        {
            return;
        }
        if !event
            .held_buttons()
            .contains(dioxus::html::input_data::MouseButton::Primary)
        {
            block_click.set(true);
            cancel.call(());
            return;
        }
        move_point.call((
            event.pointer_id(),
            event.client_coordinates().x,
            event.client_coordinates().y,
        ));
        if gesture.peek().as_ref().is_some_and(|g| g.active) {
            event.prevent_default();
            event.stop_propagation();
        }
    });
    let release_ids = ids.clone();
    let release = use_callback(move |event: PointerEvent| {
        if menu.is_some_and(|m| m.released()) {
            event.prevent_default();
            event.stop_propagation();
            return;
        }
        let Some(g) = gesture
            .peek()
            .clone()
            .filter(|g| g.pointer == event.pointer_id() && !g.released)
        else {
            return;
        };
        if !g.active {
            cancel.call(());
            return;
        }
        event.prevent_default();
        event.stop_propagation();
        move_point.call((
            event.pointer_id(),
            event.client_coordinates().x,
            event.client_coordinates().y,
        ));
        let Some(g) = gesture.peek().clone() else {
            return;
        };
        if let (Some(target), Some(organizer)) = (g.over, organizer) {
            gesture.set(None);
            organizer.finish(target.0);
            return;
        }
        if g.rects.is_empty() || (g.y - g.start).abs() < 4.0 * scale || g.to == g.from {
            cancel.call(());
            return;
        }
        let Some(&anchor) = release_ids.get(g.to) else {
            cancel.call(());
            return;
        };
        if let Some(g) = gesture.write().as_mut() {
            if release_ids.starts_with(&g.ids) {
                g.ids = release_ids.clone();
            }
            g.released = true;
            g.settled = reduced;
            g.released_at = crate::platform::frame::now();
        }
        let ticket = g.ticket.clone();
        if !reduced {
            // transitionend is primary; this bounded deadline covers suppressed
            // native transitions. It is tied to the declared spring duration.
            spawn(async move {
                futures_timer::Delay::new(std::time::Duration::from_millis(SETTLE_MS + 50)).await;
                if let Ok(mut current) = gesture.try_write() {
                    if let Some(g) = current
                        .as_mut()
                        .filter(|g| g.ticket == ticket && g.released)
                    {
                        g.settled = true;
                    }
                }
            });
        }
        if let Some(organizer) = organizer {
            organizer.place(anchor, g.to > g.from);
        }
    });
    let active = gesture
        .read()
        .clone()
        .filter(|g| g.matches(&ids, revision, group, scale));
    let frozen = rebased() || active.as_ref().is_some_and(|g| g.committed(&ids));
    let committing = active
        .as_ref()
        .is_some_and(|g| g.rebase_ready && g.committed(&ids));
    let mut display_rows = rows.clone();
    if let Some(g) = active.as_ref().filter(|g| g.released && !committing) {
        // Keep the measured layout while the released row settles, even if its
        // acknowledgement/page refresh has already supplied the new order.
        display_rows.sort_by_key(|row| {
            g.ids
                .iter()
                .position(|id| *id == row.id)
                .unwrap_or(usize::MAX)
        });
    }
    rsx! {
        Div { class: "sidebar-reorder-list", "data-reordering": active.as_ref().is_some_and(|g| g.active).to_string(), "data-reduced": reduced.to_string(),
            "data-rebased": frozen.to_string(),
            style: "--reorder-duration:{SETTLE_MS}ms",
            onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::Escape && gesture.peek().as_ref().is_some_and(|g| !g.released) {
                    event.prevent_default(); event.stop_propagation(); block_click.set(true); cancel.call(());
                } else if gesture.peek().is_none() { block_click.set(false); }
            },
            onresize: move |event: ResizeEvent| {
                if let Ok(size) = event.data().get_border_box_size() {
                    let changed = list_width.peek().is_some_and(|width| (width - size.width).abs() > 0.5);
                    list_width.set(Some(size.width));
                    // Initial observation and page append change height, not row
                    // geometry. Neither may cancel a first/released drag.
                    if changed { cancel.call(()); }
                }
            },
            onscroll: move |_| cancel.call(()),
            onpointermove: move |e| moving.call(e), onpointerup: move |e| release.call(e),
            onpointercancel: move |_| { if let Some(menu) = menu { menu.released(); } cancel.call(()); },
            onpointerleave: move |e: PointerEvent| {
                if e.pointer_type() == "mouse" && gesture.peek().as_ref().is_some_and(|g| !g.active) {
                    block_click.set(true); cancel.call(());
                }
            },
            ontouchstart: move |e: TouchEvent| if e.touches().len() != 1 { cancel.call(()); },
            // Before the hold the browser owns vertical scrolling; afterwards
            // cancel its first touchmove (changing touch-action is too late).
            ontouchmove: move |e: TouchEvent| if gesture.peek().as_ref().is_some_and(|g| g.active) { e.prevent_default(); e.stop_propagation(); },
            oncontextmenu: move |e: MouseEvent| if gesture.peek().is_some() { e.prevent_default(); },
            for (index, chat) in display_rows.iter().enumerate() {
                Div { key: "{chat.id}", class: "sidebar-reorder-row",
                    style: format!("--reorder-y:{}px;--reorder-transition-state:{}", if committing { 0.0 } else { active.as_ref().map_or(0.0, |g| g.offset(index)) / scale }, if frozen { "none" } else { "initial" }),
                    ontransitionend: { let id = chat.id; move |event: TransitionEvent| {
                        event.stop_propagation();
                        // This wrapper transitions only transform; the content
                        // boundary below excludes bubbled colour/focus events.
                        if let Some(g) = gesture.write().as_mut().filter(|g| g.ids.get(g.from) == Some(&id)) { g.transition_ended(crate::platform::frame::now()); }
                    } },
                    "data-held": active.as_ref().is_some_and(|g| g.active && g.from == index && !g.released && !g.rects.is_empty()).to_string(),
                    "data-fold": fold.filter(|(from, _)| index >= *from && chat.id != selected_chat).map(|(_, kind)| kind),
                    onmounted: { let id = chat.id; move |event: MountedEvent| { nodes.write().insert(id, event.data()); } },
                    oncontextmenu: { let chat = chat.clone(); move |event: MouseEvent| {
                        event.prevent_default(); event.stop_propagation();
                        if gesture.peek().as_ref().is_some_and(|g| g.touch) { return; }
                        block_click.set(true); cancel.call(());
                        let point = event.client_coordinates();
                        if let Some(menu) = menu { menu.open(chat.clone(), false, Anchor::Point(point.x, point.y)); }
                    } },
                    onpointerdown: { let ids = ids.clone(); let chat = chat.clone(); let id = chat.id; move |event: PointerEvent| {
                        if !event.is_primary() { cancel.call(()); return; }
                        if pending || event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                        rebased.set(false); cancel.call(()); block_click.set(false);
                        let Some(index) = ids.iter().position(|candidate| *candidate == id) else { return; };
                        let Some(organizer) = organizer.filter(|o| o.begin(id, revision)) else { return; };
                        // Do not let the surrounding drawer claim this same row.
                        // Default focus and a stationary click are still native.
                        event.stop_propagation();
                        epoch += 1;
                        let p = event.client_coordinates();
                        let touch = event.pointer_type() == "touch";
                        let g = Gesture { pointer: event.pointer_id(), epoch: epoch(), x: p.x, pointer_x: p.x, start: p.y, y: p.y, touch, from: index, to: index, ids: ids.clone(), revision, group, scale, ..Default::default() };
                        let ticket = g.ticket.clone();
                        gesture.set(Some(g));
                        if let Some(menu) = menu {
                            let ticket = ticket.clone(); let chat = chat.clone();
                            spawn(async move {
                                futures_timer::Delay::new(std::time::Duration::from_millis(850)).await;
                                if gesture.try_peek().is_ok_and(|current| current.as_ref().is_some_and(|g| g.ticket == ticket && !g.travelled && !g.released)) {
                                    block_click.set(true); cancel.call(()); menu.open(chat, true, Anchor::Point(p.x, p.y));
                                }
                            });
                        }
                        if touch {
                            let ticket = ticket.clone();
                            spawn(async move {
                                futures_timer::Delay::new(std::time::Duration::from_millis(300)).await;
                                if let Some(g) = gesture.write().as_mut().filter(|g| g.ticket == ticket && !g.released) {
                                    g.active = true; rebased.set(false); block_click.set(true);
                                }
                            });
                        }
                        let ids = ids.clone(); let nodes_signal = nodes; let nodes = nodes.peek().clone();
                        let targets = organizer.targets.peek().clone();
                        spawn(async move {
                            let mut rects = Vec::new();
                            for id in ids {
                                if !gesture.peek().as_ref().is_some_and(|g| g.ticket == ticket) { return; }
                                let Some(node) = nodes.get(&id) else { cancel.call(()); return; };
                                let result = node.get_client_rect().await;
                                if !gesture.peek().as_ref().is_some_and(|g| g.ticket == ticket) { return; }
                                let Ok(rect) = result else { cancel.call(()); return; };
                                let rect = Rect { x: rect.origin.x, y: rect.origin.y, w: rect.size.width, h: rect.size.height };
                                if !rect.valid() { cancel.call(()); return; }
                                rects.push(rect);
                            }
                            let mut measured_targets = Vec::new();
                            for (scope, (target, node)) in targets {
                                if !gesture.peek().as_ref().is_some_and(|g| g.ticket == ticket) { return; }
                                if let Ok(rect) = node.get_client_rect().await {
                                    let rect = Rect { x: rect.origin.x, y: rect.origin.y, w: rect.size.width, h: rect.size.height };
                                    if rect.valid() { measured_targets.push((target, scope, rect)); }
                                }
                            }
                            if let Some(g) = gesture.write().as_mut().filter(|g| g.ticket == ticket) {
                                if !organizer.dragging() { return; }
                                g.rects = rects; g.targets = measured_targets; g.update(g.y);
                            }
                            if let Some(port) = scroll_port {
                                scroll::drive(port, gesture, nodes_signal, scroll_ids, ticket, cancel, organizer).await;
                            }
                        });
                    } },
                    onkeydown: { let ids = ids.clone(); let chat = chat.clone(); let id = chat.id; move |event: KeyboardEvent| {
                        if event.key() == Key::ContextMenu || (event.key() == Key::F10 && event.modifiers().contains(Modifiers::SHIFT)) {
                            event.prevent_default(); event.stop_propagation(); block_click.set(true); cancel.call(());
                            if let (Some(menu), Some(node)) = (menu, nodes.peek().get(&id).cloned()) { menu.open(chat.clone(), false, Anchor::Row(node)); }
                            return;
                        }
                        if pending || !event.modifiers().contains(Modifiers::ALT) { return; }
                        let Some(index) = ids.iter().position(|candidate| *candidate == id) else { return; };
                        let next = match event.key() { Key::ArrowUp => index.checked_sub(1), Key::ArrowDown => (index + 1 < ids.len()).then_some(index + 1), _ => return };
                        event.prevent_default(); event.stop_propagation(); cancel.call(()); block_click.set(false);
                        if let (Some(next), Some(organizer)) = (next, organizer) {
                            if organizer.begin(id, revision) { organizer.place(ids[next], next > index); }
                        }
                    } },
                    Div { ontransitionend: move |event: TransitionEvent| event.stop_propagation(),
                        ChatRow { chat: chat.clone(), selected_chat, on_load_chat, group, project_tree }
                    }
                }
            }
            // Mouse has no implicit capture. Touch keeps its original target.
            if active.as_ref().is_some_and(|g| g.active && !g.touch && !g.released) {
                Div { class: "sidebar-reorder-capture", aria_hidden: "true",
                    onpointermove: move |e| moving.call(e), onpointerup: move |e| release.call(e),
                    onpointercancel: move |_| cancel.call(()), onpointerleave: move |_| cancel.call(()),
                    onwheel: move |e: WheelEvent| { e.prevent_default(); cancel.call(()); },
                }
            }
            span { class: "sr-only", role: "status",
                if active.as_ref().is_some_and(|g| g.released) { "Settling chat order." }
                else if active.as_ref().is_some_and(|g| g.active) { "Reordering chat. Escape cancels." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn gesture() -> Gesture {
        Gesture {
            active: true,
            from: 1,
            to: 1,
            rects: (0..5)
                .map(|i| Rect {
                    x: 20.0,
                    y: i as f64 * 40.0,
                    w: 280.0,
                    h: 40.0,
                })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn acknowledgement_rebases_only_after_settling_without_replaying_offsets() {
        let mut g = Gesture {
            ids: vec![2, 5, 6, 7],
            revision: 1,
            scale: 1.0,
            active: true,
            from: 0,
            to: 2,
            released: true,
            ..Default::default()
        };
        let placed = vec![5, 6, 2, 7];
        assert_eq!(g.placed_ids(), placed);
        assert!(g.matches(&g.ids, 1, None, 1.0));
        assert!(g.matches(&placed, 2, None, 1.0));
        assert!(
            !g.committed(&placed),
            "fast acknowledgement must not interrupt the spring"
        );
        g.settled = true;
        assert!(
            !g.committed(&g.ids),
            "slow acknowledgement must not restore the old order"
        );
        assert!(g.committed(&placed));
        assert!(!g.matches(&placed, 2, Some(9), 1.0));
        assert!(!g.matches(&placed, 2, None, 1.5));
        assert!(!g.matches(&[7, 6, 5, 2], 3, None, 1.0));
        g.released = false;
        assert!(
            !g.matches(&placed, 2, None, 1.0),
            "live drag must still cancel on external changes"
        );
    }
    #[test]
    fn early_transition_does_not_finish_the_first_release() {
        let mut g = Gesture {
            released: true,
            released_at: 1000.0,
            ..gesture()
        };
        for now in [1000.0, 1150.0, 1499.0] {
            g.transition_ended(now);
            assert!(!g.settled);
        }
        g.transition_ended(1500.0);
        assert!(g.settled);
    }
    #[test]
    fn scroll_keeps_the_lifted_row_under_a_stationary_finger() {
        let mut g = Gesture {
            ids: vec![1, 2, 3, 4, 5],
            revision: 1,
            scale: 1.0,
            start: 60.0,
            y: 100.0,
            ..gesture()
        };
        g.update(g.y);
        let before = g.rects[g.from].y + g.offset(g.from);
        g.scrolled(40.0);
        assert_eq!(g.rects[g.from].y + g.offset(g.from), before);
        assert_eq!(g.to, 3);
        g.scrolled(-40.0);
        assert_eq!(g.rects[g.from].y + g.offset(g.from), before);
        assert_eq!(g.to, 2);
        assert!(g.matches(&[1, 2, 3, 4, 5, 6], 1, None, 1.0));
        assert!(!g.matches(&[2, 1, 3, 4, 5, 6], 1, None, 1.0));
        assert!(!g.matches(&[1, 2, 3, 4, 5, 6], 2, None, 1.0));
        g.released = true;
        let start = g.start;
        g.scrolled(80.0);
        assert_eq!(g.start, start);
    }
    #[test]
    fn movement_permanently_disqualifies_the_long_hold_menu() {
        let mut g = Gesture {
            active: true,
            touch: true,
            ..Default::default()
        };
        assert!(g.moved(2.0, 2.0, 6.0));
        assert!(!g.travelled);
        assert!(g.moved(20.0, 2.0, 6.0));
        assert!(g.travelled);
        assert!(g.moved(0.0, 0.0, 6.0));
        assert!(g.travelled);
    }
    #[test]
    fn returning_to_original_slot_keeps_the_original_order() {
        let mut g = Gesture {
            ids: vec![2, 5, 6, 7, 8],
            ..gesture()
        };
        g.update(90.0);
        assert_ne!(g.placed_ids(), g.ids);
        g.update(0.0);
        assert_eq!(g.to, g.from);
        assert_eq!(g.placed_ids(), g.ids);
    }
    #[test]
    fn vertical_midpoints_move_only_crossed_neighbours_and_reverse() {
        let mut g = gesture();
        g.update(19.0);
        assert_eq!(g.to, 1);
        g.update(21.0);
        assert_eq!(g.to, 2);
        assert_eq!(g.offset(0), 0.0);
        assert_eq!(g.offset(2), -40.0);
        assert_eq!(g.offset(3), 0.0);
        g.update(90.0);
        assert_eq!(g.to, 3);
        assert_eq!(g.offset(3), -40.0);
        g.update(-21.0);
        assert_eq!(g.to, 0);
        assert_eq!(g.offset(0), 40.0);
        g.update(0.0);
        assert_eq!(g.to, 1);
        assert_eq!(g.offset(0), 0.0);
    }
    #[test]
    fn variable_heights_bounds_and_release_are_stable() {
        let mut g = gesture();
        g.rects[1].h = 60.0;
        for r in &mut g.rects[2..] {
            r.y += 20.0;
        }
        g.update(500.0);
        assert_eq!(g.to, 4);
        assert_eq!(g.offset(2), -60.0);
        g.released = true;
        assert_eq!(g.offset(1), 120.0);
        g.update(f64::NAN);
        g.update(-500.0);
        assert_eq!(g.to, 4);
    }
    #[test]
    fn click_slop_horizontal_motion_and_touch_scroll_do_not_lift() {
        let mut g = Gesture::default();
        assert!(g.moved(2.0, 3.0, 6.0));
        assert!(!g.active);
        assert!(!g.moved(50.0, 1.0, 6.0));
        assert!(!g.active);
        let mut touch = Gesture {
            touch: true,
            ..Default::default()
        };
        assert!(!touch.moved(1.0, 12.0, 6.0));
        assert!(!touch.active);
        touch.active = true; // stationary hold claims the gesture
        assert!(touch.moved(100.0, 12.0, 6.0));
        assert_eq!(touch.y, 12.0);
        assert!(g.moved(1.0, 12.0, 6.0));
        assert!(g.active);
    }
}
