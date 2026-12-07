//! The face's artwork. The body (its lit gradient, darker rim, top light and felt grain) is the
//! mock's own SVG, rasterised off the main thread by GPUI's SVG renderer and kept in a small
//! cache; the eyes are GPUI paths, so they can move every frame without a new raster.

use gpui::{point, App, Bounds, EntityId, Hsla, PathBuilder, Pixels, Point, RenderImage, Window};
use kanto_frontend_shared::presentation::bot_face::{body, bot_face, eyes, ink, mix, Eye, Face};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// The face's viewBox is `3 3 94 94`; the raster reaches this far past it on every side, so
/// the felt halo, the lean and the diamond's corners are never cut off (the mock's SVG
/// overflows its box the same way).
pub(super) const MARGIN: f32 = 16.;

/// The face's lean (`.face`): translate, rotate (degrees) and scaleY about its base, in body
/// units, as the mock's CSS transition carries them.
pub(super) type Lean = [f32; 4];
pub(super) const UPRIGHT: Lean = [0., 0., 0., 1.];

/// The face's lean for a look direction: `translate(lx*2px, ly*1.5px) rotate(lx*4deg)
/// scaleY(1 - ly*ly*.03)`.
pub(super) fn lean((x, y): (f32, f32)) -> Lean {
    [x * 2., y * 1.5, x * 4., 1. - y * y * 0.03]
}

/// A 2D affine map, as SVG's `matrix(a b c d e f)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Affine([f32; 6]);

impl Affine {
    pub(super) fn translate(x: f32, y: f32) -> Self {
        Self([1., 0., 0., 1., x, y])
    }
    pub(super) fn scale(x: f32, y: f32) -> Self {
        Self([x, 0., 0., y, 0., 0.])
    }
    pub(super) fn rotate(degrees: f32) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self([cos, sin, -sin, cos, 0., 0.])
    }
    /// `self` after `inner`: SVG's `transform="self inner"`.
    pub(super) fn then(self, inner: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [a2, b2, c2, d2, e2, f2] = inner.0;
        Self([
            a * a2 + c * b2,
            b * a2 + d * b2,
            a * c2 + c * d2,
            b * c2 + d * d2,
            a * e2 + c * f2 + e,
            b * e2 + d * f2 + f,
        ])
    }
    pub(super) fn apply(self, (x, y): (f32, f32)) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }
}

/// The face transform the mock's CSS gives `.face`, about its base at 50,94.
pub(super) fn face_transform([x, y, degrees, scale_y]: Lean) -> Affine {
    Affine::translate(50., 94.)
        .then(Affine::translate(x, y))
        .then(Affine::rotate(degrees))
        .then(Affine::scale(1., scale_y))
        .then(Affine::translate(-50., -94.))
}

/// Felt grain needs room to read; under 20px it turns to mud, so small faces stay flat.
pub(super) fn felt(size: f32) -> bool {
    size >= 20.
}

/// The body's SVG: the mock's gradients and, with `felt`, its felt filter, at `pixels` square
/// for the face box plus [`MARGIN`]. Its leaning is baked in; the eyes are drawn on top.
pub(super) fn body_svg(face: &Face, felt: bool, pixels: u32, lean: Lean) -> String {
    let path = body(face.shape).path;
    let [a, b, c, d, e, f] = face_transform(lean).0;
    let filter = if felt {
        concat!(
            r#"<filter id="felt" x="-8%" y="-8%" width="116%" height="116%" color-interpolation-filters="sRGB">"#,
            r#"<feTurbulence type="fractalNoise" baseFrequency=".5 .14" numOctaves="3" seed="4" result="nap"/>"#,
            r#"<feColorMatrix in="nap" type="matrix" values="0 0 0 1.3 -.15  0 0 0 1.3 -.15  0 0 0 1.3 -.15  0 0 0 0 1" result="grey"/>"#,
            r#"<feBlend in="grey" in2="SourceGraphic" mode="soft-light" result="napped"/>"#,
            r#"<feComposite in="napped" in2="SourceGraphic" operator="arithmetic" k2=".32" k3=".68" result="mixed"/>"#,
            r#"<feComposite in="mixed" in2="SourceGraphic" operator="in" result="body"/>"#,
            r#"<feTurbulence type="fractalNoise" baseFrequency=".8" numOctaves="1" seed="9" result="fuzz"/>"#,
            r#"<feDisplacementMap in="body" in2="fuzz" scale="3.4" xChannelSelector="R" yChannelSelector="G" result="frayed"/>"#,
            r#"<feGaussianBlur in="frayed" stdDeviation="1.4" result="halo"/>"#,
            r#"<feMerge><feMergeNode in="halo"/><feMergeNode in="frayed"/></feMerge></filter>"#,
        )
    } else {
        ""
    };
    let start = 3. - MARGIN;
    let span = 94. + 2. * MARGIN;
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{pixels}" height="{pixels}" viewBox="{start} {start} {span} {span}">"#,
            r#"<defs><linearGradient id="fill" x1="0" y1="0" x2="0" y2="1">"#,
            r#"<stop offset="0" stop-color="{light}"/><stop offset=".55" stop-color="{color}"/><stop offset="1" stop-color="{dark}"/></linearGradient>"#,
            r##"<radialGradient id="top" cx=".5" cy=".12" r=".62"><stop offset="0" stop-color="#fff" stop-opacity=".2"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></radialGradient>"##,
            r##"<radialGradient id="rim" cx=".5" cy=".4" r=".62"><stop offset=".55" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".2"/></radialGradient>"##,
            "{filter}</defs>",
            r#"<g transform="matrix({a} {b} {c} {d} {e} {f})"><g{use_felt}>"#,
            r#"<path d="{path}" fill="url(#fill)"/><path d="{path}" fill="url(#rim)"/><path d="{path}" fill="url(#top)"/>"#,
            "</g></g></svg>"
        ),
        pixels = pixels,
        start = start,
        span = span,
        light = mix(face.color, 255.0, 0.16),
        color = face.color,
        dark = mix(face.color, 0.0, 0.16),
        filter = filter,
        a = a,
        b = b,
        c = c,
        d = d,
        e = e,
        f = f,
        use_felt = if felt { r#" filter="url(#felt)""# } else { "" },
        path = path,
    )
}

