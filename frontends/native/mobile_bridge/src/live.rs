//! The live page picture on the phone. While the browser runs, the runtime streams the
//! page as H.264; the shared live core decodes it on its own thread straight onto the
//! app's texture (Android: MediaCodec on the texture's surface; iOS: VideoToolbox into a
//! CVPixelBuffer the texture takes). Touch and keyboard input go on the core's data
//! channel; when it isn't open the app sends the same input as HTTP commands.

use crate::{api::PhoneBrowserUpdate, live_texture, runtime::AbortOnDrop};
use kanto_contracts::browser::{
    BrowserInput, BrowserInputEvent, BrowserInputLease, BrowserStreamEvent, BrowserVideoScroll,
};
use kanto_live::{
    input::{self, Fit},
    native::{InputChannel, LiveFrame, Pipeline},
    stats::Stats,
    DecoderKind, Picture,
};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};
use tokio::sync::Notify;

/// After a live picture, the JPEG pictures the stream still sends for viewers without
/// video are not shown for this long: the live picture is the newer one.
const LIVE_HOLD: Duration = Duration::from_secs(1);

/// What one watch of the browser talks to the app and the runtime through.
pub(crate) struct Link {
    /// Hands an update to the app.
    pub report: Box<dyn Fn(PhoneBrowserUpdate) + Send + Sync>,
    /// Asks the runtime for a key picture over HTTP, for when the data channel is closed.
    pub ask_key: Arc<dyn Fn() + Send + Sync>,
    /// Opens the input peer for a session and viewer. It runs until the guard drops.
    pub open_peer: Box<dyn Fn(u64, u64) -> Option<(InputChannel, AbortOnDrop)> + Send + Sync>,
}

/// One browser screen's live picture and input, across its watches.
#[derive(Default)]
pub(crate) struct Live {
    state: Mutex<State>,
    /// The open input channel. Kept apart from `state` so the decoding thread can ask it
    /// for a key picture; nothing else is locked while it is held.
    channel: Arc<Mutex<Option<InputChannel>>>,
}

#[derive(Default)]
struct State {
    /// The app texture the picture is drawn on; 0 for none.
    texture: i64,
    visible: bool,
    watches: u64,
    watch: Option<Watch>,
    /// Keys sent down on the channel, by DOM code, with the key value they went down with.
    keys: HashMap<String, String>,
}

struct Watch {
    id: u64,
    link: Arc<Link>,
    /// The browser session, whether it runs, and the viewer id the stream was named with.
    session: u64,
    running: bool,
    viewer: Option<u64>,
    /// The session and viewer the open peer was asked for.
    peer: Option<((u64, u64), AbortOnDrop)>,
    decoding: Option<Decoding>,
    /// The texture generation a decoder could not start on; not retried until it changes.
    failed: Option<u64>,
    ready: Arc<Notify>,
    _frames: AbortOnDrop,
    last_live: Option<Instant>,
    shown: Option<Shown>,
    report_next: bool,
}

struct Decoding {
    pipeline: Pipeline,
    /// The texture generation it draws on.
    generation: u64,
}

/// What the app was last told about the live picture.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    width: u32,
    height: u32,
    above: u32,
    below: u32,
    decoder: Option<DecoderKind>,
}

/// Ends its watch's live picture and input peer when dropped.
pub(crate) struct WatchGuard {
    live: Arc<Live>,
    id: u64,
}

impl WatchGuard {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.live.end(self.id);
    }
}

