//! Device-local chat image. Uploads never leave this client.
use crate::features::notice::Notices;
use crate::platform::preferences::{self, Preference};
use base64::{engine::general_purpose::STANDARD, Engine};
use dioxus::prelude::*;
use kanto_frontend_shared::background_pixels::{self, Effect};
use serde::{Deserialize, Serialize};

const RED_FUJI: Asset = asset!("/assets/backgrounds/red-fuji.webp");
const FUJI_PRESET: &str = "red-fuji";
const PLUM_GARDEN: Asset = asset!("/assets/backgrounds/plum-garden.webp");
const PLUM_PRESET: &str = "plum-garden";

mod dither;

#[component]
fn WidePicture(image: String, effect: Effect, #[props(default)] preview: bool) -> Element {
    let alt = if preview {
        "Chat background preview"
    } else {
        ""
    };
    #[cfg(target_arch = "wasm32")]
    if effect.enabled && !image.starts_with(GIF_PREFIX) {
        return rsx! { dither::Picture { src: picture_url(&image), alt, effect, dotted: true, class: "kanto-wide-backdrop-art", opacity: 1.0 } };
    }
    rsx! { img { class: "kanto-wide-backdrop-art", src: picture_url(&image), alt } }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Background {
    image: String,
    opacity: u8,
    effect: Effect,
    #[serde(skip)]
    animated_gif: bool,
}
impl Background {
    fn visible(&self, reduced: bool) -> bool {
        !reduced || !self.animated_gif
    }
}
fn undithered() -> Effect {
    Effect {
        enabled: false,
        ..Effect::default()
    }
}
#[derive(Clone, Copy, PartialEq)]
struct Owner {
    value: Signal<Option<Background>>,
    saved: Signal<bool>,
    busy: Signal<bool>,
    ready: Signal<bool>,
    read_error: Signal<Option<ReadError>>,
    scope: ScopeId,
}
fn use_owner() -> Owner {
    use_context_provider(|| Owner {
        value: Signal::new(None),
        // Only a successful read with no record opts into the wide default.
        saved: Signal::new(true),
        busy: Signal::new(false),
        ready: Signal::new(false),
        read_error: Signal::new(None),
        scope: dioxus::core::current_scope_id(),
    })
}

pub(super) fn provide() {
    let owner = use_owner();
    use_effect(move || owner.read());
}

#[derive(Clone, Copy, PartialEq)]
enum ReadError {
    Unavailable,
    Invalid,
}

async fn read_background() -> Result<Option<Option<Background>>, ReadError> {
    let raw = preferences::load(Preference::ChatBackground)
        .await
        .map_err(|_| ReadError::Unavailable)?;
    decode(raw).map_err(|_| ReadError::Invalid)
}

impl Owner {
    fn read(mut self) {
        if *self.busy.peek() || *self.ready.peek() {
            return;
        }
        self.busy.set(true);
        self.read_error.set(None);
        dioxus::core::Runtime::current().spawn(self.scope, async move {
            self.accept_read(super::retry_device_read(read_background).await);
            self.busy.set(false);
        });
    }

    fn accept_read(&mut self, result: Result<Option<Option<Background>>, ReadError>) {
        // Missing and explicitly cleared are different; neither is a read failure.
        match result {
            Ok(value) => {
                self.saved.set(value.is_some());
                self.value.set(value.flatten());
                self.ready.set(true);
                self.read_error.set(None);
            }
            Err(error) => self.read_error.set(Some(error)),
        }
    }
}

fn decode(raw: Option<String>) -> Result<Option<Option<Background>>, ()> {
    raw.map(|raw| {
        let mut value: Option<Background> = serde_json::from_str(&raw).map_err(|_| ())?;
        if let Some(value) = &mut value {
            if background_pixels::opacity(value.opacity).is_none() || !value.effect.valid() {
                return Err(());
            }
            value.animated_gif = check_image(&value.image).ok_or(())?;
        }
        Ok(value)
    })
    .transpose()
}

fn picture_url(image: &str) -> String {
    match image {
        FUJI_PRESET => RED_FUJI.to_string(),
        PLUM_PRESET => PLUM_GARDEN.to_string(),
        _ => image.to_owned(),
    }
}

const MAX_IMAGE_BYTES: usize = preferences::CHAT_BACKGROUND_IMAGE_BYTES;
#[cfg(any(target_arch = "wasm32", test))]
const GIF_PREFIX: &str = "data:image/gif;base64,";

fn raster_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

// A successful check reports whether the GIF has motion, without putting
// anything other than the original picture in device storage.
fn check_image(value: &str) -> Option<bool> {
    if matches!(value, FUJI_PRESET | PLUM_PRESET) {
        return Some(false);
    }
    let (mime, encoded) = value.strip_prefix("data:")?.split_once(";base64,")?;
    if encoded.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let bytes = STANDARD.decode(encoded).ok()?;
    if bytes.len() > MAX_IMAGE_BYTES || raster_mime(&bytes)? != mime {
        return None;
    }
    kanto_platform::raster::check(&bytes, mime)
}

const SAVE_ERROR: &str = "Couldn't save the picture.";

fn clear_invalid(mut owner: Owner, feedback: Notices) {
    if *owner.busy.peek() || *owner.read_error.peek() != Some(ReadError::Invalid) {
        return;
    }
    owner.busy.set(true);
    dioxus::core::Runtime::current().spawn(owner.scope, async move {
        // Retry the read first so we never clear a picture that now loads or
        // overwrite storage we cannot read.
        match read_background().await {
            Err(ReadError::Invalid) if owner.busy.try_peek().is_ok() => {
                match preferences::save(Preference::ChatBackground, "null".to_owned()).await {
                    Ok(()) => owner.accept_read(Ok(Some(None))),
                    Err(_) => feedback.show(SAVE_ERROR),
                }
            }
            result => owner.accept_read(result),
        }
        owner.busy.set(false);
    });
}

fn save(owner: Owner, value: Option<Background>, feedback: Notices) {
    let writable = value.clone();
    persist(owner, value, feedback, async move {
        let raw = serde_json::to_string(&writable).map_err(|_| ())?;
        preferences::save(Preference::ChatBackground, raw)
            .await
            .map_err(|_| ())
    });
}

fn persist(
    mut owner: Owner,
    value: Option<Background>,
    feedback: Notices,
    write: impl std::future::Future<Output = Result<(), ()>> + 'static,
) {
    if *owner.busy.peek() || !*owner.ready.peek() {
        return;
    }
    owner.busy.set(true);
    dioxus::core::Runtime::current().spawn(owner.scope, async move {
        match write.await {
            Ok(()) => {
                owner.value.set(value);
                owner.saved.set(true);
            }
            Err(()) => feedback.show(SAVE_ERROR),
        }
        owner.busy.set(false);
    });
}

#[component]
pub(crate) fn ChatBackdrop() -> Element {
    // The wide layout draws the art once under the whole main pane.
    let wide = crate::routes::use_wide_layout();
    let Some(owner) = try_consume_context::<Owner>().filter(|_| !wide) else {
        return rsx! {};
    };
    rsx! {
        if let Some(value) = (owner.value)() {
            Picture { value, class: "settings-chat-backdrop", alt: "" }
        }
    }
}
#[component]
fn Picture(value: Background, class: &'static str, alt: &'static str) -> Element {
    if !value.visible(super::motion_reduced()) {
        return rsx! {};
    }
    let opacity = background_pixels::opacity(value.opacity).unwrap_or(1.0);
    #[cfg(target_arch = "wasm32")]
    if value.effect.enabled && !value.image.starts_with(GIF_PREFIX) {
        return rsx! { dither::Picture { src: picture_url(&value.image), alt, effect: value.effect, dotted: false, class, opacity } };
    }
    rsx! { img { class, src: picture_url(&value.image), alt, style: format!("opacity:{opacity}") } }
}

/// What the wide main pane shows over its backdrop.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Scene {
    /// An empty chat: the composer alone, art at full strength.
    Empty,
    /// A chat with messages: faded art and a reading column.
    Chat,
    /// Scheduled, Dashboard or an editor tab: faded art only.
    Panel,
}

