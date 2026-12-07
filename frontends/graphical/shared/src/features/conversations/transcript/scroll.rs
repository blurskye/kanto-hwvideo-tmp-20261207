//! Reading position belongs to the current conversation view, not its wide or
//! compact shell. Renderer adapters supply geometry; this owner decides follow.
use crate::{
    models::AppState,
    platform::scroll::{self, ScrollSnapshot},
};
use dioxus::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Default)]
struct ReadingMemory(Rc<RefCell<Vec<(String, Rc<RefCell<Position>>)>>>);

impl ReadingMemory {
    fn position(&self, scope: String) -> Rc<RefCell<Position>> {
        let mut rows = self.0.borrow_mut();
        if let Some(index) = rows.iter().position(|(key, _)| *key == scope) {
            let row = rows.remove(index);
            let position = row.1.clone();
            rows.push(row);
            return position;
        }
        // Bounded view cache, never canonical history or AI memory.
        if rows.len() == 16 {
            rows.remove(0);
        }
        let position = Rc::new(RefCell::new(Position::default()));
        rows.push((scope, position.clone()));
        position
    }
}

pub(crate) fn provide(app: Signal<AppState>) {
    let memory = use_context_provider(ReadingMemory::default);
    let binding = use_memo(move || app.read().auth.binding.clone());
    let mut previous = use_signal(move || binding());
    use_effect(move || {
        let next = binding();
        if *previous.peek() != next {
            memory.0.borrow_mut().clear();
            previous.set(next);
        }
        // Loading/navigation may temporarily empty the transcript. That is not
        // permission to discard the current reading anchor.
    });
}

#[derive(Clone, Debug)]
struct Anchor {
    key: String,
    offset: f64,
    height: f64,
    width: f64,
}

#[derive(Debug)]
struct Position {
    following: bool,
    top: f64,
    anchor: Option<Anchor>,
}
impl Default for Position {
    fn default() -> Self {
        Self {
            following: true,
            top: 0.0,
            anchor: None,
        }
    }
}

impl Position {
    fn update(&mut self, view: &ScrollSnapshot, user_scroll: bool) -> f64 {
        if view.height <= 0.0 || view.width <= 0.0 {
            return view.top;
        }
        if user_scroll && (view.top - self.top).abs() > 0.5 {
            self.following = view.maximum - view.top <= 2.0;
            self.top = view.top;
            self.remember(view, view.top);
        }
        let target = if self.following {
            view.maximum
        } else {
            self.anchor
                .as_ref()
                .and_then(|anchor| {
                    view.anchors
                        .iter()
                        .find(|(key, _, _)| *key == anchor.key)
                        .map(|(_, y, height)| {
                            // Width-driven wrapping changes a message's height. Preserve
                            // the measured position within it, not a global pixel offset.
                            let offset = if (anchor.width - view.width).abs() > 0.5
                                && anchor.offset > 0.0
                                && anchor.height > 0.0
                            {
                                anchor.offset * height / anchor.height
                            } else {
                                anchor.offset
                            };
                            y + offset
                        })
                })
                .unwrap_or(self.top)
        }
        .clamp(0.0, view.maximum);
        self.top = target;
        self.remember(view, target);
        target
    }

    fn remember(&mut self, view: &ScrollSnapshot, top: f64) {
        if let Some((key, y, height)) = view
            .anchors
            .iter()
            .find(|(_, y, h)| y + h > top)
            .or_else(|| view.anchors.last())
        {
            self.anchor = Some(Anchor {
                key: key.clone(),
                offset: top - y,
                height: *height,
                width: view.width,
            });
        }
    }
}

pub(crate) struct TranscriptScroll {
    pub id: String,
    pub show_latest: Signal<bool>,
    pub revision: Signal<u64>,
    position: Rc<RefCell<Position>>,
    skip_new_reveal: Rc<Cell<bool>>,
}

impl TranscriptScroll {
    pub fn jump(&mut self) {
        self.skip_new_reveal.set(true);
        self.position.borrow_mut().following = true;
        self.show_latest.set(false);
        self.revision += 1; // Real DOM mutation requests another resolved-layout notification.
    }
}