/// Microseconds on this process's monotonic clock, the pipeline's clock.
fn clock() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Asks for a key picture on the data channel, or over HTTP when it is closed.
fn ask_key(channel: &Mutex<Option<InputChannel>>, http: &(dyn Fn() + Send + Sync)) {
    let sent = lock(channel).as_ref().is_some_and(InputChannel::want_key);
    if !sent {
        http();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Live {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Starts a watch. A newer watch replaces an older one still ending.
    pub(crate) fn begin(self: &Arc<Self>, link: Link) -> WatchGuard {
        let ready = Arc::new(Notify::new());
        let retired;
        let id = {
            let mut state = self.state();
            state.watches += 1;
            let id = state.watches;
            let frames = crate::runtime::spawn_detached(show_pictures(
                Arc::downgrade(self),
                id,
                ready.clone(),
            ));
            retired = state.watch.replace(Watch {
                id,
                link: Arc::new(link),
                session: 0,
                running: false,
                viewer: None,
                peer: None,
                decoding: None,
                failed: None,
                ready,
                _frames: frames,
                last_live: None,
                shown: None,
                report_next: true,
            });
            state.keys.clear();
            *lock(&self.channel) = None;
            id
        };
        drop(retired);
        WatchGuard {
            live: self.clone(),
            id,
        }
    }

    fn end(&self, id: u64) {
        let retired = {
            let mut state = self.state();
            if state.watch.as_ref().is_none_or(|watch| watch.id != id) {
                return;
            }
            state.keys.clear();
            *lock(&self.channel) = None;
            state.watch.take()
        };
        // The decoder and the peer stop outside the lock.
        drop(retired);
    }

    /// The draws-on texture the app made for this screen; 0 when it has none.
    pub(crate) fn set_texture(self: &Arc<Self>, texture: i64) {
        let retired = {
            let mut state = self.state();
            if state.texture == texture {
                return;
            }
            live_texture::unbind(state.texture, self);
            state.texture = texture;
            live_texture::bind(texture, Arc::downgrade(self));
            state.watch.as_mut().and_then(|watch| watch.decoding.take())
        };
        drop(retired);
    }

    /// The browser is on screen. Only then does the phone hold an input peer, which is
    /// also what makes the runtime send it the live picture.
    pub(crate) fn set_visible(&self, visible: bool) {
        let retired = {
            let mut state = self.state();
            state.visible = visible;
            self.connect(&mut state)
        };
        drop(retired);
    }

    /// The texture's surface or registration changed: the decoder starts again on it with
    /// the next picture.
    pub(crate) fn output_changed(&self) {
        let retired = {
            let mut state = self.state();
            state.watch.as_mut().and_then(|watch| watch.decoding.take())
        };
        drop(retired);
    }

    /// The app wants to hear about the next live picture even if nothing about it changed:
    /// it dropped the one it showed (a new tab, a gap).
    pub(crate) fn report_next(&self) {
        if let Some(watch) = self.state().watch.as_mut() {
            watch.report_next = true;
        }
    }

    /// A status of the watched session. `viewer` is set only on the stream's first one.
    pub(crate) fn status(&self, id: u64, session: u64, running: bool, viewer: Option<u64>) {
        let retired = {
            let mut state = self.state();
            let Some(watch) = state.watch.as_mut().filter(|watch| watch.id == id) else {
                return;
            };
            watch.session = session;
            watch.running = running;
            if viewer.is_some() {
                watch.viewer = viewer;
            }
            self.connect(&mut state)
        };
        drop(retired);
    }

    /// Opens or closes the input peer to match what is on screen. Returns the peer it
    /// closed, to drop outside the lock.
    fn connect(&self, state: &mut State) -> Option<AbortOnDrop> {
        let visible = state.visible;
        let watch = state.watch.as_mut()?;
        let wanted = watch
            .viewer
            .filter(|_| visible && watch.running)
            .map(|viewer| (watch.session, viewer));
        if watch.peer.as_ref().map(|(target, _)| *target) == wanted {
            return None;
        }
        let closed = watch.peer.take().map(|(_, peer)| peer);
        let mut channel = lock(&self.channel);
        *channel = None;
        if let Some((session, viewer)) = wanted {
            if let Some((opened, peer)) = (watch.link.open_peer)(session, viewer) {
                *channel = Some(opened);
                watch.peer = Some(((session, viewer), peer));
            }
        }
        drop(channel);
        state.keys.clear();
        closed
    }

    /// One H.264 part or gap of the live picture. A decoder starts on the texture with the
    /// first part after it changed, and then asks for a key picture.
    pub(crate) fn video(&self, id: u64, event: BrowserStreamEvent) {
        let starts = matches!(event, BrowserStreamEvent::Video { .. });
        let mut retired = None;
        {
            let mut state = self.state();
            let texture = state.texture;
            let Some(watch) = state.watch.as_mut().filter(|watch| watch.id == id) else {
                return;
            };
            let output = live_texture::output(texture);
            let current = output.as_ref().map(|(generation, _)| *generation);
            if watch.decoding.as_ref().map(|decoding| decoding.generation) != current {
                retired = watch.decoding.take();
            }
            if watch.decoding.is_none() && starts {
                if let Some((generation, output)) = output.filter(|_| watch.failed != current) {
                    let ready = watch.ready.clone();
                    let (channel, http) = (self.channel.clone(), watch.link.ask_key.clone());
                    let pipeline = Pipeline::start(
                        output,
                        clock,
                        move || ready.notify_one(),
                        move || ask_key(&channel, http.as_ref()),
                    );
                    match pipeline {
                        Some(pipeline) => {
                            watch.decoding = Some(Decoding {
                                pipeline,
                                generation,
                            });
                            watch.failed = None;
                            watch.report_next = true;
                            // A new decoder waits for a key picture the runtime may not
                            // send by itself for a while.
                            ask_key(&self.channel, watch.link.ask_key.as_ref());
                        }
                        None => watch.failed = Some(generation),
                    }
                }
            }
            if let Some(decoding) = &watch.decoding {
                decoding.pipeline.push(event);
            }
        }
        drop(retired);
    }

    /// Whether a JPEG picture of the stream is shown: not while live pictures arrive.
    pub(crate) fn frame(&self, id: u64) -> bool {
        let mut state = self.state();
        let Some(watch) = state.watch.as_mut().filter(|watch| watch.id == id) else {
            return true;
        };
        let shown = shows_jpeg(watch.last_live, Instant::now());
        if shown {
            // The app now shows the JPEG; the next live picture switches it back.
            watch.report_next = true;
        }
        shown
    }

    /// Takes every picture the decoder has ready, hands it to the texture, and tells the
    /// app when what it shows changed.
    fn show(&self, id: u64) {
        loop {
            let (update, link) = {
                let mut state = self.state();
                let texture = state.texture;
                let Some(watch) = state.watch.as_mut().filter(|watch| watch.id == id) else {
                    return;
                };
                let Some(decoding) = &watch.decoding else {
                    return;
                };
                let Some(frame) = decoding.pipeline.take() else {
                    return;
                };
                let shown = shown(&frame, decoding.pipeline.decoder());
                present(&decoding.pipeline, texture, frame.picture);
                watch.last_live = Some(Instant::now());
                let update = (std::mem::take(&mut watch.report_next) || watch.shown != Some(shown))
                    .then(|| live_update(shown));
                watch.shown = Some(shown);
                (update, watch.link.clone())
            };
            if let Some(update) = update {
                (link.report)(update);
            }
        }
    }

    /// The decoder now running and its counts; None while none runs.
    pub(crate) fn stats(&self) -> Option<Stats> {
        let state = self.state();
        Some(state.watch.as_ref()?.decoding.as_ref()?.pipeline.stats())
    }

    /// The size of the page in the picture last shown, in its pixels.
    fn page(&self) -> Option<(f64, f64)> {
        let shown = self.state().watch.as_ref()?.shown?;
        let rows = shown.height - shown.above - shown.below;
        Some((f64::from(shown.width), f64::from(rows)))
    }

    /// Where `point` of the shown picture (`width` x `height` logical pixels, the page
    /// only) falls on the page, as fractions of it.
    fn spot(&self, point: (f64, f64), shown: (f64, f64), clamp: bool) -> Option<(f64, f64)> {
        let picture = self.page().unwrap_or(shown);
        input::picture_point(
            point,
            (0.0, 0.0, shown.0, shown.1),
            picture,
            Fit::Contain,
            clamp,
        )
    }

    fn send(&self, lease: BrowserInputLease, event: BrowserInputEvent) -> bool {
        let channel = lock(&self.channel);
        channel.as_ref().is_some_and(|channel| {
            channel.send(&BrowserInput {
                lease,
                event,
                trace: None,
            })
        })
    }

    fn channel_open(&self) -> bool {
        lock(&self.channel)
            .as_ref()
            .is_some_and(InputChannel::is_open)
    }

    /// A tap on the picture: the main button down and up there. False when it did not go
    /// on the channel, so the app clicks over HTTP.
    pub(crate) fn tap(
        &self,
        lease: BrowserInputLease,
        point: (f64, f64),
        shown: (f64, f64),
    ) -> bool {
        if !self.channel_open() {
            return false;
        }
        let Some(at) = self.spot(point, shown, false) else {
            return false;
        };
        let [moved, down, up] = tap_events(at);
        self.send(lease, moved);
        if !self.send(lease, down) {
            return false;
        }
        // The button went down: never click a second time over HTTP, even if this fails.
        self.send(lease, up);
        true
    }

    /// A finger dragging the page by `finger` logical pixels; `page_width` is the page's
    /// width in CSS pixels. False when it did not go on the channel.
    pub(crate) fn pan(
        &self,
        lease: BrowserInputLease,
        point: (f64, f64),
        shown: (f64, f64),
        finger: (f64, f64),
        page_width: f64,
    ) -> bool {
        if !self.channel_open() {
            return false;
        }
        let (Some(at), Some((dx, dy))) = (
            self.spot(point, shown, true),
            pan_delta(finger, shown.0, page_width),
        ) else {
            return false;
        };
        self.send(lease, input::pan(at, dx, dy))
    }

    /// A hardware keyboard key. False when it did not go on the channel; the app then
    /// types or presses it over HTTP.
    pub(crate) fn key(&self, lease: BrowserInputLease, key: KeyPress<'_>) -> bool {
        if !self.channel_open() {
            return false;
        }
        let mut state = self.state();
        let Some(event) = key_event(&mut state.keys, key) else {
            return false;
        };
        let sent = self.send(lease, event);
        if key.down && !sent {
            if let Some(code) = hid_code(key.usage) {
                state.keys.remove(code);
            }
        }
        sent
    }

    /// Committed text from the app's text input. Returns what did not go on the channel,
    /// for the app to type over HTTP; empty when all of it went.
    pub(crate) fn text<'a>(&self, lease: BrowserInputLease, text: &'a str) -> &'a str {
        if !self.channel_open() {
            return text;
        }
        input::send_text(text, |event| self.send(lease, event))
    }
}

