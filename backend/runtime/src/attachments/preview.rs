//! Optional raster projection. Decoder resource exhaustion never rejects storage.
#[cfg(unix)]
pub(super) mod video;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{AnimationDecoder, ImageDecoder};
use std::{
    fs::File,
    io::{self, BufReader, Cursor, Read, Seek, SeekFrom},
    sync::Arc,
};

pub(super) const MAX_INPUT_BYTES: u64 = 512 * 1024 * 1024;
pub(super) const MAX_RASTER_INPUT_BYTES: u64 = 32 * 1024 * 1024;
const RASTER_WORKING_BYTES: u64 = 128 * 1024 * 1024;

pub(super) async fn render(file: Arc<File>, edge: u32) -> Option<String> {
    static DECODERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = DECODERS.acquire().await.ok()?;
    // The owned permit stays inside the worker even if its requesting view leaves.
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        raster(file, edge)
    })
    .await
    .ok()
    .flatten()
}
/// Validate the declared native input format before the turn is persisted.
pub(super) async fn validate_image(file: Arc<File>, content_type: &str) -> anyhow::Result<()> {
    use super::Failure;
    let format = match content_type {
        "image/png" => image::ImageFormat::Png,
        "image/jpeg" => image::ImageFormat::Jpeg,
        "image/gif" => image::ImageFormat::Gif,
        "image/webp" => image::ImageFormat::WebP,
        _ => return Err(Failure::Invalid.into()),
    };
    let permit = super::service::WORKERS.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        validate_native_image(file, format).map_err(|_| Failure::Invalid)
    })
    .await??;
    Ok(())
}

fn validate_native_image(file: Arc<File>, format: image::ImageFormat) -> anyhow::Result<()> {
    use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
    use image::ImageFormat;

    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let mut reader = BufReader::new(Positioned { file, offset: 0 });

    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(reader)?;
            decoder.set_limits(limits)?;
            validate_frames(decoder.into_frames())
        }
        // Decode the default image without the animation adapter, which
        // cannot represent 16-bit frames.
        ImageFormat::Png => {
            let decoder = PngDecoder::with_limits(reader, limits.clone())?;
            validate_still(decoder, limits)
        }
        ImageFormat::WebP => {
            // A decoder may stop at EOF while discovering the animation's chunks.
            let mut header = [0; 8];
            reader.read_exact(&mut header)?;
            let riff_size = u32::from_le_bytes(header[4..].try_into()?);
            anyhow::ensure!(reader.seek(SeekFrom::End(0))? >= u64::from(riff_size) + 8);
            reader.rewind()?;
            let decoder = WebPDecoder::new(reader)?;
            if decoder.has_animation() {
                let (width, height) = decoder.dimensions();
                // WebP's iterator has no allocation limit of its own. Allow for
                // the canvas, a decoded subframe and the returned RGBA frame.
                limits.check_dimensions(width, height)?;
                limits.reserve(u64::from(width) * u64::from(height) * 12)?;
                validate_frames(decoder.into_frames())
            } else {
                validate_still(decoder, limits)
            }
        }
        _ => {
            let mut reader = image::ImageReader::with_format(reader, format);
            reader.limits(limits.clone());
            validate_still(reader.into_decoder()?, limits)
        }
    }
}

fn validate_still(mut decoder: impl ImageDecoder, mut limits: image::Limits) -> anyhow::Result<()> {
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    image::DynamicImage::from_decoder(decoder)?;
    Ok(())
}

fn validate_frames(frames: image::Frames<'_>) -> anyhow::Result<()> {
    // Bound total decode work as well as the live frame buffers.
    const PIXEL_BUDGET: u64 = 64 * 1024 * 1024;
    let mut remaining_pixels = PIXEL_BUDGET;
    for frame in frames {
        let frame = frame?;
        let (width, height) = frame.buffer().dimensions();
        remaining_pixels = remaining_pixels
            .checked_sub((u64::from(width) * u64::from(height)).max(4096))
            .ok_or_else(|| anyhow::anyhow!("Animation exceeds its decode budget."))?;
    }
    anyhow::ensure!(remaining_pixels < PIXEL_BUDGET, "Animation has no frames.");
    Ok(())
}

