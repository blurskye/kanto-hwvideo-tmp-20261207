//! The runtime's managed browser, with native controls and streamed page frames.
use crate::{
    composer::input::{InputEvent, TextInput},
    icons, net,
    session::Session,
    settings::layout::{primary_button, primary_button_off},
    single_line::SingleLine,
    theme::{px, Theme},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::StreamExt;
use gpui::{
    canvas, div, img, prelude::*, AnyElement, Bounds, ClickEvent, Context, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Image, ImageFormat,
    IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, ObjectFit,
    Pixels, Point, Render, RenderImage, ScrollDelta, ScrollWheelEvent, Subscription, Task,
    UTF16Selection, Window,
};
use image::ImageDecoder;
use kanto_client::{
    bots::BotConnection,
    browser_live as live,
    browser_sessions::{BrowserEvents, BrowserSessionConnection},
    connection::ClientError,
    native::NativeConnection,
};
use kanto_contracts::browser::*;
use kanto_live::{
    input::{self as live_input, DesktopScroll, Fit, System},
    native::{InputChannel, LiveFrame, Pipeline, MAX_BACKLOG},
    Picture,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    io::Cursor,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use crate::settings::browser::profile_label;

pub(super) type Controls = Rc<RefCell<HashMap<String, TakenControl>>>;

pub(super) struct TakenControl {
    session: u64,
    revision: u64,
    lease: BrowserInputLease,
}

pub(super) enum BrowserEvent {
    Profile(String),
    Quote(String),
    View(BrowserSessionView),
    Closed,
    CloseRefused,
}

impl EventEmitter<BrowserEvent> for BrowserView {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrowserAction {
    Input,
    Command,
    InvalidInput,
    PasteTooLarge,
    Control,
    HandBack,
    Grant,
    Close,
}

impl BrowserAction {
    fn message(self) -> &'static str {
        match self {
            Self::Input => "Couldn't open the page.",
            Self::Command => "Couldn't send input.",
            Self::InvalidInput => "This browser input isn't supported.",
            Self::PasteTooLarge => "This text is too long to paste.",
            Self::Control => "Couldn't take control.",
            Self::HandBack => "Couldn't hand the browser back.",
            Self::Grant => "Couldn't change agent access.",
            Self::Close => "Couldn't close the page.",
        }
    }
}

/// The address bar's own check, shown under the field until it is edited.
const ADDRESS_INVALID: &str = "Enter a valid web address.";
/// Real failures are toasts; the page area never shows a message over the page.
const OPEN_FAILED: &str = "Couldn't open the browser.";
const BROWSER_LOST: &str = "The browser isn't answering.";
/// Reconnect attempts in a row before a lost browser is worth a toast.
const LOST_AFTER: u32 = 3;
const QUOTE_FAILURE: &str = "Couldn't add to chat.";
const SELECTION_TOO_LARGE: &str = "Select less text and try again.";

#[derive(Default)]
struct PageSelection {
    generation: u64,
    available: bool,
    pending: bool,
    anchor: Option<Point<Pixels>>,
}
impl PageSelection {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.available = false;
        self.pending = false;
    }

    /// The quoted text, or why nothing was quoted.
    fn complete(
        &mut self,
        text: Result<Option<String>, &'static str>,
    ) -> Result<String, &'static str> {
        self.pending = false;
        match text {
            Ok(Some(text)) if !text.is_empty() => {
                self.invalidate();
                Ok(text)
            }
            Ok(_) => {
                self.available = false;
                Err(super::SELECT_TEXT_NOTICE)
            }
            Err(notice) => Err(notice),
        }
    }
}

struct QueuedInput {
    command: BrowserCommand,
    from_page: bool,
}

pub struct BrowserView {
    profile: String,
    controls: Controls,
    menu: bool,
    profiles_open: bool,
    profiles: Vec<SavedBrowserProfile>,
    loading: bool,
    connected: bool,
    icon: Option<gpui::ImageSource>,
    session: Session,
    address: Entity<TextInput>,
    view: Option<BrowserSessionView>,
    tab: Option<u32>,
    closed: bool,
    active: bool,
    picture: Entity<BrowserPicture>,
    frame_size: Option<FrameSize>,
    /// The picture shown belongs to the bound page as it is now. Nothing on screen depends
    /// on it: the last picture stays until a new one replaces it, as in a browser.
    picture_live: bool,
    /// The site the shown picture was taken on. A settled page on another site drops it.
    picture_site: Option<String>,
    viewport: Option<(u32, u32, f64)>,
    resize_task: Option<Task<()>>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    focus: FocusHandle,
    opened: bool,
    open_failed: bool,
    busy: bool,
    address_invalid: bool,
    pending_url: Option<String>,
    address_editing: bool,
    address_focus: Vec<Subscription>,
    page_focus: Vec<Subscription>,
    inputs: VecDeque<QueuedInput>,
    stream: Option<Task<()>>,
    stream_ready: Option<tokio::sync::watch::Receiver<Option<u64>>>,
    stream_media: Option<tokio::sync::watch::Sender<bool>>,
    /// The live input channel for the current stream attachment.
    live: Option<LiveInput>,
    /// A live picture has been shown on this attachment, so still pictures are stale.
    live_shown: bool,
    /// Pointer buttons sent down on the live channel that still need their release, one
    /// bit per DOM button.
    live_buttons: u8,
    /// Keys sent down on the live channel, by DOM code, with the key each produced.
    live_keys: HashMap<String, String>,
    /// The modifiers the page has been sent as held.
    live_modifiers: Modifiers,
    composition: String,
    selection: PageSelection,
    /// Who asked you to take the browser, kept while you hold it after taking control.
    waited: Option<BrowserTakeoverRequest>,
    /// Bot names for the waiting line, read when a bot first asks.
    bot_names: HashMap<String, String>,
    names_read: Option<Task<()>>,
    /// The ad blocker's panel under the shield is open.
    shield_open: bool,
    /// What the engine blocked on the page, once read.
    shield_blocked: Option<u64>,
    /// When a press outside closed the panel, so the same press on the shield doesn't reopen it.
    shield_dismissed: Option<std::time::Instant>,
}

struct LiveInput {
    channel: InputChannel,
    _peer: Task<()>,
}

#[derive(Clone, Copy)]
pub(super) struct FrameSize {
    pub(super) viewport: (u32, u32),
    pub(super) pixels: (u32, u32),
}

// Use only in disposable screenshot builds. Never include a URL or frame data.
fn capture_frame_trace() -> bool {
    cfg!(debug_assertions)
        && option_env!("KANTO_BUILD_DESKTOP_FAILURE_CAPTURE").is_some()
        && std::env::var_os("KANTO_CAPTURE_BROWSER_FRAMES").is_some()
}

// Frame updates invalidate only the picture, not the toolbar, menu or panel tabs.
struct BrowserPicture {
    frame: Option<Arc<RenderImage>>,
    /// The decoder's own picture, drawn as a surface: where it was decoded, or NV12 the
    /// window uploads once.
    surfaces: surfaces::Surfaces,
    /// New pixels went into the frame's image in place: the window's copy of it needs
    /// them before its next draw.
    fresh: bool,
    /// Rows of the frame above and below the page, which never show.
    rows: (u32, u32),
    /// The page as layers, when the runtime streams those instead of video.
    layers: Option<layers::LayerPicture>,
    /// The page area, as last laid out.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Latency checks only: the shown picture's times, noted once it is drawn.
    trace: Option<app_trace::Picture>,
}

impl BrowserPicture {
    fn new(bounds: Rc<Cell<Option<Bounds<Pixels>>>>) -> Self {
        Self {
            frame: None,
            surfaces: surfaces::Surfaces::default(),
            fresh: false,
            rows: (0, 0),
            layers: None,
            bounds,
            trace: None,
        }
    }

    /// Puts `frame` on screen. A frame the size of the shown one takes over its image, so
    /// the window rewrites that image's pixels in place instead of making a texture for
    /// every picture. Returns the replaced picture when nothing else holds it, for reuse.
    fn replace(&mut self, mut frame: RenderImage, cx: &mut Context<Self>) -> Option<Picture> {
        drop_layers(self, cx);
        let spare = self.surfaces.clear();
        let old = self.frame.take();
        match &old {
            Some(old)
                if old.frame_count() == 1
                    && frame.frame_count() == 1
                    && old.size(0) == frame.size(0) =>
            {
                frame.id = old.id;
                self.fresh = true;
            }
            Some(old) => {
                // A replaced picture leaves the sprite atlas, or a live page fills it.
                cx.drop_image(old.clone(), None);
                self.fresh = false;
            }
            None => self.fresh = false,
        }
        self.frame = Some(Arc::new(frame));
        if spare.is_some() {
            return spare;
        }
        let old = Arc::try_unwrap(old?).ok()?;
        let pixels = old.into_frames().into_iter().next()?.into_buffer();
        let (width, height) = pixels.dimensions();
        Some(Picture::Bgra {
            width,
            height,
            pixels: pixels.into_raw(),
        })
    }

    /// Puts the decoder's own picture on screen as a surface. Returns a picture for the
    /// decoder to reuse.
    fn replace_surface(&mut self, picture: Picture, cx: &mut Context<Self>) -> Option<Picture> {
        drop_layers(self, cx);
        if let Some(old) = self.frame.take() {
            cx.drop_image(old, None);
        }
        self.fresh = false;
        self.surfaces.show(picture)
    }

    /// Takes the picture off screen and out of the sprite atlas.
    fn clear(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.frame.take() {
            cx.drop_image(old, None);
        }
        self.surfaces.clear();
        self.fresh = false;
        self.trace = None;
    }

    /// The shown picture's size in pixels.
    fn shown_size(&self) -> Option<(f32, f32)> {
        if let Some((width, height)) = self.surfaces.size() {
            return Some((width as f32, height as f32));
        }
        let full = self.frame.as_ref()?.size(0);
        Some((full.width.0 as f32, full.height.0 as f32))
    }

    /// The shown picture as an element: filling the page area, letterboxed, when `placed`
    /// is None; else `top` down from its clip's top at `width` x `height`.
    fn element(&self, placed: Option<(f32, f32, f32)>) -> Option<AnyElement> {
        if let Some(surface) = self.surfaces.element() {
            return Some(match placed {
                None => surface
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                Some((top, width, height)) => surface
                    .absolute()
                    .left(px(0.))
                    .top(px(top))
                    .w(px(width))
                    .h(px(height))
                    .object_fit(ObjectFit::Fill)
                    .into_any_element(),
            });
        }
        let image = img(self.frame.clone()?).id("browser-frame");
        Some(match placed {
            None => image
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Some((top, width, height)) => image
                .absolute()
                .left(px(0.))
                .top(px(top))
                .w(px(width))
                .h(px(height))
                .object_fit(ObjectFit::Fill)
                .into_any_element(),
        })
    }
}

impl Render for BrowserPicture {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.surfaces.check(window);
        if self.frame.is_some() && capture_frame_trace() {
            eprintln!("browser-frame: render image element");
        }
        let picture = div().size_full().relative().overflow_hidden();
        if let Some(layers) = &self.layers {
            let (width, rows) = (layers.width as f32, layers.rows as f32);
            let Some(bounds) = self.bounds.get().filter(|_| width > 0. && rows > 0.) else {
                return picture;
            };
            // Fitted inside the page area and centred, like the pointer mapping expects.
            let (area_width, area_height) =
                (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let fit = (area_width / width).min(area_height / rows);
            let (shown_width, shown_height) = (width * fit, rows * fit);
            return picture.child(
                div()
                    .id("browser-frame")
                    .absolute()
                    .left(gpui::px((area_width - shown_width) / 2.))
                    .top(gpui::px((area_height - shown_height) / 2.))
                    .w(gpui::px(shown_width))
                    .h(gpui::px(shown_height))
                    .overflow_hidden()
                    .children(layers::draw(layers, fit)),
            );
        }
        let Some((width, height)) = self.shown_size() else {
            return picture;
        };
        if let Some(frame) = self.frame.clone() {
            // Pixels written over the shown image reach the window's copy before this draw;
            // an image the window has not drawn yet goes in whole when it is drawn.
            if std::mem::take(&mut self.fresh) && !window.update_image(&frame) {
                let _ = window.drop_image(frame);
            }
        }
        let (above, below) = self.rows;
        let page_rows = height - (above + below) as f32;
        let trace = self.trace.take();
        let Some(bounds) = self.bounds.get().filter(|_| width > 0. && page_rows > 0.) else {
            // Not laid out yet: a picture with no rows past the page shows whole.
            if above + below > 0 {
                return picture;
            }
            return picture
                .children(self.element(None))
                .children(app_trace::drawn(trace, None));
        };
        // Fitted inside the page area and centred, like the pointer mapping expects; the
        // rows past the page stay clipped off.
        let (area_width, area_height) =
            (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let fit = (area_width / width).min(area_height / page_rows);
        let (shown_width, shown_height) = (width * fit, page_rows * fit);
        let (left, top) = (
            (area_width - shown_width) / 2.,
            (area_height - shown_height) / 2.,
        );
        let shown = Bounds {
            origin: gpui::point(
                bounds.origin.x + gpui::px(left),
                bounds.origin.y + gpui::px(top),
            ),
            size: gpui::size(gpui::px(shown_width), gpui::px(shown_height)),
        };
        let placed = (-(above as f32 * fit), shown_width, height * fit);
        picture
            .child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(shown_width))
                    .h(px(shown_height))
                    .overflow_hidden()
                    .children(self.element(Some(placed))),
            )
            .children(app_trace::drawn(trace, Some(shown)))
    }
}