/// The pixels a face's raster has: its box (`width` window pixels) plus the margin, at twice
/// the window's scale. The GPU's linear sampling brings it down to size, which keeps the felt's
/// streaks and soft edge as the browser draws them; at device size the grain turns to speckle
/// and the edge to jagged fray.
pub(super) fn raster_pixels(width: f32, scale_factor: f32) -> u32 {
    ((94. + 2. * MARGIN) / 94. * width * scale_factor * 2.)
        .ceil()
        .max(1.) as u32
}

/// Where the raster sits for a face box: the box grown by the margin.
pub(super) fn raster_bounds(face: Bounds<Pixels>) -> Bounds<Pixels> {
    let grow = face.size.width * (MARGIN / 94.);
    face.dilate(grow)
}

/// One cached body raster.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) struct Key {
    look: String,
    felt: bool,
    pixels: u32,
    /// The lean, in thousandths (the mock's CSS variables carry three decimals).
    lean: [i32; 4],
}

impl Key {
    pub(super) fn new(look: &str, felt: bool, pixels: u32, lean: Lean) -> Self {
        Self {
            look: look.to_owned(),
            felt,
            pixels,
            lean: lean.map(|value| (value * 1000.).round() as i32),
        }
    }
    fn upright(&self) -> bool {
        self.lean == UPRIGHT.map(|value| (value * 1000.).round() as i32)
    }
    fn same_body(&self, other: &Self) -> bool {
        self.look == other.look && self.felt == other.felt && self.pixels == other.pixels
    }

    fn lean(&self) -> Lean {
        self.lean.map(|value| value as f32 / 1000.)
    }
}

struct Entry {
    image: Arc<RenderImage>,
    used: Instant,
}

/// Rendered bodies. Inactive upright faces stay until the cache is full; inactive leans can
/// also age out. Each leaves the atlas on eviction.
#[derive(Default)]
struct Cache {
    ready: HashMap<Key, Entry>,
    pending: HashMap<Key, HashSet<EntityId>>,
}

const UPRIGHT_KEPT: usize = 160;
const LEANING_KEPT: usize = 32;
const LEANING_AGE: Duration = Duration::from_secs(2);

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