/// The scene for the main pane: another view, a chat with something to read,
/// or an empty chat.
pub(crate) fn scene(panel: bool, has_messages: bool) -> Scene {
    if panel {
        Scene::Panel
    } else if has_messages {
        Scene::Chat
    } else {
        Scene::Empty
    }
}

fn wide_background(saved: bool, value: Option<Background>) -> Option<Background> {
    if saved {
        value
    } else {
        Some(Background {
            image: FUJI_PRESET.into(),
            opacity: background_pixels::DEFAULT_OPACITY,
            effect: Effect::default(),
            animated_gif: false,
        })
    }
}

/// The wide main pane's backdrop. It sits under every view, so the art reads
/// the same in each tab.
#[component]
pub(crate) fn WideBackdrop(scene: Scene) -> Element {
    let owner = try_consume_context::<Owner>();
    let reduced = super::motion_reduced();
    let art = owner
        .filter(|owner| (owner.ready)())
        .and_then(|owner| wide_background((owner.saved)(), (owner.value)()))
        .filter(|art| art.visible(reduced));
    let state = match scene {
        Scene::Empty => "empty",
        Scene::Chat => "chat",
        Scene::Panel => "panel",
    };
    let strength = art
        .as_ref()
        .map_or(1.0, |art| f64::from(art.opacity) / 100.0);
    let has_art = art.is_some();
    rsx! {
        style { dangerous_inner_html: include_str!("backdrop.css") }
        div { class: "kanto-wide-backdrop", aria_hidden: "true",
            "data-state": state, "data-art": has_art.to_string(), "data-reduced": reduced.to_string(),
            style: "--backdrop-strength:{strength}",
            if let Some(art) = art {
                WidePicture { image: art.image, effect: art.effect }
                if scene == Scene::Chat { div { class: "kanto-reading-column" } }
            }
        }
    }
}

