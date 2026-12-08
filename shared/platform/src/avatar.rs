//! Nonvisual validation of saved raster pixels, available before UI startup.
//! Acquisition/projection remains platform-UI owned; this never resizes, reads a
//! path, follows a URL or returns replacement pixels.
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{ImageFormat, ImageReader, Limits};
use kanto_contracts::avatars::{EDGE, MAX_BYTES};
use std::io::Cursor;

const MAX_ALLOC: u64 = 1024 * 1024;

/// Validate a bounded PNG/JPEG URL using the pinned raster decoder.
/// Limits are configured before decoding; large persisted images are rejected,
/// never resized into validity. Errors contain no saved image or local path.
/// Drop an invalid avatar projection so the caller can draw its generated face.
pub fn clear_invalid(value: &mut String) {
    if !value.is_empty() && validate_saved(value).is_err() {
        value.clear();
    }
}

pub fn validate_saved(value: &str) -> Result<()> {
    ensure!(value.len() <= MAX_BYTES, "Saved avatar is too large.");
    let (format, encoded) = if let Some(data) = value.strip_prefix("data:image/png;base64,") {
        (ImageFormat::Png, data)
    } else if let Some(data) = value.strip_prefix("data:image/jpeg;base64,") {
        (ImageFormat::Jpeg, data)
    } else {
        anyhow::bail!("Saved avatar must be a PNG or JPEG data URL.");
    };
    // STANDARD requires canonical padding/trailing bits. The complete URL bound
    // also bounds both encoded input and this allocation (less than 12 KiB).
    let bytes = STANDARD
        .decode(encoded)
        .context("Invalid saved avatar base64.")?;
    ensure!(
        image::guess_format(&bytes)? == format,
        "Saved avatar MIME does not match its pixels."
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(EDGE);
    limits.max_image_height = Some(EDGE);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes.as_slice()), format);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .context("Invalid saved avatar pixels or decoder limit.")?;
    ensure!(
        decoded.width() > 0
            && decoded.height() > 0
            && decoded.width() <= EDGE
            && decoded.height() <= EDGE,
        "Saved avatar exceeds the pixel dimensions."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
