//! Chat backgrounds stay on this device; selected files are never uploaded.
use super::super::{
    layout::{card, outline_button, row, row_text, segment, segments},
    prefs, Settings,
};
use crate::{
    icons, local_file,
    theme::{px, Theme},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use gpui::private::serde;
use gpui::{
    div, img, prelude::*, AnyElement, ClickEvent, Context, Div, Hsla, Image, ImageFormat, Img,
    ObjectFit, RenderImage,
};
use image::{AnimationDecoder, ImageDecoder};
use kanto_client::private_file::{was_published, write_private};
use serde_json::{json, value::RawValue, Value};
use std::{
    future::Future,
    io::Cursor,
    path::PathBuf,
    sync::{Arc, OnceLock, RwLock},
    time::Instant,
};

#[derive(Clone)]
struct Background {
    bytes: Arc<[u8]>,
    image: Arc<RenderImage>,
    opacity: u8,
}
static BACKGROUND: OnceLock<RwLock<Option<Background>>> = OnceLock::new();
fn state() -> &'static RwLock<Option<Background>> {
    BACKGROUND.get_or_init(|| RwLock::new(None))
}
fn file() -> Option<PathBuf> {
    prefs::file().map(|p| p.with_file_name("desktop-background.json"))
}
const DEFAULT_OPACITY: u8 = 30;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENCODED_BYTES: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4;
const MAX_RECORD_BYTES: usize = MAX_ENCODED_BYTES + 1024;
const MAX_FRAME_PIXELS: u64 = 8 * 1024 * 1024;
const MAX_TOTAL_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_FRAMES: usize = 120;

pub(crate) fn init() {
    if let Some(background) = file().and_then(|path| read_saved(path).ok()) {
        *state().write().unwrap() = Some(background);
    }
}

#[derive(serde::Deserialize)]
#[serde(crate = "gpui::private::serde")]
struct SavedBackground<'a> {
    image: String,
    // Keep the default for malformed opacity values without allocating a JSON tree.
    #[serde(borrow)]
    opacity: Option<&'a RawValue>,
}

fn read_saved(path: PathBuf) -> Result<Background, ()> {
    let (file, size) = local_file::open_regular(&path).map_err(|_| ())?;
    let raw = local_file::read_bounded(file, size, MAX_RECORD_BYTES).map_err(|_| ())?;
    let saved: SavedBackground<'_> = serde_json::from_slice(&raw).map_err(|_| ())?;
    // Check the actual decoded length, including the distinction between equal-length
    // base64 strings with and without padding, before reserving the decode buffer.
    if saved.image.len() > MAX_ENCODED_BYTES
        || saved.image.len() % 4 != 0
        || saved.image.trim_end_matches('=').len() * 3 / 4 > MAX_IMAGE_BYTES
    {
        return Err(());
    }
    let bytes = STANDARD.decode(saved.image).map_err(|_| ())?;
    let mut background = decode(bytes)?;
    background.opacity = saved
        .opacity
        .and_then(|value| serde_json::from_str::<u64>(value.get()).ok())
        .unwrap_or(u64::from(DEFAULT_OPACITY))
        .clamp(10, 100) as u8;
    Ok(background)
}