impl BrowserView {
    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        // The toolbar paints the placeholder at its actual width; the space
        // keeps a shaped line for the caret even when the address is empty.
        let address = cx.new(|cx| TextInput::new(cx, " ", false, false));
        cx.subscribe(&address, |this: &mut Self, _, event: &InputEvent, cx| {
            if *event == InputEvent::Changed {
                this.address_editing = true;
                this.address_invalid = false;
                cx.notify();
            }
        })
        .detach();
        let bounds = Rc::new(Cell::new(None));
        Self {
            profile: String::new(),
            controls: Controls::default(),
            menu: false,
            profiles_open: false,
            profiles: Vec::new(),
            loading: false,
            connected: true,
            icon: None,
            session,
            address,
            view: None,
            tab: None,
            closed: false,
            active: true,
            picture: cx.new(|_| BrowserPicture::new(bounds.clone())),
            frame_size: None,
            picture_live: false,
            picture_site: None,
            viewport: None,
            resize_task: None,
            bounds,
            focus: cx.focus_handle(),
            opened: false,
            open_failed: false,
            busy: false,
            address_invalid: false,
            pending_url: None,
            address_editing: false,
            address_focus: Vec::new(),
            page_focus: Vec::new(),
            inputs: VecDeque::new(),
            stream: None,
            stream_ready: None,
            stream_media: None,
            live: None,
            live_shown: false,
            live_buttons: 0,
            live_keys: HashMap::new(),
            live_modifiers: Modifiers::default(),
            composition: String::new(),
            selection: PageSelection::default(),
            waited: None,
            bot_names: HashMap::new(),
            names_read: None,
            shield_open: false,
            shield_blocked: None,
            shield_dismissed: None,
        }
    }

    pub(super) fn with_profile(
        session: Session,
        profile: String,
        controls: Controls,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut browser = Self::new(session, cx);
        browser.profile = profile;
        browser.controls = controls;
        browser.active = false;
        browser
    }

    fn selection_request(&self) -> Option<BrowserSelectionRequest> {
        if !self.page_ready() {
            return None;
        }
        let view = self.view.as_ref()?;
        let tab = self.tab?;
        let lease = view.input_lease?;
        if self.control_lease() != Some(lease)
            || !view
                .tabs
                .iter()
                .any(|entry| entry.id == tab && entry.active)
        {
            return None;
        }
        Some(BrowserSelectionRequest {
            profile: self.profile.clone(),
            session: view.session,
            tab,
            lease,
        })
    }

    pub(super) fn quote_with_shortcut(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        self.focus.is_focused(window) && self.add_selection(cx)
    }

    fn add_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(request) = self.selection_request() else {
            return false;
        };
        if self.selection.pending {
            return true;
        }
        self.selection.generation = self.selection.generation.wrapping_add(1);
        self.selection.pending = true;
        cx.notify();
        self.read_selection(request, true, cx);
        true
    }

    fn read_selection(
        &self,
        request: BrowserSelectionRequest,
        explicit: bool,
        cx: &mut Context<Self>,
    ) {
        let connection = self.session.connection.clone();
        let expected = request.clone();
        let generation = self.selection.generation;
        net::run(
            cx,
            async move {
                connection
                    .browser_selection(request)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |this, result, cx| {
                if this.selection.generation != generation
                    || this.selection_request().as_ref() != Some(&expected)
                {
                    return;
                }
                let text = match result {
                    Ok(Ok(text)) => Ok(text),
                    Ok(Err(BrowserError::SelectionTooLarge)) => Err(SELECTION_TOO_LARGE),
                    _ => Err(QUOTE_FAILURE),
                };
                if explicit {
                    match this.selection.complete(text) {
                        Ok(text) => cx.emit(BrowserEvent::Quote(text)),
                        Err(notice) => crate::toast::show(notice, cx),
                    }
                } else {
                    this.selection.available = match text {
                        Ok(Some(text)) => !text.is_empty(),
                        Err(SELECTION_TOO_LARGE) => true,
                        _ => false,
                    };
                }
                cx.notify();
            },
        );
    }

    fn selection_controls(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bounds = self.bounds.get()?;
        if self.selection_request().is_none() || !self.selection.available {
            return None;
        }
        let anchor = self
            .selection
            .anchor
            .unwrap_or_else(|| gpui::point(bounds.left() + px(8.), bounds.top()));
        let left = (anchor.x - bounds.left())
            .max(px(8.))
            .min((bounds.size.width - px(180.)).max(px(8.)));
        let above = anchor.y - bounds.top() - px(34.);
        let top = if above >= px(4.) {
            above
        } else {
            anchor.y - bounds.top() + px(8.)
        };
        let browser = cx.weak_entity();
        Some(
            div()
                .absolute()
                .left(left)
                .top(top.max(px(4.)))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .child(super::markdown::selection_pill_enabled(
                    "Add to chat",
                    icons::CHAT,
                    theme,
                    !self.selection.pending,
                    move |_, _, cx| {
                        let _ = browser.update(cx, |browser, cx| browser.add_selection(cx));
                    },
                ))
                .into_any_element(),
        )
    }

    pub(super) fn binding(&self) -> (&str, Option<u32>) {
        (&self.profile, self.tab)
    }

    pub(super) fn bind(&mut self, view: BrowserSessionView, tab: u32, cx: &mut Context<Self>) {
        self.tab = Some(tab);
        self.active = false;
        self.apply_view(view, cx);
    }

    pub(super) fn binding_pending(&self, profile: &str) -> bool {
        self.profile == profile && self.tab.is_none() && self.busy
    }

    pub(super) fn icon(&self) -> Option<gpui::ImageSource> {
        self.icon.clone()
    }

    /// The page is loading: its tab shows the turning ring in place of the site icon.
    pub(super) fn loading(&self) -> bool {
        self.loading && !self.held_elsewhere()
    }

    /// The page area shows the page (its last picture, or plain while the first one comes)
    /// unless the tab is a blank one at rest, which shows the shortcuts instead.
    fn shows_page(&self) -> bool {
        let blank = self
            .view
            .as_ref()
            .and_then(|view| surface_tab(&view.tabs, self.tab))
            .is_none_or(|tab| tab.url.is_empty() || tab.url == "about:blank");
        self.frame_size.is_some() || self.pending_url.is_some() || self.loading || !blank
    }

    /// The browser behind the kept picture stopped.
    fn ended(&self) -> bool {
        self.view
            .as_ref()
            .is_some_and(|view| view.phase == BrowserPhase::Ended)
    }

    /// Records a failed start once, as a toast; the page area stays as it was.
    fn open_failed(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.open_failed, true) {
            crate::toast::show(OPEN_FAILED, cx);
        }
    }

    fn control_lease(&self) -> Option<BrowserInputLease> {
        let session = self.view.as_ref()?.session;
        self.controls
            .borrow()
            .get(&self.profile)
            .filter(|control| control.session == session)
            .map(|control| control.lease)
    }

    /// Page input goes through while the bound page runs here. It never waits for a fresh
    /// picture: wheel and keys keep flowing while the page paints, as in a browser.
    fn page_ready(&self) -> bool {
        self.active
            && !self.closed
            && self.connected
            && !self.held_elsewhere()
            && self.view.as_ref().is_some_and(|view| {
                view.phase == BrowserPhase::Running
                    && surface_tab(&view.tabs, self.tab).is_some_and(|tab| tab.active)
            })
    }

    fn held_elsewhere(&self) -> bool {
        self.view.as_ref().is_some_and(|view| {
            view.input_owner == BrowserInputOwner::Person
                && view.input_lease.is_some()
                && view.input_lease != self.control_lease()
        })
    }

    pub(super) fn focus_page(&self, window: &mut Window, cx: &gpui::App) {
        if self.page_ready() {
            window.focus(&self.focus);
        } else {
            window.focus(&self.address.focus_handle(cx));
        }
    }

    pub(crate) fn focus_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.address_editing = true;
        self.address
            .update(cx, |input, cx| input.select_all_text(cx));
        window.focus(&self.address.focus_handle(cx));
    }

    fn restore_address(&mut self, cx: &mut Context<Self>) {
        let url = self
            .view
            .as_ref()
            .and_then(|view| surface_tab(&view.tabs, self.tab))
            .map(|tab| tab.url.as_str())
            .filter(|url| *url != "about:blank")
            .unwrap_or("");
        self.address.update(cx, |input, cx| {
            if input.text() != url {
                input.set_text(url, cx);
            }
        });
        self.address_editing = false;
        cx.notify();
    }

    pub(crate) fn title(&self) -> &str {
        self.view
            .as_ref()
            .and_then(|view| surface_tab(&view.tabs, self.tab))
            .map(|tab| tab.title.as_str())
            .filter(|title| !title.is_empty() && *title != "about:blank")
            .unwrap_or("Browser")
    }

    pub(crate) fn activate(&mut self, cx: &mut Context<Self>) {
        if self.active || self.closed {
            return;
        }
        self.active = true;
        if self.closed {
            return;
        }
        self.schedule_resize(cx);
        if self.tab.is_some() {
            self.start_stream(cx);
            self.navigate_pending(cx);
        } else if self.opened && !self.open_failed {
            self.start(cx);
        }
    }

    pub(crate) fn deactivate(&mut self) {
        self.release_live_input();
        self.active = false;
        self.picture_live = false;
        self.selection.invalidate();
        self.composition.clear();
        self.inputs.clear();
        self.pending_url = None;
        self.resize_task = None;
        if !self.closed {
            self.drop_stream();
        }
    }

    fn drop_stream(&mut self) {
        self.stream = None;
        self.stream_ready = None;
        self.stream_media = None;
        self.end_live();
    }

    fn end_live(&mut self) {
        self.live = None;
        self.live_shown = false;
        self.live_buttons = 0;
        self.live_keys.clear();
        self.live_modifiers = Modifiers::default();
    }

    /// Opens this attachment's input peer, which also asks the runtime for the live picture.
    fn start_live(&mut self, session: u64, viewer: u64, cx: &mut Context<Self>) {
        let (channel, peer) = live::open(
            self.session.connection.clone(),
            self.profile.clone(),
            session,
            viewer,
        );
        self.live = Some(LiveInput {
            channel,
            _peer: net::spawn(cx, peer),
        });
    }

    /// Asks the runtime for a key picture the decoder needs: on the live channel while it
    /// is open, else over HTTP.
    fn ask_key_picture(&self, cx: &mut Context<Self>) {
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.channel.want_key())
        {
            return;
        }
        let connection = self.session.connection.clone();
        net::spawn(
            cx,
            live::request_key_picture(connection, self.profile.clone()),
        )
        .detach();
    }

    /// The live channel and the lease to send under, while this window holds the page.
    fn live_lease(&self) -> Option<(&InputChannel, BrowserInputLease)> {
        if !self.page_ready() {
            return None;
        }
        let channel = &self.live.as_ref()?.channel;
        let view = self.view.as_ref()?;
        let lease = self
            .control_lease()
            .filter(|lease| view.input_lease == Some(*lease))?;
        Some((channel, lease))
    }

    /// Sends one event on the live channel at once, as the web viewer does: it never
    /// waits behind commands. False when no channel is open under this window's lease,
    /// or it is full.
    fn send_live(&self, event: BrowserInputEvent) -> bool {
        let Some((channel, lease)) = self.live_lease() else {
            return false;
        };
        let stamp = app_trace::enabled().then(app_trace::now);
        let kind = app_trace::kind(&event);
        let sent = channel.send(&BrowserInput {
            lease,
            event,
            trace: stamp,
        });
        if let (true, Some(stamp)) = (sent, stamp) {
            app_trace::input(kind, stamp);
        }
        sent
    }

    /// Where `position` falls on the page, as fractions of it. `clamp` keeps a point off
    /// the picture on its nearest edge, for a drag or a release.
    fn page_spot(&self, position: Point<Pixels>, clamp: bool) -> Option<(f64, f64)> {
        page_fraction(self.bounds.get()?, self.frame_size?, position, clamp)
    }

    fn page_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let left = event.button == MouseButton::Left;
        if left && self.ended() && !self.busy {
            self.retry(cx);
            return;
        }
        if !self.page_ready() {
            return;
        }
        let (Some(bounds), Some(size)) = (self.bounds.get(), self.frame_size) else {
            return;
        };
        let Some((x, y)) = page_point(bounds, size, event.position) else {
            return;
        };
        window.focus(&self.focus);
        if left {
            self.selection.anchor = Some(event.position);
        }
        let button = dom_button(event.button);
        if self.live_buttons & (1 << button) != 0 {
            return;
        }
        let pressed = self.page_spot(event.position, false).is_some_and(|(x, y)| {
            self.send_live(BrowserInputEvent::Button {
                x,
                y,
                button,
                down: true,
            })
        });
        if pressed {
            self.live_buttons |= 1 << button;
            self.selection.invalidate();
            self.address_invalid = false;
        } else if left {
            live_fallback("click");
            self.page_input(BrowserCommand::ClickAt { x, y }, cx);
        }
    }

    /// Lets go of a live press, wherever the pointer went meanwhile.
    fn live_release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let button = dom_button(event.button);
        if self.live_buttons & (1 << button) == 0 {
            return;
        }
        self.live_buttons &= !(1 << button);
        if let Some((x, y)) = self.page_spot(event.position, true) {
            self.send_live(BrowserInputEvent::Button {
                x,
                y,
                button,
                down: false,
            });
        }
        if button == 0 {
            self.probe_selection_soon(cx);
        }
    }

    /// Reads the selection once the live release has reached the page.
    fn probe_selection_soon(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(request) = this.selection_request() {
                    this.read_selection(request, false, cx);
                }
            });
        })
        .detach();
    }

    /// The bound page a picture may be shown for; `tab` is the still picture's tab.
    fn picture_page(&self, tab: Option<u32>) -> Option<(u64, u32, &str)> {
        let view = self.view.as_ref()?;
        let bound = surface_tab(&view.tabs, self.tab)?;
        (view.phase == BrowserPhase::Running
            && bound.active
            && tab.is_none_or(|tab| bound.id == tab)
            && !bound.url.is_empty()
            && bound.url != "about:blank")
            .then_some((view.session, bound.id, bound.url.as_str()))
    }

    pub(super) fn closing(&self) -> bool {
        self.closed
    }

    /// Returns true if there is no remote page to close.
    pub(super) fn close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.closed {
            return false;
        }
        self.pending_url = None;
        if !self.busy && self.no_page_to_close() {
            return true;
        }
        self.closed = true;
        self.selection.invalidate();
        self.resize_task = None;
        self.inputs.clear();
        self.address_invalid = false;
        // Keep the viewer connected for its input lease, but stop displaying
        // frames and playing audio while the close is pending.
        if let Some(media) = &self.stream_media {
            media.send_replace(false);
        }
        self.close_when_ready(cx);
        cx.notify();
        false
    }

    fn no_page_to_close(&self) -> bool {
        self.tab.is_none()
            || self.view.as_ref().is_some_and(|view| {
                view.phase == BrowserPhase::Ended || surface_tab(&view.tabs, self.tab).is_none()
            })
    }

    fn close_when_ready(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.no_page_to_close() {
            self.close_finished(true, cx);
        } else if let Some(tab) = self.tab {
            self.input(BrowserCommand::CloseTab { tab }, cx);
        }
    }

    fn close_finished(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        self.closed = false;
        if confirmed {
            self.deactivate();
            cx.emit(BrowserEvent::Closed);
        } else {
            if self.active {
                if let Some(media) = &self.stream_media {
                    media.send_replace(true);
                }
            } else {
                self.drop_stream();
            }
            crate::toast::show(BrowserAction::Close.message(), cx);
            cx.emit(BrowserEvent::CloseRefused);
        }
        cx.notify();
    }

    fn submit_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match resolve_address(self.address.read(cx).text()) {
            Some(url) => {
                if self.navigate(url, cx) && self.page_ready() {
                    window.focus(&self.focus);
                }
            }
            None => {
                self.address_editing = true;
                self.address_invalid = true;
                cx.notify();
            }
        }
    }

    fn navigate(&mut self, url: String, cx: &mut Context<Self>) -> bool {
        if !self.active || self.closed {
            return false;
        }
        self.address_invalid = false;
        self.loading = true;
        self.address_editing = false;
        self.address
            .update(cx, |input, cx| input.set_text(&url, cx));
        if self.tab.is_some()
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.phase == BrowserPhase::Running)
        {
            if self.pending_url.is_some() || !self.connected || self.stream.is_none() {
                self.pending_url = Some(url);
                self.navigate_pending(cx);
            } else {
                self.input(BrowserCommand::Navigate { url, target: None }, cx);
            }
        } else {
            self.pending_url = Some(url);
            self.start(cx);
        }
        true
    }

    fn navigate_pending(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending_url.is_none() {
            return false;
        }
        // The last tab reply may still name the lease released when we hid.
        // Wait for the current viewer's status before input resolves ownership.
        if self.active && !self.closed && !self.busy && self.tab.is_some() {
            let attached = self.view.as_ref().is_some_and(|view| {
                view.phase == BrowserPhase::Running
                    && self.stream_ready.as_ref().is_some_and(|ready| {
                        *ready.borrow() == Some(view.session) && ready.has_changed().is_ok()
                    })
            });
            if attached {
                let url = self.pending_url.take().unwrap();
                self.input(BrowserCommand::Navigate { url, target: None }, cx);
            }
        }
        true
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.active || self.closed {
            return;
        }
        self.open_failed = false;
        self.address_invalid = false;
        if !self.connected
            || self
                .view
                .as_ref()
                .is_some_and(|view| view.phase == BrowserPhase::Ended)
        {
            self.drop_stream();
        }
        self.busy = true;
        let connection = self.session.connection.clone();
        let profile = self.profile.clone();
        net::run(
            cx,
            async move {
                let opened = connection
                    .browser_session(BrowserSessionRequest {
                        profile: profile.clone(),
                        action: BrowserSessionAction::Open,
                    })
                    .await;
                match opened {
                    Ok(Ok(view)) => Ok(Some(view)),
                    // The reply may have been lost. Read the result instead of opening twice.
                    Err(_) | Ok(Err(BrowserError::Busy)) if !profile.is_empty() => Ok(connection
                        .browser_session(BrowserSessionRequest {
                            profile,
                            action: BrowserSessionAction::View,
                        })
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .filter(|view| view.phase == BrowserPhase::Running)),
                    _ => Ok(None),
                }
            },
            |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(Some(view)) => {
                        let url = this.pending_url.take();
                        this.accept_view(view, cx);
                        if !this.closed && this.active {
                            this.pending_url = url;
                            this.start_stream(cx);
                            this.input(BrowserCommand::NewTab { url: None }, cx);
                        }
                    }
                    _ => {
                        this.pending_url = None;
                        this.open_failed(cx);
                        this.loading = false;
                        this.restore_address(cx);
                    }
                }
                if this.closed {
                    this.close_when_ready(cx);
                }
                cx.notify();
            },
        );
    }

    fn accept_view(&mut self, view: BrowserSessionView, cx: &mut Context<Self>) {
        if self.apply_view(view, cx) {
            cx.emit(BrowserEvent::View(self.view.as_ref().unwrap().clone()));
        }
    }

    pub(super) fn apply_view(&mut self, view: BrowserSessionView, cx: &mut Context<Self>) -> bool {
        let previous = self.view.as_ref();
        let same_session = previous.is_some_and(|known| known.session == view.session);
        let session_changed = previous.is_some() && !same_session;
        let publish = !same_session || previous.is_some_and(|known| known.revision < view.revision);
        if !publish && view.created_tab.is_none() {
            return false;
        }
        if self.profile.is_empty() {
            self.profile = view.profile.clone();
        }
        let old_tab = self.tab;
        let old_page = previous.and_then(|known| surface_tab(&known.tabs, old_tab));
        let old_icon = old_page.and_then(|tab| tab.icon.as_deref());
        if session_changed {
            self.tab = None;
            self.inputs.clear();
            self.pending_url = None;
            self.address_editing = false;
            self.viewport = None;
            self.resize_task = None;
            self.bounds.set(None);
        }
        let created_tab = view.created_tab;
        // A newer push view may already include the new tab, but not the reply's binding.
        let mut view = if publish {
            view
        } else {
            self.view.as_ref().unwrap().clone()
        };
        self.tab = created_tab
            .or(self.tab)
            .filter(|id| surface_tab(&view.tabs, Some(*id)).is_some());
        let tab = surface_tab(&view.tabs, self.tab);
        let icon = tab.and_then(|tab| tab.icon.as_deref());
        if old_icon != icon {
            self.icon = icon.and_then(site_icon);
        }
        let blank = tab.is_none_or(|tab| tab.url.is_empty() || tab.url == "about:blank");
        // Only a new address makes the picture another page's. A page that starts loading
        // (a reload, a lazy part) still shows itself, and its queued input still applies.
        let navigating = old_page
            .zip(tab)
            .is_some_and(|(old, new)| old.url != new.url);
        // The old page holds while the next one loads; once that page settles on another
        // site, the held picture would show the wrong page, so the plain page shows instead.
        let other_site = tab.is_some_and(|tab| {
            !tab.loading && self.picture_site.is_some() && site_name(&tab.url) != self.picture_site
        });
        if session_changed || old_tab != self.tab || blank || other_site {
            self.clear_picture(cx);
        } else if navigating || !tab.is_some_and(|tab| tab.active) {
            self.invalidate_picture();
            self.selection.invalidate();
            self.composition.clear();
        }
        self.loading = tab.is_some_and(|tab| tab.loading);
        view.created_tab = None;
        self.view = Some(view);
        self.note_waiting(cx);
        if !self.address_editing && self.pending_url.is_none() {
            self.restore_address(cx);
        }
        cx.notify();
        publish
    }

    fn invalidate_picture(&mut self) {
        self.picture_live = false;
        self.inputs.retain(|input| !input.from_page);
    }

    fn clear_picture(&mut self, cx: &mut Context<Self>) {
        self.invalidate_picture();
        self.picture_site = None;
        self.selection.invalidate();
        self.composition.clear();
        if self.frame_size.take().is_some() {
            self.picture.update(cx, |picture, cx| {
                picture.clear(cx);
                drop_layers(picture, cx);
                cx.notify();
            });
        }
    }

    fn start_stream(&mut self, cx: &mut Context<Self>) {
        if self.stream.is_some() || (!self.active && !self.closed) || self.profile.is_empty() {
            return;
        }
        let (ready, waiting) = tokio::sync::watch::channel(None);
        self.stream_ready = Some(waiting);
        let (media, playing) = tokio::sync::watch::channel(self.active && !self.closed);
        self.stream_media = Some(media);
        let connection = self.session.connection.clone();
        let profile = self.profile.clone();
        self.stream = Some(cx.spawn(async move |this, cx| {
            let mut readiness = Some(ready);
            let mut failures = 0_u32;
            loop {
                let ready = if let Some(ready) = readiness.take() {
                    ready
                } else {
                    let (ready, waiting) = tokio::sync::watch::channel(None);
                    if this
                        .update(cx, |this, _| this.stream_ready = Some(waiting))
                        .is_err()
                    {
                        return;
                    }
                    ready
                };
                let connection = connection.clone();
                let profile = profile.clone();
                let playing = playing.clone();
                let (sender, mut receiver) = futures_channel::mpsc::unbounded();
                // Live pictures decode on their own thread, which says when the newest one
                // is ready to take, and when the decoder needs a key picture to go on.
                let (picture_ready, key_wanted) = (sender.clone(), sender.clone());
                // What the window draws decides how pictures leave the decoder.
                let Ok(output) = this.update(cx, |this, cx| {
                    this.picture
                        .update(cx, |picture, _| picture.surfaces.output())
                }) else {
                    return;
                };
                let video = Pipeline::start(
                    output,
                    app_trace::now,
                    move || {
                        let _ = picture_ready.unbounded_send(StreamItem::Picture);
                    },
                    move || {
                        let _ = key_wanted.unbounded_send(StreamItem::WantKey);
                    },
                )
                .map(Arc::new);
                if let Some(video) = &video {
                    let attached = this.update(cx, |this, cx| {
                        this.picture
                            .update(cx, |picture, _| picture.surfaces.attach(video))
                    });
                    if attached.is_err() {
                        return;
                    }
                }
                let decoder = video.clone();
                let Ok(work) = this.update(cx, |_, cx| {
                    net::spawn(cx, async move {
                        // The decoder's thread holds a sender too, so the end is said outright.
                        let sender = EndOfStream(sender);
                        let Ok(mut events) =
                            connection.browser_session_stream(profile.clone()).await
                        else {
                            // The browser may really have ended, rather than just the connection.
                            if let Ok(Ok(view)) = connection
                                .browser_session(BrowserSessionRequest {
                                    profile,
                                    action: BrowserSessionAction::View,
                                })
                                .await
                            {
                                sender.send(StreamItem::Event(
                                    false,
                                    BrowserStreamEvent::Status { view, viewer: None },
                                    None,
                                ));
                            }
                            return;
                        };
                        let (audio, samples) = tokio::sync::mpsc::channel(4);
                        let read = async move {
                            let mut layer_images = layers::LayerImages::default();
                            while let Ok(Ok(Some(event))) =
                                tokio::time::timeout(Duration::from_secs(20), events.next()).await
                            {
                                let trace = capture_frame_trace();
                                let picture = match event {
                                    BrowserStreamEvent::Ended { .. } => break,
                                    BrowserStreamEvent::Sound { data } => {
                                        if *playing.borrow() {
                                            let _ = audio.try_send(data);
                                        }
                                        continue;
                                    }
                                    BrowserStreamEvent::Frame {
                                        tab,
                                        width,
                                        height,
                                        ref data,
                                        ..
                                    } => {
                                        let playing = *playing.borrow();
                                        if trace {
                                            eprintln!("browser-frame: receive tab={tab:?} viewport={width}x{height} encoded={} playing={playing}", data.len());
                                        }
                                        if !playing {
                                            continue;
                                        }
                                        let Some((picture, size)) =
                                            decode_picture(data, (width, height))
                                        else {
                                            if trace {
                                                eprintln!("browser-frame: decode rejected tab={tab:?}");
                                            }
                                            continue;
                                        };
                                        Some(Decoded::Picture(picture, size))
                                    }
                                    // Every part is decoded, in order, since later pictures
                                    // refer to earlier ones, on the decoder's own thread. The
                                    // reader waits only when it is far behind; the runtime
                                    // then skips this viewer ahead to a new key picture.
                                    BrowserStreamEvent::Video { .. } => {
                                        if let Some(decoder) = &decoder {
                                            while decoder.backlog() >= MAX_BACKLOG {
                                                tokio::time::sleep(Duration::from_millis(2)).await;
                                            }
                                            decode_part(decoder, event, *playing.borrow());
                                        }
                                        continue;
                                    }
                                    // Hidden frames update the tiles; only shown ones draw.
                                    BrowserStreamEvent::Layer { hidden, ref data } => {
                                        let show = *playing.borrow() && !hidden;
                                        let Some(picture) = layer_images.apply(data, show) else {
                                            continue;
                                        };
                                        Some(Decoded::Layers(picture))
                                    }
                                    BrowserStreamEvent::Gap { .. } => {
                                        if let Some(decoder) = &decoder {
                                            decoder.push(event);
                                        }
                                        layer_images.lost();
                                        continue;
                                    }
                                    _ => None,
                                };
                                let event = match event {
                                    BrowserStreamEvent::Layer { hidden, .. } => {
                                        BrowserStreamEvent::Layer {
                                            hidden,
                                            data: String::new(),
                                        }
                                    }
                                    event => event,
                                };
                                if !sender.send(StreamItem::Event(true, event, picture)) {
                                    return;
                                }
                            }
                        };
                        tokio::select! {
                            _ = read => {}
                            _ = play_audio_stream(samples) => {}
                        }
                    })
                }) else {
                    return;
                };
                // Each attempt gets its own readiness gate. An input waiting for this
                // attempt never follows it to the next connection.
                let mut attached = false;
                let mut stream_page: Option<(u64, u32, String)> = None;
                while let Some(item) = receiver.next().await {
                    let (watching, event, picture) = match item {
                        StreamItem::End => break,
                        StreamItem::WantKey => {
                            if this.update(cx, |this, cx| this.ask_key_picture(cx)).is_err() {
                                return;
                            }
                            continue;
                        }
                        StreamItem::Picture => {
                            let Some(frame) = video.as_ref().and_then(|video| video.take()) else {
                                continue;
                            };
                            if let Some(kind) = video
                                .as_ref()
                                .filter(|_| app_trace::enabled())
                                .and_then(|video| video.decoder())
                            {
                                app_trace::decoder(kind);
                            }
                            let taken = app_trace::now();
                            let spare = this.update(cx, |this, cx| {
                                let reported_page = stream_page
                                    .as_ref()
                                    .map(|(session, tab, url)| (*session, *tab, url.as_str()));
                                let current_page = this.picture_page(None);
                                if this.connected
                                    && current_page.is_some()
                                    && current_page == reported_page
                                {
                                    this.live_shown = true;
                                    this.show_live(frame, taken, cx)
                                } else {
                                    Some(frame.picture)
                                }
                            });
                            let Ok(spare) = spare else {
                                return;
                            };
                            if let (Some(video), Some(spare)) = (&video, spare) {
                                video.recycle(spare);
                            }
                            continue;
                        }
                        StreamItem::Event(watching, event, picture) => (watching, event, picture),
                    };
                    let started = match &event {
                        BrowserStreamEvent::Status { view, .. }
                            if watching && view.phase == BrowserPhase::Running =>
                        {
                            Some(view.session)
                        }
                        _ => None,
                    };
                    if this
                        .update(cx, |this, cx| {
                            match event {
                                BrowserStreamEvent::Ended { .. } => {
                                    // Status (or the read on reattach) supplies the actual state.
                                }
                                BrowserStreamEvent::Status { view, .. }
                                    if view.phase == BrowserPhase::Ended =>
                                {
                                    // Keep the screenshot but don't let it receive input.
                                    // A stopped browser is not a failure: the page stays, and the
                                    // next click on it opens the browser again.
                                    if let Some(known) = &mut this.view {
                                        known.phase = BrowserPhase::Ended;
                                    }
                                    this.invalidate_picture();
                                    this.loading = false;
                                    cx.notify();
                                }
                                BrowserStreamEvent::Status { view, viewer } => {
                                    stream_page = view
                                        .tabs
                                        .iter()
                                        .find(|tab| tab.active)
                                        .map(|tab| (view.session, tab.id, tab.url.clone()));
                                    if capture_frame_trace() {
                                        let active = view.tabs.iter().find(|tab| tab.active);
                                        eprintln!("browser-frame: status revision={} phase={:?} active={:?} bound={:?} loading={:?}",
                                            view.revision, view.phase, active.map(|tab| tab.id),
                                            this.tab, active.map(|tab| tab.loading));
                                    }
                                    let (session, running) =
                                        (view.session, view.phase == BrowserPhase::Running);
                                    this.accept_view(view, cx);
                                    // Only the first status names this subscription's viewer.
                                    if let Some(viewer) = viewer.filter(|_| watching && running) {
                                        this.start_live(session, viewer, cx);
                                    }
                                }
                                BrowserStreamEvent::Wheel(_) => {}
                                BrowserStreamEvent::Layer { .. } => {
                                    let Some(Decoded::Layers(mut layers)) = picture else {
                                        return;
                                    };
                                    for old in std::mem::take(&mut layers.dropped) {
                                        cx.drop_image(old, None);
                                    }
                                    let reported_page = stream_page
                                        .as_ref()
                                        .map(|(session, tab, url)| (*session, *tab, url.as_str()));
                                    let current_page = this.picture_page(None);
                                    if this.connected
                                        && current_page.is_some()
                                        && current_page == reported_page
                                    {
                                        this.live_shown = true;
                                        this.show_layers(layers, cx);
                                    }
                                }
                                // Live pictures replace the slower still ones while they flow.
                                BrowserStreamEvent::Frame { fallback, .. }
                                    if this.live_shown && !fallback => {}
                                BrowserStreamEvent::Frame { tab, .. } => {
                                    let current_page = this.picture_page(Some(tab));
                                    // A command reply can report navigation before the stream does.
                                    let reported_page = stream_page
                                        .as_ref()
                                        .map(|(session, tab, url)| (*session, *tab, url.as_str()));
                                    if this.connected
                                        && current_page.is_some()
                                        && current_page == reported_page
                                    {
                                        if let Some(Decoded::Picture(picture, size)) = picture {
                                            this.show_frame(picture, size, (0, 0), None, cx);
                                        }
                                    } else if capture_frame_trace() {
                                        eprintln!("browser-frame: reject tab={tab:?} connected={} current={} matches_reported={}",
                                            this.connected, current_page.is_some(), current_page == reported_page);
                                    }
                                }
                                _ => {}
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                    if let Some(started) = started {
                        if attached && *ready.borrow() == Some(started) {
                            continue;
                        }
                        attached = true;
                        ready.send_replace(Some(started));
                        let _ = this.update(cx, |this, cx| {
                            this.connected = true;
                            this.navigate_pending(cx);
                            if let Some(tab) = this.view.as_ref().and_then(|view| {
                                surface_tab(&view.tabs, this.tab).filter(|tab| !tab.active)
                            }) {
                                if this.active && !this.closed {
                                    this.input(BrowserCommand::SelectTab { tab: tab.id }, cx);
                                }
                            }
                            cx.notify();
                        });
                    }
                }
                work.await;
                ready.send_replace(None);
                drop(ready);
                if this
                    .update(cx, |this, cx| {
                        this.connected = false;
                        this.picture_live = false;
                        this.end_live();
                        this.selection.invalidate();
                        this.composition.clear();
                        this.inputs.clear();
                        this.loading = false;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                if attached {
                    failures = 0;
                }
                failures = failures.saturating_add(1);
                // Short drops reconnect unseen; one that keeps failing is said once.
                if failures == LOST_AFTER {
                    let _ = this.update(cx, |this, cx| {
                        if this.active && !this.closed {
                            crate::toast::show(BROWSER_LOST, cx);
                        }
                    });
                }
                cx.background_executor()
                    .timer(kanto_client::events::reconnect_delay(failures))
                    .await;
            }
        }));
    }

    fn page_has_keyboard(&mut self, focused: bool, cx: &mut Context<Self>) {
        if !focused {
            self.composition.clear();
            self.release_live_input();
        }
        let held = self.control_lease();
        if self.page_ready()
            && held.is_some()
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.input_lease == held)
        {
            self.page_input(BrowserCommand::Focus { focused }, cx);
        }
    }

    /// Whether back, forward and reload can act: the toolbar buttons' rule.
    fn controls_enabled(&self) -> bool {
        self.connected
            && !self.busy
            && !self.held_elsewhere()
            && self.view.as_ref().is_some_and(|view| {
                view.phase == BrowserPhase::Running && surface_tab(&view.tabs, self.tab).is_some()
            })
    }

    /// Back, forward or reload from the leader key, under the toolbar buttons' rule.
    pub(crate) fn press_toolbar(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if self.controls_enabled() {
            self.input(BrowserCommand::Press { key: key.into() }, cx);
        }
    }

    fn input(&mut self, command: BrowserCommand, cx: &mut Context<Self>) {
        self.dispatch_input(
            QueuedInput {
                command,
                from_page: false,
            },
            cx,
        );
    }

    fn page_input(&mut self, command: BrowserCommand, cx: &mut Context<Self>) {
        self.dispatch_input(
            QueuedInput {
                command,
                from_page: true,
            },
            cx,
        );
    }

    fn dispatch_input(&mut self, input: QueuedInput, cx: &mut Context<Self>) {
        let QueuedInput { command, from_page } = input;
        let closing = matches!(command, BrowserCommand::CloseTab { .. });
        if (!closing && (!self.active || self.closed)) || (from_page && !self.page_ready()) {
            return;
        }
        let user_input = !matches!(
            &command,
            BrowserCommand::Resize { .. }
                | BrowserCommand::Focus { .. }
                | BrowserCommand::SelectTab { .. }
                | BrowserCommand::CloseTab { .. }
                | BrowserCommand::NewTab { url: None }
        );
        let probe_selection = matches!(
            &command,
            BrowserCommand::ClickAt { .. } | BrowserCommand::Press { .. }
        );
        if user_input {
            self.selection.invalidate();
            self.address_invalid = false;
        }
        let failure = if navigates(&command) {
            BrowserAction::Input
        } else {
            BrowserAction::Command
        };
        if !closing && !self.connected && (user_input || self.stream_ready.is_none()) {
            self.input_not_sent(user_input.then_some(failure), cx);
            return;
        }
        if self.busy {
            if self.inputs.len() < 128 {
                self.inputs.push_back(QueuedInput { command, from_page });
            } else {
                self.input_not_sent(user_input.then_some(failure), cx);
            }
            return;
        }
        let Some(view) = self.view.as_ref() else {
            if closing {
                self.close_finished(false, cx);
            } else {
                self.input_not_sent(user_input.then_some(failure), cx);
            }
            return;
        };
        let creating = matches!(command, BrowserCommand::NewTab { .. });
        let attach_for_close = closing && self.stream.is_none();
        if !attach_for_close
            && (self.held_elsewhere()
                || (view.input_lease.is_none()
                    && view.agent_grant == BrowserGrant::Full
                    && !creating)
                || (self.tab.is_none() && !creating))
        {
            if closing {
                self.close_finished(false, cx);
            } else {
                self.input_not_sent(user_input.then_some(failure), cx);
            }
            return;
        }
        let held = self.control_lease();
        let lease = held.filter(|lease| Some(*lease) == view.input_lease);
        let tab = self.tab;
        let session = view.session;
        self.start_stream(cx);
        let Some(ready) = self.stream_ready.clone() else {
            if closing {
                self.close_finished(false, cx);
            } else {
                self.input_not_sent(user_input.then_some(failure), cx);
            }
            return;
        };
        let connection = self.session.connection.clone();
        let profile = self.profile.clone();
        let navigation = match &command {
            BrowserCommand::Navigate { url, .. } => Some(url.clone()),
            _ => None,
        };
        let command = match command {
            BrowserCommand::Navigate { url, .. } => BrowserCommand::Navigate {
                url,
                target: tab.map(|tab| kanto_contracts::browser::BrowserPage { session, tab }),
            },
            command => command,
        };
        self.loading |= navigates(&command);
        self.busy = true;
        net::run(
            cx,
            async move {
                if !wait_for_stream(ready, Some(session)).await {
                    return Ok(None);
                }
                let lease = if attach_for_close {
                    let current = connection
                        .browser_session(BrowserSessionRequest {
                            profile: profile.clone(),
                            action: BrowserSessionAction::View,
                        })
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())?;
                    if current.session != session {
                        return Ok(None);
                    }
                    if current.phase == BrowserPhase::Ended
                        || surface_tab(&current.tabs, tab).is_none()
                    {
                        return Ok(Some((None, Ok(current))));
                    }
                    if current.input_lease.is_some() && current.input_lease != held
                        || current.input_lease.is_none()
                            && current.agent_grant == BrowserGrant::Full
                    {
                        return Ok(None);
                    }
                    current.input_lease
                } else {
                    lease
                };
                let (lease, taken) = match lease {
                    Some(lease) => (lease, None),
                    None => {
                        let view = connection
                            .browser_session(BrowserSessionRequest {
                                profile: profile.clone(),
                                action: BrowserSessionAction::Control {
                                    control: BrowserControl::Take,
                                },
                            })
                            .await
                            .map_err(|e| e.to_string())?
                            .map_err(|e| e.to_string())?;
                        let lease = view
                            .input_lease
                            .filter(|_| view.session == session)
                            .ok_or_else(|| "Couldn't take browser control.".to_owned())?;
                        (lease, Some(view))
                    }
                };
                let reply = async {
                    if let Some(tab) = tab {
                        if !matches!(
                            command,
                            BrowserCommand::SelectTab { .. } | BrowserCommand::CloseTab { .. }
                        ) {
                            send_input(
                                &connection,
                                profile.clone(),
                                lease,
                                BrowserCommand::SelectTab { tab },
                                failure,
                            )
                            .await?;
                        }
                    }
                    send_input(&connection, profile, lease, command, failure).await
                }
                .await;
                Ok(Some((taken, reply)))
            },
            move |this, result, cx| {
                this.busy = false;
                if this
                    .view
                    .as_ref()
                    .is_none_or(|view| view.session != session)
                {
                    if this.closed {
                        this.close_finished(this.no_page_to_close(), cx);
                    }
                    cx.notify();
                    return;
                }
                let reply = match result {
                    Ok(Some((taken, reply))) => {
                        if let Some(taken) = taken {
                            if this.accept_take(&taken) && reply.is_err() {
                                this.accept_view(taken, cx);
                            }
                        }
                        match reply {
                            Ok(view) if view.session != session => Err(failure),
                            reply => reply.map(Some),
                        }
                    }
                    Ok(None) => Ok(None),
                    Err(_) => Err(failure),
                };
                match reply {
                    Ok(Some(view)) => {
                        this.accept_view(view, cx);
                        if closing {
                            this.close_finished(this.no_page_to_close(), cx);
                            return;
                        }
                        if !this.closed
                            && this.active
                            && !this.navigate_pending(cx)
                            && !this.drain_input(cx)
                            && probe_selection
                        {
                            if let Some(request) = this.selection_request() {
                                this.read_selection(request, false, cx);
                            }
                        }
                    }
                    Ok(None)
                        if creating
                            && this.active
                            && !this.closed
                            && this.tab.is_none()
                            && this.stream.is_none() =>
                    {
                        // Hiding the pane dropped the stream before NewTab could be sent.
                        this.start_stream(cx);
                        this.input(BrowserCommand::NewTab { url: None }, cx);
                    }
                    Err(BrowserAction::InvalidInput)
                        if !creating && this.active && !this.closed =>
                    {
                        if failure == BrowserAction::Input {
                            this.loading = false;
                            this.restore_address(cx);
                        }
                        this.drain_input(cx);
                        this.input_not_sent(user_input.then_some(BrowserAction::InvalidInput), cx);
                    }
                    result => {
                        if closing {
                            this.close_finished(this.no_page_to_close(), cx);
                            return;
                        }
                        this.inputs.clear();
                        if result.is_ok() {
                            if let Some(url) = navigation.filter(|_| !this.closed) {
                                this.pending_url.get_or_insert(url);
                            }
                        }
                        let pending_url =
                            result.is_err() && creating && this.pending_url.take().is_some();
                        let message = result.err().filter(|_| user_input || pending_url);
                        if creating && this.active && !this.closed && message.is_none() {
                            this.open_failed(cx);
                        } else if creating && this.active && !this.closed {
                            this.open_failed = true;
                        }
                        if (failure == BrowserAction::Input || pending_url)
                            && message != Some(BrowserAction::Input)
                        {
                            this.loading = false;
                            this.restore_address(cx);
                        }
                        this.input_not_sent(message, cx);
                    }
                }
                if this.closed {
                    this.close_when_ready(cx);
                }
                cx.notify();
            },
        );
    }

    fn drain_input(&mut self, cx: &mut Context<Self>) -> bool {
        while let Some(input) = self.inputs.pop_front() {
            self.dispatch_input(input, cx);
            if self.busy {
                return true;
            }
        }
        false
    }

    fn input_not_sent(&mut self, failure: Option<BrowserAction>, cx: &mut Context<Self>) {
        if let Some(failure) = failure {
            crate::toast::show(failure.message(), cx);
            if failure == BrowserAction::Input {
                self.loading = false;
                self.restore_address(cx);
            }
        }
        cx.notify();
    }

    // Only a Take reply can install control. A sibling may already have accepted
    // a later Take even if its status hasn't reached this view yet.
    fn accept_take(&mut self, reply: &BrowserSessionView) -> bool {
        let Some(lease) = reply.input_lease else {
            return false;
        };
        if !self.active
            || self.closed
            || self.view.as_ref().is_none_or(|known| {
                known.session != reply.session
                    || (known.revision > reply.revision && known.input_lease != Some(lease))
            })
        {
            return false;
        }
        let mut controls = self.controls.borrow_mut();
        if controls.get(&self.profile).is_some_and(|control| {
            control.session == reply.session && control.revision > reply.revision
        }) {
            return false;
        }
        controls.insert(
            self.profile.clone(),
            TakenControl {
                session: reply.session,
                revision: reply.revision,
                lease,
            },
        );
        true
    }

    fn take_control(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.active || self.closed || (!self.connected && self.stream.is_some()) {
            return;
        }
        if self.stream.is_none() {
            self.start_stream(cx);
        }
        let Some(ready) = self.stream_ready.clone() else {
            return;
        };
        self.busy = true;
        let connection = self.session.connection.clone();
        let profile = self.profile.clone();
        net::run(
            cx,
            async move {
                if !wait_for_stream(ready, None).await {
                    return Ok(None);
                }
                connection
                    .browser_session(BrowserSessionRequest {
                        profile,
                        action: BrowserSessionAction::Control {
                            control: BrowserControl::Take,
                        },
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map(Some)
                    .map_err(|e| e.to_string())
            },
            Self::control_finished,
        );
    }

    /// While the agent may drive this browser, the person holding it can give it back.
    fn holds_for_agent(&self) -> bool {
        self.view.as_ref().is_some_and(|view| {
            view.phase == BrowserPhase::Running
                && view.agent_grant == BrowserGrant::Full
                && view.input_lease.is_some()
                && view.input_lease == self.control_lease()
        })
    }

    /// The agent is running a command in this browser it may watch or use.
    fn agent_using(&self) -> bool {
        self.view.as_ref().is_some_and(|view| {
            view.phase == BrowserPhase::Running
                && view.agent_grant != BrowserGrant::None
                && view.agent_busy
        })
    }

    /// Releases the lease this window holds, so the agent can use the browser again.
    fn hand_back(&mut self, cx: &mut Context<Self>) {
        let Some(lease) = self.control_lease() else {
            return;
        };
        if self.busy || self.closed || !self.holds_for_agent() {
            return;
        }
        self.busy = true;
        let connection = self.session.connection.clone();
        let profile = self.profile.clone();
        let site = self
            .view
            .as_ref()
            .and_then(|view| surface_tab(&view.tabs, self.tab))
            .and_then(|tab| site_name(&tab.url));
        net::run(
            cx,
            async move {
                connection
                    .hand_back_browser(profile, lease)
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(view) => {
                        let mut controls = this.controls.borrow_mut();
                        if controls
                            .get(&this.profile)
                            .is_some_and(|control| control.lease == lease)
                        {
                            controls.remove(&this.profile);
                        }
                        drop(controls);
                        this.accept_view(view, cx);
                        crate::toast::show(
                            format!(
                                "Handed {} back to the agent.",
                                site.as_deref().unwrap_or("the browser")
                            ),
                            cx,
                        );
                    }
                    Err(_) => crate::toast::show(BrowserAction::HandBack.message(), cx),
                }
                cx.notify();
            },
        );
    }

    /// A takeover request is kept from when it shows until the browser is handed back: once you
    /// take control the view stops carrying it, and the bar still says who asked.
    fn note_waiting(&mut self, cx: &mut Context<Self>) {
        let waiting = self
            .view
            .as_ref()
            .and_then(|view| view.waiting_for_you.clone());
        match waiting {
            Some(request) => {
                let unnamed = request
                    .bot_id
                    .as_ref()
                    .is_some_and(|bot| !self.bot_names.contains_key(bot));
                if unnamed && self.names_read.is_none() {
                    let connection = self.session.connection.clone();
                    self.names_read = Some(net::run_owned(
                        cx,
                        async move { connection.bots().await },
                        |this: &mut Self, result, cx| {
                            this.names_read = None;
                            // Quiet on failure: the line says "An agent".
                            if let Ok(bots) = result {
                                this.bot_names =
                                    bots.into_iter().map(|bot| (bot.id, bot.name)).collect();
                                cx.notify();
                            }
                        },
                    ));
                }
                self.waited = Some(request);
            }
            None if !self.holds_for_agent() => self.waited = None,
            None => {}
        }
    }

    /// "{who} is waiting for you", naming the bot that asked.
    fn waiting_line(&self, request: &BrowserTakeoverRequest) -> String {
        waiting_words(
            request
                .bot_id
                .as_ref()
                .and_then(|bot| self.bot_names.get(bot))
                .map(String::as_str),
        )
    }

    /// While someone waits for you: who, and Take control. While this window holds a browser
    /// the agent may use: who asked, else "You have control", and Hand back.
    fn takeover_bar(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let holds = self.holds_for_agent();
        let waiting = self
            .view
            .as_ref()
            .filter(|view| view.phase == BrowserPhase::Running)
            .and_then(|view| view.waiting_for_you.as_ref());
        if !holds && waiting.is_none() {
            return None;
        }
        let button = match (holds, self.busy) {
            (true, true) => {
                primary_button_off("browser-hand-back", "Hand back", theme).into_any_element()
            }
            (true, false) => primary_button("browser-hand-back", "Hand back", theme)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.hand_back(cx)))
                .into_any_element(),
            (false, true) => {
                primary_button_off("browser-waiting-take", "Take control", theme).into_any_element()
            }
            (false, false) => primary_button("browser-waiting-take", "Take control", theme)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.take_control(cx)))
                .into_any_element(),
        };
        let asked = waiting.or(self.waited.as_ref().filter(|_| holds));
        let line = match asked {
            Some(request) => self.waiting_line(request),
            None => "You have control".to_owned(),
        };
        Some(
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
                .text_color(theme.secondary)
                .child(div().flex_1().min_w_0().single_line().child(line))
                .child(button)
                .into_any_element(),
        )
    }

    fn control_finished(
        &mut self,
        result: Result<Option<BrowserSessionView>, String>,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(Some(view)) => {
                if self.accept_take(&view) {
                    self.accept_view(view, cx);
                    if let Some(tab) = self.tab {
                        self.input(BrowserCommand::SelectTab { tab }, cx);
                    } else {
                        self.start(cx);
                    }
                } else if self.active {
                    crate::toast::show(BrowserAction::Control.message(), cx);
                }
            }
            Ok(None) => {}
            Err(_) => crate::toast::show(BrowserAction::Control.message(), cx),
        }
        if self.closed {
            self.close_when_ready(cx);
        }
        cx.notify();
    }

    fn set_grant(&mut self, grant: BrowserGrant, cx: &mut Context<Self>) {
        if self.busy || !self.active || self.closed {
            return;
        }
        self.busy = true;
        let connection = self.session.connection.clone();
        let profile = self.profile.clone();
        net::run(
            cx,
            async move {
                connection
                    .set_browser_grant(profile, grant)
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            },
            |this, result, cx| {
                this.busy = false;
                let saved = result.is_ok();
                this.grant_finished(result, cx);
                if saved
                    && this.active
                    && !this.closed
                    && this.connected
                    && this.view.as_ref().is_some_and(|view| {
                        view.phase == BrowserPhase::Running
                            && (view.agent_grant != BrowserGrant::Full
                                || view.input_lease.is_some())
                    })
                    && !this.held_elsewhere()
                {
                    this.drain_input(cx);
                } else {
                    if this.inputs.iter().any(|input| navigates(&input.command)) {
                        this.loading = false;
                        this.restore_address(cx);
                    }
                    this.inputs.clear();
                }
                cx.notify();
            },
        );
    }

    fn grant_finished(&mut self, result: Result<BrowserGrant, String>, cx: &mut gpui::App) {
        match result {
            Ok(grant) => {
                if let Some(view) = &mut self.view {
                    view.agent_grant = grant;
                }
            }
            Err(_) => crate::toast::show(BrowserAction::Grant.message(), cx),
        }
    }

    fn load_profiles(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .browser_profiles()
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .map(|roster| roster.profiles)
                    .ok_or_else(String::new)
            },
            |this, result, cx| {
                if let Ok(profiles) = result {
                    this.profiles = profiles;
                    cx.notify();
                }
            },
        );
    }

    fn preferences(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let trigger = div()
            .id("browser-settings")
            .size(px(30.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(self.menu, |button| button.bg(theme.hover))
            .hover(move |s| s.bg(theme.hover))
            .child(icons::icon(icons::MORE, px(16.), theme.secondary))
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = !this.menu;
                if this.menu {
                    this.load_profiles(cx);
                }
                cx.notify();
            }));
        let menu = self.menu.then(|| {
            let mut profile = div().flex().flex_col().gap(px(2.)).child(
                div()
                    .id("browser-profile")
                    .w(px(120.))
                    .h(px(30.))
                    .px(px(6.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.content)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        self.profiles
                            .iter()
                            .find(|entry| entry.id == self.profile)
                            .map(|entry| profile_label(&entry.name))
                            .unwrap_or_else(|| {
                                if self.profile == DEFAULT_PROFILE {
                                    "Sandbox".into()
                                } else {
                                    "Profile".into()
                                }
                            }),
                    )
                    .child(icons::icon(icons::CHEVRON_DOWN, px(12.), theme.secondary))
                    .when(!self.busy, |row| {
                        row.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                            this.profiles_open = !this.profiles_open;
                            cx.notify();
                        }))
                    }),
            );
            if self.profiles_open {
                let options = self
                    .profiles
                    .iter()
                    .map(|entry| (entry.id.clone(), profile_label(&entry.name)))
                    .chain(std::iter::once((
                        DEFAULT_PROFILE.to_owned(),
                        "Sandbox".into(),
                    )));
                let mut picker = div()
                    .id("browser-saved-profile-options")
                    .max_h(px(240.))
                    .overflow_y_scroll();
                for (id, name) in options {
                    picker = picker.child(
                        div()
                            .id(gpui::SharedString::from(id.clone()))
                            .h(px(30.))
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .when(id == self.profile, |row| row.bg(theme.selected))
                            .hover(move |s| s.bg(theme.hover))
                            .cursor_pointer()
                            .child(name)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menu = false;
                                this.profiles_open = false;
                                if id != this.profile {
                                    cx.emit(BrowserEvent::Profile(id.clone()));
                                }
                                cx.notify();
                            })),
                    );
                }
                profile = profile.child(picker);
            }
            let mut grants = div()
                .flex()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.line)
                .overflow_hidden();
            for (index, (grant, label)) in [
                (BrowserGrant::None, "Off"),
                (BrowserGrant::ReadOnly, "Watch"),
                (BrowserGrant::Full, "Use"),
            ]
            .into_iter()
            .enumerate()
            {
                grants = grants.child(
                    div()
                        .id(("browser-grant", index))
                        .h(px(30.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .when(index > 0, |button| {
                            button.border_l_1().border_color(theme.line)
                        })
                        .when(
                            self.view
                                .as_ref()
                                .is_some_and(|view| view.agent_grant == grant),
                            |button| button.bg(theme.selected),
                        )
                        .when(!self.busy && self.view.is_some(), |button| {
                            button
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.hover))
                                .active(move |s| s.bg(theme.hover))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.set_grant(grant, cx)),
                                )
                        })
                        .child(label),
                );
            }
            let mut menu = crate::dropdown::surface(theme)
                .w(px(272.))
                .gap(px(10.))
                .text_size(px(12.))
                .text_color(theme.secondary)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .min_h(px(30.))
                        .child("Profile")
                        .child(profile),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .min_h(px(30.))
                        .child("Agent access")
                        .child(grants),
                );
            if self.view.as_ref().is_some_and(|view| {
                view.phase == BrowserPhase::Running
                    && (view.input_owner == BrowserInputOwner::Agent || self.held_elsewhere())
            }) {
                menu = menu.child(
                    div()
                        .id("browser-take-control")
                        .hover(move |s| s.bg(theme.hover))
                        .active(move |s| s.bg(theme.hover))
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(theme.line)
                        .rounded(px(4.))
                        .cursor_pointer()
                        .child("Take control")
                        .on_click(cx.listener(|this, _, _, cx| this.take_control(cx))),
                );
            }
            if !self.connected
                || self
                    .view
                    .as_ref()
                    .is_some_and(|view| view.phase == BrowserPhase::Ended)
            {
                menu = menu.child(
                    div()
                        .id("browser-reconnect")
                        .hover(move |s| s.bg(theme.hover))
                        .active(move |s| s.bg(theme.hover))
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(theme.line)
                        .rounded(px(4.))
                        .cursor_pointer()
                        .child(if !self.connected {
                            "Reconnect"
                        } else {
                            "Refresh"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.retry(cx);
                        })),
                );
            }
            menu.into_any_element()
        });
        crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(6.),
            cx.listener(|this, _, _, cx| {
                this.menu = false;
                this.profiles_open = false;
                cx.notify();
            }),
        )
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.tab.is_none()
            || self
                .view
                .as_ref()
                .is_none_or(|view| view.phase == BrowserPhase::Ended)
        {
            self.start(cx);
        } else {
            // Skip the automatic retry delay, but wait for a fresh picture.
            self.invalidate_picture();
            self.stream = None;
            self.start_stream(cx);
        }
        cx.notify();
    }

    fn button(
        &self,
        id: &'static str,
        icon: &'static str,
        command: BrowserCommand,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = self.controls_enabled();
        div()
            .id(id)
            .size(px(30.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme.secondary)
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.input(command.clone(), cx)
                    }))
            })
            .child(icons::icon(
                icon,
                px(16.),
                if enabled {
                    theme.secondary
                } else {
                    theme.muted
                },
            ))
            .into_any_element()
    }

    /// Shows a picture of the page; `rows` are its rows above and below the page. Returns
    /// the picture it replaced, when nothing else holds it, for reuse.
    fn show_frame(
        &mut self,
        frame: RenderImage,
        size: FrameSize,
        rows: (u32, u32),
        trace: Option<app_trace::Picture>,
        cx: &mut Context<Self>,
    ) -> Option<Picture> {
        self.present(size, rows, trace, cx, |picture, cx| {
            picture.replace(frame, cx)
        })
    }

    /// Puts a picture of the page on screen with `replace`, as `show_frame` does.
    fn present(
        &mut self,
        size: FrameSize,
        rows: (u32, u32),
        trace: Option<app_trace::Picture>,
        cx: &mut Context<Self>,
        replace: impl FnOnce(&mut BrowserPicture, &mut Context<BrowserPicture>) -> Option<Picture>,
    ) -> Option<Picture> {
        let first = !self.picture_live;
        if capture_frame_trace() {
            eprintln!(
                "browser-frame: present viewport={:?} pixels={:?} first={first}",
                size.viewport, size.pixels
            );
        }
        self.frame_size = Some(size);
        self.picture_live = true;
        self.picture_site = self
            .view
            .as_ref()
            .and_then(|view| surface_tab(&view.tabs, self.tab))
            .and_then(|tab| site_name(&tab.url));
        let replaced = self.picture.update(cx, |picture, cx| {
            picture.rows = rows;
            picture.trace = trace;
            let replaced = replace(picture, cx);
            cx.notify();
            replaced
        });
        if first {
            cx.notify();
        }
        replaced
    }

    /// Shows a decoded live picture, cropped to the page's own rows. Returns a picture to
    /// reuse, as `show_frame` does.
    fn show_live(
        &mut self,
        frame: LiveFrame,
        taken: u64,
        cx: &mut Context<Self>,
    ) -> Option<Picture> {
        let LiveFrame {
            picture,
            scroll,
            timing,
            received,
            decoded,
            skipped,
        } = frame;
        let (width, height) = picture.size();
        let scale = self.viewport.map_or(1., |(.., scale)| scale);
        let css = |pixels: u32| ((f64::from(pixels) / scale).round() as u32).max(1);
        // The page is the picture's rows between the ones painted past its edges.
        let rows = match scroll {
            Some(rows) if rows.above.saturating_add(rows.below) < height => {
                (rows.above, rows.below)
            }
            _ => (0, 0),
        };
        let page_rows = height - rows.0 - rows.1;
        let size = FrameSize {
            viewport: (css(width), css(page_rows)),
            pixels: (width, page_rows),
        };
        let trace = app_trace::enabled().then(|| app_trace::Picture {
            timing,
            received,
            decoded,
            taken,
            skipped,
            width,
            height,
        });
        match picture {
            Picture::Bgra { pixels, .. } => {
                let pixels = image::RgbaImage::from_raw(width, height, pixels)?;
                let frame = RenderImage::new([image::Frame::new(pixels)]);
                self.show_frame(frame, size, rows, trace, cx)
            }
            // Dmabufs, shared textures, pixel buffers and NV12 planes draw as surfaces.
            picture => self.present(size, rows, trace, cx, |shown, cx| {
                shown.replace_surface(picture, cx)
            }),
        }
    }

    /// Shows a frame of the page's layers: the page is its device pixels.
    fn show_layers(&mut self, layers: layers::LayerPicture, cx: &mut Context<Self>) {
        let first = !self.picture_live;
        let scale = self.viewport.map_or(1., |(.., scale)| scale);
        let css = |pixels: u32| ((f64::from(pixels) / scale).round() as u32).max(1);
        let pixels = (layers.width, layers.rows);
        self.frame_size = Some(FrameSize {
            viewport: (css(pixels.0), css(pixels.1)),
            pixels,
        });
        self.picture_live = true;
        self.picture_site = self
            .view
            .as_ref()
            .and_then(|view| surface_tab(&view.tabs, self.tab))
            .and_then(|tab| site_name(&tab.url));
        self.picture.update(cx, |picture, cx| {
            picture.clear(cx);
            picture.layers = Some(layers);
            cx.notify();
        });
        if first {
            cx.notify();
        }
    }

    fn measure_viewport(&mut self, bounds: Bounds<Pixels>, scale: f64, cx: &mut Context<Self>) {
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        if width <= 0. || height <= 0. {
            return;
        }
        let width = (width.round() as u32).clamp(MIN_VIEWPORT_WIDTH, MAX_VIEWPORT_WIDTH);
        let height = (height.round() as u32).clamp(MIN_VIEWPORT_HEIGHT, MAX_VIEWPORT_HEIGHT);
        // Leave room for the screenshot dimensions to round up.
        let max_scale =
            (f64::from(MAX_PICTURE_PIXELS) / f64::from((width + 1) * (height + 1))).sqrt();
        let viewport = (width, height, scale.clamp(1., 4.).min(max_scale));
        if self.viewport != Some(viewport) {
            self.viewport = Some(viewport);
            self.schedule_resize(cx);
        }
    }

    fn schedule_resize(&mut self, cx: &mut Context<Self>) {
        if self.viewport.is_none() || !self.active || self.closed {
            return;
        }
        self.resize_task = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            let waiting = this.update(cx, |this, cx| {
                if this.busy || this.view.is_none() {
                    return true;
                }
                this.resize(cx);
                false
            });
            if !matches!(waiting, Ok(true)) {
                break;
            }
        }));
    }

    fn resize(&mut self, cx: &mut Context<Self>) {
        let Some((width, height, device_scale_factor)) = self.viewport else {
            return;
        };
        if !self.active || self.closed || self.held_elsewhere() {
            return;
        }
        let lease = self.control_lease().filter(|lease| {
            self.view
                .as_ref()
                .is_some_and(|view| view.input_lease == Some(*lease))
        });
        if lease.is_some() {
            self.input(
                BrowserCommand::Resize {
                    width,
                    height,
                    device_scale_factor,
                },
                cx,
            );
        } else {
            let Some(session) = self.view.as_ref().map(|view| view.session) else {
                return;
            };
            let connection = self.session.connection.clone();
            let profile = self.profile.clone();
            net::run(
                cx,
                async move {
                    connection
                        .browser_session(BrowserSessionRequest {
                            profile,
                            action: BrowserSessionAction::Resize {
                                width,
                                height,
                                device_scale_factor,
                            },
                        })
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())
                },
                move |this, result, cx| {
                    if let Ok(view) = result {
                        if view.session == session
                            && this
                                .view
                                .as_ref()
                                .is_some_and(|known| known.session == session)
                        {
                            this.accept_view(view, cx);
                        }
                    }
                },
            );
        }
    }

    fn page_key(
        &mut self,
        event: &KeyDownEvent,
        held: Modifiers,
        capslock: bool,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if app_key(event) || !self.page_ready() {
            return;
        }
        // Paste sends this computer's clipboard as text, as in the web viewer.
        if key.modifiers.control && key.key == "v" {
            match cx.read_from_clipboard().and_then(|item| item.text()) {
                Some(text) if text.len() > MAX_TEXT => {
                    self.input_not_sent(Some(BrowserAction::PasteTooLarge), cx);
                    cx.stop_propagation();
                    return;
                }
                Some(text) if !text.is_empty() => {
                    self.page_input(BrowserCommand::Type { text }, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        let plain = !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform;
        // Keys typed while an input method composes are its own.
        if plain && !self.composition.is_empty() {
            return;
        }
        // A held key repeats in the page's own browser, as in any browser window.
        if event.is_held && key_code(key).is_some_and(|code| self.live_keys.contains_key(&code)) {
            cx.stop_propagation();
            return;
        }
        if self.live_key_down(key, held, capslock) {
            cx.stop_propagation();
            return;
        }
        // A character no US key types goes through the platform input method as text, as
        // printable keys do before the live channel opens.
        if key.key != "tab" && plain && key.key_char.as_ref().is_some_and(|text| !text.is_empty()) {
            return;
        }
        live_fallback("key");
        let name = match key.key.as_str() {
            "enter" => "Enter",
            "backspace" => "Backspace",
            "tab" => "Tab",
            "escape" => "Escape",
            "left" => "ArrowLeft",
            "right" => "ArrowRight",
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "delete" => "Delete",
            "home" => "Home",
            "end" => "End",
            "pageup" => "PageUp",
            "pagedown" => "PageDown",
            "f5" => "F5",
            other => other,
        };
        let mut parts = Vec::new();
        if key.modifiers.control {
            parts.push("Control");
        }
        if key.modifiers.platform {
            parts.push("Meta");
        }
        if key.modifiers.alt {
            parts.push("Alt");
        }
        if key.modifiers.shift {
            parts.push("Shift");
        }
        parts.push(name);
        self.page_input(
            BrowserCommand::Press {
                key: parts.join("+"),
            },
            cx,
        );
        cx.stop_propagation();
    }

    /// Sends a key down on the live channel as the display's US keyboard types it, after
    /// telling the page which modifiers are held. True when it went.
    fn live_key_down(&mut self, key: &Keystroke, held: Modifiers, capslock: bool) -> bool {
        if self.live_lease().is_none() {
            return false;
        }
        let Some((code, value)) = live_key(key, held.shift, capslock) else {
            return false;
        };
        self.sync_modifiers(held);
        let down = BrowserInputEvent::Key {
            code: code.clone(),
            key: value.clone(),
            down: true,
        };
        if !self.send_live(down) {
            return false;
        }
        self.live_keys.insert(code, value);
        true
    }

    fn page_key_up(&mut self, event: &KeyUpEvent, cx: &mut Context<Self>) {
        let Some(code) = key_code(&event.keystroke) else {
            return;
        };
        if let Some(key) = self.live_keys.remove(&code) {
            self.send_live(BrowserInputEvent::Key {
                code,
                key,
                down: false,
            });
            cx.stop_propagation();
        }
    }

    /// Tells the page which modifiers are held now, as the left-hand keys.
    fn sync_modifiers(&mut self, held: Modifiers) {
        if self.live_lease().is_none() {
            return;
        }
        let sent = self.live_modifiers;
        for (now, before, code, key) in [
            (held.control, sent.control, "ControlLeft", "Control"),
            (held.shift, sent.shift, "ShiftLeft", "Shift"),
            (held.alt, sent.alt, "AltLeft", "Alt"),
            (held.platform, sent.platform, "MetaLeft", "Meta"),
        ] {
            if now != before {
                self.send_live(BrowserInputEvent::Key {
                    code: code.into(),
                    key: key.into(),
                    down: now,
                });
            }
        }
        self.live_modifiers = Modifiers {
            function: false,
            ..held
        };
    }

    /// Lets go of every key and modifier sent down, as when the keyboard leaves the page.
    fn release_live_input(&mut self) {
        for (code, key) in std::mem::take(&mut self.live_keys) {
            self.send_live(BrowserInputEvent::Key {
                code,
                key,
                down: false,
            });
        }
        self.sync_modifiers(Modifiers::default());
        self.live_modifiers = Modifiers::default();
    }

    /// Types text on the live channel as US keys when every character has one, pressing
    /// or letting go of Shift around the ones that need it. False leaves it to a command.
    fn type_live(&mut self, text: &str) -> bool {
        if self.live_lease().is_none() || text.chars().count() > MAX_LIVE_TEXT {
            return false;
        }
        let Some(keys) = text
            .chars()
            .map(|character| {
                live_input::us_key(character).map(|(code, shifted)| (code, shifted, character))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        let shift_key = |down| BrowserInputEvent::Key {
            code: "ShiftLeft".into(),
            key: "Shift".into(),
            down,
        };
        let held = self.live_modifiers.shift;
        let mut shift = held;
        for (code, shifted, character) in keys {
            if shifted != shift {
                self.send_live(shift_key(shifted));
                shift = shifted;
            }
            let key = character.to_string();
            self.send_live(BrowserInputEvent::Key {
                code: code.clone(),
                key: key.clone(),
                down: true,
            });
            self.send_live(BrowserInputEvent::Key {
                code,
                key,
                down: false,
            });
        }
        if shift != held {
            self.send_live(shift_key(held));
        }
        true
    }
}

impl Render for BrowserView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if !self.opened {
            self.opened = true;
            let focus = self.address.focus_handle(cx);
            self.address_focus.push(cx.subscribe_in(
                &self.address,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if *event == InputEvent::Submit {
                        this.submit_address(window, cx);
                    }
                },
            ));
            self.address_focus
                .push(cx.on_focus(&focus, window, |this, _, cx| {
                    this.address_editing = true;
                    this.address
                        .update(cx, |input, cx| input.select_all_text(cx));
                    cx.notify();
                }));
            self.address_focus
                .push(cx.on_blur(&focus, window, |this, _, cx| {
                    // Submit already replaced the address with the requested URL.
                    if this.address_editing {
                        this.restore_address(cx);
                    }
                }));
            // The page shows a caret only while its view has the keyboard, as in a browser.
            let page = self.focus.clone();
            self.page_focus
                .push(cx.on_focus(&page, window, |this, _, cx| {
                    this.page_has_keyboard(true, cx)
                }));
            self.page_focus
                .push(cx.on_blur(&page, window, |this, _, cx| {
                    this.page_has_keyboard(false, cx)
                }));
            // A window left with keys held never sees them come up.
            self.page_focus
                .push(cx.observe_window_activation(window, |this, window, _| {
                    if !window.is_window_active() {
                        this.release_live_input();
                    }
                }));
            if self.active {
                self.focus_address(window, cx);
                if self.tab.is_none() {
                    self.start(cx);
                }
            }
        }
        let toolbar = div()
            .flex_none()
            .min_h(px(40.))
            .pl(px(7.))
            .pr(px(76.))
            .flex()
            .items_center()
            .gap(px(2.))
            .bg(theme.content)
            .border_b_1()
            .border_color(theme.line)
            .child(self.button(
                "browser-back",
                icons::SET_BACK,
                BrowserCommand::Press {
                    key: "Alt+ArrowLeft".into(),
                },
                theme,
                cx,
            ))
            .child(self.button(
                "browser-forward",
                icons::FORWARD,
                BrowserCommand::Press {
                    key: "Alt+ArrowRight".into(),
                },
                theme,
                cx,
            ))
            .child(if self.loading() {
                // As in a browser, Reload turns into Stop while the page loads.
                self.button(
                    "browser-stop",
                    icons::CLOSE,
                    BrowserCommand::Press {
                        key: "BrowserStop".into(),
                    },
                    theme,
                    cx,
                )
            } else {
                self.button(
                    "browser-reload",
                    icons::RELOAD,
                    BrowserCommand::Press { key: "F5".into() },
                    theme,
                    cx,
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .mx(px(5.))
                    .child(
                        div()
                            .h(px(29.))
                            .px(px(11.))
                            .text_size(px(11.7))
                            .rounded_full()
                            .border_1()
                            .border_color(if self.address.focus_handle(cx).is_focused(window) {
                                theme.accent
                            } else {
                                gpui::transparent_black()
                            })
                            .bg(theme.bg)
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icons::icon(icons::SEARCH, px(14.), theme.muted))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .when(self.address.read(cx).text().is_empty(), |field| {
                                        field.child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .single_line()
                                                .text_color(theme.muted)
                                                .child("Search or enter address"),
                                        )
                                    })
                                    .child(self.address.clone()),
                            )
                            .children(self.shield(theme, cx))
                            .capture_key_down(cx.listener(
                                |this, event: &KeyDownEvent, window, cx| {
                                    if event.keystroke.key == "escape" && this.dismiss_shield(cx) {
                                        cx.stop_propagation();
                                    } else if event.keystroke.key == "escape" {
                                        this.address_invalid = false;
                                        this.restore_address(cx);
                                        if this.page_ready() {
                                            window.focus(&this.focus);
                                        }
                                        cx.stop_propagation();
                                    }
                                },
                            )),
                    )
                    .children(self.address_invalid.then(|| {
                        gpui::deferred(
                            div()
                                .absolute()
                                .top(px(34.))
                                .left_0()
                                .w_full()
                                .px(px(11.))
                                .py(px(4.))
                                .bg(theme.content)
                                .text_size(px(12.))
                                .text_color(theme.danger)
                                .child(ADDRESS_INVALID),
                        )
                    })),
            )
            .children(self.agent_using().then(|| {
                // One quiet line while the agent works; nothing while it is idle.
                div()
                    .flex_none()
                    .min_w_0()
                    .ml(px(4.))
                    .mr(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.))
                    .line_height(px(15.4))
                    .text_color(theme.secondary)
                    .child(crate::motion::pulse_dot(
                        "browser-busy",
                        theme.accent,
                        theme.motion,
                    ))
                    .child(div().min_w_0().single_line().child("An agent is using it"))
            }))
            .child(self.preferences(theme, cx));
        let body = if self.held_elsewhere() {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .text_color(theme.secondary)
                .child("Another Kanto window is using this browser.")
                .child(
                    div()
                        .id("browser-use-here")
                        .hover(move |s| s.bg(theme.hover))
                        .active(move |s| s.bg(theme.hover))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme.line)
                        .bg(theme.raised)
                        .cursor_pointer()
                        .child("Use here")
                        .on_click(cx.listener(|this, _, _, cx| this.take_control(cx))),
                )
                .into_any_element()
        } else if self.shows_page() {
            // Nothing ever covers or dims the page: the last picture stays until the next
            // one replaces it, and with none yet the page area is plain.
            let bounds = self.bounds.clone();
            let input = cx.entity();
            let focus = self.focus.clone();
            let mut page = div()
                .id("browser-page")
                .relative()
                .flex_1()
                .min_h_0()
                .track_focus(&self.focus)
                .child(self.picture.clone())
                .child(
                    canvas(
                        move |rect, _, _| bounds.set(Some(rect)),
                        move |rect, _, window, cx| {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(rect, input.clone()),
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .when(!self.composition.is_empty(), |page| {
                    page.child(
                        div()
                            .absolute()
                            .bottom(px(8.))
                            .left(px(8.))
                            .px(px(8.))
                            .py(px(4.))
                            .bg(theme.raised)
                            .text_color(theme.text)
                            .child(self.composition.clone()),
                    )
                })
                .children(self.selection_controls(theme, cx))
                .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.page_mouse_down(event, window, cx)
                }))
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                    // A drag keeps going past the picture's edge, as in a browser.
                    let dragging = this.live_buttons != 0;
                    if let Some((x, y)) = this.page_spot(event.position, dragging) {
                        this.send_live(BrowserInputEvent::Move { x, y });
                    }
                }))
                .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                    if !this.page_ready() {
                        return;
                    }
                    let (dx, dy) = wheel_step(event.delta, event.modifiers.shift);
                    if dx == 0. && dy == 0. {
                        return;
                    }
                    let Some(at) = this.page_spot(event.position, false) else {
                        return;
                    };
                    // Each wheel event goes to the display's own pointer as it comes, as
                    // the pixel pan the web viewer sends; the page scrolls itself and the
                    // next picture shows it.
                    if !this.send_live(live_input::pan(at, dx, dy)) {
                        live_fallback("wheel");
                        this.page_input(
                            BrowserCommand::Wheel {
                                dx: dx as i64,
                                dy: dy as i64,
                            },
                            cx,
                        );
                    }
                }))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.page_key(event, window.modifiers(), window.capslock().on, cx)
                }))
                .on_key_up(
                    cx.listener(|this, event: &KeyUpEvent, _, cx| this.page_key_up(event, cx)),
                )
                .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, _| {
                    this.sync_modifiers(event.modifiers)
                }));
            // A press ends where it is let go, on the page or off it.
            for button in MouseButton::all() {
                page = page
                    .on_mouse_up(
                        button,
                        cx.listener(|this, event: &MouseUpEvent, _, cx| {
                            this.live_release(event, cx)
                        }),
                    )
                    .on_mouse_up_out(
                        button,
                        cx.listener(|this, event: &MouseUpEvent, _, cx| {
                            this.live_release(event, cx)
                        }),
                    );
            }
            page.into_any_element()
        } else {
            let mut tiles = div()
                .flex_1()
                .min_h_0()
                .pt(px(50.))
                .flex()
                .justify_center()
                .items_start()
                .gap(px(4.));
            for (index, (label, url)) in [
                ("Google", "https://www.google.com"),
                ("Wikipedia", "https://en.wikipedia.org"),
                ("GitHub", "https://github.com"),
                ("YouTube", "https://www.youtube.com"),
            ]
            .into_iter()
            .enumerate()
            {
                tiles = tiles.child(
                    div()
                        .id(("browser-shortcut", index))
                        .w(px(76.))
                        .pt(px(9.))
                        .pb(px(7.))
                        .rounded(px(9.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.hover))
                        .child(
                            div()
                                .size(px(40.))
                                .rounded_full()
                                .bg(theme.content)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(shortcut_icon(index, theme)),
                        )
                        .child(
                            div()
                                .text_size(px(10.8))
                                .text_color(theme.secondary)
                                .child(label),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            if this.navigate(url.into(), cx) && this.page_ready() {
                                window.focus(&this.focus);
                            }
                        })),
                );
            }
            tiles.into_any_element()
        };
        let bounds = self.bounds.clone();
        let browser = cx.weak_entity();
        div()
            .size_full()
            .bg(theme.bg)
            .text_size(px(13.))
            .flex()
            .flex_col()
            .child(toolbar)
            .children(self.takeover_bar(theme, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(body)
                    .child(
                        canvas(
                            move |rect, window, cx| {
                                bounds.set(Some(rect));
                                let browser = browser.clone();
                                let scale = window.scale_factor() as f64;
                                cx.defer(move |cx| {
                                    browser
                                        .update(cx, |browser, cx| {
                                            browser.measure_viewport(rect, scale, cx);
                                        })
                                        .ok();
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
    }
}

/// One GPUI wheel event as the page pixels the web viewer sends for the same wheel or
/// touchpad; see [`live_input::desktop_scroll`]. `shift` is whether Shift was held.
fn wheel_step(delta: ScrollDelta, shift: bool) -> (f64, f64) {
    let delta = match delta {
        ScrollDelta::Lines(lines) => DesktopScroll::Lines {
            x: f64::from(lines.x),
            y: f64::from(lines.y),
        },
        ScrollDelta::Pixels(pixels) => DesktopScroll::Pixels {
            x: f64::from(f32::from(pixels.x)),
            y: f64::from(f32::from(pixels.y)),
        },
    };
    live_input::desktop_scroll(delta, shift, System::current())
}

/// Characters of committed text typed on the live channel at most; longer text goes as
/// one command.
const MAX_LIVE_TEXT: usize = 32;

/// The DOM button number of a pointer button.
fn dom_button(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Navigate(NavigationDirection::Back) => 3,
        MouseButton::Navigate(NavigationDirection::Forward) => 4,
    }
}

/// The DOM code and key a keystroke is on the display's US keyboard, given whether Shift
/// and Caps Lock are on; see [`live_input::desktop_key`].
fn live_key(key: &Keystroke, shift: bool, capslock: bool) -> Option<(String, String)> {
    live_input::desktop_key(&key.key, key.key_char.as_deref(), shift, capslock)
}

/// The DOM code of a key let go, to find the key sent down for it.
fn key_code(key: &Keystroke) -> Option<String> {
    live_input::desktop_key_code(&key.key, key.key_char.as_deref())
}

/// Notes page input sent as a command because the live channel could not take it.
fn live_fallback(input: &str) {
    eprintln!("browser: {input} went as a command, not on the live channel");
}

/// Page input leaves the same editable shortcuts with the app as the web viewer.
pub(super) fn app_key(event: &KeyDownEvent) -> bool {
    crate::settings::resolve_shortcut(
        event,
        kanto_frontend_shared::commands::shortcuts::ShortcutContext {
            editable: true,
            ..Default::default()
        },
    ) != kanto_frontend_shared::commands::shortcut_bindings::Resolution::Pass
}

async fn wait_for_stream(
    mut ready: tokio::sync::watch::Receiver<Option<u64>>,
    session: Option<u64>,
) -> bool {
    let started = ready
        .wait_for(Option::is_some)
        .await
        .ok()
        .and_then(|started| *started);
    started.is_some() && (session.is_none() || session == started) && ready.has_changed().is_ok()
}

async fn send_input(
    connection: &NativeConnection,
    profile: String,
    lease: BrowserInputLease,
    command: BrowserCommand,
    failure: BrowserAction,
) -> Result<BrowserSessionView, BrowserAction> {
    match connection
        .browser_session(BrowserSessionRequest {
            profile,
            action: BrowserSessionAction::Input { lease, command },
        })
        .await
    {
        Ok(Ok(view)) => Ok(view),
        Err(ClientError::InvalidRequest) | Ok(Err(BrowserError::InvalidRequest)) => {
            Err(BrowserAction::InvalidInput)
        }
        _ => Err(failure),
    }
}

fn navigates(command: &BrowserCommand) -> bool {
    matches!(
        command,
        BrowserCommand::Navigate { .. } | BrowserCommand::NewTab { url: Some(_) }
    ) || matches!(command, BrowserCommand::Press { key } if matches!(key.as_str(), "F5" | "Alt+ArrowLeft" | "Alt+ArrowRight"))
}

const MAX_ICON_BYTES: usize = 48 * 1024;
const MAX_PICTURE_PIXELS: u32 = 24 * 1024 * 1024;

/// A page's site as the toast names it: its host without `www.`, or the address as it is.
/// A blank page has none.
fn site_name(url: &str) -> Option<String> {
    if url.is_empty() || url == "about:blank" {
        return None;
    }
    Some(
        url::Url::parse(url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_owned))
            .map(|host| host.strip_prefix("www.").unwrap_or(&host).to_owned())
            .unwrap_or_else(|| url.to_owned()),
    )
}

fn site_icon(source: &str) -> Option<gpui::ImageSource> {
    let (header, data) = source.split_once(',')?;
    if data.len() > MAX_ICON_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let bytes = STANDARD.decode(data).ok()?;
    let format = match header {
        "data:image/png;base64" => ImageFormat::Png,
        "data:image/jpeg;base64" => ImageFormat::Jpeg,
        "data:image/webp;base64" => ImageFormat::Webp,
        "data:image/gif;base64" => ImageFormat::Gif,
        "data:image/x-icon;base64" | "data:image/vnd.microsoft.icon;base64" => {
            let decoder = image::codecs::ico::IcoDecoder::new(Cursor::new(bytes)).ok()?;
            let (width, height) = decoder.dimensions();
            if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
                return None;
            }
            return Some(Arc::new(render_image(decoder)?).into());
        }
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes)).into())
}

