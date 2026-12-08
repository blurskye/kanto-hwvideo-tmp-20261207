//! Window-owned logical dimensions. The browser listens to Window/VisualViewport
//! through Rust web-sys bindings.
use dioxus::prelude::*;

#[derive(Clone, Copy)]
pub struct Viewport(pub ReadSignal<(f64, f64)>);

/// None until a platform supplies dimensions; SSR defaults are not measurements.
#[derive(Clone, Copy)]
pub(crate) struct MeasuredViewport(pub Memo<Option<(f64, f64)>>);

pub(crate) fn provide_viewport(scale: Memo<f64>) {
    let injected = try_use_context::<Viewport>();
    let size = use_signal(|| None::<(f64, f64)>);
    let measured = use_memo(move || {
        injected
            .map(|viewport| viewport.0())
            .or_else(|| size())
            .filter(|&(w, h)| valid_dimensions(w, h))
            .map(|dimensions| normalize(dimensions, scale()))
    });
    let logical =
        use_memo(move || measured().unwrap_or_else(|| normalize((1200.0, 800.0), scale())));
    use_context_provider(|| Viewport(logical.into()));
    use_context_provider(|| MeasuredViewport(measured));
    #[cfg(target_arch = "wasm32")]
    browser::observe(size);
}

fn valid_dimensions(width: f64, height: f64) -> bool {
    width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0
}
fn normalize((width, height): (f64, f64), scale: f64) -> (f64, f64) {
    (width / scale, height / scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usable_space_applies_device_scale_once() {
        assert_eq!(normalize((1200.0, 800.0), 1.0), (1200.0, 800.0));
        assert_eq!(normalize((1200.0, 800.0), 1.25), (960.0, 640.0));
        assert_eq!(normalize((960.0, 640.0), 1.25), (768.0, 512.0));
        assert_eq!(normalize((1200.0, 800.0), 0.8), (1500.0, 1000.0));
    }
    #[test]
    fn only_real_positive_viewports_become_fixed_dimensions() {
        assert!(valid_dimensions(393.0, 813.0));
        for pair in [
            (0.0, 813.0),
            (393.0, 0.0),
            (-1.0, 813.0),
            (f64::NAN, 5.0),
            (3.0, f64::INFINITY),
        ] {
            assert!(!valid_dimensions(pair.0, pair.1));
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use wasm_bindgen::{closure::Closure, JsCast};
    use web_sys::{Event, EventTarget};

    struct Listener {
        target: EventTarget,
        event: &'static str,
        callback: Closure<dyn FnMut(Event)>,
    }
    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = self.target.remove_event_listener_with_callback(
                self.event,
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
    fn update(mut size: Signal<Option<(f64, f64)>>) {
        let window = web_sys::window().expect("A web renderer requires a Window");
        let width = window
            .inner_width()
            .expect("Window.innerWidth")
            .as_f64()
            .expect("numeric innerWidth");
        let height = window
            .visual_viewport()
            .map(|v| v.height())
            .unwrap_or_else(|| {
                window
                    .inner_height()
                    .expect("Window.innerHeight")
                    .as_f64()
                    .expect("numeric innerHeight")
            });
        if valid_dimensions(width, height) && *size.peek() != Some((width, height)) {
            size.set(Some((width, height)));
        }
    }
    pub(super) fn observe(size: Signal<Option<(f64, f64)>>) {
        let listeners = use_hook(|| Rc::new(RefCell::new(Vec::<Listener>::new())));
        let cleanup = listeners.clone();
        use_drop(move || cleanup.borrow_mut().clear());
        use_effect(move || {
            // Effects run after hydration: initial browser and SSR output agree.
            update(size);
            let window = web_sys::window().expect("A web renderer requires a Window");
            let mut targets = vec![(EventTarget::from(window.clone()), "resize")];
            if let Some(viewport) = window.visual_viewport() {
                targets.push((EventTarget::from(viewport.clone()), "resize"));
                targets.push((EventTarget::from(viewport), "scroll"));
            }
            let mut owned = listeners.borrow_mut();
            owned.clear();
            for (target, event) in targets {
                let callback =
                    Closure::wrap(Box::new(move |_: Event| update(size)) as Box<dyn FnMut(Event)>);
                target
                    .add_event_listener_with_callback(event, callback.as_ref().unchecked_ref())
                    .expect("Register viewport listener");
                owned.push(Listener {
                    target,
                    event,
                    callback,
                });
            }
        });
    }
}
