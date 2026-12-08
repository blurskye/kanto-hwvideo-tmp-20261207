use super::*;
use dioxus::prelude::*;
use futures_util::future::{select, Either};
use js_sys::{Promise, Reflect};
use kanto_contracts::device_preferences::QuietHours;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    time::Duration,
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
    AudioContext, AudioContextState, Event, Notification, NotificationOptions, OscillatorType,
    Window,
};

pub(super) struct FocusListener {
    window: Window,
    callback: Closure<dyn FnMut(Event)>,
}

impl Drop for FocusListener {
    fn drop(&mut self) {
        let _ = self
            .window
            .remove_event_listener_with_callback("focus", self.callback.as_ref().unchecked_ref());
    }
}

pub(super) fn on_focus(mut epoch: Signal<u64>) -> Option<FocusListener> {
    let window = web_sys::window()?;
    let callback = Closure::<dyn FnMut(Event)>::new(move |_| {
        let next = epoch.peek().wrapping_add(1);
        epoch.set(next);
    });
    window
        .add_event_listener_with_callback("focus", callback.as_ref().unchecked_ref())
        .ok()?;
    Some(FocusListener { window, callback })
}

pub(super) fn permission() -> BrowserPermission {
    let supported = web_sys::window().is_some_and(|window| {
        window.is_secure_context()
            && Reflect::get(window.as_ref(), &JsValue::from_str("Notification"))
                .is_ok_and(|value| value.is_function())
    });
    let value = supported
        .then(|| JsValue::from(Notification::permission()))
        .and_then(|value| value.as_string());
    BrowserPermission::from_api(value.as_deref())
}

pub(super) fn request_permission() -> impl std::future::Future<Output = BrowserPermission> {
    let current = permission();
    let promise = (current == BrowserPermission::Default)
        .then(Notification::request_permission)
        .and_then(Result::ok);
    async move {
        let Some(promise) = promise else {
            return current;
        };
        match JsFuture::from(promise).await {
            Ok(value) => BrowserPermission::from_api(value.as_string().as_deref()),
            Err(_) => permission(),
        }
    }
}

pub(super) async fn deliver(
    body: &'static str,
    quiet: Option<kanto_contracts::device_preferences::QuietHours>,
    permit: Permit,
) -> Delivery {
    show(body, quiet, permit)
        .await
        .map_or(Delivery::Suppressed, |_| Delivery::Accepted)
}

#[derive(Default)]
pub(crate) struct RequestNotices(Rc<RefCell<HashMap<String, Notice>>>);

struct Notice {
    notification: Notification,
    _on_close: Closure<dyn FnMut(Event)>,
}

impl Drop for Notice {
    fn drop(&mut self) {
        self.notification.set_onclose(None);
    }
}

impl RequestNotices {
    pub(crate) fn handle(&self) -> RequestNoticeHandle {
        RequestNoticeHandle(Rc::downgrade(&self.0))
    }

    pub(crate) fn reconcile(&self, open: &[String]) {
        self.0.borrow_mut().retain(|id, notice| {
            if open.contains(id) {
                return true;
            }
            notice.notification.set_onclose(None);
            notice.notification.close();
            false
        });
    }
}

impl Drop for RequestNotices {
    fn drop(&mut self) {
        self.reconcile(&[]);
    }
}

pub(crate) struct RequestNoticeHandle(Weak<RefCell<HashMap<String, Notice>>>);

