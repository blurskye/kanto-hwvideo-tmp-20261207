//! Bounded avatar projection of a user-selected image; never persist its path
//! or SVG markup. Native raster decoders and a shared, non-executing SVG renderer.
use dioxus::html::FileData;
use kanto_client::connection::ClientError;

/// Bound vector parsing separately from streaming/decoding large photographs.
pub(crate) const MAX_SVG_BYTES: usize = 512 * 1024;

/// Render SVG without a browser document, scripts, external files or network.
/// XML entities are disabled; pixel allocation does not follow the source size.
pub(crate) fn svg(bytes: &[u8]) -> Result<String, ClientError> {
    use base64::Engine as _;
    use resvg::{tiny_skia, usvg};
    if bytes.len() > MAX_SVG_BYTES {
        return Err(ClientError::InvalidRequest);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ClientError::InvalidRequest)?;
    let document = usvg::roxmltree::Document::parse_with_options(
        text,
        usvg::roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 8192,
        },
    )
    .map_err(|_| ClientError::InvalidRequest)?;
    if document
        .descendants()
        .any(|node| node.ancestors().take(65).count() > 64)
    {
        return Err(ClientError::InvalidRequest);
    }
    let mut options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    if document.descendants().any(|node| node.has_tag_name("text")) {
        #[cfg(not(target_arch = "wasm32"))]
        options.fontdb_mut().load_system_fonts();
    }
    let tree =
        usvg::Tree::from_xmltree(&document, &options).map_err(|_| ClientError::InvalidRequest)?;
    if tree.root().children().is_empty() {
        return Err(ClientError::InvalidRequest);
    }
    let size = tree.size();
    // Contain vector artwork at every size; cropping could cut off a logo.
    for edge in [kanto_contracts::avatars::EDGE, 96, 64, 48, 32] {
        let mut pixels = tiny_skia::Pixmap::new(edge, edge).ok_or(ClientError::InvalidRequest)?;
        pixels.fill(tiny_skia::Color::from_rgba8(238, 238, 238, 255));
        let factor = (edge as f32 / size.width()).min(edge as f32 / size.height());
        let transform = tiny_skia::Transform::from_row(
            factor,
            0.0,
            0.0,
            factor,
            (edge as f32 - size.width() * factor) / 2.0,
            (edge as f32 - size.height() * factor) / 2.0,
        );
        resvg::render(&tree, transform, &mut pixels.as_mut());
        let png = pixels
            .encode_png()
            .map_err(|_| ClientError::InvalidRequest)?;
        let result = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        );
        if kanto_contracts::avatars::raster(&result) {
            return Ok(result);
        }
    }
    Err(ClientError::InvalidRequest)
}

// File-picker MIME/extension filters are not a decoder trust boundary.
fn raster_header(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn svg_is_a_bounded_raster_without_cropping_the_logo() {
        use base64::Engine as _;
        let value = svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="red"/></svg>"#).unwrap();
        assert!(kanto_contracts::avatars::raster(&value));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value.split_once(',').unwrap().1)
            .unwrap();
        let pixels = resvg::tiny_skia::Pixmap::decode_png(&bytes).unwrap();
        assert_eq!((pixels.width(), pixels.height()), (128, 128));
        assert_eq!(pixels.pixel(64, 64).unwrap().red(), 255);
        assert_eq!(pixels.pixel(64, 64).unwrap().green(), 0);
        assert_eq!(pixels.pixel(64, 0).unwrap().green(), 238);
    }

    #[test]
    fn svg_does_not_execute_or_embed_active_content() {
        let plain = br#"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="red"/></svg>"#;
        let decorated = br#"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="red"/><script>alert(1)</script><foreignObject width="128" height="128"><div xmlns="http://www.w3.org/1999/xhtml">markup</div></foreignObject><image href="https://example.invalid/secret.png" width="128" height="128"/><image href="file:///private.png" width="128" height="128"/></svg>"#;
        assert_eq!(svg(plain).unwrap(), svg(decorated).unwrap());
    }

    #[test]
    fn svg_rejects_entities_excessive_depth_and_large_sources() {
        assert!(svg(br#"<!DOCTYPE svg [<!ENTITY payload "expanded">]><svg xmlns="http://www.w3.org/2000/svg"><text>&payload;</text></svg>"#).is_err());
        assert!(svg(&vec![b' '; MAX_SVG_BYTES + 1]).is_err());
        let nested = format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{}<rect width=\"10\" height=\"10\"/>{}</svg>", "<g>".repeat(65), "</g>".repeat(65));
        assert!(svg(nested.as_bytes()).is_err());
        assert!(svg(b"not an image").is_err());
        assert!(svg(b"<html/>").is_err());
    }

    #[test]
    fn raster_acquisition_does_not_pass_markup_to_native_decoders() {
        for header in [
            b"\x89PNG\r\n\x1a\n".as_slice(),
            b"\xff\xd8\xff",
            b"GIF89a",
            b"RIFFxxxxWEBP",
        ] {
            assert!(raster_header(header));
        }
        for header in [
            b"<svg></svg>".as_slice(),
            b"<?xml svg",
            b"RIFFxxxxWAVE",
            b"data:image/png",
            b"",
        ] {
            assert!(!raster_header(header));
        }
    }
}