/// What the stream reader made of a picture event.
enum Decoded {
    Picture(RenderImage, FrameSize),
    Layers(layers::LayerPicture),
}

/// What the stream reader hands the view.
enum StreamItem {
    /// An event, whether it came while watching, and the picture made from it.
    Event(bool, BrowserStreamEvent, Option<Decoded>),
    /// The decoder has a newest live picture to take.
    Picture,
    /// The decoder needs a key picture the runtime won't send by itself.
    WantKey,
    /// The reader stopped.
    End,
}

/// The reader's sender, which says the stream ended however the reader stops.
struct EndOfStream(futures_channel::mpsc::UnboundedSender<StreamItem>);

impl EndOfStream {
    fn send(&self, item: StreamItem) -> bool {
        self.0.unbounded_send(item).is_ok()
    }
}

impl Drop for EndOfStream {
    fn drop(&mut self) {
        let _ = self.0.unbounded_send(StreamItem::End);
    }
}

/// Queues a live part to decode. While the browser is not playing every part still
/// decodes, for the pictures after it, but none shows.
fn decode_part(decoder: &Pipeline, mut event: BrowserStreamEvent, playing: bool) {
    if let BrowserStreamEvent::Video {
        hidden, encoder, ..
    } = &mut event
    {
        *hidden |= !playing;
        if let Some(encoder) = encoder {
            app_trace::encoder(encoder);
        }
    }
    decoder.push(event);
}