pub(crate) fn use_transcript_scroll(
    scope: String,
    chat: usize,
    on_edge: Option<EventHandler<bool>>,
) -> TranscriptScroll {
    let memory = use_context::<ReadingMemory>();
    let position = use_hook(move || memory.position(scope));
    let mut show_latest = use_signal(|| !position.borrow().following);
    let revision = use_signal(|| 0_u64);
    let id = format!("chat-scroll-{chat}");
    let state = position.clone();
    let skip_new_reveal = use_hook(|| Rc::new(Cell::new(false)));
    let skip = skip_new_reveal.clone();
    scroll::observe(id.clone(), move |view, user| {
        let mut state = state.borrow_mut();
        if user {
            skip.set(true);
        }
        let divider = (!skip.get() && view.width > 0.0 && view.height > 0.0)
            .then(|| {
                view.anchors
                    .iter()
                    .find(|(key, _, _)| key == super::unread::ANCHOR)
            })
            .flatten();
        let target = if let Some((_, y, height)) = divider {
            skip.set(true);
            let target = if *y < view.top || y + height > view.top + view.height {
                y.clamp(0.0, view.maximum)
            } else {
                view.top
            };
            state.following = view.maximum - target <= 2.0;
            state.top = target;
            state.remember(&view, target);
            target
        } else {
            state.update(&view, user)
        };
        let show = !state.following && view.maximum > 0.0;
        if *show_latest.peek() != show {
            show_latest.set(show);
        }
        // Follow the rendered bottom in this layout, not a queued spring target.
        // Layout changes restore anchors without acquiring reader ownership.
        if let Some(on_edge) = on_edge {
            on_edge.call(view.maximum - target <= 2.0);
        }
        scroll::ScrollTarget {
            top: target,
            smooth: false,
            following: state.following,
        }
    });
    TranscriptScroll {
        id,
        show_latest,
        revision,
        position,
        skip_new_reveal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(top: f64, width: f64, height: f64) -> ScrollSnapshot {
        ScrollSnapshot {
            top,
            maximum: height * 3.0 - 100.0,
            width,
            height: 100.0,
            anchors: (0..3)
                .map(|i| (i.to_string(), i as f64 * height, height))
                .collect(),
        }
    }
    #[test]
    fn shell_remount_shares_position_but_chats_and_application_roots_do_not() {
        let memory = ReadingMemory::default();
        let original = memory.position("runtime-a/principal-a/chat-1".into());
        original.borrow_mut().following = false;
        assert!(Rc::ptr_eq(
            &original,
            &memory.position("runtime-a/principal-a/chat-1".into())
        ));
        assert!(
            memory
                .position("runtime-a/principal-a/chat-2".into())
                .borrow()
                .following
        );
        assert!(
            !memory
                .position("runtime-a/principal-a/chat-1".into())
                .borrow()
                .following
        );
        assert!(
            memory
                .position("runtime-b/principal-a/chat-1".into())
                .borrow()
                .following
        );
        assert!(
            ReadingMemory::default()
                .position("runtime-a/principal-a/chat-1".into())
                .borrow()
                .following
        );
    }

    #[test]
    fn inter_message_gaps_stay_in_pixels_and_bounds_do_not_opt_into_follow() {
        let mut state = Position::default();
        let mut old = view(0.0, 800.0, 200.0);
        old.anchors = vec![("0".into(), 0.0, 200.0), ("1".into(), 220.0, 200.0)];
        state.update(&old, false);
        old.top = 212.0;
        state.update(&old, true);
        let mut narrow = view(0.0, 360.0, 400.0);
        narrow.anchors = vec![("0".into(), 0.0, 400.0), ("1".into(), 420.0, 400.0)];
        assert_eq!(state.update(&narrow, false), 412.0);
        narrow.maximum = 100.0;
        assert_eq!(state.update(&narrow, false), 100.0);
        assert!(
            !state.following,
            "layout clamping is not a user request to follow"
        );
    }

    #[test]
    fn prepending_history_keeps_the_visible_message_and_screen_offset() {
        let mut state = Position::default();
        state.update(&view(0.0, 800.0, 200.0), false);
        state.update(&view(25.0, 800.0, 200.0), true);
        let mut prepended = view(425.0, 800.0, 200.0);
        prepended.maximum += 400.0;
        for (_, y, _) in &mut prepended.anchors {
            *y += 400.0;
        }
        prepended.anchors.insert(0, ("older".into(), 0.0, 400.0));
        assert_eq!(state.update(&prepended, false), 425.0);
        assert_eq!(state.anchor.as_ref().unwrap().key, "0");
        assert!(!state.following);
    }

    #[test]
    fn follow_manual_anchor_resize_stream_and_jump() {
        let mut state = Position::default();
        assert_eq!(state.update(&view(0.0, 800.0, 200.0), false), 500.0);
        assert_eq!(state.update(&view(250.0, 800.0, 200.0), true), 250.0);
        assert!(!state.following);
        assert_eq!(state.update(&view(0.0, 360.0, 400.0), false), 500.0);
        // Appending below the reading position does not change it.
        let mut streamed = view(500.0, 360.0, 400.0);
        streamed.maximum += 500.0;
        assert_eq!(state.update(&streamed, false), 500.0);
        assert_eq!(state.anchor.as_ref().unwrap().key, "1");
        state.following = true;
        assert_eq!(state.update(&streamed, false), streamed.maximum);
    }
}