/// Shows the pictures of watch `id` as they get ready, until the watch ends.
async fn show_pictures(live: Weak<Live>, id: u64, ready: Arc<Notify>) {
    loop {
        ready.notified().await;
        let Some(live) = live.upgrade() else {
            return;
        };
        live.show(id);
    }
}

/// Hands a decoded picture to the texture. A picture already on the surface needs
/// nothing; a BGRA one is given back for reuse once it was copied.
fn present(pipeline: &Pipeline, texture: i64, picture: Picture) {
    match picture {
        Picture::Presented { .. } => {}
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        Picture::PixelBuffer { buffer, .. } => live_texture::present(texture, &buffer),
        Picture::Bgra {
            width,
            height,
            pixels,
        } => {
            live_texture::present_bgra(texture, width, height, &pixels);
            pipeline.recycle(Picture::Bgra {
                width,
                height,
                pixels,
            });
        }
        // Planes and GPU pictures come only for a desktop window's output.
        #[allow(unreachable_patterns)]
        _ => {}
    }
}

fn shown(frame: &LiveFrame, decoder: Option<DecoderKind>) -> Shown {
    let (width, height) = frame.picture.size();
    let (above, below) = page_rows(height, frame.scroll);
    Shown {
        width,
        height,
        above,
        below,
        decoder,
    }
}

