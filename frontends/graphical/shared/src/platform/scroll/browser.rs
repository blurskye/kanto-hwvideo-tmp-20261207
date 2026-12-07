use super::*;
use crate::features::stream::Spring;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{closure::Closure, JsCast};
use web_sys::{
    Element, Event, HtmlElement, MutationObserver, MutationObserverInit, ResizeObserver,
};

struct Motion {
    alive: bool,
    running: bool,
    target: Option<f64>,
    written: Option<f64>,
    gesture: bool,
    shift: f64,
    spring: Spring,
}
struct Observation {
    element: HtmlElement,
    motion: Rc<RefCell<Motion>>,
    scroll: Closure<dyn FnMut(Event)>,
    gesture: Closure<dyn FnMut(Event)>,
    resize: ResizeObserver,
    mutation: MutationObserver,
    _resize_callback: Closure<dyn FnMut()>,
    _mutation_callback: Closure<dyn FnMut()>,
}
const GESTURES: &[&str] = &["wheel", "touchstart", "pointerdown", "keydown"];
impl Drop for Observation {
    fn drop(&mut self) {
        self.motion.borrow_mut().alive = false;
        self.resize.disconnect();
        self.mutation.disconnect();
        let _ = self
            .element
            .remove_event_listener_with_callback("scroll", self.scroll.as_ref().unchecked_ref());
        for name in GESTURES {
            let _ = self
                .element
                .remove_event_listener_with_callback(name, self.gesture.as_ref().unchecked_ref());
        }
    }
}
fn snapshot(element: &HtmlElement, shift: f64) -> ScrollSnapshot {
    let rect = element.get_bounding_client_rect();
    let scale = if element.client_width() > 0 {
        rect.width() / f64::from(element.client_width())
    } else {
        1.0
    };
    let top = f64::from(element.scroll_top());
    let nodes = element
        .query_selector_all("[data-scroll-anchor]")
        .expect("internal selector");
    let anchors = (0..nodes.length())
        .filter_map(|index| {
            let node = nodes.item(index)?.dyn_into::<Element>().ok()?;
            let key = node.get_attribute("data-scroll-anchor")?;
            let bounds = node.get_bounding_client_rect();
            Some((
                key,
                (bounds.top() - rect.top()) / scale + top - shift,
                bounds.height() / scale,
            ))
        })
        .collect();
    ScrollSnapshot {
        top,
        maximum: f64::from((element.scroll_height() - element.client_height()).max(0)),
        width: f64::from(element.client_width()),
        height: f64::from(element.client_height()),
        anchors,
    }
}