const ACCEPT: &str = "image/png,image/jpeg,image/gif,image/webp";

/// Reads a picked image and saves it as the chat background.
fn choose(mut owner: Owner, feedback: Notices, event: FormEvent) {
    if *owner.busy.peek() || !*owner.ready.peek() {
        return;
    }
    let Some(file) = event.files().into_iter().next() else {
        return;
    };
    if file.size() > MAX_IMAGE_BYTES as u64 {
        feedback.show("Choose an image smaller than 4 MB.");
        return;
    }
    owner.busy.set(true);
    dioxus::core::Runtime::current().spawn(owner.scope, async move {
        let result = file
            .read_bytes()
            .await
            .map_err(|_| "Couldn't read that image.")
            .and_then(|bytes| {
                if bytes.len() > MAX_IMAGE_BYTES {
                    return Err("Choose an image smaller than 4 MB.");
                }
                let mime = raster_mime(&bytes).ok_or("Choose a PNG, JPEG, WebP or GIF image.")?;
                let animated_gif = kanto_platform::raster::check(&bytes, mime)
                    .ok_or("Couldn't read that image.")?;
                Ok(Background {
                    image: format!("data:{mime};base64,{}", STANDARD.encode(&bytes)),
                    opacity: 30,
                    animated_gif,
                    effect: owner
                        .value
                        .peek()
                        .as_ref()
                        .map_or_else(undithered, |value| value.effect),
                })
            });
        owner.busy.set(false);
        match result {
            // If the chooser closed during the file read, don't start a new write.
            Ok(value) if owner.busy.try_peek().is_ok() => save(owner, Some(value), feedback),
            Ok(_) => {}
            Err(error) => feedback.show(error),
        }
    });
}

fn is_custom(value: Option<&Background>) -> bool {
    value.is_some_and(|value| !matches!(value.image.as_str(), FUJI_PRESET | PLUM_PRESET))
}

