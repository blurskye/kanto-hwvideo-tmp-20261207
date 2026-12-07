//! A chat's Desktop tab: a desktop started on demand in Podman, shown the way the browser shows a
//! page. The agent uses it and you watch; take control and the agent waits until you give it back.
//! It stops by itself a while after nobody looks at it.
use super::browser::{bgra, page_point, FrameSize};
use crate::{
    motion, net,
    session::Session,
    settings::layout::{outline_button, primary_button, primary_button_off},
    single_line::SingleLine,
    theme::{px, Theme},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use gpui::{
    canvas, div, img, prelude::*, relative, rgb, Animation, AnimationExt, AnyElement, Bounds,
    ClickEvent, Context, FocusHandle, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent,
    ObjectFit, Pixels, RenderImage, Task, Window,
};
use image::ImageDecoder;
use kanto_client::connection::ClientError;
use kanto_contracts::desktops::{
    DesktopAction, DesktopKey, DesktopRequest, DesktopState, DesktopView,
};
use std::{
    cell::Cell,
    collections::VecDeque,
    io::Cursor,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// What the bar calls the desktop, and where it runs, after the name.
const NAME: &str = "Desktop";
const HOME: &str = "Podman";
const STARTING: &str = "Starting desktop in Podman…";
/// The desktop's display; input positions are given in its pixels.
const DISPLAY: (u32, u32) = (1024, 768);
/// The longest text one Type call takes.
const MAX_TYPED: usize = 256;
/// The largest picture side the tab decodes.
const MAX_SIDE: u32 = 4096;
const FRAME_EVERY: Duration = Duration::from_millis(250);
const STATE_EVERY: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(8);
/// Control lapses after 30 s without input; a held desktop renews it well before.
const RENEW_EVERY: Duration = Duration::from_secs(15);
/// The screen behind the picture, from the mock's desktop.
const SCREEN: u32 = 0x1b2230;

const START_FAILED: &str = "Couldn't start the desktop.";
const TAKE_FAILED: &str = "Couldn't take control.";
const GIVE_BACK_FAILED: &str = "Couldn't give the desktop back.";
const INPUT_FAILED: &str = "Couldn't send that to the desktop.";

/// What the tab draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Starting,
    Running,
    /// "Stopped" · "Start again"; a desktop still stopping can't start yet.
    Stopped {
        can_start: bool,
    },
}

#[derive(Debug, PartialEq)]
enum Input {
    Text(String),
    Key(DesktopKey),
    Click(u16, u16),
}

impl Input {
    fn action(self, session_id: String, lease: String) -> DesktopAction {
        match self {
            Self::Text(text) => DesktopAction::Type {
                session_id,
                lease,
                text,
            },
            Self::Key(key) => DesktopAction::Press {
                session_id,
                lease,
                key,
            },
            Self::Click(x, y) => DesktopAction::Click {
                session_id,
                lease,
                x,
                y,
            },
        }
    }
}

struct Answer {
    view: DesktopView,
    picture: Option<image::RgbaImage>,
}

pub(super) struct DesktopTab {
    session: Session,
    chat_id: i64,
    view: Option<DesktopView>,
    frame: Option<Arc<RenderImage>>,
    frame_size: Option<FrameSize>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    shown: bool,
    watching: bool,
    watch: Option<Task<()>>,
    /// A read failed: the next one asks for the desktop's state, not its picture.
    stale: bool,
    /// Start is on its way.
    starting: bool,
    /// Take control or Give back is on its way.
    busy: bool,
    input: VecDeque<DesktopAction>,
    sending: bool,
    send: Option<Task<()>>,
    renewed: Instant,
    focus: FocusHandle,
}

impl DesktopTab {
    pub(super) fn new(session: Session, chat_id: i64, cx: &mut Context<Self>) -> Self {
        Self {
            session,
            chat_id,
            view: None,
            frame: None,
            frame_size: None,
            bounds: Rc::new(Cell::new(None)),
            shown: false,
            watching: false,
            watch: None,
            stale: false,
            starting: false,
            busy: false,
            input: VecDeque::new(),
            sending: false,
            send: None,
            renewed: Instant::now(),
            focus: cx.focus_handle(),
        }
    }

    pub(super) fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    /// The tab is showing: its picture is read while it is.
    pub(super) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown != shown {
            self.shown = shown;
            self.watch(cx);
        }
    }

    fn phase(&self) -> Phase {
        match self.view.as_ref().map(|view| view.state) {
            _ if self.starting => Phase::Starting,
            Some(DesktopState::Starting) => Phase::Starting,
            Some(DesktopState::Running) if self.session_id().is_some() => Phase::Running,
            Some(DesktopState::Running) => Phase::Starting,
            Some(DesktopState::Stopping) => Phase::Stopped { can_start: false },
            _ => Phase::Stopped { can_start: true },
        }
    }

    fn session_id(&self) -> Option<String> {
        self.view.as_ref()?.session_id.clone()
    }

    /// Control is ours: the runtime gives the lease only to the window holding it.
    fn holding(&self) -> bool {
        self.phase() == Phase::Running
            && self.view.as_ref().is_some_and(|view| view.lease.is_some())
    }

    fn agent_using(&self) -> bool {
        self.phase() == Phase::Running
            && !self.holding()
            && self.view.as_ref().is_some_and(|view| view.agent_busy)
    }

    fn call(
        &self,
        action: DesktopAction,
        cx: &mut Context<Self>,
    ) -> Task<Result<Answer, ClientError>> {
        let connection = self.session.connection.clone();
        let request = DesktopRequest {
            chat_id: self.chat_id,
            bot_id: None,
            action,
        };
        net::spawn(cx, async move {
            let reply = connection.desktop(request).await?;
            let picture = reply.jpeg.as_deref().and_then(decode_screen);
            Ok(Answer {
                view: reply.view,
                picture,
            })
        })
    }

    /// Picking Desktop starts it; one that runs or starts already is only shown.
    pub(super) fn start(&mut self, cx: &mut Context<Self>) {
        if self.phase() != (Phase::Stopped { can_start: true }) {
            self.watch(cx);
            return;
        }
        self.starting = true;
        let call = self.call(DesktopAction::Start, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |this, cx| {
                this.starting = false;
                match result {
                    Ok(answer) => this.accept(answer.view, cx),
                    Err(_) => crate::toast::show(START_FAILED, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn accept(&mut self, view: DesktopView, cx: &mut Context<Self>) {
        let renewed = self.view.as_ref().is_some_and(|old| old.lease.is_some());
        if view.state != DesktopState::Running {
            self.frame = None;
            self.frame_size = None;
        }
        if view.lease.is_none() {
            self.input.clear();
        } else if !renewed {
            self.renewed = Instant::now();
        }
        // A desktop that fails after it was shown running or starting says so once.
        if view.state == DesktopState::Failed
            && self
                .view
                .as_ref()
                .is_some_and(|old| old.state != DesktopState::Failed)
        {
            crate::toast::show(START_FAILED, cx);
        }
        self.view = Some(view);
        self.watch(cx);
    }

    fn show(&mut self, pixels: image::RgbaImage) {
        self.frame_size = Some(FrameSize {
            viewport: DISPLAY,
            pixels: (pixels.width(), pixels.height()),
        });
        self.frame = Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])));
    }

    /// A starting or stopping desktop is read until it settles, a running one while it shows.
    fn wants_reads(&self) -> bool {
        match self.view.as_ref().map(|view| view.state) {
            Some(DesktopState::Starting | DesktopState::Stopping) => true,
            Some(DesktopState::Running) => self.shown,
            _ => false,
        }
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watching || !self.wants_reads() {
            return;
        }
        self.watching = true;
        self.watch = Some(cx.spawn(async move |this, cx| {
            let mut delay = Duration::ZERO;
            loop {
                let next = this.update(cx, |this, cx| this.next_read(cx));
                let Ok(Some((call, pause))) = next else {
                    let _ = this.update(cx, |this, _| this.watching = false);
                    return;
                };
                let result = call.await;
                let Ok(failed) = this.update(cx, |this, cx| this.read_finished(result, cx)) else {
                    return;
                };
                delay = if failed {
                    (delay * 2).clamp(STATE_EVERY, MAX_BACKOFF)
                } else {
                    pause
                };
                cx.background_executor().timer(delay).await;
            }
        }));
    }

    fn next_read(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(Task<Result<Answer, ClientError>>, Duration)> {
        if !self.wants_reads() {
            return None;
        }
        let view = self.view.as_ref()?;
        let running = view.state == DesktopState::Running && !self.stale;
        let held = view.lease.is_some();
        let action = match self.session_id().filter(|_| running) {
            Some(session_id) if held && self.renewed.elapsed() >= RENEW_EVERY => {
                self.renewed = Instant::now();
                DesktopAction::Take { session_id }
            }
            Some(session_id) => DesktopAction::Frame { session_id },
            None => DesktopAction::View,
        };
        let pause = if running { FRAME_EVERY } else { STATE_EVERY };
        Some((self.call(action, cx), pause))
    }

    /// Takes a read's answer; true when it failed and the next read should wait longer.
    fn read_finished(
        &mut self,
        result: Result<Answer, ClientError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let failed = match result {
            Ok(answer) => {
                self.stale = false;
                self.accept(answer.view, cx);
                if let Some(pixels) = answer.picture {
                    self.show(pixels);
                }
                false
            }
            // A runtime without desktops, or one that no longer lets this window in.
            Err(ClientError::Incompatible | ClientError::Unauthorized | ClientError::Forbidden) => {
                self.view = None;
                self.frame = None;
                false
            }
            Err(_) => {
                self.stale = true;
                true
            }
        };
        cx.notify();
        failed
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.session_id() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        let call = self.call(DesktopAction::Take { session_id }, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(answer) if answer.view.lease.is_some() => {
                        this.renewed = Instant::now();
                        this.accept(answer.view, cx);
                    }
                    Ok(answer) => {
                        this.accept(answer.view, cx);
                        crate::toast::show(TAKE_FAILED, cx);
                    }
                    Err(_) => crate::toast::show(TAKE_FAILED, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn give_back(&mut self, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        let (Some(session_id), Some(lease)) = (view.session_id.clone(), view.lease.clone()) else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.input.clear();
        let call = self.call(DesktopAction::Release { session_id, lease }, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(answer) => {
                        this.accept(answer.view, cx);
                        crate::toast::show(format!("Gave {NAME} back to the agent."), cx);
                    }
                    Err(_) => crate::toast::show(GIVE_BACK_FAILED, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Queues input while control is held. Typed text runs together into one call.
    fn send(&mut self, input: Input, cx: &mut Context<Self>) {
        if !self.holding() {
            return;
        }
        let Some(view) = &self.view else {
            return;
        };
        let (Some(session_id), Some(lease)) = (view.session_id.clone(), view.lease.clone()) else {
            return;
        };
        if let (Input::Text(text), Some(DesktopAction::Type { text: queued, .. })) =
            (&input, self.input.back_mut())
        {
            if queued.len() + text.len() <= MAX_TYPED {
                // Still queued, so the running send takes it.
                queued.push_str(text);
                return;
            }
        }
        self.input.push_back(input.action(session_id, lease));
        self.flush(cx);
    }

    /// Sends queued input one call at a time, so keys arrive in the order they were pressed.
    fn flush(&mut self, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        self.sending = true;
        self.send = Some(cx.spawn(async move |this, cx| loop {
            let next = this.update(cx, |this, cx| {
                let action = this.input.pop_front();
                if action.is_none() {
                    this.sending = false;
                }
                action.map(|action| this.call(action, cx))
            });
            let Ok(Some(call)) = next else {
                return;
            };
            let result = call.await;
            let done = this.update(cx, |this, cx| {
                match result {
                    Ok(answer) => this.accept(answer.view, cx),
                    Err(_) => {
                        this.input.clear();
                        this.stale = true;
                        crate::toast::show(INPUT_FAILED, cx);
                    }
                }
                cx.notify();
            });
            if done.is_err() {
                return;
            }
        }));
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.holding() {
            return;
        }
        if let Some(input) = key_input(&event.keystroke) {
            cx.stop_propagation();
            self.send(input, cx);
        }
    }

    fn click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.holding() {
            return;
        }
        window.focus(&self.focus);
        let (Some(bounds), Some(size)) = (self.bounds.get(), self.frame_size) else {
            return;
        };
        if let Some((x, y)) = page_point(bounds, size, event.position) {
            self.send(
                Input::Click(display_position(x, 0), display_position(y, 1)),
                cx,
            );
        }
    }

    fn waiting(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let column = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .text_size(px(13.))
            .text_color(theme.secondary);
        let can_start = match self.phase() {
            Phase::Starting => {
                return column
                    .child(STARTING)
                    .child(wait_bar(theme))
                    .into_any_element();
            }
            Phase::Stopped { can_start } => can_start,
            Phase::Running => true,
        };
        let again = div()
            .id("desktop-start-again")
            .min_h(px(32.))
            .px(px(6.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .child("Start again");
        let again = if can_start {
            again
                .text_color(theme.text)
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start(cx)))
        } else {
            again.text_color(theme.muted)
        };
        column
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child("Stopped")
                    .child("·")
                    .child(again),
            )
            .into_any_element()
    }

    fn bar(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let holding = self.holding();
        let warning = self.view.as_ref().and_then(|view| view.warning.clone());
        let state = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(theme.secondary);
        let state = if holding {
            state.child(div().min_w_0().single_line().child("You have control"))
        } else if self.agent_using() {
            state
                .child(motion::pulse_dot(
                    "desktop-busy",
                    theme.accent,
                    theme.motion,
                ))
                .child(div().min_w_0().single_line().child("An agent is using it"))
        } else if let Some(warning) = warning {
            state.child(div().min_w_0().single_line().child(warning))
        } else {
            state
        };
        let button = match (holding, self.busy) {
            (true, true) => {
                primary_button_off("desktop-give-back", "Give back", theme).into_any_element()
            }
            (true, false) => outline_button("desktop-give-back", "Give back", theme)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.give_back(cx)))
                .into_any_element(),
            (false, true) => {
                primary_button_off("desktop-take", "Take control", theme).into_any_element()
            }
            (false, false) => primary_button("desktop-take", "Take control", theme)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.take(cx);
                    window.focus(&this.focus);
                }))
                .into_any_element(),
        };
        div()
            .flex_none()
            .min_h(px(44.))
            .py(px(6.))
            .pl(px(14.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(theme.line)
            .text_size(px(12.))
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.45))
                    .single_line()
                    .text_color(theme.text)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(NAME),
            )
            .child(
                div()
                    .flex_shrink()
                    .min_w_0()
                    .single_line()
                    .text_color(theme.secondary)
                    .child(HOME),
            )
            .child(state)
            .child(button)
            .into_any_element()
    }

    fn screen(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let bounds = self.bounds.clone();
        let holding = self.holding();
        div()
            .id("desktop-screen")
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .m(px(12.))
            .overflow_hidden()
            .rounded(px(8.))
            .bg(rgb(SCREEN))
            .when(holding, |screen| {
                screen.border_2().border_color(theme.accent)
            })
            .when(!holding, |screen| {
                screen.border_1().border_color(theme.line)
            })
            .when_some(self.frame.clone(), |screen, frame| {
                screen.child(img(frame).size_full().object_fit(ObjectFit::Contain))
            })
            .child(
                canvas(move |rect, _, _| bounds.set(Some(rect)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.click(event, window, cx)
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
            .into_any_element()
    }
}

impl Render for DesktopTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let body = if self.phase() == Phase::Running {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.bar(theme, cx))
                .child(self.screen(theme, cx))
                .into_any_element()
        } else {
            self.waiting(theme, cx)
        };
        div()
            .id("desktop-tab")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(body)
    }
}