fn live_update(shown: Shown) -> PhoneBrowserUpdate {
    PhoneBrowserUpdate::Live {
        width: shown.width,
        height: shown.height,
        above: shown.above,
        below: shown.below,
        decoder: shown
            .decoder
            .map_or_else(String::new, |kind| kind.name.to_owned()),
        hardware: shown.decoder.is_some_and(|kind| kind.hardware),
    }
}

/// The rows of a picture painted above and below the page, which the phone never shows,
/// as the desktop does. None of them when they would leave no page.
fn page_rows(height: u32, scroll: Option<BrowserVideoScroll>) -> (u32, u32) {
    match scroll {
        Some(rows) if rows.above.saturating_add(rows.below) < height => (rows.above, rows.below),
        _ => (0, 0),
    }
}

/// Whether a JPEG picture is shown now, given when the last live picture was.
fn shows_jpeg(last_live: Option<Instant>, now: Instant) -> bool {
    last_live.is_none_or(|at| now.saturating_duration_since(at) >= LIVE_HOLD)
}

/// A tap at `at`: the pointer there, then the main button down and up.
fn tap_events(at: (f64, f64)) -> [BrowserInputEvent; 3] {
    [
        input::moved(at),
        input::button(at, 0, true),
        input::button(at, 0, false),
    ]
}

/// The page pan of a finger drag, in CSS pixels: the page moves with the finger, so a
/// finger moving up scrolls the page down. `shown_width` is the picture's width on screen
/// and `page_width` the page's in CSS pixels.
fn pan_delta(finger: (f64, f64), shown_width: f64, page_width: f64) -> Option<(f64, f64)> {
    let scale = page_width / shown_width;
    (scale.is_finite() && scale > 0.0).then(|| (-finger.0 * scale, -finger.1 * scale))
}

/// One hardware keyboard key event as the app saw it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeyPress<'a> {
    /// Flutter's USB HID usage: the page in the high 16 bits, 0x07 for keyboard keys.
    pub usage: u32,
    /// The text the key typed, if any. Android gives none under Ctrl.
    pub character: Option<&'a str>,
    pub down: bool,
    pub shift: bool,
    /// Ctrl or Meta is held.
    pub shortcut: bool,
}