impl RequestNoticeHandle {
    pub(crate) async fn deliver(
        self,
        event: String,
        body: &'static str,
        quiet: Option<QuietHours>,
        permit: Permit,
    ) -> Delivery {
        let Some(notification) = show(body, quiet, permit).await else {
            return Delivery::Suppressed;
        };
        let Some(rows) = self.0.upgrade() else {
            notification.close();
            return Delivery::Suppressed;
        };
        let on_close = Closure::<dyn FnMut(Event)>::new({
            let (rows, event) = (self.0, event.clone());
            move |closed: Event| {
                let (rows, event) = (rows.clone(), event.clone());
                let target = closed.target();
                // Remove the handler after its invocation has returned.
                spawn_local(async move {
                    if let (Some(rows), Some(target)) = (rows.upgrade(), target) {
                        let mut rows = rows.borrow_mut();
                        if rows.get(&event).is_some_and(|notice| {
                            let notification: &JsValue = notice.notification.as_ref();
                            let target: &JsValue = target.as_ref();
                            notification == target
                        }) {
                            rows.remove(&event);
                        }
                    }
                });
            }
        });
        notification.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        let previous = rows.borrow_mut().insert(
            event,
            Notice {
                notification,
                _on_close: on_close,
            },
        );
        if let Some(previous) = previous {
            previous.notification.set_onclose(None);
            previous.notification.close();
        }
        Delivery::Accepted
    }
}

async fn show(
    body: &'static str,
    quiet: Option<kanto_contracts::device_preferences::QuietHours>,
    permit: Permit,
) -> Option<Notification> {
    let minute = local_minute().await;
    if !permit.current()
        || permission() != BrowserPermission::Granted
        || !quiet_hours_allow(quiet, minute)
    {
        return None;
    }

    let options = NotificationOptions::new();
    options.set_body(body);
    options.set_silent(Some(true));
    Notification::new_with_options("Kanto Bot", &options).ok()
}

thread_local! {
    static CHIME_CONTEXT: RefCell<Option<AudioContext>> = const { RefCell::new(None) };
}

pub(super) fn sound_supported() -> bool {
    web_sys::window().is_some_and(|window| {
        Reflect::get(window.as_ref(), &JsValue::from_str("AudioContext"))
            .is_ok_and(|value| value.is_function())
    })
}

fn chime_context() -> Option<AudioContext> {
    CHIME_CONTEXT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = AudioContext::new().ok();
        }
        slot.clone()
    })
}

/// A blocked resume can wait for a later user gesture instead of rejecting.
async fn resume_confirmed(promise: Promise) -> bool {
    matches!(
        select(
            Box::pin(JsFuture::from(promise)),
            Box::pin(futures_timer::Delay::new(Duration::from_millis(500))),
        )
        .await,
        Either::Left((Ok(_), _))
    )
}

/// The existing sound toggle can unlock audio on its user gesture, without playing.
pub(crate) fn prepare_chat_end_sound() {
    let Some(audio) = chime_context().filter(|audio| audio.state() == AudioContextState::Suspended)
    else {
        return;
    };
    if let Ok(promise) = audio.resume() {
        spawn_local(async move {
            let _ = resume_confirmed(promise).await;
        });
    }
}

pub(crate) async fn play_chat_end_sound(
    failed: bool,
    quiet: Option<QuietHours>,
    current: impl Fn() -> bool,
) {
    let Some(audio) = current().then(chime_context).flatten() else {
        return;
    };
    if audio.state() == AudioContextState::Suspended {
        let Ok(promise) = audio.resume() else {
            return;
        };
        if !resume_confirmed(promise).await {
            return;
        }
    }
    if audio.state() == AudioContextState::Running
        && quiet_hours_allow(quiet, local_minute().await)
        && current()
    {
        let _ = schedule_chime(&audio, failed);
    }
}

fn schedule_chime(audio: &AudioContext, failed: bool) -> Result<(), JsValue> {
    let start = audio.current_time();
    for (index, frequency) in [660.0, if failed { 440.0 } else { 880.0 }]
        .into_iter()
        .enumerate()
    {
        let at = start + index as f64 * 0.12;
        let tone = audio.create_oscillator()?;
        let gain = audio.create_gain()?;
        tone.set_type(OscillatorType::Sine);
        tone.frequency().set_value(frequency);
        gain.gain().set_value_at_time(0.0001, at)?;
        gain.gain()
            .exponential_ramp_to_value_at_time(0.15, at + 0.02)?;
        gain.gain()
            .exponential_ramp_to_value_at_time(0.0001, at + 0.18)?;
        tone.connect_with_audio_node(&gain)?
            .connect_with_audio_node(&audio.destination())?;
        tone.start_with_when(at)?;
        tone.stop_with_when(at + 0.2)?;
    }
    Ok(())
}