/// Frees a layer picture's images from the sprite atlas.
fn drop_layers(picture: &mut BrowserPicture, cx: &mut Context<BrowserPicture>) {
    if let Some(old) = picture.layers.take() {
        for image in old.images.into_values() {
            cx.drop_image(image, None);
        }
    }
}

fn decode_picture(data: &str, viewport: (u32, u32)) -> Option<(RenderImage, FrameSize)> {
    let (width, height) = viewport;
    if !(1..=MAX_VIEWPORT_WIDTH).contains(&width) || !(1..=MAX_VIEWPORT_HEIGHT).contains(&height) {
        return None;
    }
    let bytes = STANDARD.decode(data).ok()?;
    let decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes)).ok()?;
    let (pixel_width, pixel_height) = decoder.dimensions();
    // The runtime reports CSS pixels alongside a JPEG at up to 4x device scale.
    // Allow a pixel of rounding in either direction, including at 1x.
    if capture_frame_trace() {
        eprintln!(
            "browser-frame: JPEG pixels={pixel_width}x{pixel_height} viewport={width}x{height}"
        );
    }
    if pixel_width == 0
        || pixel_height == 0
        || !(width - 1..=width * 4 + 1).contains(&pixel_width)
        || !(height - 1..=height * 4 + 1).contains(&pixel_height)
        || pixel_width > MAX_FRAME_DIMENSION
        || pixel_height > MAX_FRAME_DIMENSION
        || pixel_width * pixel_height > MAX_PICTURE_PIXELS
        || (pixel_width * height).abs_diff(pixel_height * width) > width + height
    {
        return None;
    }
    let size = FrameSize {
        viewport,
        pixels: (pixel_width, pixel_height),
    };
    Some((render_image(decoder)?, size))
}

