use super::*;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{closure::Closure, JsCast};
use web_sys::{Event, MediaQueryList};

struct Listener {
    query: MediaQueryList,
    callback: Closure<dyn FnMut(Event)>,
}
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self
            .query
            .remove_event_listener_with_callback("change", self.callback.as_ref().unchecked_ref());
    }
}

pub(super) fn observe(mut system: Signal<SystemAppearance>) {
    let listeners = use_hook(|| Rc::new(RefCell::new(Vec::<Listener>::new())));
    let cleanup = listeners.clone();
    use_drop(move || cleanup.borrow_mut().clear());
    use_effect(move || {
        let listeners = listeners.clone();
        spawn(async move {
            let mut install = || -> Result<Vec<Listener>, String> {
                let window = web_sys::window().ok_or("No browser window.")?;
                let query = |name| {
                    window
                        .match_media(name)
                        .map_err(|_| "Could not read system appearance.".to_owned())?
                        .ok_or_else(|| "System appearance queries are unavailable.".to_owned())
                };
                let dark = query("(prefers-color-scheme: dark)")?;
                let motion = query("(prefers-reduced-motion: reduce)")?;
                let sources = [dark.clone(), motion.clone()];
                let update = move || {
                    let next = SystemAppearance {
                        dark: Some(dark.matches()),
                        reduced_motion: Some(motion.matches()),
                    };
                    if *system.peek() != next {
                        system.set(next);
                    }
                };
                // Keep the actual query objects and callbacks together until root teardown.
                let mut owned = Vec::new();
                for query in sources {
                    let mut update = update.clone();
                    let callback =
                        Closure::wrap(Box::new(move |_: Event| update()) as Box<dyn FnMut(Event)>);
                    query
                        .add_event_listener_with_callback(
                            "change",
                            callback.as_ref().unchecked_ref(),
                        )
                        .map_err(|_| "Could not observe system appearance changes.".to_owned())?;
                    owned.push(Listener { query, callback });
                }
                let mut update = update;
                update();
                Ok(owned)
            };
            if let Ok(owned) =
                crate::features::appearance::retry_device_read(|| std::future::ready(install()))
                    .await
            {
                *listeners.borrow_mut() = owned;
            }
        });
    });
}
