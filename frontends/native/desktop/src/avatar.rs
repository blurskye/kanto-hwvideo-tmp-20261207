//! A bot's avatar, as the crisp mock's `BotAvatar`: its picture, else the plush face its seed
//! draws (`kanto_frontend_shared::presentation::bot_face`), alive the same way. Left alone it
//! glances about every few seconds and blinks; while it works it keeps one busy glance and
//! shows typing dots; when it needs you its eyes lift. Inside a [`Host`] row it turns to the
//! pointer, holds on it 700ms after the pointer leaves, then drifts back. Reduced motion keeps
//! it still. Any size works: 44px sidebar rows, 16px tabs, the 64px bot editor, 28px rows.

pub(crate) mod agent;
mod art;
#[path = "settings/avatar_editor.rs"]
pub(crate) mod editor;
mod pose;
#[cfg(test)]
mod tests;

use crate::theme::{px, Theme};
use base64::{engine::general_purpose::STANDARD, Engine};
use gpui::{
    canvas, div, fill, hsla, img, point, prelude::*, size, App, Bounds, BoxShadow, Context,
    Corners, DispatchPhase, ElementId, Entity, HitboxBehavior, MouseExitEvent, MouseMoveEvent,
    ObjectFit, Pixels, Point, RenderImage, Task, Window,
};
use kanto_contracts::bots::Bot;
use kanto_frontend_shared::presentation::bot_face::{aim, bot_face, idle_glance};
use pose::{Tween, Wander, DRIFT, TURN, WIDEN};
use std::{
    cell::Cell,
    io::Cursor,
    rc::Rc,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

/// The seed a bot's face is drawn from: its saved look, else its id, else its name, as the
/// web's `BotAvatar` picks it.
pub fn seed(bot: &Bot) -> &str {
    [&bot.avatar_seed, &bot.id, &bot.name]
        .into_iter()
        .find(|value| !value.is_empty())
        .map(String::as_str)
        .unwrap_or_default()
}

/// What an avatar shows: a bot's picture when it has a bounded raster one, else the face its
/// seed draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub seed: String,
    pub picture: Option<String>,
}

impl Look {
    pub fn of(bot: &Bot) -> Self {
        Self {
            seed: seed(bot).to_owned(),
            picture: (!bot.icon.is_empty()).then(|| bot.icon.clone()),
        }
    }

    /// A face with no picture, for a seed alone (a bot not in the list, or a draft's New look).
    pub fn face(seed: impl Into<String>) -> Self {
        Self {
            seed: seed.into(),
            picture: None,
        }
    }
}

/// The pointer over a host row, shared by every avatar in it.
#[derive(Default)]
struct Hover {
    /// Window pixels.
    at: Option<Point<Pixels>>,
    /// The pointer is over the row: the eyes open a touch wider.
    hovering: bool,
    /// The eyes are on the pointer; this holds 700ms after it leaves.
    noticed: bool,
    hold: Option<Task<()>>,
}

impl Hover {
    fn track(&mut self, over: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        match over {
            Some(at) => {
                self.hold = None;
                if self.at != Some(at) || !self.hovering || !self.noticed {
                    self.at = Some(at);
                    self.hovering = true;
                    self.noticed = true;
                    cx.notify();
                }
            }
            None if self.hovering => {
                self.hovering = false;
                self.hold = Some(cx.spawn(async move |hover, cx| {
                    cx.background_executor().timer(HOLD).await;
                    hover
                        .update(cx, |hover, cx| {
                            hover.noticed = false;
                            cx.notify();
                        })
                        .ok();
                }));
                cx.notify();
            }
            None => {}
        }
    }
}

/// How long the eyes stay on the pointer after it leaves the row.
const HOLD: Duration = Duration::from_millis(700);

/// A row whose avatars look at the pointer while it is over the row (the mock's
/// `data-avatar-host`). Make one per row in the view's render, give it to the row's avatars,
/// and put [`Host::layer`] in the row.
#[derive(Clone)]
pub struct Host(Entity<Hover>);

