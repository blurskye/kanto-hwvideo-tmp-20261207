//! A chat's own desktop in the panel. Opening its tab starts one in Podman; its
//! picture is read while the tab is on screen, and you drive it only while you
//! hold control. The runtime stops it a while after nobody looks at it.
use crate::{features::run_view, models::AppState};
use dioxus::prelude::*;
use futures_util::StreamExt;
use kanto_client::connection::ClientError;
use kanto_contracts::desktops::{
    DesktopAction, DesktopKey, DesktopReply, DesktopRequest, DesktopState, DesktopView,
};
use std::time::Duration;

const STYLE: &str = include_str!("chat_desktop.css");
/// The desktop's display size; a click on its picture lands on this grid.
const DISPLAY: (f64, f64) = (1024.0, 768.0);
/// Control lapses after 30 seconds without input; holding it renews well before.
const RENEW_SECONDS: i64 = 12;

#[derive(Clone, Default)]
struct Shown {
    view: Option<DesktopView>,
    /// The last picture, as a data URL.
    picture: Option<String>,
    /// One quiet line after a failed action.
    note: Option<&'static str>,
}

impl Shown {
    fn apply(&mut self, reply: DesktopReply) {
        if reply.view.state != DesktopState::Running {
            self.picture = None;
        } else if let Some(jpeg) = reply.jpeg {
            self.picture = Some(format!("data:image/jpeg;base64,{jpeg}"));
        }
        self.view = Some(reply.view);
    }
}

enum Input {
    Start,
    Take,
    GiveBack,
    Click(u16, u16),
    Type(String),
    Press(DesktopKey),
}

/// A point on the shown picture, as a pixel of the desktop's display.
fn to_display(x: f64, y: f64, width: f64, height: f64) -> Option<(u16, u16)> {
    if !(width > 0.0 && height > 0.0 && x >= 0.0 && y >= 0.0 && x.is_finite() && y.is_finite()) {
        return None;
    }
    let column = (x / width * DISPLAY.0).floor().min(DISPLAY.0 - 1.0);
    let row = (y / height * DISPLAY.1).floor().min(DISPLAY.1 - 1.0);
    Some((column as u16, row as u16))
}

/// The keys the desktop takes besides text; anything else stays with the page.
fn desktop_key(key: &Key) -> Option<DesktopKey> {
    Some(match key {
        Key::Enter => DesktopKey::Enter,
        Key::Escape => DesktopKey::Escape,
        Key::Tab => DesktopKey::Tab,
        Key::Backspace => DesktopKey::Backspace,
        Key::Delete => DesktopKey::Delete,
        Key::ArrowLeft => DesktopKey::Left,
        Key::ArrowRight => DesktopKey::Right,
        Key::ArrowUp => DesktopKey::Up,
        Key::ArrowDown => DesktopKey::Down,
        _ => return None,
    })
}

async fn call(
    app: Signal<AppState>,
    chat: i64,
    action: DesktopAction,
) -> Result<DesktopReply, ClientError> {
    let source = run_view::capture(app);
    if source.chat_id != chat || chat <= 0 {
        return Err(ClientError::StaleContext);
    }
    let reply = source
        .endpoint()?
        .desktop(DesktopRequest {
            chat_id: chat,
            bot_id: None,
            action,
        })
        .await?;
    if !source.current() {
        return Err(ClientError::StaleContext);
    }
    Ok(reply)
}