fn decode(bytes: Vec<u8>) -> Result<Background, ()> {
    use image::{
        codecs::{gif::GifDecoder, jpeg::JpegDecoder, png::PngDecoder, webp::WebPDecoder},
        ImageFormat,
    };

    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(());
    }
    let source = Cursor::new(bytes.as_slice());
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    let frames = match image::guess_format(&bytes).map_err(|_| ())? {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(source).map_err(|_| ())?;
            decoder.set_limits(limits.clone()).map_err(|_| ())?;
            check_frame_size(&decoder, &limits)?;
            bounded_frames(decoder.into_frames())?
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(source).map_err(|_| ())?;
            if decoder.has_animation() {
                check_frame_size(&decoder, &limits)?;
                bounded_frames(decoder.into_frames())?
            } else {
                still_frame(decoder, limits)?
            }
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::with_limits(source, limits.clone()).map_err(|_| ())?;
            if decoder.is_apng().map_err(|_| ())? {
                check_frame_size(&decoder, &limits)?;
                bounded_frames(decoder.apng().map_err(|_| ())?.into_frames())?
            } else {
                still_frame(decoder, limits)?
            }
        }
        ImageFormat::Jpeg => still_frame(JpegDecoder::new(source).map_err(|_| ())?, limits)?,
        _ => return Err(()),
    };
    Ok(Background {
        image: Arc::new(RenderImage::new(frames)),
        bytes: bytes.into(),
        opacity: DEFAULT_OPACITY,
    })
}

fn check_frame_size(decoder: &impl ImageDecoder, limits: &image::Limits) -> Result<(), ()> {
    let (width, height) = decoder.dimensions();
    limits.check_dimensions(width, height).map_err(|_| ())?;
    let pixels = u64::from(width) * u64::from(height);
    if !(1..=MAX_FRAME_PIXELS).contains(&pixels) {
        return Err(());
    }
    Ok(())
}

fn still_frame(
    mut decoder: impl ImageDecoder,
    mut limits: image::Limits,
) -> Result<Vec<image::Frame>, ()> {
    check_frame_size(&decoder, &limits)?;
    limits.reserve(decoder.total_bytes()).map_err(|_| ())?;
    decoder.set_limits(limits).map_err(|_| ())?;
    let pixels = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| ())?
        .into_rgba8();
    bounded_frames(std::iter::once(Ok(image::Frame::new(pixels))))
}

fn bounded_frames(
    frames: impl Iterator<Item = image::ImageResult<image::Frame>>,
) -> Result<Vec<image::Frame>, ()> {
    let mut decoded = Vec::new();
    let mut pixels = 0;
    for frame in frames {
        let mut frame = frame.map_err(|_| ())?;
        let (width, height) = frame.buffer().dimensions();
        pixels += u64::from(width) * u64::from(height);
        if decoded.len() == MAX_FRAMES || pixels > MAX_TOTAL_PIXELS {
            return Err(());
        }
        for pixel in frame.buffer_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        decoded.push(frame);
    }
    if decoded.is_empty() {
        return Err(());
    }
    Ok(decoded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum ActionError {
    Open,
    Remove,
    Opacity,
    Sync,
}

impl ActionError {
    fn message(self) -> &'static str {
        match self {
            Self::Open => "Couldn't open the image. Choose it again.",
            Self::Remove => "Couldn't remove the background.",
            Self::Opacity => "Couldn't change the background opacity.",
            Self::Sync => "Background changed, but it might not be kept after restart.",
        }
    }
}

fn save(
    store: &RwLock<Option<Background>>,
    path: Option<PathBuf>,
    value: Option<Background>,
    action: ActionError,
) -> Result<(), ActionError> {
    let path = path.ok_or(action)?;
    std::fs::create_dir_all(path.parent().ok_or(action)?).map_err(|_| action)?;
    let raw = value
        .as_ref()
        .map(|v| json!({ "image": STANDARD.encode(&v.bytes), "opacity": v.opacity }))
        .unwrap_or(Value::Null);
    let raw = serde_json::to_vec(&raw).map_err(|_| action)?;
    let result = match write_private(&path, &raw) {
        Ok(()) => Ok(()),
        Err(error) if was_published(&error) => Err(ActionError::Sync),
        Err(_) => return Err(action),
    };
    *store.write().unwrap() = value;
    result
}

fn read_image(path: PathBuf) -> Result<Background, ()> {
    let (file, size) = local_file::open_regular(&path).map_err(|_| ())?;
    let bytes = local_file::read_bounded(file, size, MAX_IMAGE_BYTES).map_err(|_| ())?;
    decode(bytes)
}

/// What the main pane shows over the backdrop, as the web's `Scene`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scene {
    /// An empty chat: the composer alone, the art at full strength under a vignette, or the
    /// plain background without art.
    Empty,
    /// A chat with messages: the art fades to a trace behind a flat reading column.
    Chat,
    /// Another view (dashboard, schedules, an editor tab): the faded art only.
    Panel,
}