impl Host {
    pub fn new(key: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Self {
        Self(window.use_keyed_state(key, cx, |_, _| Hover::default()))
    }

    /// Fills the row and follows the pointer over it. It takes no clicks from the row.
    pub fn layer(&self) -> impl IntoElement {
        let hover = self.0.clone();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let moved = hover.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let over = hitbox.is_hovered(window).then_some(event.position);
                        moved.update(cx, |hover, cx| hover.track(over, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        hover.update(cx, |hover, cx| hover.track(None, cx));
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

/// One face's avatar. Build it with [`avatar`].
#[derive(IntoElement)]
pub struct Avatar {
    key: ElementId,
    look: Look,
    size: f32,
    working: bool,
    badge: bool,
    attention: bool,
    host: Option<Host>,
    theme: Theme,
}

/// An avatar `size` interface pixels square. `key` tells it apart from the other avatars under
/// the same element id; it keeps its motion while the key stays.
pub fn avatar(key: impl Into<ElementId>, look: Look, size: f32, theme: Theme) -> Avatar {
    Avatar {
        key: key.into(),
        look,
        size,
        working: false,
        badge: true,
        attention: false,
        host: None,
        theme,
    }
}

impl Avatar {
    /// The bot is running: one busy glance and a typing badge.
    pub fn working(mut self, working: bool) -> Self {
        self.working = working;
        self
    }

    /// Whether a working face wears the typing badge. A row that already says "Running" leaves
    /// it off (the mock's `badge={false}`).
    pub fn badge(mut self, badge: bool) -> Self {
        self.badge = badge;
        self
    }

    /// The bot needs you: its eyes lift a little.
    pub fn attention(mut self, attention: bool) -> Self {
        self.attention = attention;
        self
    }

    /// Look at the pointer while it is over this row.
    pub fn host(mut self, host: &Host) -> Self {
        self.host = Some(host.clone());
        self
    }
}

/// A face that is fading out after a New look, and the raster it last drew.
struct Leaving {
    look: String,
    since: Instant,
    shown: Option<Weak<RenderImage>>,
}

/// One avatar's motion between frames.
struct State {
    mounted: Instant,
    look: String,
    leaving: Option<Leaving>,
    /// When the current look popped in; `None` once it has.
    entered: Option<Instant>,
    wander: Wander,
    /// When the typing badge showed.
    working_since: Option<Instant>,
    /// The eyes' translate in body units.
    gaze: Tween<2>,
    lean: Tween<4>,
    widen: Tween<1>,
    /// The wake-up for the next glance or blink, and when it fires.
    wake: Option<(Instant, Task<()>)>,
    /// The body raster this face last drew, if it is still cached.
    shown: Option<Weak<RenderImage>>,
    /// The decoded picture, and the data URL it came from.
    picture: Picture,
}

/// What the avatar's parts read from its driver each frame.
#[derive(Clone, Copy)]
struct Frame {
    pose: art::Pose,
    /// Seconds since the typing badge showed.
    dots: f64,
}

/// What a frame's motion depends on.
struct Input<'a> {
    look: &'a str,
    working: bool,
    attention: bool,
    /// Reduced motion, or a picture: no glances, gaze or blinks.
    still: bool,
    animate_dots: bool,
}

impl State {
    fn new(look: &str, now: Instant) -> Self {
        Self {
            mounted: now,
            look: look.to_owned(),
            leaving: None,
            entered: None,
            wander: Wander::default(),
            working_since: None,
            gaze: Tween::new([0., 0.], now),
            lean: Tween::new(art::UPRIGHT, now),
            widen: Tween::new([1.], now),
            wake: None,
            shown: None,
            picture: Picture::default(),
        }
    }

    /// Takes in a render's look: a new one pops in over the old as it fades (instantly when
    /// still), and the badge's clock starts when work does.
    fn show(&mut self, look: &str, still: bool, working: bool, now: Instant) {
        if self.look != look {
            let old = std::mem::replace(&mut self.look, look.to_owned());
            let shown = self.shown.take();
            self.wander.restart();
            if !still {
                self.leaving = Some(Leaving {
                    look: old,
                    since: now,
                    shown,
                });
                self.entered = Some(now);
            }
        }
        if still
            || self
                .leaving
                .as_ref()
                .is_some_and(|leaving| now.duration_since(leaving.since) >= pose::LEAVE)
        {
            self.leaving = None;
        }
        if still
            || self
                .entered
                .is_some_and(|since| now.duration_since(since) >= pose::ENTER)
        {
            self.entered = None;
        }
        self.working_since = working.then(|| self.working_since.unwrap_or(now));
    }

    /// The faces to draw this render: the leaving one under the current one, each with its
    /// opacity and scale.
    fn layers(&self, now: Instant) -> Vec<(String, bool, f32, f32)> {
        let mut layers = Vec::new();
        if let Some(leaving) = &self.leaving {
            layers.push((
                leaving.look.clone(),
                true,
                pose::leaving(now.duration_since(leaving.since)),
                1.,
            ));
        }
        let (scale, opacity) = self
            .entered
            .map_or((1., 1.), |since| pose::entering(now.duration_since(since)));
        layers.push((self.look.clone(), false, opacity, scale));
        layers
    }

    /// This frame's pose for a face box at `rect` (window pixels). Moves the glance timer on,
    /// heads each transition for its target, and asks for the next frame while anything moves
    /// or for a wake-up at the next glance or blink.
    fn frame(
        &mut self,
        input: &Input,
        rect: (f64, f64, f64, f64),
        hover: (Option<Point<Pixels>>, bool, bool),
        now: Instant,
        cx: &mut Context<Self>,
    ) -> (Frame, bool) {
        let alive = !input.still;
        let (at, hovering, noticed) = if alive { hover } else { (None, false, false) };
        let next_glance = self.wander.tick(input.look, alive && !input.working, now);
        let idle = idle_glance(input.look, self.wander.wander, input.working);
        let pointer = at.map_or((0., 0.), |at| {
            aim(
                rect,
                (f64::from(f32::from(at.x)), f64::from(f32::from(at.y))),
            )
        });
        let (look, lean, timing) = if noticed {
            (pointer, pointer, TURN)
        } else {
            (idle, (0., 0.), DRIFT)
        };
        let (look, lean) = (
            (look.0 as f32, look.1 as f32),
            (lean.0 as f32, lean.1 as f32),
        );
        // The eyes travel about a sixth of the body; needing you, they lift 3 units.
        let lift = if input.attention { -3. } else { 0. };
        self.gaze.aim(
            [look.0 * 12., lift + look.1 * 15.],
            timing,
            input.still,
            now,
        );
        self.lean.aim(art::lean(lean), timing, input.still, now);
        self.widen
            .aim([if hovering { 1.1 } else { 1. }], WIDEN, input.still, now);

        let since = now.duration_since(self.mounted).as_secs_f64();
        let blink_at = since - bot_face(input.look).blink_delay;
        let (blink, until_blink) = if alive {
            (pose::blink(blink_at), Some(pose::until_blink(blink_at)))
        } else {
            (1., None)
        };
        let dots = self
            .working_since
            .map_or(0., |since| now.duration_since(since).as_secs_f64());
        let moving = self.gaze.moving(now)
            || self.lean.moving(now)
            || self.widen.moving(now)
            || until_blink == Some(0.)
            || input.animate_dots
            || self.leaving.is_some()
            || self.entered.is_some();

        let wake = [
            next_glance,
            until_blink.map(|seconds| now + Duration::from_secs_f64(seconds)),
        ]
        .into_iter()
        .flatten()
        .min()
        .filter(|_| !moving);
        match wake {
            None => self.wake = None,
            // Already set for then (give or take the clock's rounding).
            Some(at)
                if self.wake.as_ref().is_some_and(|&(due, _)| {
                    due.max(at) - due.min(at) < Duration::from_millis(5)
                }) => {}
            Some(at) => {
                let delay = at.saturating_duration_since(now);
                self.wake = Some((
                    at,
                    cx.spawn(async move |state, cx| {
                        cx.background_executor().timer(delay).await;
                        state.update(cx, |_, cx| cx.notify()).ok();
                    }),
                ));
            }
        }
        let pose = art::Pose {
            lean: self.lean.value(now),
            gaze: self.gaze.value(now),
            widen: self.widen.value(now)[0],
            blink,
        };
        (Frame { pose, dots }, moving)
    }
}

/// The image for a validated data URL, decoded once per source.
#[derive(Default)]
struct Picture(Option<(String, Option<Arc<RenderImage>>)>);

impl Picture {
    fn image(&mut self, source: &str) -> Option<Arc<RenderImage>> {
        if self.0.as_ref().is_none_or(|(seen, _)| seen != source) {
            self.0 = Some((source.to_owned(), decode(source)));
        }
        self.0.as_ref().and_then(|(_, image)| image.clone())
    }
}

/// Decode pixels before choosing a picture over the generated face.
fn decode(source: &str) -> Option<Arc<RenderImage>> {
    use image::{ImageFormat, ImageReader, Limits};
    use kanto_contracts::avatars::{self, EDGE};

    if !avatars::raster(source) {
        return None;
    }
    let (header, data) = source.split_once(',')?;
    let format = match header {
        "data:image/png;base64" => ImageFormat::Png,
        "data:image/jpeg;base64" => ImageFormat::Jpeg,
        _ => return None,
    };
    let bytes = STANDARD.decode(data).ok()?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(EDGE);
    limits.max_image_height = Some(EDGE);
    limits.max_alloc = Some(1024 * 1024);
    reader.limits(limits);
    let mut pixels = reader.decode().ok()?.into_rgba8();
    if pixels.width() == 0 || pixels.height() == 0 {
        return None;
    }
    // GPUI's atlas expects BGRA.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

/// GPUI can replay a scene without painting again. Its element state follows the scene,
/// including reused views, so keep the raster there until no scene needs its tile.
fn keep_image_for_scene(
    image: &Arc<RenderImage>,
    window: &mut Window,
    cx: &mut App,
    sweep: fn(&mut App),
) {
    let key = ElementId::named_usize("avatar-image", image.id.0);
    window.use_keyed_state(key, cx, |_, cx| {
        cx.on_release(move |pin: &mut Option<Arc<RenderImage>>, cx| {
            drop(pin.take());
            sweep(cx);
        })
        .detach();
        Some(image.clone())
    });
}

impl RenderOnce for Avatar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = Instant::now();
        let Avatar {
            key,
            look,
            size,
            working,
            badge: with_badge,
            attention,
            host,
            theme,
        } = self;
        let state = window.use_keyed_state(key, cx, |_, _| State::new(&look.seed, now));
        let still = !theme.motion;
        let picture = look
            .picture
            .as_deref()
            .and_then(|source| state.update(cx, |state, _| state.picture.image(source)));
        state.update(cx, |state, _| {
            state.show(&look.seed, still || picture.is_some(), working, now)
        });
        let shared = Rc::new(Cell::new(Frame {
            pose: art::Pose::REST,
            dots: 0.,
        }));

        // The driver: measured each frame, it moves the face and shares the pose.
        let driver = {
            let (state, shared, seed) = (state.clone(), shared.clone(), look.seed.clone());
            let animate_dots = working && with_badge && !still;
            let still = still || picture.is_some();
            canvas(
                move |bounds, window, cx| {
                    let hover = host.as_ref().map_or((None, false, false), |host| {
                        let hover = host.0.read(cx);
                        (hover.at, hover.hovering, hover.noticed)
                    });
                    let rect = (
                        f64::from(f32::from(bounds.origin.x)),
                        f64::from(f32::from(bounds.origin.y)),
                        f64::from(f32::from(bounds.size.width)),
                        f64::from(f32::from(bounds.size.height)),
                    );
                    let input = Input {
                        look: &seed,
                        working,
                        attention,
                        still,
                        animate_dots,
                    };
                    let (frame, moving) = state.update(cx, |state, cx| {
                        state.frame(&input, rect, hover, Instant::now(), cx)
                    });
                    shared.set(frame);
                    if moving {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };

        let mut slot = div().flex_none().relative().size(px(size)).child(driver);
        if let Some(image) = picture {
            slot = slot.child(
                div()
                    .absolute()
                    .size_full()
                    .overflow_hidden()
                    .rounded(px(size * 0.28))
                    .bg(theme.raised)
                    .child(img(image).size_full().object_fit(ObjectFit::Cover)),
            );
        } else {
            let felt = art::felt(size);
            let layers = state.read(cx).layers(now);
            for (seed, leaving, opacity, scale) in layers {
                let (state, shared) = (state.clone(), shared.clone());
                slot = slot.child(
                    div().absolute().size_full().opacity(opacity).child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, cx| {
                                let view = window.current_view();
                                let pose = shared.get().pose;
                                state.update(cx, |state, cx| {
                                    let shown = if leaving {
                                        match state.leaving.as_mut() {
                                            Some(leaving) => &mut leaving.shown,
                                            None => return,
                                        }
                                    } else {
                                        &mut state.shown
                                    };
                                    art::paint_face(
                                        &seed, felt, bounds, scale, pose, shown, view, window, cx,
                                    );
                                });
                            },
                        )
                        .size_full(),
                    ),
                );
            }
        }
        if working && with_badge {
            slot = slot.child(badge(shared, still, theme));
        }
        slot
    }
}

/// The typing badge: three dots that bob in turn, on the bottom-right corner, ringed in the
/// sidebar's colour. Still, they rest at .8.
fn badge(shared: Rc<Cell<Frame>>, still: bool, theme: Theme) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |face, _, window, _| {
            let dot = art::dot_size(face);
            let badge = art::badge_bounds(face);
            let round = badge.size.height * 0.5;
            window.paint_shadows(
                badge,
                Corners::all(round),
                &[BoxShadow {
                    color: hsla(0., 0., 0., 0.3),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(3.),
                    spread_radius: px(0.),
                }],
            );
            let ring = px(1.5);
            window.paint_quad(fill(badge.dilate(ring), theme.chrome).corner_radii(round + ring));
            window.paint_quad(fill(badge, theme.raised).corner_radii(round));
            let t = shared.get().dots;
            for index in 0..3 {
                let (lift, opacity) = if still {
                    (0., 0.8)
                } else {
                    pose::dot(t, index)
                };
                let centre = point(
                    badge.left() + dot * (0.9 + 0.5 + 1.6 * index as f32),
                    badge.center().y + dot * lift,
                );
                window.paint_quad(
                    fill(
                        Bounds::centered_at(centre, size(dot, dot)),
                        theme.text.opacity(opacity),
                    )
                    .corner_radii(dot * 0.5),
                );
            }
        },
    )
    .absolute()
    .size_full()
}

/// A group chat's face: up to four bots. Two sit larger, corner to corner and overlapping;
/// three or four share a 2×2 grid, the third centred under the first two (the mock's
/// `BotCluster`).
pub fn cluster(looks: &[Look], size: f32, theme: Theme, host: Option<&Host>) -> gpui::AnyElement {
    let shown = &looks[..looks.len().min(4)];
    let mini = cluster_face(size, shown.len());
    let mut slot = div().flex_none().relative().size(px(size));
    for (index, look) in shown.iter().enumerate() {
        let (left, top) = match (shown.len(), index) {
            (1, _) => ((size - mini) / 2., (size - mini) / 2.),
            (2, 0) => (0., 0.),
            (2, _) => (size - mini, size - mini),
            (3, 2) => ((size - mini) / 2., size - mini),
            (_, index) => (
                if index % 2 == 0 { 0. } else { size - mini },
                if index < 2 { 0. } else { size - mini },
            ),
        };
        let mut face = avatar(("cluster-face", index), look.clone(), mini, theme);
        if let Some(host) = host {
            face = face.host(host);
        }
        slot = slot.child(div().absolute().left(px(left)).top(px(top)).child(face));
    }
    slot.into_any_element()
}

/// Each face's size in a cluster of `count`.
fn cluster_face(size: f32, count: usize) -> f32 {
    (size * if count == 2 { 0.62 } else { 0.5 }).round()
}