#[component]
pub(super) fn ChatDesktop(app: Signal<AppState>, chat: i64, active: bool, phone: bool) -> Element {
    let mut shown = use_signal(Shown::default);
    let mut showing = use_signal(|| active);
    let mut taken_at = use_signal(|| 0i64);
    let mut image = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let mut screen = use_signal(|| None::<std::rc::Rc<MountedData>>);
    use_effect(use_reactive!(|active| showing.set(active)));
    let input = use_coroutine(move |mut inputs: UnboundedReceiver<Input>| async move {
        while let Some(next) = inputs.next().await {
            let view = shown.peek().view.clone();
            let session = view.as_ref().and_then(|view| view.session_id.clone());
            let lease = view.as_ref().and_then(|view| view.lease.clone());
            let running = view
                .as_ref()
                .is_some_and(|view| view.state == DesktopState::Running);
            let (action, failure) = match (next, session, lease) {
                (Input::Start, _, _) => (DesktopAction::Start, "Couldn't start the desktop."),
                (Input::Take, Some(session_id), _) if running => {
                    (DesktopAction::Take { session_id }, "Couldn't take control.")
                }
                (Input::GiveBack, Some(session_id), Some(lease)) => (
                    DesktopAction::Release { session_id, lease },
                    "Couldn't give it back.",
                ),
                (Input::Click(x, y), Some(session_id), Some(lease)) => (
                    DesktopAction::Click {
                        session_id,
                        lease,
                        x,
                        y,
                    },
                    "That didn't reach the desktop.",
                ),
                (Input::Type(text), Some(session_id), Some(lease)) => (
                    DesktopAction::Type {
                        session_id,
                        lease,
                        text,
                    },
                    "That didn't reach the desktop.",
                ),
                (Input::Press(key), Some(session_id), Some(lease)) => (
                    DesktopAction::Press {
                        session_id,
                        lease,
                        key,
                    },
                    "That didn't reach the desktop.",
                ),
                _ => continue,
            };
            let taking = matches!(action, DesktopAction::Take { .. });
            match call(app, chat, action).await {
                Ok(reply) => {
                    if taking {
                        taken_at.set(crate::platform::clock::now_seconds());
                    }
                    let mut next = shown.write();
                    next.note = None;
                    next.apply(reply);
                }
                Err(ClientError::StaleContext) => {}
                Err(_) => shown.write().note = Some(failure),
            }
        }
    });
    // Reads the desktop while its tab is on screen: the first look starts it.
    use_future(move || async move {
        let mut first = true;
        let mut misses = 0u32;
        loop {
            if !*showing.peek() {
                futures_timer::Delay::new(Duration::from_millis(400)).await;
                continue;
            }
            let view = shown.peek().view.clone();
            let state = view.as_ref().map(|view| view.state);
            let session = view.as_ref().and_then(|view| view.session_id.clone());
            let action = match (state, session) {
                (Some(DesktopState::Running), Some(session_id)) => {
                    DesktopAction::Frame { session_id }
                }
                (
                    Some(DesktopState::Stopped | DesktopState::Failed | DesktopState::Unavailable),
                    _,
                ) => {
                    // Start again is yours to press.
                    futures_timer::Delay::new(Duration::from_millis(400)).await;
                    continue;
                }
                _ => DesktopAction::View,
            };
            let delay = match call(app, chat, action).await {
                Ok(reply) => {
                    misses = 0;
                    let stopped = matches!(
                        reply.view.state,
                        DesktopState::Stopped | DesktopState::Failed
                    );
                    if std::mem::take(&mut first) && stopped {
                        input.send(Input::Start);
                    }
                    let holding = reply.view.lease.is_some();
                    let running = reply.view.state == DesktopState::Running;
                    {
                        let mut next = shown.write();
                        if !holding && next.note == Some("Couldn't give it back.") {
                            next.note = None;
                        }
                        next.apply(reply);
                    }
                    if holding
                        && crate::platform::clock::now_seconds() - *taken_at.peek() >= RENEW_SECONDS
                    {
                        taken_at.set(crate::platform::clock::now_seconds());
                        input.send(Input::Take);
                    }
                    if running {
                        300
                    } else {
                        1000
                    }
                }
                Err(ClientError::StaleContext) => 400,
                Err(_) => {
                    misses += 1;
                    // A changed or ended session is read again from its start.
                    let mut next = shown.write();
                    next.view = None;
                    next.picture = None;
                    if misses >= 3 {
                        next.note = Some("Couldn't reach the desktop.");
                    }
                    (500u64 << misses.min(4)).min(8000)
                }
            };
            futures_timer::Delay::new(Duration::from_millis(delay)).await;
        }
    });
    let state = shown.read().clone();
    let view = state.view.clone();
    let holding = view.as_ref().is_some_and(|view| view.lease.is_some());
    let other = view
        .as_ref()
        .is_some_and(|view| view.human_holding && view.lease.is_none());
    let busy = view.as_ref().is_some_and(|view| view.agent_busy);
    let running = view
        .as_ref()
        .is_some_and(|view| view.state == DesktopState::Running);
    rsx! {
        style { dangerous_inner_html: STYLE }
        if running {
            div { class: "desktop-view", role: "group", aria_label: "Desktop", "data-phone": phone.to_string(),
                div { class: "desktop-bar",
                    span { class: "desktop-name", "Desktop" }
                    span { class: "desktop-detail", "Podman" }
                    if holding {
                        span { class: "desktop-state", span { "You have control" } }
                    } else if other {
                        span { class: "desktop-state", span { "Someone else has control" } }
                    } else if busy {
                        span { class: "desktop-state desktop-busy", role: "status", i { aria_hidden: "true" } span { "An agent is using it" } }
                    }
                    if holding {
                        button { class: "desktop-button", r#type: "button", onclick: move |_| input.send(Input::GiveBack), "Give back" }
                    } else if !other {
                        button { class: "desktop-button primary", r#type: "button",
                            onclick: move |_| {
                                input.send(Input::Take);
                                if let Some(screen) = screen.peek().clone() {
                                    spawn(async move { let _ = screen.set_focus(true).await; });
                                }
                            },
                            "Take control"
                        }
                    }
                }
                div { class: if holding { "desktop-screen holding" } else { "desktop-screen" },
                    tabindex: if holding { "0" } else { "-1" },
                    aria_label: if holding { "Desktop screen, you have control" } else { "Desktop screen" },
                    onmounted: move |event| screen.set(Some(event.data())),
                    onkeydown: move |event: KeyboardEvent| {
                        if !holding || event.is_composing() {
                            return;
                        }
                        let modifiers = event.modifiers();
                        if modifiers.ctrl() || modifiers.alt() || modifiers.meta() {
                            return;
                        }
                        let key = event.key();
                        // Shift+Tab leaves the desktop, so the page stays reachable by keyboard.
                        if key == Key::Tab && modifiers.shift() {
                            return;
                        }
                        let next = match desktop_key(&key) {
                            Some(key) => Input::Press(key),
                            None => match key {
                                Key::Character(text) if !text.chars().any(char::is_control) => Input::Type(text),
                                _ => return,
                            },
                        };
                        event.prevent_default();
                        event.stop_propagation();
                        input.send(next);
                    },
                    if let Some(picture) = state.picture.clone() {
                        img { src: picture, alt: "", draggable: "false",
                            onmounted: move |event| image.set(Some(event.data())),
                            onclick: move |event: MouseEvent| {
                                if !holding {
                                    return;
                                }
                                let point = event.element_coordinates();
                                let Some(shown_image) = image.peek().clone() else { return; };
                                spawn(async move {
                                    let Ok(rect) = shown_image.get_client_rect().await else { return; };
                                    if let Some((x, y)) = to_display(point.x, point.y, rect.size.width, rect.size.height) {
                                        input.send(Input::Click(x, y));
                                    }
                                });
                            },
                        }
                    }
                }
                if let Some(note) = state.note {
                    p { class: "desktop-note", role: "status", "{note}" }
                }
            }
        } else {
            div { class: "desktop-wait", role: "status", "data-phone": phone.to_string(),
                match view.as_ref().map(|view| view.state) {
                    None | Some(DesktopState::Starting) => rsx! {
                        if view.is_some() || state.note.is_none() {
                            span { class: "desktop-wait-line", "Starting desktop in Podman…" }
                            span { class: "desktop-wait-bar", aria_hidden: "true", b {} }
                        } else if let Some(note) = state.note {
                            span { class: "desktop-wait-line", "{note}" }
                        }
                    },
                    Some(DesktopState::Stopping) => rsx! { span { class: "desktop-wait-line", "Stopping" } },
                    Some(DesktopState::Unavailable) => {
                        let warning = view.as_ref().and_then(|view| view.warning.clone())
                            .unwrap_or_else(|| "Desktops aren't available on this machine.".into());
                        rsx! { span { class: "desktop-wait-line", "{warning}" } }
                    }
                    Some(ended) => rsx! {
                        span { class: "desktop-wait-line",
                            if ended == DesktopState::Failed { "Couldn't start" } else { "Stopped" }
                            span { aria_hidden: "true", "·" }
                            button { class: "desktop-again", r#type: "button", onclick: move |_| input.send(Input::Start), "Start again" }
                        }
                        if let Some(note) = state.note {
                            span { class: "desktop-note", "{note}" }
                        }
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_the_picture_lands_on_the_display() {
        assert_eq!(to_display(0.0, 0.0, 512.0, 384.0), Some((0, 0)));
        assert_eq!(to_display(256.0, 192.0, 512.0, 384.0), Some((512, 384)));
        assert_eq!(
            to_display(512.0, 384.0, 512.0, 384.0),
            Some((1023, 767)),
            "the far edge stays on the display"
        );
        assert_eq!(to_display(-1.0, 4.0, 512.0, 384.0), None);
        assert_eq!(to_display(4.0, 4.0, 0.0, 384.0), None);
        assert_eq!(to_display(f64::NAN, 4.0, 512.0, 384.0), None);
    }

    #[test]
    fn only_named_keys_go_to_the_desktop() {
        assert_eq!(desktop_key(&Key::Enter), Some(DesktopKey::Enter));
        assert_eq!(desktop_key(&Key::ArrowUp), Some(DesktopKey::Up));
        assert_eq!(desktop_key(&Key::F5), None);
        assert_eq!(desktop_key(&Key::Character("a".into())), None);
    }

    #[test]
    fn a_stopped_desktop_drops_its_picture() {
        let view = |state| DesktopView {
            state,
            session_id: Some("s".into()),
            human_holding: false,
            lease: None,
            agent_busy: false,
            warning: None,
        };
        let mut shown = Shown::default();
        shown.apply(DesktopReply {
            view: view(DesktopState::Running),
            jpeg: Some("AAAA".into()),
        });
        assert_eq!(
            shown.picture.as_deref(),
            Some("data:image/jpeg;base64,AAAA")
        );
        shown.apply(DesktopReply {
            view: view(DesktopState::Running),
            jpeg: None,
        });
        assert!(
            shown.picture.is_some(),
            "a reply without a picture keeps the last one"
        );
        shown.apply(DesktopReply {
            view: view(DesktopState::Stopped),
            jpeg: None,
        });
        assert!(shown.picture.is_none());
    }
}
