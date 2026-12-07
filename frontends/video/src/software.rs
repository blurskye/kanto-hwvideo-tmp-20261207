//! OpenH264 in software: the decoder of last resort on every native system. With
//! `Output::Native` its pictures leave as NV12 copied straight out of the decoder (planes
//! on Linux and Windows, an IOSurface pixel buffer on macOS and iOS) and the window's GPU
//! turns them into RGB; only BGRA output converts colours here.

use crate::{
    AccessUnit, Copies, DecodeError, Decoder, DecoderKind, Output, Picture, StreamConfig,
    MAX_PIXELS,
};
use openh264::decoder::DecodedYUV;
use openh264::formats::YUVSource;

/// Picture buffers kept for reuse.
const SPARE: usize = 3;

pub(crate) struct Software {
    decoder: openh264::decoder::Decoder,
    headers: Vec<u8>,
    length_size: usize,
    stream: Vec<u8>,
    spare: Vec<Vec<u8>>,
    target: Target,
}

/// What a wanted picture becomes.
enum Target {
    /// BGRA converted here.
    Bgra,
    /// NV12 planes the window uploads and converts.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    Planes,
    /// An NV12 pixel buffer the window samples.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    PixelBuffer(crate::videotoolbox::Nv12Buffers),
}

/// The byte order a decoded picture is written in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    Bgra,
    /// What an Android window takes.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    Rgba,
}

impl Software {
    /// For pictures in BGRA, or for `Output::Native` in NV12 where the window draws that.
    pub(crate) fn new(output: &Output) -> Option<Self> {
        let target = match output {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Output::Native(window) if window.planes => Target::Planes,
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            Output::Native(_) => Target::PixelBuffer(crate::videotoolbox::Nv12Buffers::new()),
            _ => Target::Bgra,
        };
        Some(Self {
            decoder: openh264::decoder::Decoder::new().ok()?,
            headers: Vec::new(),
            length_size: 4,
            stream: Vec::new(),
            spare: Vec::new(),
            target,
        })
    }

    /// Decodes one unit; with `want` set, the picture's size and pixels in `order`.
    pub(crate) fn decode_pixels(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
        order: Order,
    ) -> Result<Option<(u32, u32, Vec<u8>)>, DecodeError> {
        let decoded = decode_unit(
            &mut self.decoder,
            &mut self.stream,
            &self.headers,
            unit,
            want,
        )?;
        let Some(decoded) = decoded else {
            return Ok(None);
        };
        let (width, height) = decoded.dimensions();
        let mut pixels = self.spare.pop().unwrap_or_default();
        // A buffer of the same size is overwritten whole, so it needs no clearing.
        pixels.resize(width * height * 4, 0);
        decoded.write_rgba8(&mut pixels);
        if order == Order::Bgra {
            rgba_to_bgra(&mut pixels);
        }
        Ok(Some((width as u32, height as u32, pixels)))
    }

    /// Keeps a picture's memory for a later one.
    pub(crate) fn give_back(&mut self, pixels: Vec<u8>) {
        if self.spare.len() < SPARE && pixels.capacity() > 0 {
            self.spare.push(pixels);
        }
    }
}

/// Decodes one unit; the picture when `want` is set and it came out at a size taken here.
fn decode_unit<'a>(
    decoder: &'a mut openh264::decoder::Decoder,
    stream: &mut Vec<u8>,
    headers: &[u8],
    unit: &AccessUnit<'_>,
    want: bool,
) -> Result<Option<DecodedYUV<'a>>, DecodeError> {
    stream.clear();
    if unit.key {
        stream.extend_from_slice(headers);
    }
    unit.annex_b(stream).ok_or(DecodeError::NeedKey)?;
    let decoded = decoder
        .decode(stream.as_slice())
        .map_err(|_| DecodeError::NeedKey)?;
    Ok(decoded.filter(|decoded| {
        let (width, height) = decoded.dimensions();
        want && width > 0 && height > 0 && (width as u64) * (height as u64) <= MAX_PIXELS
    }))
}