pub(super) fn observe(
    id: String,
    decide: impl FnMut(ScrollSnapshot, bool) -> ScrollTarget + 'static,
) {
    let appearance = try_consume_context::<crate::features::appearance::Appearance>();
    let decide = use_hook(move || Rc::new(RefCell::new(decide)));
    let owned = use_hook(|| Rc::new(RefCell::new(None::<Observation>)));
    let cleanup = owned.clone();
    use_drop(move || {
        cleanup.borrow_mut().take();
    });
    use_effect(move || {
        let Some(element) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(&id))
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        else {
            return;
        };
        let Some(column) = element
            .query_selector(".chat-message-column")
            .ok()
            .flatten()
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        else {
            return;
        };
        let motion = Rc::new(RefCell::new(Motion {
            alive: true,
            running: false,
            target: None,
            written: None,
            gesture: false,
            shift: 0.0,
            spring: Spring::default(),
        }));
        let runtime = dioxus::core::Runtime::current();
        let owner = dioxus::core::current_scope_id();
        let target = element.clone();
        let state = motion.clone();
        let decide = decide.clone();
        let mut geometry = None;
        let flow = column.clone();
        let apply = Rc::new(RefCell::new(move |user| {
            if !target.is_connected() || target.client_height() == 0 {
                return;
            }
            let mut state_ref = state.borrow_mut();
            let top = f64::from(target.scroll_top());
            // Own frame writes must never be mistaken for reader intent.
            if user
                && state_ref
                    .written
                    .is_some_and(|written| (written - top).abs() <= 0.5)
            {
                return;
            }
            if user && state_ref.shift != 0.0 {
                target.set_scroll_top((top - state_ref.shift).round() as i32);
                let _ = flow.style().remove_property("transform");
                state_ref.shift = 0.0;
            }
            let view = snapshot(&target, state_ref.shift);
            let resolved = (view.width, view.height, view.maximum);
            let resized = geometry.is_none_or(|(w, h, _)| w != view.width || h != view.height);
            let user = user && (state_ref.gesture || geometry == Some(resolved));
            if user {
                state_ref.gesture = false;
            }
            geometry = Some(resolved);
            let maximum = view.maximum;
            let choice = decide.borrow_mut()(view, user);
            let destination = choice.top.clamp(0.0, maximum);
            if !destination.is_finite() {
                return;
            }
            if !choice.smooth || resized || user {
                state_ref.target = None;
                state_ref.shift = 0.0;
                let _ = flow.style().remove_property("transform");
                state_ref.spring.reset(destination);
                state_ref.written = Some(destination.round());
                target.set_scroll_top(destination.round() as i32);
                return;
            }
            if !state_ref.running {
                if (destination - top).abs() <= 0.25 {
                    return;
                }
                state_ref.spring.reset(top);
            }
            if state_ref.spring.position > destination {
                state_ref.spring.reset(destination);
            }
            state_ref.target = Some(destination);
            state_ref.shift = (destination - state_ref.spring.position).max(0.0);
            let _ = flow.style().set_property(
                "transform",
                &format!("translate3d(0,{}px,0)", state_ref.shift),
            );
            state_ref.written = Some(destination.round());
            target.set_scroll_top(destination.round() as i32);
            if state_ref.running {
                return;
            }
            state_ref.running = true;
            drop(state_ref);
            let state = state.clone();
            let target = target.clone();
            let flow = flow.clone();
            runtime.spawn(owner, async move {
                let mut last = crate::platform::frame::now();
                loop {
                    crate::platform::frame::next().await;
                    let now = crate::platform::frame::now();
                    let mut state = state.borrow_mut();
                    let destination = state.target;
                    if !state.alive || !target.is_connected() || destination.is_none() {
                        state.running = false;
                        break;
                    }
                    let destination = destination.unwrap();
                    let reduced =
                        appearance.is_some_and(|a| a.value.peek().reduce_motion(*a.system.peek()));
                    if reduced {
                        state.spring.reset(destination);
                    }
                    let top = state.spring.advance(destination, now - last);
                    last = now;
                    state.shift = (destination - top).max(0.0);
                    if state.shift <= 0.25 {
                        state.shift = 0.0;
                        let _ = flow.style().remove_property("transform");
                        state.target = None;
                        state.running = false;
                        break;
                    }
                    let _ = flow
                        .style()
                        .set_property("transform", &format!("translate3d(0,{}px,0)", state.shift));
                }
            });
        }));
        let run = apply.clone();
        let scroll = Closure::wrap(
            Box::new(move |_: Event| run.borrow_mut()(true)) as Box<dyn FnMut(Event)>
        );
        let intent = motion.clone();
        let flow = column.clone();
        let target = element.clone();
        let run = apply.clone();
        let gesture = Closure::wrap(Box::new(move |_: Event| {
            let mut state = intent.borrow_mut();
            let top = (f64::from(target.scroll_top()) - state.shift).max(0.0);
            state.shift = 0.0;
            state.target = None;
            state.gesture = true;
            state.spring.reset(top);
            state.written = None;
            let _ = flow.style().remove_property("transform");
            target.set_scroll_top(top.round() as i32);
            drop(state);
            run.borrow_mut()(true);
        }) as Box<dyn FnMut(Event)>);
        element
            .add_event_listener_with_callback("scroll", scroll.as_ref().unchecked_ref())
            .expect("scroll listener");
        for name in GESTURES {
            element
                .add_event_listener_with_callback(name, gesture.as_ref().unchecked_ref())
                .expect("gesture listener");
        }
        let run = apply.clone();
        let resize_callback =
            Closure::wrap(Box::new(move || run.borrow_mut()(false)) as Box<dyn FnMut()>);
        let resize =
            ResizeObserver::new(resize_callback.as_ref().unchecked_ref()).expect("ResizeObserver");
        resize.observe(&element);
        if let Some(column) = element.first_element_child() {
            resize.observe(&column);
        }
        let run = apply.clone();
        let mutation_callback =
            Closure::wrap(Box::new(move || run.borrow_mut()(false)) as Box<dyn FnMut()>);
        let mutation = MutationObserver::new(mutation_callback.as_ref().unchecked_ref())
            .expect("MutationObserver");
        let options = MutationObserverInit::new();
        options.set_child_list(true);
        options.set_subtree(true);
        options.set_character_data(true);
        options.set_attributes(true);
        // Ignore our compositor-only style writes (and avoid feedback/reflow).
        options.set_attribute_filter(&web_sys::js_sys::Array::of1(&"data-scroll-revision".into()));
        mutation
            .observe_with_options(&element, &options)
            .expect("transcript changes");
        *owned.borrow_mut() = Some(Observation {
            element,
            motion,
            scroll,
            gesture,
            resize,
            mutation,
            _resize_callback: resize_callback,
            _mutation_callback: mutation_callback,
        });
        apply.borrow_mut()(false);
    });
}
