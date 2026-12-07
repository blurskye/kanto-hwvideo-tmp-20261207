//! Device clipboard access. No backend request, hidden textarea or script bridge.
pub(crate) mod attachments;

use dioxus::prelude::*;
use std::{cell::RefCell, future::Future, pin::Pin, rc::Rc};

pub(crate) const UNAVAILABLE: &str = "Could not copy. Check clipboard access and try again.";
use super::notifications::Permit;
type Writer = Rc<dyn Fn(String, Permit) -> Pin<Box<dyn Future<Output = Result<(), &'static str>>>>>;
type PreferenceGate = Rc<dyn Fn() -> Result<Permit, &'static str>>;
struct Release(Permit);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.revoke();
    }
}

#[derive(Clone, Default)]
pub(crate) struct Clipboard(
    /// Filled only by test writers; the browser writes through
    /// `navigator.clipboard` directly and never reads the slot.
    #[allow(dead_code)]
    Rc<RefCell<Option<Writer>>>,
    Option<PreferenceGate>,
);

#[cfg(test)]
impl Clipboard {
    pub(crate) fn recording(sink: Rc<RefCell<Vec<String>>>) -> Self {
        Self(
            Rc::new(RefCell::new(Some(Rc::new(move |text, _| {
                sink.borrow_mut().push(text);
                Box::pin(std::future::ready(Ok(())))
            })))),
            None,
        )
    }
}

/// Reuse the window's physical writer, with this application's acknowledged
/// preferences. No native editor Copy/Paste handling is changed.
pub(crate) fn provide_preferences(device: crate::features::device_preferences::DeviceExperience) {
    let window = try_consume_context::<Clipboard>().unwrap_or_default();
    use_context_provider(move || {
        Clipboard(
            window.0,
            Some(Rc::new(move || {
                if !device.ready.try_peek().is_ok_and(|ready| *ready) {
                    return Err("Clipboard settings haven't loaded.");
                }
                if !device
                    .value
                    .try_peek()
                    .is_ok_and(|value| value.chat.clipboard_copy)
                {
                    return Err("App copy actions are disabled in Chat & input settings.");
                }
                device
                    .effect_permit()
                    .ok_or("The clipboard is busy. Try again in a moment.")
            })),
        )
    });
}

pub(crate) fn provide() {
    use_context_provider(Clipboard::default);
}

#[cfg(all(test, not(target_arch = "wasm32"), not(feature = "server")))]
mod tests {
    use super::*;

    #[test]
    fn current_device_denial_precedes_writer_without_changing_exact_copy_text() {
        use std::task::{Context, Poll, Waker};
        let allowed = Rc::new(std::cell::Cell::new(false));
        let received = Rc::new(RefCell::new(Vec::new()));
        let choice = allowed.clone();
        let sink = received.clone();
        let clipboard = Clipboard(
            Rc::new(RefCell::new(Some(Rc::new(move |text, _permit| {
                sink.borrow_mut().push(text);
                Box::pin(std::future::ready(Ok(())))
            })))),
            Some(Rc::new(move || {
                if choice.get() {
                    Ok(Permit::default())
                } else {
                    Err("App copy actions are disabled in Chat & input settings.")
                }
            })),
        );
        let exact = "Ω\r\n你好\n\n";
        let mut context = Context::from_waker(Waker::noop());
        assert!(matches!(
            clipboard.write(exact.into()).as_mut().poll(&mut context),
            Poll::Ready(Err(_))
        ));
        assert!(received.borrow().is_empty());
        allowed.set(true);
        assert_eq!(
            clipboard.write(exact.into()).as_mut().poll(&mut context),
            Poll::Ready(Ok(()))
        );
        assert_eq!(received.borrow().as_slice(), [exact]);
        allowed.set(false);
        assert!(matches!(
            clipboard.write(exact.into()).as_mut().poll(&mut context),
            Poll::Ready(Err(_))
        ));
        assert_eq!(received.borrow().len(), 1);
    }