fn render_image(decoder: impl ImageDecoder) -> Option<RenderImage> {
    Some(RenderImage::new([image::Frame::new(bgra(decoder)?)]))
}

/// Decodes a picture into the BGRA pixels GPUI draws.
pub(super) fn bgra(decoder: impl ImageDecoder) -> Option<image::RgbaImage> {
    let mut pixels = image::DynamicImage::from_decoder(decoder)
        .ok()?
        .into_rgba8();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2); // GPUI uses BGRA.
    }
    Some(pixels)
}

fn shortcut_icon(index: usize, theme: Theme) -> AnyElement {
    let mark = match index {
        0 => icons::icon(icons::SEARCH, px(15.), gpui::rgb(0x006ac3).into()).into_any_element(),
        1 => div()
            .text_color(gpui::rgb(0x111111))
            .text_size(px(16.))
            .font_family("serif")
            .child("W")
            .into_any_element(),
        2 => icons::icon(icons::GITHUB, px(18.), gpui::rgb(0x111111).into()).into_any_element(),
        _ => icons::icon(icons::YOUTUBE, px(18.), gpui::rgb(0xff0033).into()).into_any_element(),
    };
    div()
        .size(px(20.))
        .rounded(px(4.))
        .bg(gpui::rgb(0xffffff))
        .flex()
        .items_center()
        .justify_center()
        .text_color(theme.text)
        .child(mark)
        .into_any_element()
}