/// The scene for the main pane: another view, a chat with something to read, or an empty chat.
pub(crate) fn scene(panel: bool, has_messages: bool) -> Scene {
    if panel {
        Scene::Panel
    } else if has_messages {
        Scene::Chat
    } else {
        Scene::Empty
    }
}

/// How long the art takes to fade, and the reading column to come in.
pub(crate) const FADE: std::time::Duration = std::time::Duration::from_millis(420);
/// The faded art keeps this share of its strength, as the web's `* .12`.
const FADED: f32 = 0.12;
/// The faded art keeps this share of its colour, as the web's `saturate(.3)`.
const SATURATION: f32 = 0.3;

/// The backdrop under the main pane. `fade` runs from 0 (an empty chat's look) to 1 (faded),
/// so a view can animate between them; `column` is the chat's reading width, if it has one.
pub(crate) fn backdrop(scene: Scene, fade: f32, column: Option<f32>, theme: Theme) -> Div {
    let layer = div().absolute().inset_0().overflow_hidden();
    let Some(art) = state().read().unwrap().clone() else {
        // The mock's empty chat has no art and no pattern: the plain background.
        return layer;
    };
    let fade = fade.clamp(0., 1.);
    let corner = px(crate::theme::RADIUS_PANEL - 1.);
    // `saturate(s)` is the colour image at `s` over its grey copy at `1 - s`. At strength `a`
    // that is the grey layer at `a(1 - s) / (1 - a s)` and the colour layer at `a s` above it.
    let strength = f32::from(art.opacity) / 100. * (1. - (1. - FADED) * fade);
    let saturation = 1. - (1. - SATURATION) * fade;
    let colour = strength * saturation;
    let grey = if colour < 1. {
        strength * (1. - saturation) / (1. - colour)
    } else {
        0.
    };
    let picture = |grayscale: bool, opacity: f32| {
        div()
            .absolute()
            .inset_0()
            .opacity(opacity)
            .child(background_image(
                &art.image,
                if grayscale {
                    "background-grey"
                } else {
                    "background-colour"
                },
                theme.motion,
                |image| {
                    image
                        .size_full()
                        .rounded(corner)
                        .grayscale(grayscale)
                        .object_fit(ObjectFit::Cover)
                },
            ))
    };
    layer
        .when(grey > 0., |layer| layer.child(picture(true, grey)))
        .child(picture(false, colour))
        // The vignette fades the art into the panel; it lifts as the art fades.
        .when(fade < 1., |layer| {
            layer.child(
                div().absolute().inset_0().opacity(1. - fade).child(
                    img(vignette(theme.bg))
                        .size_full()
                        .rounded(corner)
                        .object_fit(ObjectFit::Fill),
                ),
            )
        })
        .when_some(column.filter(|_| scene == Scene::Chat), |layer, width| {
            layer.child(reading_column(width, fade, theme))
        })
}

/// A flat column the colour of the panel under the transcript, feathered over 48px each side.
fn reading_column(width: f32, opacity: f32, theme: Theme) -> Div {
    let feather = |angle| {
        div()
            .flex_none()
            .w(px(48.))
            .h_full()
            .bg(gpui::linear_gradient(
                angle,
                gpui::linear_color_stop(theme.bg.opacity(0.), 0.),
                gpui::linear_color_stop(theme.bg, 1.),
            ))
    };
    div()
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .opacity(opacity)
        .child(
            div()
                .flex()
                .h_full()
                .w(px(width + 96.))
                .max_w_full()
                .child(feather(90.))
                .child(div().flex_1().h_full().bg(theme.bg))
                .child(feather(270.)),
        )
}