/// The DOM code of a keyboard key's USB HID usage. None outside the keyboard page.
pub(crate) fn hid_code(usage: u32) -> Option<&'static str> {
    if usage >> 16 != 0x07 {
        return None;
    }
    input::hid_code(u16::try_from(usage & 0xffff).ok()?)
}

/// The channel event of a key, keeping `held` in step: a key goes up with the key value it
/// went down with, and only if it went down on the channel. A character the US keyboard
/// does not type from that key goes as text and is not held.
fn key_event(held: &mut HashMap<String, String>, key: KeyPress<'_>) -> Option<BrowserInputEvent> {
    // A key outside the keyboard page can still type a character.
    let code = hid_code(key.usage).unwrap_or("Unidentified");
    if !key.down {
        let value = held.remove(code)?;
        return input::key(code, &value, false, key.shortcut);
    }
    let value = key_value(code, key.character, key.shift)?;
    let held_with = input::Held {
        shift: key.shift,
        control: key.shortcut,
        ..input::Held::default()
    };
    let event = input::typed_key(code, &value, true, held_with)?;
    if matches!(event, BrowserInputEvent::Key { .. }) {
        held.insert(code.to_owned(), value);
    }
    Some(event)
}

/// The DOM key value of a key down: the text it typed; otherwise the key's name, or the
/// US letter or digit it is (Android types nothing under Ctrl).
fn key_value(code: &str, character: Option<&str>, shift: bool) -> Option<String> {
    if let Some(text) =
        character.filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
    {
        return Some(text.to_owned());
    }
    if let Some(name) = named_key(code) {
        return Some(name);
    }
    if let Some(letter) = code.strip_prefix("Key").filter(|letter| letter.len() == 1) {
        return Some(if shift {
            letter.to_ascii_uppercase()
        } else {
            letter.to_ascii_lowercase()
        });
    }
    code.strip_prefix("Digit")
        .filter(|digit| digit.len() == 1)
        .map(str::to_owned)
}