/// Sound parts waiting for the speaker; past this the oldest sound is behind the picture
/// and new parts are dropped.
const SOUND_QUEUE: usize = 16;

async fn play_audio_stream(mut samples: tokio::sync::mpsc::Receiver<String>) {
    let (parts, played) = std::sync::mpsc::sync_channel(SOUND_QUEUE);
    let speaker = std::thread::Builder::new()
        .name("browser-sound".into())
        .spawn(move || play_sound(played));
    if speaker.is_err() {
        return;
    }
    while let Some(data) = samples.recv().await {
        let Some(part) = sound_part(&data) else {
            continue;
        };
        if let Err(std::sync::mpsc::TrySendError::Disconnected(_)) = parts.try_send(part) {
            return;
        }
    }
}

/// The runtime streams 48 kHz stereo 16-bit PCM as base64.
fn sound_part(data: &str) -> Option<Vec<u8>> {
    if data.len() > MAX_SOUND_DATA {
        return None;
    }
    STANDARD
        .decode(data)
        .ok()
        .filter(|bytes| bytes.len() % 4 == 0)
}

/// Plays on the desktop's PulseAudio server, which PipeWire serves too. An output that
/// fails is opened again a second later; until then sound is dropped.
#[cfg(target_os = "linux")]
fn play_sound(parts: std::sync::mpsc::Receiver<Vec<u8>>) {
    use libpulse_binding::{
        def::BufferAttr,
        sample::{Format, Spec},
        stream::Direction,
    };
    use libpulse_simple_binding::Simple;
    use std::time::Instant;

    let spec = Spec {
        format: Format::S16le,
        rate: 48_000,
        channels: 2,
    };
    // About 60 ms in the server's buffer keeps sound with the picture.
    let buffer = BufferAttr {
        maxlength: u32::MAX,
        tlength: 48_000 * 4 * 60 / 1000,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize: u32::MAX,
    };
    let mut output: Option<Simple> = None;
    let mut retry = Instant::now();
    while let Ok(part) = parts.recv() {
        if output.is_none() && Instant::now() >= retry {
            output = Simple::new(
                None,
                "Kanto",
                Direction::Playback,
                None,
                "Browser",
                &spec,
                None,
                Some(&buffer),
            )
            .ok();
            if output.is_none() {
                retry = Instant::now() + Duration::from_secs(1);
            }
        }
        if output
            .as_ref()
            .is_some_and(|speaker| speaker.write(&part).is_err())
        {
            output = None;
            retry = Instant::now() + Duration::from_secs(1);
        }
    }
}