/// The art's mask, `radial-gradient(ellipse 80% 75% at 50% 42%, black 30%, rgb(0 0 0 / .55)
/// 70%, transparent 100%)`, at a point given as fractions of the pane.
fn art_mask(x: f32, y: f32) -> f32 {
    let distance = (((x - 0.5) / 0.8).powi(2) + ((y - 0.42) / 0.75).powi(2)).sqrt();
    if distance <= 0.3 {
        1.
    } else if distance <= 0.7 {
        1. - 0.45 * (distance - 0.3) / 0.4
    } else {
        (0.55 * (1. - (distance - 0.7) / 0.3)).max(0.)
    }
}

/// The mask drawn the other way round: the panel colour wherever the art should fade. GPUI
/// has no masks, so this small image is stretched over the art. One is kept per colour.
fn vignette(colour: Hsla) -> Arc<RenderImage> {
    const WIDTH: u32 = 160;
    const HEIGHT: u32 = 120;
    static CACHE: OnceLock<RwLock<Option<(Hsla, Arc<RenderImage>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(None));
    if let Some((cached, image)) = cache.read().unwrap().as_ref() {
        if *cached == colour {
            return image.clone();
        }
    }
    let rgba = gpui::Rgba::from(colour);
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    // GPUI's frames are BGRA.
    let pixels = image::RgbaImage::from_fn(WIDTH, HEIGHT, |x, y| {
        let mask = art_mask(
            (x as f32 + 0.5) / WIDTH as f32,
            (y as f32 + 0.5) / HEIGHT as f32,
        );
        image::Rgba([
            channel(rgba.b),
            channel(rgba.g),
            channel(rgba.r),
            channel(1. - mask),
        ])
    });
    let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
    *cache.write().unwrap() = Some((colour, image.clone()));
    image
}

const PRESETS: [(&str, Option<&[u8]>); 4] = [
    ("Plain", None),
    (
        "Red Fuji",
        Some(include_bytes!("../../../assets/backgrounds/red-fuji.webp")),
    ),
    (
        "Plum garden",
        Some(include_bytes!(
            "../../../assets/backgrounds/plum-garden.webp"
        )),
    ),
    ("Your picture", None),
];

fn preset_image(index: usize) -> Option<Arc<Image>> {
    static IMAGES: OnceLock<[Option<Arc<Image>>; 4]> = OnceLock::new();
    IMAGES.get_or_init(|| {
        PRESETS.map(|(_, bytes)| {
            bytes.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Webp, bytes.to_vec())))
        })
    })[index]
        .clone()
}

