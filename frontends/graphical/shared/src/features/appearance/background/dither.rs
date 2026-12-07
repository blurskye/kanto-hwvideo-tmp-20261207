//! Static canvas consumer. One decoded source is shared by mounted backdrops.
#[cfg(any(target_arch = "wasm32", test))]
use kanto_frontend_shared::background_pixels::{self, Effect as PixelEffect, Grid};

#[cfg(any(target_arch = "wasm32", test))]
pub(super) fn pixels(
    rgba: Vec<u8>,
    grid: Grid,
    effect: PixelEffect,
    ink: [u8; 3],
    dotted: bool,
) -> Option<Vec<u8>> {
    background_pixels::transform(rgba, grid, effect, ink, false, dotted)
}

#[cfg(target_arch = "wasm32")]
pub(super) use browser::Picture;

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use dioxus::prelude::*;
    use std::{
        cell::RefCell,
        collections::HashMap,
        rc::{Rc, Weak},
    };
    use wasm_bindgen::{closure::Closure, Clamped, JsCast, JsValue};
    use web_sys::{
        CanvasRenderingContext2d, Event, HtmlCanvasElement, HtmlImageElement, MediaQueryList,
        ResizeObserver,
    };

    fn canvas(width: u32, height: u32) -> Result<HtmlCanvasElement, JsValue> {
        let canvas: HtmlCanvasElement = web_sys::window()
            .unwrap()
            .document()
            .unwrap()
            .create_element("canvas")?
            .dyn_into()?;
        canvas.set_width(width);
        canvas.set_height(height);
        Ok(canvas)
    }
    fn context(canvas: &HtmlCanvasElement) -> Result<CanvasRenderingContext2d, JsValue> {
        Ok(canvas.get_context("2d")?.ok_or(JsValue::NULL)?.dyn_into()?)
    }

    struct Source {
        image: HtmlImageElement,
        frame: RefCell<Option<HtmlCanvasElement>>,
    }
    impl Source {
        fn frame(&self) -> Result<HtmlCanvasElement, JsValue> {
            if let Some(frame) = self.frame.borrow().as_ref() {
                return Ok(frame.clone());
            }
            let (iw, ih) = (
                f64::from(self.image.natural_width()),
                f64::from(self.image.natural_height()),
            );
            if iw == 0.0 || ih == 0.0 {
                return Err(JsValue::NULL);
            }
            let bound = (f64::from(background_pixels::MAX_SOURCE_EDGE) / iw.max(ih)).min(1.0);
            let source = canvas(
                (iw * bound).round().max(1.0) as u32,
                (ih * bound).round().max(1.0) as u32,
            )?;
            context(&source)?.draw_image_with_html_image_element_and_dw_and_dh(
                &self.image,
                0.0,
                0.0,
                f64::from(source.width()),
                f64::from(source.height()),
            )?;
            *self.frame.borrow_mut() = Some(source.clone());
            Ok(source)
        }
    }
    thread_local! {
        static SOURCES: RefCell<HashMap<String, Weak<Source>>> = RefCell::new(HashMap::new());
    }
    fn shared_source(src: &str) -> Result<Rc<Source>, JsValue> {
        SOURCES.with(|sources| {
            let mut sources = sources.borrow_mut();
            sources.retain(|_, source| source.strong_count() > 0);
            if let Some(source) = sources.get(src).and_then(Weak::upgrade) {
                return Ok(source);
            }
            let image = HtmlImageElement::new()?;
            image.set_src(src);
            let source = Rc::new(Source {
                image,
                frame: RefCell::new(None),
            });
            sources.insert(src.to_owned(), Rc::downgrade(&source));
            Ok(source)
        })
    }

    fn paint(
        target: &HtmlCanvasElement,
        source: &Source,
        effect: PixelEffect,
        dotted: bool,
        ink: [u8; 3],
    ) -> Result<(), JsValue> {
        let frame = source.frame()?;
        let pane = target.parent_element().ok_or(JsValue::NULL)?;
        let rect = pane.get_bounding_client_rect();
        let (width, height) = (rect.width(), rect.height());
        let zoom = width / f64::from(pane.client_width().max(1));
        let dpr = web_sys::window().unwrap().device_pixel_ratio().max(0.1);
        let grid = Grid::for_view(width, height, dpr, effect).ok_or(JsValue::NULL)?;
        let (out_width, out_height) = grid.output_dimensions(dotted).ok_or(JsValue::NULL)?;
        let Grid {
            columns,
            rows,
            cell_device_pixels,
        } = grid;
        let cell = cell_device_pixels as f64 / dpr;
        let cells = canvas(columns as u32, rows as u32)?;
        let ctx = context(&cells)?;
        let scale =
            (width / f64::from(frame.width())).max(height / f64::from(frame.height())) / cell;
        let (w, h) = (
            f64::from(frame.width()) * scale,
            f64::from(frame.height()) * scale,
        );
        ctx.draw_image_with_html_canvas_element_and_dw_and_dh(
            &frame,
            (width / cell - w) / 2.0,
            (height / cell - h) / 2.0,
            w,
            h,
        )?;
        let rgba = ctx
            .get_image_data(0.0, 0.0, columns as f64, rows as f64)?
            .data()
            .0;
        let pixels = pixels(rgba, grid, effect, ink, dotted).ok_or(JsValue::NULL)?;
        target.set_width(out_width as u32);
        target.set_height(out_height as u32);
        target
            .style()
            .set_property("width", &format!("{}px", columns as f64 * cell / zoom))?;
        target
            .style()
            .set_property("height", &format!("{}px", rows as f64 * cell / zoom))?;
        let pixels = web_sys::ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(&pixels),
            target.width(),
            target.height(),
        )?;
        context(target)?.put_image_data(&pixels, 0.0, 0.0)?;
        target.set_attribute("data-painted-src", &source.image.src())?;
        target.set_attribute("data-painted", "true")?;
        Ok(())
    }

    struct Renderer {
        source: Rc<Source>,
        resize: ResizeObserver,
        resolution: MediaQueryList,
        repaint: Closure<dyn FnMut()>,
        changed: Closure<dyn FnMut(Event)>,
    }
    impl Renderer {
        fn new(
            target: HtmlCanvasElement,
            src: &str,
            mut revision: Signal<u32>,
            effect: PixelEffect,
            dotted: bool,
        ) -> Result<Self, JsValue> {
            let source = shared_source(src)?;
            let picture = source.clone();
            let pane = target.parent_element().ok_or(JsValue::NULL)?;
            let repaint = Closure::<dyn FnMut()>::new(move || {
                // Decorative art stays silent if the browser cannot paint it.
                let ink = web_sys::window()
                    .and_then(|window| window.get_computed_style(&target).ok().flatten())
                    .map(|style| style.get_property_value("color").unwrap_or_default())
                    .and_then(|rgb| parse_rgb(&rgb))
                    .unwrap_or([0; 3]);
                let _ = paint(&target, &picture, effect, dotted, ink);
            });
            let resize = ResizeObserver::new(repaint.as_ref().unchecked_ref())?;
            resize.observe(&pane);

            let window = web_sys::window().unwrap();
            window.add_event_listener_with_callback("resize", repaint.as_ref().unchecked_ref())?;
            let resolution = window
                .match_media(&format!(
                    "(resolution: {}dppx)",
                    window.device_pixel_ratio()
                ))?
                .ok_or(JsValue::NULL)?;
            // Re-arm the resolution query after every DPR change, not on a timer.
            let changed = Closure::<dyn FnMut(Event)>::new(move |_| revision += 1);
            resolution
                .add_event_listener_with_callback("change", changed.as_ref().unchecked_ref())?;
            source
                .image
                .add_event_listener_with_callback("load", repaint.as_ref().unchecked_ref())?;
            let _ = repaint
                .as_ref()
                .unchecked_ref::<js_sys::Function>()
                .call0(&JsValue::NULL);
            Ok(Self {
                source,
                resize,
                resolution,
                repaint,
                changed,
            })
        }
    }
    impl Drop for Renderer {
        fn drop(&mut self) {
            let _ = self
                .source
                .image
                .remove_event_listener_with_callback("load", self.repaint.as_ref().unchecked_ref());
            self.resize.disconnect();
            let _ = self.resolution.remove_event_listener_with_callback(
                "change",
                self.changed.as_ref().unchecked_ref(),
            );
            if let Some(window) = web_sys::window() {
                let _ = window.remove_event_listener_with_callback(
                    "resize",
                    self.repaint.as_ref().unchecked_ref(),
                );
            }
        }
    }

    fn parse_rgb(rgb: &str) -> Option<[u8; 3]> {
        let body = rgb.strip_prefix("rgb(")?.strip_suffix(')')?;
        let mut values = body.split(',').map(|part| part.trim().parse::<u8>().ok());
        Some([values.next()??, values.next()??, values.next()??])
    }

    #[component]
    pub(crate) fn Picture(
        src: String,
        alt: &'static str,
        effect: PixelEffect,
        dotted: bool,
        class: &'static str,
        opacity: f64,
    ) -> Element {
        let mut mounted = use_signal(|| None::<Rc<MountedData>>);
        let revision = use_signal(|| 0u32);
        let renderer = use_hook(|| Rc::new(RefCell::new(None::<Renderer>)));
        let cleanup = renderer.clone();
        use_drop(move || {
            cleanup.borrow_mut().take();
        });
        use_effect(use_reactive(
            (&src, &effect, &dotted),
            move |(src, effect, dotted)| {
                let _ = revision();
                let Some(node) = mounted() else {
                    return;
                };
                let Some(target) = node
                    .downcast::<web_sys::Element>()
                    .and_then(|element| element.dyn_ref::<HtmlCanvasElement>())
                    .cloned()
                else {
                    return;
                };
                renderer.borrow_mut().take();
                if target.get_attribute("data-painted-src").as_deref() != Some(src.as_str()) {
                    // Reset the bitmap before the replacement renderer attempts a decode.
                    target.set_width(0);
                    target.set_height(0);
                    let _ = target.remove_attribute("data-painted-src");
                    let _ = target.remove_attribute("data-painted");
                }
                *renderer.borrow_mut() = Renderer::new(target, &src, revision, effect, dotted).ok();
            },
        ));
        rsx! { div { class, style: if class == "kanto-wide-backdrop-art" { "overflow:hidden".into() } else { format!("overflow:hidden;opacity:{opacity}") },
            canvas { role: if alt.is_empty() { "presentation" } else { "img" }, aria_label: alt, style: "display:block", onmounted: move |event: MountedEvent| mounted.set(Some(event.data())) }
        } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bayer_quantizes_each_channel_and_keeps_alpha() {
        let grid = Grid {
            columns: 2,
            rows: 1,
            cell_device_pixels: 1,
        };
        let rgba = vec![100, 128, 240, 77, 100, 128, 240, 99];
        assert_eq!(
            pixels(rgba, grid, PixelEffect::default(), [0; 3], false).unwrap(),
            [170, 170, 255, 77, 85, 85, 255, 99]
        );
    }

    #[test]
    fn dots_leave_transparent_right_and_bottom_gaps() {
        let grid = Grid {
            columns: 1,
            rows: 1,
            cell_device_pixels: 3,
        };
        let pixel = [85, 170, 255, 99];
        let effect = PixelEffect {
            style: background_pixels::Style::Ink,
            ..PixelEffect::default()
        };
        assert_eq!(
            pixels(vec![255, 255, 255, 99], grid, effect, [85, 170, 255], true).unwrap(),
            [pixel, pixel, [0; 4], pixel, pixel, [0; 4], [0; 4], [0; 4], [0; 4]].concat()
        );
    }

    #[test]
    fn quiet_tones_pull_colour_toward_grey_and_mid_tone() {
        let grid = Grid {
            columns: 1,
            rows: 1,
            cell_device_pixels: 1,
        };
        assert_eq!(
            pixels(
                vec![255, 0, 0, 77],
                grid,
                PixelEffect::default(),
                [0; 3],
                true
            )
            .unwrap(),
            [170, 85, 85, 77]
        );
    }
}