    #[test]
    fn queued_native_copy_cannot_outlive_acknowledged_device_custody() {
        use std::task::{Context, Poll, Waker};
        let permit = Permit::default();
        let choice = permit.clone();
        let received = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = received.clone();
        let (finish, wait) = futures_channel::oneshot::channel::<()>();
        let wait = Rc::new(RefCell::new(Some(wait)));
        let clipboard = Clipboard(
            Rc::new(RefCell::new(Some(Rc::new(move |text, permit| {
                let wait = wait.borrow_mut().take().unwrap();
                let sink = sink.clone();
                Box::pin(async move {
                    wait.await.map_err(|_| UNAVAILABLE)?;
                    if !permit.current() {
                        return Err("Clipboard settings changed.");
                    }
                    sink.borrow_mut().push(text);
                    Ok(())
                })
            })))),
            Some(Rc::new(move || Ok(choice.clone()))),
        );
        let mut task = clipboard.write("Ω\r\n你好\n\n".into());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(task.as_mut().poll(&mut cx).is_pending());
        permit.revoke();
        finish.send(()).unwrap();
        assert!(matches!(task.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
        assert!(received.borrow().is_empty());
    }
    #[test]
    fn text_is_not_serialized_or_truncated_and_oversized_writes_fail_before_dispatch() {
        use std::task::{Context, Poll, Waker};
        let received = Rc::new(RefCell::new(Vec::new()));
        let sink = received.clone();
        let clipboard = Clipboard(
            Rc::new(RefCell::new(Some(Rc::new(move |text, _permit| {
                sink.borrow_mut().push(text);
                Box::pin(std::future::ready(Ok(())))
            })))),
            None,
        );
        let mut context = Context::from_waker(Waker::noop());
        assert_eq!(
            clipboard
                .write("λ\n\"quotes\"".into())
                .as_mut()
                .poll(&mut context),
            Poll::Ready(Ok(()))
        );
        assert_eq!(received.borrow().as_slice(), ["λ\n\"quotes\""]);
        assert_eq!(
            clipboard
                .write("x".repeat(kanto_contracts::data_maintenance::MAX_BACKUP_BYTES + 1))
                .as_mut()
                .poll(&mut context),
            Poll::Ready(Err("Text is too large to copy."))
        );
        assert_eq!(received.borrow().len(), 1);
    }
}

pub(crate) fn can_copy_text(text: &str) -> bool {
    {
        text.len() <= kanto_contracts::data_maintenance::MAX_BACKUP_BYTES
    }
}

impl Clipboard {
    // Start the browser write during the user action, before awaiting the promise.
    // Native writes use the same window-owned shell as editor cut/copy/paste.
    pub(crate) fn write(
        &self,
        text: String,
    ) -> Pin<Box<dyn Future<Output = Result<(), &'static str>>>> {
        let permit = match &self.1 {
            Some(gate) => match gate() {
                Ok(permit) => permit,
                Err(reason) => return Box::pin(std::future::ready(Err(reason))),
            },
            None => Permit::default(),
        };
        // Construct before returning the future: disposal BEFORE first polling
        // must also release bounded device custody.
        let release = Release(permit.clone());
        if !can_copy_text(&text) {
            return Box::pin(std::future::ready(Err("Text is too large to copy.")));
        }
        #[cfg(target_arch = "wasm32")]
        {
            let Some(window) = web_sys::window().filter(|window| window.is_secure_context()) else {
                return Box::pin(std::future::ready(Err(UNAVAILABLE)));
            };
            let clipboard = window.navigator().clipboard();
            let value: &wasm_bindgen::JsValue = clipboard.as_ref();
            if value.is_undefined() || value.is_null() {
                return Box::pin(std::future::ready(Err(UNAVAILABLE)));
            }
            let promise = clipboard.write_text(&text);
            Box::pin(async move {
                let _release = release;
                wasm_bindgen_futures::JsFuture::from(promise)
                    .await
                    .map(|_| ())
                    .map_err(|_| UNAVAILABLE)
            })
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let writer = self.0.borrow().clone();
            let task = match writer {
                Some(write) => write(text, permit),
                None => Box::pin(std::future::ready(Err(UNAVAILABLE))),
            };
            Box::pin(async move {
                let _release = release;
                task.await
            })
        }
    }
}
