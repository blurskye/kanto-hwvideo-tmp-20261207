//! Bounded validation of device-local raster pictures.
use image::{AnimationDecoder, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

const MIN_GIF_FRAME_BYTES: u64 = 1024 * 1024;
const MAX_GIF_DECODE_BYTES: u64 = 1024 * 1024 * 1024;

/// Decode the picture and report whether a GIF has more than one frame.
pub fn check(bytes: &[u8], mime: &str) -> Option<bool> {
    let format = match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::WebP,
        _ => return None,
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(160 * 1024 * 1024);
    let input = Cursor::new(bytes);
    if format == ImageFormat::Gif {
        let mut decoder = image::codecs::gif::GifDecoder::new(input).ok()?;
        let canvas_bytes = decoder.total_bytes();
        // The decoder keeps one canvas and may allocate both a frame and a
        // composited canvas per step. Bound oversized frames and long streams.
        let frame_bytes = (2 * canvas_bytes).max(MIN_GIF_FRAME_BYTES);
        limits.max_alloc = limits
            .max_alloc
            .map(|cap| cap.min(canvas_bytes + frame_bytes));
        decoder.set_limits(limits).ok()?;
        let mut count = 0;
        for frame in decoder.into_frames() {
            frame.ok()?;
            count += 1;
            if count * frame_bytes > MAX_GIF_DECODE_BYTES {
                return None;
            }
        }
        return (count != 0).then_some(count > 1);
    }
    let mut reader = ImageReader::with_format(input, format);
    reader.limits(limits);
    reader.decode().ok()?;
    Some(false)
}