/// While a body is rendering, skip intermediate leaning poses. Repaint waiting views
/// when it lands so each can request its current pose.
pub(super) fn body_image(key: &Key, view: EntityId, cx: &mut App) -> Option<Arc<RenderImage>> {
    let now = Instant::now();
    let found = CACHE.with_borrow_mut(|cache| {
        cache.ready.get_mut(key).map(|entry| {
            entry.used = now;
            entry.image.clone()
        })
    });
    if found.is_some() {
        return found;
    }
    let started = CACHE.with_borrow_mut(|cache| {
        if let Some((_, views)) = cache.pending.iter_mut().find(|(active, _)| {
            *active == key || (!key.upright() && !active.upright() && active.same_body(key))
        }) {
            views.insert(view);
            return false;
        }
        cache.pending.insert(key.clone(), HashSet::from([view]));
        true
    });
    if started {
        let svg = body_svg(&bot_face(&key.look), key.felt, key.pixels, key.lean());
        let key = key.clone();
        let raster = cx
            .background_executor()
            .spawn(async move { rasterize(svg.as_bytes()) });
        cx.spawn(async move |cx| {
            let image = raster.await;
            cx.update(|cx| {
                let now = Instant::now();
                let views = CACHE.with_borrow_mut(|cache| {
                    let views = cache.pending.remove(&key).unwrap_or_default();
                    if let Some(image) = image {
                        cache.ready.insert(key, Entry { image, used: now });
                    }
                    views
                });
                sweep(cx);
                for view in views {
                    cx.notify(view);
                }
            })
            .ok();
        })
        .detach();
    }
    // Use the latest finished lean while the current pose is still rendering.
    if key.upright() {
        return None;
    }
    CACHE.with_borrow(|cache| {
        cache
            .ready
            .iter()
            .filter(|(ready, _)| !ready.upright() && ready.same_body(key))
            .max_by_key(|(_, entry)| entry.used)
            .map(|(_, entry)| entry.image.clone())
    })
}

fn sweep(cx: &mut App) {
    let now = Instant::now();
    let gone: Vec<Arc<RenderImage>> = CACHE.with_borrow_mut(|cache| {
        let mut gone = Vec::new();
        for (upright, limit) in [(true, UPRIGHT_KEPT), (false, LEANING_KEPT)] {
            let mut recent = Vec::new();
            for (key, entry) in &cache.ready {
                if key.upright() != upright || Arc::strong_count(&entry.image) != 1 {
                    continue;
                }
                if !upright && now.duration_since(entry.used) > LEANING_AGE {
                    gone.push(key.clone());
                } else {
                    recent.push((key, entry.used));
                }
            }
            let extra = recent.len().saturating_sub(limit);
            if extra != 0 {
                recent.sort_by_key(|(_, used)| *used);
                gone.extend(recent.into_iter().take(extra).map(|(key, _)| key.clone()));
            }
        }
        gone.iter()
            .filter_map(|key| cache.ready.remove(key))
            .map(|entry| entry.image)
            .collect()
    });
    for image in gone {
        cx.drop_image(image, None);
    }
}

/// Render SVG bytes to the BGRA, straight-alpha image GPUI's atlas takes.
/// (GPUI keeps its own SVG renderer private, so this uses the same resvg it does.)
pub(super) fn rasterize(svg: &[u8]) -> Option<Arc<RenderImage>> {
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size().to_int_size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    let (width, height) = (pixmap.width(), pixmap.height());
    let mut pixels = pixmap.take();
    for pixel in pixels.chunks_exact_mut(4) {
        unpremultiply_bgra(pixel);
    }
    let buffer = image::RgbaImage::from_raw(width, height, pixels)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// Premultiplied RGBA to straight BGRA, in place.
pub(super) fn unpremultiply_bgra(pixel: &mut [u8]) {
    pixel.swap(0, 2);
    let alpha = pixel[3];
    if alpha > 0 && alpha < 255 {
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha))
                .min(255) as u8;
        }
    }
}

/// A `#rrggbb` colour.
pub(super) fn hex(value: &str) -> Hsla {
    let value = value.trim_start_matches('#');
    gpui::rgb(u32::from_str_radix(value, 16).unwrap_or(0x808080)).into()
}

/// One eye's outline in its own units (centred on 0,0), as cubic segments: a start point,
/// then (control, control, end) triples.
pub(super) fn eye_outline(eye: Eye) -> ((f32, f32), Vec<[(f32, f32); 3]>) {
    // A quarter circle's cubic control distance.
    const K: f32 = 0.552_284_8;
    let (x, y, width, height, rx, ry) = match eye {
        Eye::Rect {
            x,
            y,
            width,
            height,
            rx,
        } => {
            let rx = rx.min(width / 2.);
            (x, y, width, height, rx, rx.min(height / 2.))
        }
        Eye::Circle { r } => (-r, -r, 2. * r, 2. * r, r, r),
        Eye::Ellipse { rx, ry } => (-rx, -ry, 2. * rx, 2. * ry, rx, ry),
    };
    let (x, y, width, height) = (x as f32, y as f32, width as f32, height as f32);
    let (rx, ry) = (rx as f32, ry as f32);
    let (right, bottom) = (x + width, y + height);
    let line = |from: (f32, f32), to: (f32, f32)| [from, to, to];
    let corner = |from: (f32, f32), to: (f32, f32), bend: (f32, f32)| {
        [
            (
                from.0 + (bend.0 - from.0) * K,
                from.1 + (bend.1 - from.1) * K,
            ),
            (to.0 + (bend.0 - to.0) * K, to.1 + (bend.1 - to.1) * K),
            to,
        ]
    };
    let start = (x + rx, y);
    let segments = vec![
        line(start, (right - rx, y)),
        corner((right - rx, y), (right, y + ry), (right, y)),
        line((right, y + ry), (right, bottom - ry)),
        corner((right, bottom - ry), (right - rx, bottom), (right, bottom)),
        line((right - rx, bottom), (x + rx, bottom)),
        corner((x + rx, bottom), (x, bottom - ry), (x, bottom)),
        line((x, bottom - ry), (x, y + ry)),
        corner((x, y + ry), (x + rx, y), (x, y)),
    ];
    (start, segments)
}