#[component]
fn BackgroundTiles(
    owner: Owner,
    feedback: Notices,
    busy: bool,
    background: Option<Background>,
) -> Element {
    let selected = background.as_ref().map(|value| value.image.as_str());
    let plain = selected.is_none();
    let custom = is_custom(background.as_ref());
    let custom_preview = background
        .as_ref()
        .filter(|value| custom && value.visible(super::motion_reduced()));
    let effect = background
        .as_ref()
        .map_or_else(Effect::default, |value| value.effect);
    rsx! {
        style { dangerous_inner_html: include_str!("background-tiles.css") }
        div { class: "sk-backdrop-picker", role: "radiogroup", aria_label: "Chat background",
            button { r#type: "button", role: "radio", class: "sk-backdrop-tile", aria_checked: plain.to_string(), disabled: busy,
                onclick: move |_| if !plain { save(owner, None, feedback) },
                span { class: "sk-backdrop-thumb plain" } span { "Plain" } }
            for (preset, label) in [(FUJI_PRESET, "Red Fuji"), (PLUM_PRESET, "Plum garden")] {
                { let on = selected == Some(preset); rsx! { button { key: "{preset}", r#type: "button", role: "radio", class: "sk-backdrop-tile",
                    aria_checked: on.to_string(), disabled: busy,
                    onclick: move |_| if !on {
                        save(owner, Some(Background { image: preset.into(), opacity: background_pixels::DEFAULT_OPACITY, effect, animated_gif: false }), feedback);
                    },
                    span { class: "sk-backdrop-thumb", style: format!("background-image:url({})", picture_url(preset)) }
                    span { "{label}" }
                } } }
            }
            label { role: "radio", class: "sk-backdrop-tile", aria_checked: custom.to_string(),
                span { class: "sk-backdrop-thumb",
                    if let Some(value) = custom_preview {
                        img { src: value.image.clone(), alt: "" }
                    } else if !custom {
                        crate::features::settings::kit::SkIcon { name: "plus" }
                    }
                }
                span { "Your picture" }
                input { class: "sk-backdrop-file", r#type: "file", accept: ACCEPT, aria_label: "Choose an image or GIF", disabled: busy,
                    onchange: move |event: FormEvent| choose(owner, feedback, event) }
            }
        }
    }
}