fn raster(file: Arc<File>, edge: u32) -> Option<String> {
    // Some codecs buffer encoded input before accepting allocation limits.
    // Omit only this optional projection if its decoder budget is exhausted.
    let encoded_bytes = file.metadata().ok()?.len();
    if encoded_bytes > MAX_RASTER_INPUT_BYTES {
        return None;
    }
    let mut limits = image::Limits::default();
    // Separately bound the later orientation peak: a rotation can hold two
    // full rasters. Thumbnail and PNG work is bounded by the 2048px edge.
    limits.max_alloc = Some(RASTER_WORKING_BYTES / 2);
    let mut reader = image::ImageReader::new(BufReader::new(Positioned {
        file: Arc::clone(&file),
        offset: 0,
    }))
    .with_guessed_format()
    .ok()?;
    let jpeg = reader.format() == Some(image::ImageFormat::Jpeg);
    let row_buffered_jpeg = jpeg
        && jpeg_has_row_buffered_scan(BufReader::new(Positioned { file, offset: 0 }))
            .unwrap_or(false);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().ok()?;
    let raster_bytes = decoder.total_bytes();
    if jpeg {
        // The JPEG adapter ignores max_alloc during decode. Budget for four
        // i16 planes padded to MCU boundaries unless the first scan can be
        // decoded a single MCU row (at most 32 pixels high) at a time.
        let (width, height) = decoder.dimensions();
        let padded_width = u64::from(width) + 31;
        let coefficient_height = if row_buffered_jpeg {
            32
        } else {
            u64::from(height) + 31
        };
        let coefficients = padded_width * coefficient_height * 8;
        // The decoder also holds the encoded Vec, copies of metadata, and
        // scratch rows. These are gone before orientation allocates again.
        let scratch = padded_width * 32 * 8 + 8 * 1024 * 1024;
        if raster_bytes + coefficients + 2 * encoded_bytes.next_power_of_two() + scratch
            > RASTER_WORKING_BYTES
        {
            return None;
        }
    }
    limits.reserve(raster_bytes).ok()?;
    decoder.set_limits(limits).ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let budget = if edge > 256 {
        kanto_contracts::attachments::ATTACHMENT_EXPANDED_PREVIEW_BYTES
    } else {
        kanto_contracts::attachments::ATTACHMENT_PREVIEW_BYTES
    };
    let mut edge = edge.clamp(256, 2048);
    loop {
        let projection = image::DynamicImage::ImageRgba8(
            image
                .thumbnail(edge.min(image.width()), edge.min(image.height()))
                .to_rgba8(),
        );
        let mut png = Cursor::new(Vec::new());
        projection
            .write_to(&mut png, image::ImageFormat::Png)
            .ok()?;
        let encoded = STANDARD.encode(png.into_inner());
        if encoded.len() <= budget {
            return Some(encoded);
        }
        if edge == 256 {
            return None;
        }
        edge = (edge / 2).max(256);
    }
}
// image does not expose the scan layout. Its pinned zune-jpeg decoder
// uses full planes for progressive frames and sequential frames whose first
// scan has fewer than all frame components. Default to that bound for any
// marker layout we cannot confirm.
fn jpeg_has_row_buffered_scan(mut input: impl Read + Seek) -> io::Result<bool> {
    let mut marker = [0; 2];
    input.read_exact(&mut marker)?;
    if marker != [0xff, 0xd8] {
        return Ok(false);
    }

    let mut components = 0;
    loop {
        input.read_exact(&mut marker)?;
        if marker[0] != 0xff {
            return Ok(false);
        }
        while marker[1] == 0xff {
            input.read_exact(&mut marker[1..])?;
        }
        let mut length = [0; 2];
        input.read_exact(&mut length)?;
        let length = u16::from_be_bytes(length);
        match marker[1] {
            0xc0 | 0xc1 if components == 0 && length >= 8 => {
                // Sequential SOF: precision, height, width, component count.
                let mut frame = [0; 6];
                input.read_exact(&mut frame)?;
                components = u16::from(frame[5]);
                if !(1..=4).contains(&components) || length != 8 + 3 * components {
                    return Ok(false);
                }
                input.seek_relative(i64::from(length - 8))?;
            }
            0xda if components != 0 && length == 6 + 2 * components => {
                let mut scans = [0];
                input.read_exact(&mut scans)?;
                return Ok(u16::from(scans[0]) == components);
            }
            // Skip only markers the decoder consumes by their declared length.
            // Its APP0 parser can over-read a malformed six-byte segment.
            0xe0 if length == 6 => return Ok(false),
            0xe0..=0xef | 0xc4 | 0xdb | 0xdd | 0xfe if length >= 2 => {
                input.seek_relative(i64::from(length - 2))?;
            }
            _ => return Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn raster_is_small_real_and_independent_of_shared_descriptor_position() {
        let root = std::env::temp_dir().join(format!("kanto-preview-{}", uuid::Uuid::new_v4()));
        let mut file = super::super::blob_store::files::temporary(&root).unwrap();
        let image = image::RgbaImage::from_fn(600, 400, |x, y| {
            image::Rgba([(x % 255) as u8, (y % 255) as u8, 90, 255])
        });
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut file, image::ImageFormat::Png)
            .unwrap();
        let position = file.stream_position().unwrap();
        let file = Arc::new(file);
        let (a, b) = tokio::join!(render(file.clone(), 256), render(file.clone(), 256));
        assert_eq!(a, b);
        let encoded = a.unwrap();
        assert!(encoded.len() < kanto_contracts::attachments::ATTACHMENT_PREVIEW_BYTES);
        let decoded = image::load_from_memory(&STANDARD.decode(encoded).unwrap()).unwrap();
        assert_eq!(decoded.width(), 256);
        assert!(decoded.height() <= 256);
        assert_eq!(
            file.try_clone().unwrap().stream_position().unwrap(),
            position
        );
        let expanded = render(file.clone(), 2048).await.unwrap();
        let decoded = image::load_from_memory(&STANDARD.decode(expanded).unwrap()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (600, 400));

        // A full-size camera JPEG uses coefficient rows, not four full planes.
        let mut jpeg = super::super::blob_store::files::temporary(&root).unwrap();
        let (width, height) = (4032, 3024);
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(
                image::RgbImage::new(width, height).as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        let encoded = render(Arc::new(jpeg), 256)
            .await
            .expect("a 12 MP sequential JPEG fits the preview budget");
        assert!(encoded.len() < kanto_contracts::attachments::ATTACHMENT_PREVIEW_BYTES);

        let empty = super::super::blob_store::files::temporary(&root).unwrap();
        assert!(render(Arc::new(empty), 256).await.is_none());
        let oversized_projection = super::super::blob_store::files::temporary(&root).unwrap();
        oversized_projection
            .set_len(MAX_RASTER_INPUT_BYTES + 1)
            .unwrap();
        assert!(render(Arc::new(oversized_projection), 2048).await.is_none());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        drop(file);
        std::fs::remove_dir(root).unwrap();
    }
}

// Cloned file descriptors share their cursor. Positional reads keep simultaneous
// decoders and ordinary chunk reads independent on the verified disk cache.
struct Positioned {
    file: Arc<File>,
    offset: u64,
}
impl Read for Positioned {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = super::blob_store::files::read_at(&self.file, bytes, self.offset)?;
        self.offset += n as u64;
        Ok(n)
    }
}
impl Seek for Positioned {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.offset = match from {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => self.offset.checked_add_signed(delta),
            SeekFrom::End(delta) => self.file.metadata()?.len().checked_add_signed(delta),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid image offset"))?;
        Ok(self.offset)
    }
}