/// Windows and macOS have no live browser sound yet.
#[cfg(not(target_os = "linux"))]
fn play_sound(parts: std::sync::mpsc::Receiver<Vec<u8>>) {
    while parts.recv().is_ok() {}
}

impl EntityInputHandler for BrowserView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        *actual = Some(0..self.composition.encode_utf16().count());
        Some(self.composition.clone())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composition.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composition.is_empty()).then(|| 0..self.composition.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composition.clear();
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composition.clear();
        if !text.is_empty() && self.page_ready() && !self.type_live(text) {
            live_fallback("text");
            self.page_input(BrowserCommand::Type { text: text.into() }, cx);
        }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page_ready() {
            self.composition = text.into();
            cx.notify();
        }
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.bounds.get()
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The bar's line while a takeover request waits: the bot's name, else "An agent".
fn waiting_words(bot: Option<&str>) -> String {
    format!("{} is waiting for you", bot.unwrap_or("An agent"))
}

fn surface_tab(tabs: &[BrowserTab], id: Option<u32>) -> Option<&BrowserTab> {
    tabs.iter().find(|tab| Some(tab.id) == id)
}

fn resolve_address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_URL {
        return None;
    }
    if let Some((scheme, rest)) = text.split_once(':') {
        match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" => {
                if !rest.starts_with("//") {
                    return None;
                }
                let url = url::Url::parse(text).ok()?;
                return (url.has_host() && url.as_str().len() <= MAX_URL)
                    .then(|| format!("{}:{rest}", url.scheme()));
            }
            "about" | "blob" | "chrome" | "chrome-extension" | "data" | "file" | "ftp" | "ftps"
            | "javascript" | "mailto" | "tel" | "view-source" | "ws" | "wss" => {
                return None;
            }
            _ => {}
        }
        if rest.starts_with("//")
            && scheme.starts_with(|ch: char| ch.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
        {
            return None;
        }
    }

    let authority = text.split(['/', '?', '#']).next()?;
    let (host, port) = authority
        .split_once(':')
        .map_or((authority, None), |(host, port)| (host, Some(port)));
    let local = host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("localhost.")
        || host.parse::<std::net::Ipv4Addr>().is_ok()
        || (authority.starts_with('[') && port.is_some());
    let looks_like_host = local
        || (port.is_none() && host.contains('.'))
        || port.is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    let has_spaces = text.contains(char::is_whitespace);
    if looks_like_host && !has_spaces {
        let url = url::Url::parse(&format!("http://{text}")).ok()?;
        if !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let scheme = match url.host()? {
            url::Host::Domain(host) if !local && host.contains('.') => "https",
            _ => "http",
        };
        let address = format!("{scheme}://{text}");
        return (address.len() <= MAX_URL).then_some(address);
    }
    if local {
        return None;
    }
    let query: String = text
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect();
    let address = format!("https://www.google.com/search?q={query}");
    (address.len() <= MAX_URL).then_some(address)
}

pub(super) fn page_point(
    bounds: Bounds<Pixels>,
    size: FrameSize,
    point: Point<Pixels>,
) -> Option<(f64, f64)> {
    page_fraction(bounds, size, point, false).map(|(x, y)| {
        (
            x * f64::from(size.viewport.0),
            y * f64::from(size.viewport.1),
        )
    })
}

/// Where a point falls on the letterboxed picture, as fractions of it. `clamp` keeps a
/// point outside the picture on its nearest edge instead of dropping it.
fn page_fraction(
    bounds: Bounds<Pixels>,
    size: FrameSize,
    point: Point<Pixels>,
    clamp: bool,
) -> Option<(f64, f64)> {
    let value = |pixels: Pixels| f64::from(f32::from(pixels));
    let area = (
        value(bounds.origin.x),
        value(bounds.origin.y),
        value(bounds.size.width),
        value(bounds.size.height),
    );
    let picture = (f64::from(size.pixels.0), f64::from(size.pixels.1));
    let point = (value(point.x), value(point.y));
    live_input::picture_point(point, area, picture, Fit::Contain, clamp)
}