/// Where each eye sits, before the face's own lean and the gaze: `translate(50±apart eyeY)
/// rotate(∓lean) scale(bodyScale)`, then the hover widening and the blink about its centre.
pub(super) fn eye_place(face: &Face, side: f32, widen: f32, blink: f32) -> Affine {
    let body = body(face.shape);
    let (_, _, lean) = eyes(face.eyes);
    Affine::translate(50. + side * body.apart as f32, body.eye_y as f32)
        .then(Affine::rotate(-side * lean as f32))
        .then(Affine::scale(body.scale as f32, body.scale as f32))
        .then(Affine::scale(widen, widen * blink))
}

/// Everything that moves a face this frame, in body units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    pub(super) lean: Lean,
    /// The eyes' translate: the gaze, lifted when it needs you.
    pub(super) gaze: [f32; 2],
    pub(super) widen: f32,
    pub(super) blink: f32,
}

impl Pose {
    pub(super) const REST: Self = Self {
        lean: UPRIGHT,
        gaze: [0., 0.],
        widen: 1.,
        blink: 1.,
    };
}

/// Paint one face: its body raster and its eyes. `bounds` is the face box and `scale` the
/// New look pop-in about its centre. While a new raster renders, `shown` can stand in if it
/// is still cached; before any has landed only the eyes show.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_face(
    look: &str,
    felt: bool,
    bounds: Bounds<Pixels>,
    scale: f32,
    pose: Pose,
    shown: &mut Option<Weak<RenderImage>>,
    view: EntityId,
    window: &mut Window,
    cx: &mut App,
) {
    let face = bot_face(look);
    let scaled = Bounds::centered_at(bounds.center(), bounds.size.map(|side| side * scale));
    let pixels = raster_pixels(f32::from(bounds.size.width), window.scale_factor());
    let wanted = Key::new(look, felt, pixels, pose.lean);
    let image = body_image(&wanted, view, cx)
        .or_else(|| shown.as_ref().and_then(Weak::upgrade))
        .or_else(|| {
            if pose.lean == UPRIGHT {
                return None;
            }
            body_image(&Key::new(look, felt, pixels, UPRIGHT), view, cx)
        });
    *shown = image.as_ref().map(Arc::downgrade);
    if let Some(image) = image {
        super::keep_image_for_scene(&image, window, cx, sweep);
        window
            .paint_image(raster_bounds(scaled), Default::default(), image, 0, false)
            .ok();
    }

    // The face box's body units to window pixels.
    let unit = scaled.size.width * (1. / 94.);
    let origin = scaled.origin;
    let to_window = |(x, y): (f32, f32)| -> Point<Pixels> {
        point(origin.x + unit * (x - 3.), origin.y + unit * (y - 3.))
    };
    let around = face_transform(pose.lean).then(Affine::translate(pose.gaze[0], pose.gaze[1]));
    let (left, right, _) = eyes(face.eyes);
    let color = hex(ink(face.light));
    for (side, eye) in [(-1., left), (1., right)] {
        let place = around.then(eye_place(&face, side, pose.widen, pose.blink));
        let (start, segments) = eye_outline(eye);
        let mut path = PathBuilder::fill();
        path.move_to(to_window(place.apply(start)));
        for [a, b, to] in segments {
            path.cubic_bezier_to(
                to_window(place.apply(to)),
                to_window(place.apply(a)),
                to_window(place.apply(b)),
            );
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

/// The typing badge's dot: `max(2px, size * .07)`.
pub(super) fn dot_size(face: Bounds<Pixels>) -> Pixels {
    (face.size.width * 0.07).max(crate::theme::px(2.))
}

/// The typing badge's box for a face box: `right: -1.2dot; bottom: -.6dot`, 6 dots wide (two
/// .9 paddings, three dots, two .6 gaps) and 3.4 tall.
pub(super) fn badge_bounds(face: Bounds<Pixels>) -> Bounds<Pixels> {
    let dot = dot_size(face);
    let right = face.right() + dot * 1.2;
    let bottom = face.bottom() + dot * 0.6;
    Bounds::from_corners(
        point(right - dot * 6., bottom - dot * 3.4),
        point(right, bottom),
    )
}