impl Decoder for Software {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        let copies = match self.target {
            // Converted and written here, then uploaded.
            Target::Bgra => Copies::new("bgra", 0, 2, true),
            // Copied out of the decoder, then uploaded.
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Target::Planes => Copies::PLANES,
            // Copied out of the decoder into memory the window's GPU samples.
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            Target::PixelBuffer(_) => Copies::new("pixelbuffer", 0, 1, false),
        };
        DecoderKind::new("openh264", false, copies)
    }

    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError> {
        self.headers = config.annex_b_headers();
        self.length_size = config.length_size;
        Ok(())
    }

    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Picture>, DecodeError> {
        if matches!(self.target, Target::Bgra) {
            let picture = self.decode_pixels(unit, want, Order::Bgra)?;
            return Ok(picture.map(|(width, height, pixels)| Picture::Bgra {
                width,
                height,
                pixels,
            }));
        }
        #[cfg(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "macos",
            target_os = "ios"
        ))]
        {
            let decoded = decode_unit(
                &mut self.decoder,
                &mut self.stream,
                &self.headers,
                unit,
                want,
            )?;
            match decoded {
                Some(decoded) => {
                    nv12_picture(&mut self.target, &mut self.spare, &decoded).map(Some)
                }
                None => Ok(None),
            }
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "macos",
            target_os = "ios"
        )))]
        {
            unreachable!("only BGRA pictures are made here")
        }
    }

    fn recycle(&mut self, picture: Picture) {
        match picture {
            Picture::Bgra { pixels, .. } => self.give_back(pixels),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Picture::Planes { data, .. } => self.give_back(data),
            _ => {}
        }
    }
}

/// A decoded picture as NV12 for the window: planes in memory, or a pixel buffer.
#[cfg(any(
    target_os = "linux",
    target_os = "windows",
    target_os = "macos",
    target_os = "ios"
))]
fn nv12_picture(
    target: &mut Target,
    spare: &mut Vec<Vec<u8>>,
    decoded: &DecodedYUV<'_>,
) -> Result<Picture, DecodeError> {
    let (width, height) = decoded.dimensions();
    let (y_row, u_row, v_row) = decoded.strides();
    let source = (
        (decoded.y(), y_row),
        (decoded.u(), u_row),
        (decoded.v(), v_row),
    );
    match target {
        Target::Bgra => unreachable!("BGRA pictures are not made here"),
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        Target::Planes => {
            let mut data = spare.pop().unwrap_or_default();
            data.resize(crate::planes_len(width as u32, height as u32), 0);
            let (luma, chroma) = data.split_at_mut(width * height);
            i420_to_nv12(
                (width, height),
                source,
                (luma, width),
                (chroma, width.div_ceil(2) * 2),
            );
            Ok(Picture::Planes {
                width: width as u32,
                height: height as u32,
                data,
            })
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        Target::PixelBuffer(buffers) => {
            let _ = spare;
            let buffer = buffers
                .picture(width as u32, height as u32, |luma, chroma| {
                    i420_to_nv12((width, height), source, luma, chroma)
                })
                .map_err(DecodeError::Broken)?;
            Ok(Picture::PixelBuffer {
                width: width as u32,
                height: height as u32,
                buffer,
            })
        }
    }
}

/// One plane of a picture: its bytes and the length of a row in them.
pub(crate) type Plane<'a> = (&'a [u8], usize);