#[component]
fn BackgroundReadError(owner: Owner, feedback: Notices) -> Element {
    rsx! {
        if let Some(error) = (owner.read_error)() {
            div {
                p { role: "status", "Couldn't load the saved picture." }
                button { class: "kanto-button", r#type: "button", disabled: (owner.busy)(), onclick: move |_| owner.read(), "Retry" }
                if error == ReadError::Invalid {
                    button { class: "kanto-button", r#type: "button", disabled: (owner.busy)(), onclick: move |_| clear_invalid(owner, feedback), "Remove saved picture" }
                }
            }
        }
    }
}

/// Wide Appearance › Chat background: pick a picture and its opacity.
/// The chat keeps a feathered reading column over the picture.
#[component]
pub(crate) fn DesktopBackgroundSettings() -> Element {
    use crate::features::settings::kit::{SkRow, SkSection};
    let Some(owner) = try_consume_context::<Owner>() else {
        return rsx! {};
    };
    let feedback = crate::features::notice::use_notices();
    let busy = (owner.busy)() || !(owner.ready)();
    let background = (owner.ready)()
        .then(|| wide_background((owner.saved)(), (owner.value)()))
        .flatten();
    let custom = is_custom(background.as_ref());
    rsx! {
        SkSection { title: "Chat background",
            div { class: "sk-card",
                div { class: "sk-backdrop-slot",
                    BackgroundReadError { owner, feedback }
                    BackgroundTiles { owner, feedback, busy, background: background.clone() }
                    if let Some(value) = background.clone().filter(|_| (owner.ready)()) {
                        div { class: "sk-backdrop-preview", style: format!("--backdrop-strength:{}", f64::from(value.opacity) / 100.0),
                            if custom {
                                Picture { value: value.clone(), class: "settings-background-preview-art", alt: "Chat background preview" }
                                span { class: "sk-backdrop-actions",
                                    label { class: "sk-btn", "Replace"
                                        input { class: "sk-file-input", r#type: "file", accept: ACCEPT, aria_label: "Replace the picture", disabled: busy,
                                            onchange: move |event: FormEvent| choose(owner, feedback, event) } }
                                    button { r#type: "button", class: "sk-btn", disabled: busy, onclick: move |_| save(owner, None, feedback), "Remove" }
                                }
                            } else {
                                WidePicture { image: value.image.clone(), effect: value.effect, preview: true }
                            }
                        }
                    }
                }
                if let Some(value) = background.as_ref() {
                    SkRow { title: "Opacity",
                        end: rsx! {
                            input { class: "sk-slider", r#type: "range", min: "10", max: "100", step: "5", value: "{value.opacity}", aria_label: "Background opacity", disabled: busy,
                                style: format!("--fill:{}%", (f64::from(value.opacity) - 10.0) / 90.0 * 100.0),
                                onchange: move |e: FormEvent| if let (Ok(opacity), Some(mut value)) = (e.value().parse::<u8>(), wide_background((owner.saved)(), (owner.value)())) { value.opacity = opacity.clamp(10, 100); save(owner, Some(value), feedback); } }
                            span { class: "sk-value", "{value.opacity}%" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATIC_GIF: &str = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAkQBADs=";

    #[test]
    fn saved_pattern_changes_the_pixels_painted_by_the_canvas() {
        use background_pixels::{Grid, Pattern};
        let mut value = wide_background(false, None).unwrap();
        let grid = Grid {
            columns: 1,
            rows: 1,
            cell_device_pixels: 1,
        };
        let source = vec![100, 128, 240, 77];
        let original = dither::pixels(source.clone(), grid, value.effect, [0; 3], false);
        value.effect.pattern = Pattern::Smooth;
        let restored = decode(Some(serde_json::to_string(&value).unwrap()))
            .unwrap()
            .flatten()
            .unwrap();
        assert_ne!(
            original,
            dither::pixels(source, grid, restored.effect, [0; 3], false)
        );
    }

    #[test]
    fn wide_backdrop_shows_the_dotted_field_only_when_empty_and_without_art() {
        fn fixture(props: WideBackdropProps) -> Element {
            rsx! { WideBackdrop { scene: props.scene } }
        }
        fn scene(scene: Scene) -> String {
            let mut dom = VirtualDom::new_with_props(fixture, WideBackdropProps { scene });
            dom.rebuild_in_place();
            dioxus::ssr::render(&dom)
        }
        let empty = scene(Scene::Empty);
        assert!(empty.contains("data-state=\"empty\""));
        assert!(empty.contains("data-art=\"false\""));
        assert!(!empty.contains("class=\"kanto-reading-column"));
        assert!(scene(Scene::Chat).contains("data-state=\"chat\""));
        assert!(scene(Scene::Panel).contains("data-state=\"panel\""));
        let css = include_str!("backdrop.css");
        assert!(css.contains("calc(var(--backdrop-strength, 1) * .12)"));
        assert!(css.contains("saturate(.3)"));
        assert!(!css.contains('#'), "colours come from tokens");
        for rule in css.split('}') {
            let selector = rule
                .rsplit("*/")
                .next()
                .unwrap()
                .split('{')
                .next()
                .unwrap()
                .trim();
            if selector.is_empty()
                || selector.starts_with("@keyframes")
                || selector.starts_with("from")
            {
                continue;
            }
            assert!(
                selector.starts_with(".kanto-app[data-phone=false] "),
                "{selector}"
            );
        }
    }

    #[test]
    fn wide_background_selects_absent_custom_and_cleared_preferences() {
        let default = wide_background(false, None).unwrap();
        assert_eq!((default.image.as_str(), default.opacity), (FUJI_PRESET, 35));
        let restored = decode(Some(serde_json::to_string(&default).unwrap()))
            .unwrap()
            .flatten();
        assert!(restored.as_ref() == Some(&default));
        let custom = Background {
            image: format!("{GIF_PREFIX}{STATIC_GIF}"),
            opacity: 65,
            effect: undithered(),
            animated_gif: false,
        };
        let selected = wide_background(true, Some(custom.clone())).unwrap();
        assert!(selected == custom);
        assert!(wide_background(true, serde_json::from_str("null").unwrap()).is_none());
    }

    #[test]
    fn unreadable_background_keeps_the_previous_picture_and_offers_a_read_retry() {
        fn fixture() -> Element {
            let mut owner = use_owner();
            use_hook(|| {
                let previous = Background {
                    image: format!("{GIF_PREFIX}{STATIC_GIF}"),
                    opacity: 65,
                    effect: undithered(),
                    animated_gif: false,
                };
                owner.value.set(Some(previous.clone()));
                owner.accept_read(decode(Some("{".into())).map_err(|_| ReadError::Invalid));
                assert!(owner.value.peek().as_ref() == Some(&previous));
                assert!(!*owner.ready.peek());
            });
            rsx! { DesktopBackgroundSettings {} }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("load the saved picture."));
        assert!(html.contains("Retry"));
        assert!(html.contains("Remove saved picture"));
        assert!(!html.contains("role=\"alert\""));
    }

    #[test]
    fn rejected_picture_save_keeps_the_previous_picture_and_shows_the_notice() {
        fn fixture() -> Element {
            use_context_provider(|| Signal::new(crate::models::AppState::default()));
            use_owner();
            rsx! {}
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let (owner, app) = dom.in_scope(ScopeId::APP, || {
            let mut owner = consume_context::<Owner>();
            let app = consume_context::<Signal<crate::models::AppState>>();
            let picture = Background {
                image: FUJI_PRESET.into(),
                opacity: 65,
                effect: Effect::default(),
                animated_gif: false,
            };
            owner.accept_read(Ok(Some(Some(picture))));
            persist(owner, None, app.into(), async { Err(()) });
            (owner, app)
        });
        dom.render_immediate_to_vec();
        assert!(owner.value.peek().as_ref().is_some_and(|v| v.opacity == 65));
        assert!(*owner.saved.peek());
        assert!(!*owner.busy.peek());
        assert_eq!(app.peek().ui.notice.text(), Some(SAVE_ERROR));
    }

    #[test]
    fn background_only_accepts_local_raster_images() {
        const ANIMATED_GIF: &str =
            "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAkQBACwAAAAAAQABAAACAkQBADs=";
        for (image, animated_gif) in [(STATIC_GIF, false), (ANIMATED_GIF, true)] {
            let raw = serde_json::to_string(&Background {
                image: format!("data:image/gif;base64,{image}"),
                opacity: 65,
                effect: undithered(),
                animated_gif: false,
            })
            .unwrap();
            let restored = decode(Some(raw)).unwrap().flatten().unwrap();
            assert!(restored.visible(false));
            assert_eq!(restored.visible(true), !animated_gif);
        }
        let mut truncated = STANDARD.decode(ANIMATED_GIF).unwrap();
        assert_eq!(truncated.pop(), Some(b';'));
        assert!(check_image(&format!("{GIF_PREFIX}{}", STANDARD.encode(&truncated))).is_none());
        // An incomplete third image descriptor after two intact frames.
        truncated.extend_from_slice(&[0x2c, 0, 0]);
        assert!(check_image(&format!("{GIF_PREFIX}{}", STANDARD.encode(&truncated))).is_none());

        for value in [
            "data:image/gif;base64,R0lGODlh",
            "data:image/png;base64,iVBORw0KGgo=",
            "https://example.com/image.png",
            "data:image/svg+xml,<svg>",
            "data:image/png;base64,not base64",
            "data:image/jpeg;base64,R0lGODlh",
            "javascript:alert(1)",
        ] {
            assert!(check_image(value).is_none());
        }
    }
}