mod app_trace;
#[cfg(test)]
mod connection_tests;
mod layers;
pub(crate) mod shield;
mod surfaces;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_waiting_line_names_the_bot_that_asked() {
        assert_eq!(waiting_words(Some("Juno")), "Juno is waiting for you");
        assert_eq!(waiting_words(None), "An agent is waiting for you");
    }

    #[gpui::test]
    fn focusing_the_address_selects_the_whole_url(cx: &mut gpui::TestAppContext) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
        let window = cx.add_window(|_, cx| {
            BrowserView::new(
                Session {
                    machine: None,
                    connection: kanto_client::http::HttpConnection::new(
                        "http://localhost:9",
                        "test-token",
                    )
                    .unwrap()
                    .into(),
                    runtime_id: "test-runtime".into(),
                },
                cx,
            )
        });
        window
            .update(cx, |browser, window, cx| {
                let url = "https://example.org/日本語";
                browser
                    .address
                    .update(cx, |input, cx| input.set_text(url, cx));
                browser.focus_address(window, cx);
                assert!(browser.address.focus_handle(cx).is_focused(window));
                let selected = browser.address.update(cx, |input, cx| {
                    input.selected_text_range(false, window, cx).unwrap().range
                });
                assert_eq!(selected, 0..url.encode_utf16().count());
                browser.restore_address(cx);
                assert_eq!(browser.address.read(cx).text(), "");
                assert!(!browser.address_editing);
            })
            .unwrap();
    }

    #[gpui::test]
    fn rejected_control_keeps_the_other_windows_control(cx: &mut gpui::TestAppContext) {
        cx.update(crate::toast::install);
        let browser = cx.new(|cx| BrowserView::new(session(), cx));
        browser.update(cx, |browser, cx| {
            let mut prior = view(Some(BrowserInputLease([2; 16])));
            prior.input_owner = BrowserInputOwner::Person;
            browser.accept_view(prior.clone(), cx);
            browser.control_finished(Err("raw control refusal".into()), cx);
            assert_eq!(browser.view, Some(prior));
            assert!(browser.held_elsewhere());
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't take control.")
            );
        });
    }

    #[gpui::test]
    fn the_agent_at_work_shows_and_a_held_browser_can_be_handed_back(
        cx: &mut gpui::TestAppContext,
    ) {
        let browser = cx.new(|cx| BrowserView::new(session(), cx));
        browser.update(cx, |browser, cx| {
            let lease = BrowserInputLease([3; 16]);
            let mut current = view(Some(lease));
            current.agent_busy = true;
            browser.accept_view(current.clone(), cx);
            assert!(
                browser.agent_using(),
                "an agent that only watches still says so"
            );
            assert!(!browser.holds_for_agent(), "the lease is another window's");
            browser.controls.borrow_mut().insert(
                browser.profile.clone(),
                TakenControl {
                    session: 7,
                    revision: 1,
                    lease,
                },
            );
            assert!(
                !browser.holds_for_agent(),
                "a watching agent has nothing to take back"
            );
            current.agent_grant = BrowserGrant::Full;
            current.revision = 2;
            browser.accept_view(current.clone(), cx);
            assert!(browser.holds_for_agent());
            current.agent_grant = BrowserGrant::None;
            current.revision = 3;
            browser.accept_view(current.clone(), cx);
            assert!(
                !browser.agent_using(),
                "an agent with no access is never shown"
            );
            current.agent_grant = BrowserGrant::Full;
            current.agent_busy = false;
            current.revision = 4;
            browser.accept_view(current, cx);
            assert!(
                !browser.agent_using(),
                "nothing shows while the agent is idle"
            );
            assert_eq!(
                BrowserAction::HandBack.message(),
                "Couldn't hand the browser back."
            );
        });
    }

    #[test]
    fn the_hand_back_toast_names_the_site_without_www() {
        assert_eq!(
            site_name("https://www.github.com/login").as_deref(),
            Some("github.com")
        );
        assert_eq!(
            site_name("http://localhost:8080/").as_deref(),
            Some("localhost")
        );
        assert_eq!(site_name("not a url").as_deref(), Some("not a url"));
        assert_eq!(site_name("about:blank"), None);
        assert_eq!(site_name(""), None);
    }

    #[gpui::test]
    fn rejected_grant_keeps_the_saved_permission(cx: &mut gpui::TestAppContext) {
        cx.update(crate::toast::install);
        let browser = cx.new(|cx| BrowserView::new(session(), cx));
        browser.update(cx, |browser, cx| {
            let mut prior = view(None);
            prior.agent_grant = BrowserGrant::ReadOnly;
            browser.accept_view(prior.clone(), cx);
            browser.grant_finished(Err("raw save refusal".into()), cx);
            assert_eq!(browser.view, Some(prior));
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't change agent access.")
            );
        });
    }

    fn session() -> Session {
        Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test-token")
                .unwrap()
                .into(),
            runtime_id: "test-runtime".into(),
        }
    }

    pub(super) fn view(lease: Option<BrowserInputLease>) -> BrowserSessionView {
        serde_json::from_value(serde_json::json!({
            "profile": "sandbox", "session": 7, "revision": 1, "phase": "running", "detail": null,
            "agent_grant": "read_only", "input_owner": if lease.is_some() { "person" } else { "agent" }, "input_lease": lease,
            "file_chooser": null, "url": "about:blank", "title": "", "tabs": [],
            "viewport_width": 1280, "viewport_height": 800
        })).unwrap()
    }

    #[gpui::test]
    fn another_windows_lease_is_not_ours_but_tabs_share_this_windows_control(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        let controls = Controls::default();
        let lease = BrowserInputLease([1; 16]);
        let browser = cx
            .new(|cx| BrowserView::with_profile(session(), "sandbox".into(), controls.clone(), cx));
        browser.update(cx, |browser, cx| {
            browser.activate(cx);
            browser.accept_view(view(Some(lease)), cx);
            assert!(browser.held_elsewhere());
            assert!(browser.accept_take(&view(Some(lease))));
            assert!(!browser.held_elsewhere());
            let mut taken = view(Some(BrowserInputLease([2; 16])));
            taken.revision = 2;
            browser.accept_view(taken, cx);
            assert!(browser.held_elsewhere());
            assert!(!browser.accept_take(&view(Some(lease))));
            browser.accept_view(view(Some(lease)), cx);
            assert!(
                browser.held_elsewhere(),
                "an older reply cannot return control"
            );
        });
    }

    #[gpui::test]
    fn page_keys_leave_app_shortcuts_local_and_preserve_browser_input(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        let browser = cx.new(|cx| BrowserView::new(session(), cx));
        browser.update(cx, |browser, cx| {
            browser.tab = Some(1);
            let mut view = view(None);
            view.tabs.push(example_tab());
            browser.accept_view(view, cx);
            browser.picture_live = true;
            browser.busy = true;
            let key = |value| KeyDownEvent {
                keystroke: gpui::Keystroke::parse(value).unwrap(),
                is_held: false,
            };
            for value in [
                "ctrl-h",
                "ctrl-j",
                "ctrl-k",
                "ctrl-l",
                "ctrl-space",
                "ctrl-t",
                "ctrl-shift-p",
            ] {
                browser.page_key(&key(value), key(value).keystroke.modifiers, false, cx);
            }
            assert!(browser.inputs.is_empty());
            browser.page_key(&key("ctrl-a"), key("ctrl-a").keystroke.modifiers, false, cx);
            browser.page_key(
                &key("alt-left"),
                key("alt-left").keystroke.modifiers,
                false,
                cx,
            );
            browser.page_key(&key("f5"), key("f5").keystroke.modifiers, false, cx);
            browser.page_key(&key("tab"), key("tab").keystroke.modifiers, false, cx);
            browser.page_key(
                &key("shift-tab"),
                key("shift-tab").keystroke.modifiers,
                false,
                cx,
            );
            assert_eq!(
                browser
                    .inputs
                    .drain(..)
                    .map(|input| input.command)
                    .collect::<Vec<_>>(),
                vec![
                    BrowserCommand::Press {
                        key: "Control+a".into()
                    },
                    BrowserCommand::Press {
                        key: "Alt+ArrowLeft".into()
                    },
                    BrowserCommand::Press { key: "F5".into() },
                    BrowserCommand::Press { key: "Tab".into() },
                    BrowserCommand::Press {
                        key: "Shift+Tab".into()
                    },
                ]
            );
        });
    }

    /// GPUI keystrokes reach the shared US key rules with their name and typed text; the
    /// rules themselves are pinned in kanto-live.
    #[test]
    fn keystrokes_and_buttons_map_through_the_shared_rules() {
        let key = |value: &str| gpui::Keystroke::parse(value).unwrap();
        let typed = |text: &str| gpui::Keystroke {
            modifiers: Modifiers::default(),
            key: text.into(),
            key_char: Some(text.into()),
        };
        let pair = |code: &str, key: &str| Some((code.to_owned(), key.to_owned()));
        // Under Ctrl the keystroke types nothing: its name gives the key.
        assert_eq!(live_key(&key("ctrl-a"), false, false), pair("KeyA", "a"));
        assert_eq!(live_key(&key("shift-a"), true, false), pair("KeyA", "A"));
        assert_eq!(live_key(&key("f5"), false, false), pair("F5", "F5"));
        assert_eq!(live_key(&typed("!"), true, false), pair("Digit1", "!"));
        assert_eq!(live_key(&typed("é"), false, false), None);
        assert_eq!(key_code(&typed("!")), Some("Digit1".into()));
        assert_eq!(key_code(&key("shift-a")), Some("KeyA".into()));
        assert_eq!(dom_button(MouseButton::Right), 2);
        assert_eq!(
            dom_button(MouseButton::Navigate(NavigationDirection::Forward)),
            4
        );
    }

    /// GPUI's wheel lines and touchpad pixels reach the shared scroll rules as they are:
    /// on Wayland a notch down is 3 lines and Chromium gives the page 120 px, a notch held
    /// with Shift comes sideways and still goes down, and 6 px of touchpad are 24 px.
    #[cfg(target_os = "linux")]
    #[test]
    fn gpui_wheels_and_touchpads_map_through_the_shared_rules() {
        let notch_down = ScrollDelta::Lines(gpui::point(0., -3.));
        assert_eq!(wheel_step(notch_down, false), (0., 120.));
        let shift_down = ScrollDelta::Lines(gpui::point(-3., 0.));
        assert_eq!(wheel_step(shift_down, true), (0., 120.));
        let pan = ScrollDelta::Pixels(gpui::point(px(0.), px(-6.)));
        assert_eq!(wheel_step(pan, false), (0., 24.));
    }

    #[gpui::test]
    fn a_page_that_starts_loading_keeps_its_picture_and_input(cx: &mut gpui::TestAppContext) {
        let browser = cx.new(|cx| BrowserView::new(session(), cx));
        browser.update(cx, |browser, cx| {
            let mut view = view(None);
            view.tabs.push(example_tab());
            view.created_tab = Some(1);
            browser.accept_view(view.clone(), cx);
            browser.frame_size = Some(FrameSize {
                viewport: (600, 400),
                pixels: (600, 400),
            });
            browser.picture_live = true;
            browser.picture_site = site_name("https://example.org");
            assert!(browser.page_ready() && browser.shows_page());

            // Busy flips while the page loads lazy parts or scrolls: nothing changes on screen.
            view.revision += 1;
            view.tabs[0].loading = true;
            browser.accept_view(view.clone(), cx);
            assert!(browser.picture_live && browser.page_ready() && browser.loading());

            // A new address keeps the old picture while the next page loads.
            view.revision += 1;
            view.tabs[0].url = "https://other.example.net/".into();
            browser.accept_view(view.clone(), cx);
            assert!(browser.frame_size.is_some() && browser.page_ready());

            // Once it has loaded on another site, the old site's picture is gone.
            view.revision += 1;
            view.tabs[0].loading = false;
            browser.accept_view(view, cx);
            assert!(browser.frame_size.is_none() && browser.shows_page());
        });
    }

    #[test]
    fn only_navigation_starts_loading() {
        for key in ["F5", "Alt+ArrowLeft", "Alt+ArrowRight"] {
            assert!(navigates(&BrowserCommand::Press { key: key.into() }));
        }
        assert!(navigates(&BrowserCommand::Navigate {
            url: "https://example.org".into(),
            target: None,
        }));
        assert!(!navigates(&BrowserCommand::Type {
            text: "draft".into()
        }));
        assert!(!navigates(&BrowserCommand::SelectTab { tab: 1 }));
    }

    fn example_tab() -> BrowserTab {
        BrowserTab {
            id: 1,
            url: "https://example.org".into(),
            title: "First".into(),
            active: true,
            can_go_back: None,
            can_go_forward: None,
            opener: None,
            loading: false,
            audible: false,
            muted: false,
            icon: None,
        }
    }

    #[gpui::test]
    fn a_restarted_session_clears_the_old_tab_binding(cx: &mut gpui::TestAppContext) {
        let browser = cx.new(|cx| BrowserView::new(session(), cx));
        browser.update(cx, |browser, cx| {
            let mut initial = view(None);
            initial.tabs.push(example_tab());
            initial.created_tab = Some(1);
            browser.accept_view(initial.clone(), cx);
            assert_eq!(browser.tab, Some(1));
            assert_eq!(browser.address.read(cx).text(), "https://example.org");
            browser.frame_size = Some(FrameSize {
                viewport: (600, 400),
                pixels: (600, 400),
            });
            assert!(browser.page_ready());

            initial.session += 1;
            initial.created_tab = None;
            browser.accept_view(initial, cx);
            assert_eq!(browser.tab, None, "tab IDs can be reused across sessions");
            assert_eq!(browser.address.read(cx).text(), "");
            assert!(browser.frame_size.is_none());
            assert!(!browser.page_ready());
        });
    }

    #[test]
    fn browser_surfaces_keep_their_own_page_when_another_tab_is_active() {
        let tabs = vec![
            BrowserTab {
                active: false,
                ..example_tab()
            },
            BrowserTab {
                id: 2,
                url: "https://example.com".into(),
                title: "Second".into(),
                active: true,
                can_go_back: None,
                can_go_forward: None,
                opener: None,
                loading: false,
                audible: false,
                muted: false,
                icon: None,
            },
        ];
        assert_eq!(surface_tab(&tabs, Some(1)).unwrap().title, "First");
        assert_eq!(
            surface_tab(&tabs, Some(2)).unwrap().url,
            "https://example.com"
        );
        assert!(surface_tab(&tabs, None).is_none());
        assert!(surface_tab(&tabs, Some(3)).is_none());
    }

    #[test]
    fn addresses_and_searches_are_resolved_without_changing_explicit_urls() {
        assert_eq!(
            resolve_address(" https://example.org/a?q=b "),
            Some("https://example.org/a?q=b".into())
        );
        assert_eq!(
            resolve_address("example.org"),
            Some("https://example.org".into())
        );
        assert_eq!(
            resolve_address("a & b"),
            Some("https://www.google.com/search?q=a%20%26%20b".into())
        );
        assert_eq!(
            resolve_address("Error: connection reset"),
            Some("https://www.google.com/search?q=Error%3A%20connection%20reset".into())
        );
        assert_eq!(
            resolve_address("error:timeout"),
            Some("https://www.google.com/search?q=error%3Atimeout".into())
        );
        assert_eq!(
            resolve_address("std.io: timeout"),
            Some("https://www.google.com/search?q=std.io%3A%20timeout".into())
        );
        assert_eq!(resolve_address(" "), None);
        assert_eq!(
            resolve_address("localhost:3000"),
            Some("http://localhost:3000".into())
        );
        assert_eq!(
            resolve_address("127.0.0.1:8080/a"),
            Some("http://127.0.0.1:8080/a".into())
        );
        assert_eq!(
            resolve_address("HTTPS://example.org/a"),
            Some("https://example.org/a".into())
        );
        assert_eq!(
            resolve_address("LOCALHOST:3000"),
            Some("http://LOCALHOST:3000".into())
        );
        assert_eq!(resolve_address("file:///etc/passwd"), None);
        assert_eq!(resolve_address("MAILTO:person@example.org"), None);
        assert_eq!(
            resolve_address("日本語"),
            Some("https://www.google.com/search?q=%E6%97%A5%E6%9C%AC%E8%AA%9E".into())
        );
    }
    #[test]
    fn page_input_excludes_letterboxing_and_maps_to_frame_pixels() {
        let rect = Bounds {
            origin: gpui::point(gpui::px(0.), gpui::px(0.)),
            size: gpui::size(gpui::px(600.), gpui::px(400.)),
        };
        let size = FrameSize {
            viewport: (600, 200),
            pixels: (1200, 400),
        };
        assert_eq!(
            page_point(rect, size, gpui::point(gpui::px(300.), gpui::px(200.))),
            Some((300., 100.))
        );
        assert_eq!(
            page_point(rect, size, gpui::point(gpui::px(300.), gpui::px(50.))),
            None
        );
    }
}

#[cfg(test)]
mod quote_tests {
    use super::*;

    #[test]
    fn browser_quote_preserves_selection_on_failure_but_clears_on_success() {
        let mut selection = PageSelection {
            available: true,
            pending: true,
            ..Default::default()
        };
        assert!(selection.available && selection.pending);
        assert_eq!(
            selection.complete(Err(QUOTE_FAILURE)),
            Err("Couldn't add to chat.")
        );
        assert!(selection.available && !selection.pending);

        selection.pending = true;
        assert_eq!(
            selection.complete(Ok(Some("  From the page\n".into()))),
            Ok("  From the page\n".to_owned())
        );
        assert!(!selection.available && !selection.pending);
        assert_eq!(selection.complete(Ok(None)), Err("Select some text first."));
    }
}