/// The mock's 120×2 bar: a 40% stripe slides across every 1.1s; reduced motion holds it full.
fn wait_bar(theme: Theme) -> AnyElement {
    let stripe = div()
        .absolute()
        .top_0()
        .bottom_0()
        .rounded(px(1.))
        .bg(theme.secondary);
    let stripe = if theme.motion {
        stripe
            .w(px(48.))
            .with_animation(
                "desktop-wait",
                Animation::new(Duration::from_millis(1100))
                    .repeat()
                    .with_easing(motion::ease_in_out),
                |stripe, turn| stripe.left(px(-48. + 168. * turn)),
            )
            .into_any_element()
    } else {
        stripe.left_0().w_full().opacity(0.5).into_any_element()
    };
    div()
        .relative()
        .w(px(120.))
        .h(px(2.))
        .overflow_hidden()
        .rounded(px(1.))
        .bg(theme.line)
        .child(stripe)
        .into_any_element()
}

/// A JPEG frame in the BGRA pixels GPUI draws, decoded off the window's thread.
fn decode_screen(data: &str) -> Option<image::RgbaImage> {
    let bytes = STANDARD.decode(data).ok()?;
    let decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    bgra(decoder)
}

/// A position on the picture in the display's pixels, kept inside it.
fn display_position(value: f64, axis: usize) -> u16 {
    let size = if axis == 0 { DISPLAY.0 } else { DISPLAY.1 };
    value.floor().clamp(0., f64::from(size - 1)) as u16
}