/// Clear only the browser selection after retaining FileData, so choosing the
/// same photo again fires change without replacing the focused input node.
#[cfg(target_arch = "wasm32")]
pub(crate) fn clear_picker(event: &dioxus::prelude::FormEvent) {
    use wasm_bindgen::JsCast;
    if let Some(input) = event
        .downcast::<web_sys::Event>()
        .and_then(web_sys::Event::target)
        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
    {
        input.set_value("");
    }
}

pub(crate) async fn photo(file: FileData) -> Result<String, ClientError> {
    // Decoder budget only; attachments retain their separate streaming contract.
    if file.size() > 512 * 1024 * 1024 {
        return Err(ClientError::InvalidRequest);
    }
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::{JsCast, JsValue};
        let file = file
            .inner()
            .downcast_ref::<web_sys::File>()
            .ok_or(ClientError::InvalidRequest)?;
        let prefix = file
            .slice_with_f64_and_f64(0.0, 12.0)
            .map_err(|_| ClientError::InvalidRequest)?;
        let prefix = wasm_bindgen_futures::JsFuture::from(prefix.array_buffer())
            .await
            .map_err(|_| ClientError::InvalidRequest)?;
        if !raster_header(&js_sys::Uint8Array::new(&prefix).to_vec()) {
            if file.size() > MAX_SVG_BYTES as f64 {
                return Err(ClientError::InvalidRequest);
            }
            let data = wasm_bindgen_futures::JsFuture::from(file.array_buffer())
                .await
                .map_err(|_| ClientError::InvalidRequest)?;
            return svg(&js_sys::Uint8Array::new(&data).to_vec());
        }
        struct ObjectUrl(String);
        impl Drop for ObjectUrl {
            fn drop(&mut self) {
                let _ = web_sys::Url::revoke_object_url(&self.0);
            }
        }
        let image = web_sys::HtmlImageElement::new().map_err(|_| ClientError::InvalidRequest)?;
        let url = ObjectUrl(
            web_sys::Url::create_object_url_with_blob(file)
                .map_err(|_| ClientError::InvalidRequest)?,
        );
        image.set_src(&url.0);
        wasm_bindgen_futures::JsFuture::from(image.decode())
            .await
            .map_err(|_| ClientError::InvalidRequest)?;
        let (w, h) = (image.natural_width() as f64, image.natural_height() as f64);
        if w <= 0.0 || h <= 0.0 {
            return Err(ClientError::InvalidRequest);
        }
        let canvas = web_sys::window()
            .and_then(|w| w.document())
            .ok_or(ClientError::InvalidRequest)?
            .create_element("canvas")
            .map_err(|_| ClientError::InvalidRequest)?
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .map_err(|_| ClientError::InvalidRequest)?;
        canvas.set_width(128);
        canvas.set_height(128);
        let context = canvas
            .get_context("2d")
            .ok()
            .flatten()
            .ok_or(ClientError::InvalidRequest)?
            .dyn_into::<web_sys::CanvasRenderingContext2d>()
            .map_err(|_| ClientError::InvalidRequest)?;
        context.set_fill_style_str("#eeeeee");
        context.fill_rect(0.0, 0.0, 128.0, 128.0);
        let factor = (128.0 / w).max(128.0 / h);
        context
            .draw_image_with_html_image_element_and_dw_and_dh(
                &image,
                (128.0 - w * factor) / 2.0,
                (128.0 - h * factor) / 2.0,
                w * factor,
                h * factor,
            )
            .map_err(|_| ClientError::InvalidRequest)?;
        for quality in [0.75, 0.5, 0.3] {
            let result = canvas
                .to_data_url_with_type_and_encoder_options(
                    "image/jpeg",
                    &JsValue::from_f64(quality),
                )
                .map_err(|_| ClientError::InvalidRequest)?;
            if kanto_contracts::avatars::raster(&result) {
                return Ok(result);
            }
        }
        return Err(ClientError::InvalidRequest);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = file;
        Err(ClientError::Incompatible)
    }
}