/// The DOM key value of a key that types no text, by its DOM code.
pub(crate) fn named_key(code: &str) -> Option<String> {
    let name = match code {
        "Enter" | "NumpadEnter" => "Enter",
        "Space" => " ",
        "ShiftLeft" | "ShiftRight" => "Shift",
        "ControlLeft" | "ControlRight" => "Control",
        "AltLeft" | "AltRight" => "Alt",
        "MetaLeft" | "MetaRight" => "Meta",
        "Backspace" | "Tab" | "Escape" | "Delete" | "Insert" | "Home" | "End" | "PageUp"
        | "PageDown" | "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "CapsLock"
        | "ContextMenu" | "PrintScreen" | "ScrollLock" | "Pause" | "NumLock" => code,
        _ => {
            let number = code.strip_prefix('F')?.parse::<u8>().ok()?;
            return (1..=24).contains(&number).then(|| code.to_owned());
        }
    };
    Some(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use kanto_contracts::browser::BrowserVideoPart;

    fn press(usage: u32, character: Option<&str>, down: bool) -> KeyPress<'_> {
        KeyPress {
            usage,
            character,
            down,
            shift: false,
            shortcut: false,
        }
    }

    fn key_of(event: &BrowserInputEvent) -> (String, String, bool) {
        match event {
            BrowserInputEvent::Key { code, key, down } => (code.clone(), key.clone(), *down),
            other => panic!("not a key: {other:?}"),
        }
    }

    #[test]
    fn keys_go_up_with_the_value_they_went_down_with() {
        let mut held = HashMap::new();
        // KeyA typed "a"; the release carries no text.
        let down = key_event(&mut held, press(0x0007_0004, Some("a"), true)).unwrap();
        assert_eq!(key_of(&down), ("KeyA".into(), "a".into(), true));
        let up = key_event(&mut held, press(0x0007_0004, None, false)).unwrap();
        assert_eq!(key_of(&up), ("KeyA".into(), "a".into(), false));
        assert!(held.is_empty());
        // A release that never went down on the channel is not sent.
        assert!(key_event(&mut held, press(0x0007_0004, None, false)).is_none());
    }

    #[test]
    fn keys_without_text_are_their_names_or_us_keys() {
        let mut held = HashMap::new();
        let enter = key_event(&mut held, press(0x0007_0028, Some("\n"), true)).unwrap();
        assert_eq!(key_of(&enter).1, "Enter");
        let shift = key_event(&mut held, press(0x0007_00e1, None, true)).unwrap();
        assert_eq!(key_of(&shift), ("ShiftLeft".into(), "Shift".into(), true));
        let f5 = key_event(&mut held, press(0x0007_003e, None, true)).unwrap();
        assert_eq!(key_of(&f5), ("F5".into(), "F5".into(), true));
        // Ctrl+A: Android types nothing, the page gets the US letter.
        let ctrl_a = KeyPress {
            shortcut: true,
            ..press(0x0007_0004, None, true)
        };
        assert_eq!(key_of(&key_event(&mut held, ctrl_a).unwrap()).1, "a");
        let ctrl_shift_a = KeyPress {
            shift: true,
            ..ctrl_a
        };
        held.clear();
        assert_eq!(key_of(&key_event(&mut held, ctrl_shift_a).unwrap()).1, "A");
        let digit = key_event(&mut held, press(0x0007_001e, None, true)).unwrap();
        assert_eq!(key_of(&digit), ("Digit1".into(), "1".into(), true));
        // Text another layout typed on a key goes as text, and its key is not held.
        let euro = key_event(&mut held, press(0x0007_0008, Some("€"), true)).unwrap();
        assert_eq!(euro, BrowserInputEvent::Text { text: "€".into() });
        assert!(!held.contains_key("KeyE"));
    }

    #[test]
    fn characters_another_layout_types_go_as_text() {
        let mut held = HashMap::new();
        // French é on the 2 key: text, and its release sends nothing.
        let down = key_event(&mut held, press(0x0007_001f, Some("é"), true)).unwrap();
        assert_eq!(down, BrowserInputEvent::Text { text: "é".into() });
        assert!(held.is_empty());
        assert!(key_event(&mut held, press(0x0007_001f, None, false)).is_none());
        // A key with no keyboard usage that typed a character.
        let unknown = key_event(&mut held, press(0, Some("ж"), true)).unwrap();
        assert_eq!(unknown, BrowserInputEvent::Text { text: "ж".into() });
        // A shortcut stays the key: Ctrl+C on a Russian keyboard.
        let copy = KeyPress {
            shortcut: true,
            ..press(0x0007_0006, Some("с"), true)
        };
        assert_eq!(
            key_of(&key_event(&mut held, copy).unwrap()),
            ("KeyC".into(), "с".into(), true)
        );
    }

    #[test]
    fn only_keyboard_keys_and_never_paste_go_on_the_channel() {
        let mut held = HashMap::new();
        // Consumer page (media keys) and an unused keyboard usage.
        assert!(key_event(&mut held, press(0x000c_00e9, None, true)).is_none());
        assert!(key_event(&mut held, press(0x0007_0000, None, true)).is_none());
        let paste = KeyPress {
            shortcut: true,
            ..press(0x0007_0019, None, true)
        };
        assert!(key_event(&mut held, paste).is_none());
        assert!(held.is_empty());
    }

    #[test]
    fn named_keys_are_the_dom_names() {
        for (code, name) in [
            ("Enter", "Enter"),
            ("NumpadEnter", "Enter"),
            ("Backspace", "Backspace"),
            ("ArrowLeft", "ArrowLeft"),
            ("Escape", "Escape"),
            ("Space", " "),
            ("ControlRight", "Control"),
            ("F1", "F1"),
            ("F24", "F24"),
        ] {
            assert_eq!(named_key(code).as_deref(), Some(name), "{code}");
        }
        for code in ["F0", "F25", "KeyA", "Digit1", "Fn"] {
            assert_eq!(named_key(code), None, "{code}");
        }
    }

    #[test]
    fn a_finger_moving_up_scrolls_the_page_down_in_css_pixels() {
        // The picture is shown 390 wide for a page 1170 CSS pixels wide.
        assert_eq!(pan_delta((0.0, -10.0), 390.0, 1170.0), Some((-0.0, 30.0)));
        assert_eq!(pan_delta((4.0, 2.0), 200.0, 200.0), Some((-4.0, -2.0)));
        assert_eq!(pan_delta((0.0, 1.0), 0.0, 1170.0), None);
        assert_eq!(pan_delta((0.0, 1.0), 390.0, 0.0), None);
    }

    #[test]
    fn a_tap_moves_there_and_clicks_the_main_button() {
        let [moved, down, up] = tap_events((0.25, 0.5));
        assert!(matches!(moved, BrowserInputEvent::Move { x, y } if x == 0.25 && y == 0.5));
        assert!(matches!(
            down,
            BrowserInputEvent::Button { x, y, button: 0, down: true } if x == 0.25 && y == 0.5
        ));
        assert!(matches!(
            up,
            BrowserInputEvent::Button {
                button: 0,
                down: false,
                ..
            }
        ));
    }

    #[test]
    fn rows_past_the_page_are_cut_only_when_some_page_is_left() {
        let rows = |above, below| BrowserVideoScroll {
            above,
            below,
            overscan: true,
            page: None,
        };
        assert_eq!(page_rows(800, None), (0, 0));
        assert_eq!(page_rows(800, Some(rows(85, 96))), (85, 96));
        assert_eq!(page_rows(800, Some(rows(400, 400))), (0, 0));
        assert_eq!(page_rows(800, Some(rows(u32::MAX, 1))), (0, 0));
    }

    #[test]
    fn jpeg_pictures_wait_while_live_ones_arrive() {
        let now = Instant::now();
        assert!(shows_jpeg(None, now));
        assert!(!shows_jpeg(Some(now), now));
        assert!(!shows_jpeg(Some(now), now + LIVE_HOLD / 2));
        assert!(shows_jpeg(Some(now), now + LIVE_HOLD));
    }

    #[test]
    fn the_app_hears_the_decoder_and_the_page_rows() {
        let shown = Shown {
            width: 1280,
            height: 900,
            above: 90,
            below: 90,
            decoder: Some(DecoderKind::new(
                "mediacodec",
                true,
                kanto_live::Copies::SURFACE,
            )),
        };
        let PhoneBrowserUpdate::Live {
            width,
            height,
            above,
            below,
            decoder,
            hardware,
        } = live_update(shown)
        else {
            panic!("not a live update");
        };
        assert_eq!((width, height, above, below), (1280, 900, 90, 90));
        assert_eq!((decoder.as_str(), hardware), ("mediacodec", true));
        let none = live_update(Shown {
            decoder: None,
            ..shown
        });
        assert!(
            matches!(none, PhoneBrowserUpdate::Live { hardware: false, ref decoder, .. } if decoder.is_empty())
        );
    }

    /// A watch whose updates and HTTP key requests are recorded.
    fn watched() -> (
        Arc<Live>,
        WatchGuard,
        Arc<Mutex<Vec<PhoneBrowserUpdate>>>,
        Arc<Mutex<u32>>,
    ) {
        let live = Arc::new(Live::default());
        let updates = Arc::new(Mutex::new(Vec::new()));
        let asked = Arc::new(Mutex::new(0));
        let (into, count) = (updates.clone(), asked.clone());
        let guard = live.begin(Link {
            report: Box::new(move |update| lock(&into).push(update)),
            ask_key: Arc::new(move || *lock(&count) += 1),
            open_peer: Box::new(|_, _| None),
        });
        (live, guard, updates, asked)
    }

    fn video(part: BrowserVideoPart, width: u32, height: u32, data: &[u8]) -> BrowserStreamEvent {
        BrowserStreamEvent::Video {
            width,
            height,
            part,
            hidden: false,
            data: STANDARD.encode(data),
            scroll: None,
            timing: None,
            encoder: None,
        }
    }

    #[test]
    fn a_decoder_starts_with_the_first_part_asks_for_a_key_and_ends_with_the_watch() {
        let (live, guard, _, asked) = watched();
        let id = guard.id;
        assert!(live.stats().is_none());
        live.video(id, BrowserStreamEvent::Gap { missed: 1 });
        assert!(live.stats().is_none(), "a gap starts no decoder");
        assert!(live.frame(id));
        live.video(
            id,
            video(BrowserVideoPart::Delta, 64, 64, &[0, 0, 0, 1, 0x41]),
        );
        assert!(live.stats().is_some());
        // No data channel here: the key picture is asked for over HTTP, once.
        assert_eq!(*lock(&asked), 1);
        live.video(
            id,
            video(BrowserVideoPart::Delta, 64, 64, &[0, 0, 0, 1, 0x41]),
        );
        assert_eq!(*lock(&asked), 1);
        // A watch that already ended changes nothing.
        live.video(id + 1, video(BrowserVideoPart::Delta, 64, 64, &[0]));
        drop(guard);
        assert!(live.stats().is_none());
    }

    #[test]
    fn without_an_open_channel_input_falls_back_to_http() {
        let (live, guard, ..) = watched();
        live.set_visible(true);
        live.status(guard.id, 3, true, Some(9));
        let lease = BrowserInputLease([7; 16]);
        assert!(!live.tap(lease, (10.0, 10.0), (100.0, 100.0)));
        assert!(!live.pan(lease, (10.0, 10.0), (100.0, 100.0), (0.0, -5.0), 400.0));
        assert!(!live.key(lease, press(0x0007_0004, Some("a"), true)));
    }

    /// Splits an Annex B access unit into its NAL units.
    fn nal_units(annex_b: &[u8]) -> Vec<&[u8]> {
        let mut starts = Vec::new();
        let mut at = 0;
        while at + 3 <= annex_b.len() {
            if annex_b[at..at + 3] == [0, 0, 1] {
                starts.push(at + 3);
                at += 3;
            } else {
                at += 1;
            }
        }
        starts
            .iter()
            .enumerate()
            .map(|(index, &start)| {
                let mut end = starts.get(index + 1).map_or(annex_b.len(), |next| next - 3);
                // A four-byte start code leaves a zero before the next unit.
                while end > start && annex_b[end - 1] == 0 && starts.get(index + 1).is_some() {
                    end -= 1;
                }
                &annex_b[start..end]
            })
            .collect()
    }

    /// The stream's config record (avcC) and its key and delta parts (4-byte lengths), as
    /// the runtime sends them, from Annex B access units.
    fn stream(units: &[Vec<u8>]) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut config = None;
        let mut parts = Vec::new();
        for unit in units {
            let nals = nal_units(unit);
            let sps = nals.iter().find(|nal| nal[0] & 0x1f == 7);
            let pps = nals.iter().find(|nal| nal[0] & 0x1f == 8);
            if let (Some(sps), Some(pps), None) = (sps, pps, &config) {
                let mut record = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
                record.extend((sps.len() as u16).to_be_bytes());
                record.extend(*sps);
                record.push(1);
                record.extend((pps.len() as u16).to_be_bytes());
                record.extend(*pps);
                config = Some(record);
            }
            let mut part = Vec::new();
            for nal in nals
                .iter()
                .filter(|nal| !matches!(nal[0] & 0x1f, 7 | 8 | 9))
            {
                part.extend((nal.len() as u32).to_be_bytes());
                part.extend(*nal);
            }
            parts.push(part);
        }
        (config.expect("the key carries its parameter sets"), parts)
    }

    #[test]
    fn decoded_pictures_reach_the_app_once_per_change() {
        const SIZE: u32 = 64;
        let mut encoder = kanto_video::encode::open(SIZE, SIZE, 30, 400_000).expect("an encoder");
        let units: Vec<Vec<u8>> = (0..4u8)
            .map(|step| {
                let pattern: Vec<u8> = (0..SIZE * SIZE)
                    .flat_map(|pixel| [(pixel as u8).wrapping_add(step * 9), step * 40, 90, 255])
                    .collect();
                encoder
                    .encode(&pattern, SIZE, SIZE, step == 0)
                    .expect("encodes")
            })
            .collect();
        let (config, parts) = stream(&units);

        let (live, guard, updates, _) = watched();
        let id = guard.id;
        live.video(id, video(BrowserVideoPart::Config, SIZE, SIZE, &config));
        for (index, part) in parts.iter().enumerate() {
            let kind = if index == 0 {
                BrowserVideoPart::Key
            } else {
                BrowserVideoPart::Delta
            };
            live.video(id, video(kind, SIZE, SIZE, part));
            std::thread::sleep(Duration::from_millis(30));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while lock(&updates).is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let seen = lock(&updates).clone();
        assert!(!seen.is_empty(), "no picture was shown");
        // Same size and decoder all along: the app is told once.
        assert_eq!(seen.len(), 1, "{seen:?}");
        let PhoneBrowserUpdate::Live {
            width,
            height,
            above,
            below,
            ref decoder,
            ..
        } = seen[0]
        else {
            panic!("not a live update: {:?}", seen[0]);
        };
        assert_eq!((width, height, above, below), (SIZE, SIZE, 0, 0));
        assert!(!decoder.is_empty());
        let stats = live.stats().expect("a decoder runs");
        assert!(stats.decoded >= 1 && stats.decoder.is_some());
        // While live pictures arrive, JPEG pictures are not shown.
        assert!(!live.frame(id));
        // After the app dropped its picture it hears about the next one again.
        live.report_next();
        live.video(id, video(BrowserVideoPart::Config, SIZE, SIZE, &config));
        live.video(id, video(BrowserVideoPart::Key, SIZE, SIZE, &parts[0]));
        let deadline = Instant::now() + Duration::from_secs(10);
        while lock(&updates).len() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(lock(&updates).len(), 2, "the next picture was not reported");
    }
}