/// What a key sends while you hold control: the named keys, or the text it types. Shortcuts with
/// Ctrl, Alt or the platform key stay with the app.
fn key_input(keystroke: &Keystroke) -> Option<Input> {
    let modifiers = keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    let key = match keystroke.key.as_str() {
        "enter" => DesktopKey::Enter,
        "escape" => DesktopKey::Escape,
        "tab" => DesktopKey::Tab,
        "backspace" => DesktopKey::Backspace,
        "delete" => DesktopKey::Delete,
        "left" => DesktopKey::Left,
        "right" => DesktopKey::Right,
        "up" => DesktopKey::Up,
        "down" => DesktopKey::Down,
        "space" => return Some(Input::Text(" ".into())),
        name => {
            // A key that types: its text, or the one character it is named by.
            let text = match keystroke.key_char.as_deref() {
                Some(text) => text,
                None if name.chars().count() == 1 => name,
                None => return None,
            };
            let valid =
                !text.is_empty() && text.len() <= MAX_TYPED && !text.chars().any(char::is_control);
            return valid.then(|| Input::Text(text.to_owned()));
        }
    };
    Some(Input::Key(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tab for chat 7. Its reads go to a closed port and are never answered in a test.
    fn desktop(cx: &mut gpui::TestAppContext) -> gpui::Entity<DesktopTab> {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| {
            cx.set_global(net::Runtime(RUNTIME.handle().clone()));
            crate::toast::install(cx);
        });
        let session = Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test-token")
                .unwrap()
                .into(),
            runtime_id: "test-runtime".into(),
        };
        cx.new(|cx| DesktopTab::new(session, 7, cx))
    }

    fn view(state: DesktopState, lease: Option<&str>) -> DesktopView {
        DesktopView {
            state,
            session_id: Some("desktop".into()),
            human_holding: lease.is_some(),
            lease: lease.map(str::to_owned),
            agent_busy: false,
            warning: None,
        }
    }

    #[gpui::test]
    fn the_tab_starts_runs_and_stops_like_the_mock(cx: &mut gpui::TestAppContext) {
        let tab = desktop(cx);
        tab.update(cx, |tab, cx| {
            assert_eq!(tab.phase(), Phase::Stopped { can_start: true });
            tab.starting = true;
            assert_eq!(tab.phase(), Phase::Starting);
            tab.starting = false;
            tab.accept(view(DesktopState::Starting, None), cx);
            assert_eq!(tab.phase(), Phase::Starting);
            assert!(
                tab.wants_reads(),
                "a starting desktop is read until it settles"
            );
            tab.accept(view(DesktopState::Running, None), cx);
            assert_eq!(tab.phase(), Phase::Running);
            assert!(!tab.wants_reads(), "a hidden desktop's picture is not read");
            tab.accept(view(DesktopState::Stopping, None), cx);
            assert_eq!(tab.phase(), Phase::Stopped { can_start: false });
            tab.accept(view(DesktopState::Failed, None), cx);
            assert_eq!(tab.phase(), Phase::Stopped { can_start: true });
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't start the desktop.")
            );
        });
    }

    #[gpui::test]
    fn control_shows_who_has_it(cx: &mut gpui::TestAppContext) {
        let tab = desktop(cx);
        tab.update(cx, |tab, cx| {
            let mut busy = view(DesktopState::Running, None);
            busy.agent_busy = true;
            tab.accept(busy.clone(), cx);
            assert!(tab.agent_using() && !tab.holding());
            // Another window holds it: the runtime shows that it is held, but not the lease.
            busy.human_holding = true;
            tab.accept(busy, cx);
            assert!(!tab.holding());
            tab.accept(view(DesktopState::Running, Some("lease")), cx);
            assert!(tab.holding() && !tab.agent_using());
        });
    }

    #[gpui::test]
    fn typed_text_runs_together_and_input_waits_for_control(cx: &mut gpui::TestAppContext) {
        let tab = desktop(cx);
        tab.update(cx, |tab, cx| {
            tab.sending = true; // Hold the queue so it can be read.
            tab.send(Input::Text("a".into()), cx);
            assert!(tab.input.is_empty(), "nothing is sent without control");
            tab.accept(view(DesktopState::Running, Some("lease")), cx);
            tab.send(Input::Text("l".into()), cx);
            tab.send(Input::Text("s".into()), cx);
            tab.send(Input::Key(DesktopKey::Enter), cx);
            tab.send(Input::Click(1023, 0), cx);
            let sent: Vec<_> = tab
                .input
                .iter()
                .map(|action| serde_json::to_value(action).unwrap())
                .collect();
            assert_eq!(
                sent,
                [
                    serde_json::json!({"kind":"type","session_id":"desktop","lease":"lease","text":"ls"}),
                    serde_json::json!({"kind":"press","session_id":"desktop","lease":"lease","key":"enter"}),
                    serde_json::json!({"kind":"click","session_id":"desktop","lease":"lease","x":1023,"y":0}),
                ]
            );
            tab.accept(view(DesktopState::Running, None), cx);
            assert!(tab.input.is_empty(), "input for a lapsed lease is dropped");
        });
    }

    #[test]
    fn keys_send_named_keys_and_text_but_leave_shortcuts() {
        let key = |value: &str| key_input(&Keystroke::parse(value).unwrap());
        assert_eq!(key("enter"), Some(Input::Key(DesktopKey::Enter)));
        assert_eq!(key("shift-tab"), Some(Input::Key(DesktopKey::Tab)));
        assert_eq!(key("space"), Some(Input::Text(" ".into())));
        assert_eq!(key("a"), Some(Input::Text("a".into())));
        assert_eq!(key("ctrl-c"), None);
        assert_eq!(key("f5"), None);
        assert_eq!(display_position(-3., 0), 0);
        assert_eq!(display_position(2000.5, 0), 1023);
        assert_eq!(display_position(767.9, 1), 767);
    }
}