pub(super) fn render(theme: Theme, cx: &mut Context<Settings>) -> Div {
    let value = state().read().unwrap().clone();
    let mut tiles = div().flex().gap(px(8.));
    for (index, (title, bytes)) in PRESETS.into_iter().enumerate() {
        let selected = match (index, &value, bytes) {
            (0, None, _) => true,
            (_, Some(saved), Some(bytes)) => saved.bytes.as_ref() == bytes,
            (3, Some(saved), None) => !PRESETS
                .iter()
                .filter_map(|(_, bytes)| *bytes)
                .any(|bytes| saved.bytes.as_ref() == bytes),
            _ => false,
        };
        let preview = div()
            .h(px(64.))
            .w_full()
            .rounded(px(6.))
            .overflow_hidden()
            .border_1()
            .border_color(if selected { theme.accent } else { theme.line })
            .bg(theme.bg)
            .flex()
            .items_center()
            .justify_center()
            .when_some(preset_image(index), |preview, image| {
                preview.child(img(image).size_full().object_fit(ObjectFit::Cover))
            })
            .when(index == 3, |preview| {
                preview.child(icons::icon(icons::PLUS, px(14.), theme.secondary))
            });
        tiles = tiles.child(
            div()
                .id(("background-preset", index))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(if selected {
                    theme.text
                } else {
                    theme.secondary
                })
                .hover(move |tile| tile.text_color(theme.text))
                .child(preview)
                .child(title)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let action = match (index, bytes) {
                        (3, _) => Action::Choose,
                        (_, Some(bytes)) => Action::Preset(bytes),
                        _ => Action::Plain,
                    };
                    request(this, action, cx);
                })),
        );
    }
    let mut slot = div().p(px(13.)).child(tiles);
    if let Some(value) = value.clone() {
        slot = slot.child(
            div()
                .relative()
                .mt(px(10.))
                .h(px(150.))
                .mb(px(10.))
                .rounded(px(8.))
                .overflow_hidden()
                .child(background_image(
                    &value.image,
                    "background-preview",
                    theme.motion,
                    |image| {
                        image
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .opacity(f32::from(value.opacity) / 100.)
                    },
                ))
                .child(div().absolute().right(px(10.)).bottom(px(10.)).child(
                    outline_button("remove-chat-background", "Remove", theme).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            request(this, Action::Plain, cx);
                        }),
                    ),
                )),
        );
    }
    let mut card = card(theme).child(slot);
    if let Some(value) = value {
        let mut opacity = segments(theme);
        for amount in [10, 30, 50, 75, 100] {
            opacity = opacity.child(
                segment(
                    ("background-opacity", amount as usize),
                    &format!("{amount}%"),
                    value.opacity == amount,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    request(this, Action::Opacity(amount), cx);
                })),
            );
        }
        card = card.child(
            row(theme, true)
                .border_t_1()
                .border_color(theme.line)
                .child(row_text("Opacity", "", theme))
                .child(opacity),
        );
    }
    card
}

// GPUI's animated image state is keyed by element ID. A different image must
// start at frame zero, even if the previous image was still animating.
fn background_image(
    image: &Arc<RenderImage>,
    key: &'static str,
    motion: bool,
    style: impl FnOnce(Img) -> Img,
) -> AnyElement {
    let element = style(img(image.clone()));
    if motion && image.frame_count() > 1 {
        element
            .id((key, Arc::as_ptr(image) as usize))
            .into_any_element()
    } else {
        element.into_any_element()
    }
}