/// Copies OpenH264's I420 (Y, Cb and Cr planes) into NV12: the luma rows as they are, then
/// Cb and Cr interleaved a pair at a time. Each side gives its own row lengths. Rows a
/// short source lacks come out neutral (black, no colour).
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn i420_to_nv12(
    (width, height): (usize, usize),
    (y, u, v): (Plane<'_>, Plane<'_>, Plane<'_>),
    luma: (&mut [u8], usize),
    chroma: (&mut [u8], usize),
) {
    let (luma, luma_row) = luma;
    for row in 0..height {
        let Some(line) = luma.get_mut(row * luma_row..row * luma_row + width) else {
            break;
        };
        let source = row_of(y, row, width);
        line[..source.len()].copy_from_slice(source);
        line[source.len()..].fill(16);
    }
    let (chroma, chroma_row) = chroma;
    let pairs_wide = width.div_ceil(2);
    for row in 0..height.div_ceil(2) {
        let start = row * chroma_row;
        let Some(line) = chroma.get_mut(start..start + pairs_wide * 2) else {
            break;
        };
        let (cb, cr) = (row_of(u, row, pairs_wide), row_of(v, row, pairs_wide));
        let pairs = line.as_chunks_mut::<2>().0;
        for ((pair, &blue), &red) in pairs.iter_mut().zip(cb).zip(cr) {
            *pair = [blue, red];
        }
        for pair in &mut pairs[cb.len().min(cr.len())..] {
            *pair = [128, 128];
        }
    }
}

/// Up to `length` bytes of row `row` of a plane; fewer where the plane ends.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn row_of<'a>((plane, row_length): Plane<'a>, row: usize, length: usize) -> &'a [u8] {
    let start = (row * row_length).min(plane.len());
    &plane[start..(start + length).min(plane.len())]
}

/// Swaps red and blue in place, a pixel at a time as one word so it vectorizes.
pub(crate) fn rgba_to_bgra(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let value = u32::from_le_bytes(*pixel);
        let swapped = (value & 0xff00_ff00) | ((value >> 16) & 0xff) | ((value & 0xff) << 16);
        *pixel = swapped.to_le_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_and_blue_swap_and_green_and_alpha_stay() {
        let mut pixels = vec![1, 2, 3, 4, 250, 0, 7, 255];
        rgba_to_bgra(&mut pixels);
        assert_eq!(pixels, [3, 2, 1, 4, 7, 0, 250, 255]);
    }

    #[test]
    fn i420_becomes_nv12_whatever_the_row_lengths() {
        // 4x2 with padded source rows: luma rows of 6, chroma rows of 3.
        let y = [1, 2, 3, 4, 0, 0, 5, 6, 7, 8, 0, 0];
        let u = [10, 11, 0];
        let v = [20, 21, 0];
        let mut out = vec![0; crate::planes_len(4, 2)];
        let (luma, chroma) = out.split_at_mut(8);
        i420_to_nv12((4, 2), ((&y, 6), (&u, 3), (&v, 3)), (luma, 4), (chroma, 4));
        assert_eq!(out, [1, 2, 3, 4, 5, 6, 7, 8, 10, 20, 11, 21]);
    }

    #[test]
    fn a_padded_destination_keeps_its_padding() {
        let y = [1, 2, 3, 4];
        let u = [9];
        let v = [8];
        let mut luma = [0xee; 6];
        let mut chroma = [0xee; 4];
        i420_to_nv12(
            (2, 2),
            ((&y, 2), (&u, 1), (&v, 1)),
            (&mut luma, 3),
            (&mut chroma, 4),
        );
        assert_eq!(luma, [1, 2, 0xee, 3, 4, 0xee]);
        assert_eq!(chroma, [9, 8, 0xee, 0xee]);
    }

    #[test]
    fn an_odd_size_rounds_chroma_up_and_a_short_source_stays_neutral() {
        // 3x3: two chroma rows of two pairs, but the source only holds one and a half.
        let y = [1; 9];
        let u = [10, 11, 12];
        let v = [20, 21, 22];
        let mut out = vec![0; crate::planes_len(3, 3)];
        let (luma, chroma) = out.split_at_mut(9);
        i420_to_nv12((3, 3), ((&y, 3), (&u, 2), (&v, 2)), (luma, 3), (chroma, 4));
        assert_eq!(&out[..9], &[1; 9]);
        assert_eq!(&out[9..], &[10, 20, 11, 21, 12, 22, 128, 128]);
    }
}