pub(in crate::settings) enum Action {
    Plain,
    Preset(&'static [u8]),
    Choose,
    Opacity(u8),
}

fn request(this: &mut Settings, action: Action, cx: &mut Context<Settings>) {
    let opened = this.page_opened;
    if this.background_saving {
        this.background_pending = Some((action, opened));
    } else {
        apply_action(this, action, opened, cx);
    }
}

fn apply_action(this: &mut Settings, action: Action, opened: Instant, cx: &mut Context<Settings>) {
    this.background_upload = None;
    match action {
        Action::Plain => publish(this, None, ActionError::Remove, cx),
        Action::Preset(bytes) => load(this, cx, async move {
            Some(
                tokio::task::spawn_blocking(move || decode(bytes.to_vec()))
                    .await
                    .unwrap_or(Err(())),
            )
        }),
        Action::Choose if this.page_opened == opened => choose(this, cx),
        Action::Choose => {}
        Action::Opacity(amount) => {
            let Some(mut value) = state().read().unwrap().clone() else {
                return;
            };
            value.opacity = amount;
            publish(this, Some(value), ActionError::Opacity, cx);
        }
    }
}

fn publish(
    this: &mut Settings,
    value: Option<Background>,
    action: ActionError,
    cx: &mut Context<Settings>,
) {
    this.background_saving = true;
    let path = file();
    let writing = crate::net::spawn(cx, async move {
        tokio::task::spawn_blocking(move || save(state(), path, value, action))
            .await
            .unwrap_or(Err(action))
    });
    cx.spawn(async move |view, cx| {
        let result = writing.await;
        let _ = view.update(cx, |this, cx| {
            this.background_saving = false;
            if let Err(error) = result {
                crate::toast::show(error.message(), cx);
            }
            if matches!(result, Ok(()) | Err(ActionError::Sync)) {
                cx.refresh_windows();
            }
            if let Some((action, opened)) = this.background_pending.take() {
                apply_action(this, action, opened, cx);
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn load(
    this: &mut Settings,
    cx: &mut Context<Settings>,
    work: impl Future<Output = Option<Result<Background, ()>>> + Send + 'static,
) {
    let reading = crate::net::spawn(cx, work);
    this.background_upload = Some(cx.spawn(async move |view, cx| {
        let result = reading.await;
        let _ = view.update(cx, |this, cx| {
            this.background_upload = None;
            match result {
                Some(Ok(image)) => publish(this, Some(image), ActionError::Open, cx),
                Some(Err(())) => crate::toast::show(ActionError::Open.message(), cx),
                None => {}
            }
        });
    }));
    cx.notify();
}

fn choose(this: &mut Settings, cx: &mut Context<Settings>) {
    let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Choose image or GIF".into()),
    });
    load(this, cx, async move {
        match picked.await {
            Ok(Ok(paths)) => {
                let path = paths?.into_iter().next()?;
                Some(
                    tokio::task::spawn_blocking(move || read_image(path))
                        .await
                        .unwrap_or(Err(())),
                )
            }
            _ => Some(Err(())),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn raster() -> Vec<u8> {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        let mut bytes = Cursor::new(Vec::new());
        pixels
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn failed_open_keeps_image_and_reports_only_the_picker_error() {
        let old = raster();
        let store = RwLock::new(Some(decode(old.clone()).unwrap()));
        let path = std::env::current_exe().unwrap().join("missing.gif");
        let result = read_image(path)
            .map_err(|_| ActionError::Open)
            .and_then(|image| save(&store, None, Some(image), ActionError::Open));
        assert_eq!(result, Err(ActionError::Open));
        assert_eq!(
            store.read().unwrap().as_ref().unwrap().bytes.as_ref(),
            &old[..]
        );
    }

    #[test]
    fn failed_opacity_write_keeps_old_image_and_opacity() {
        let old = decode(raster()).unwrap();
        let store = RwLock::new(Some(old.clone()));
        let next = Background { opacity: 75, ..old };
        let path = std::env::current_exe()
            .unwrap()
            .join("desktop-background.json");
        assert_eq!(
            save(&store, Some(path), Some(next), ActionError::Opacity),
            Err(ActionError::Opacity)
        );
        assert_eq!(store.read().unwrap().as_ref().unwrap().opacity, 30);
    }

    #[test]
    fn only_bounded_local_raster_images_are_accepted() {
        assert!(decode(raster()).is_ok());
        for bytes in [
            b"<svg/>".to_vec(),
            b"https://example.com/image.png".to_vec(),
            vec![0; MAX_IMAGE_BYTES + 1],
            b"GIF89a".to_vec(),
            b"\x89PNG\r\n\x1a\n".to_vec(),
            b"\xff\xd8\xff".to_vec(),
            b"RIFF0000WEBP".to_vec(),
        ] {
            assert!(decode(bytes).is_err());
        }
    }
    #[test]
    fn an_empty_chat_a_conversation_and_other_views_get_their_own_scene() {
        assert_eq!(scene(false, false), Scene::Empty);
        assert_eq!(scene(false, true), Scene::Chat);
        assert_eq!(scene(true, false), Scene::Panel);
        assert_eq!(scene(true, true), Scene::Panel);
    }
    #[test]
    fn the_masks_follow_the_web_gradients() {
        assert_eq!(art_mask(0.5, 0.42), 1.);
        // 70 % of the way out along the width keeps .55 of the art.
        assert!((art_mask(0.5 + 0.8 * 0.7, 0.42) - 0.55).abs() < 1e-5);
        assert!(art_mask(0.5 + 0.8, 0.42) < 1e-5);
        assert_eq!(art_mask(-0.5, 0.42), 0.);
    }
}
