//! OpenH264 in software: the decoder of last resort on every native system.

use crate::{AccessUnit, DecodeError, Decoder, DecoderKind, Picture, StreamConfig, MAX_PIXELS};

/// Picture buffers kept for reuse.
const SPARE: usize = 3;

pub(crate) struct Software {
    decoder: openh264::decoder::Decoder,
    headers: Vec<u8>,
    length_size: usize,
    stream: Vec<u8>,
    spare: Vec<Vec<u8>>,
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
    pub(crate) fn new() -> Option<Self> {
        Some(Self {
            decoder: openh264::decoder::Decoder::new().ok()?,
            headers: Vec::new(),
            length_size: 4,
            stream: Vec::new(),
            spare: Vec::new(),
        })
    }

    /// Decodes one unit; with `want` set, the picture's size and pixels in `order`.
    pub(crate) fn decode_pixels(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
        order: Order,
    ) -> Result<Option<(u32, u32, Vec<u8>)>, DecodeError> {
        self.stream.clear();
        if unit.key {
            self.stream.extend_from_slice(&self.headers);
        }
        unit.annex_b(&mut self.stream).ok_or(DecodeError::NeedKey)?;
        let decoded = self
            .decoder
            .decode(&self.stream)
            .map_err(|_| DecodeError::NeedKey)?;
        let Some(decoded) = decoded.filter(|_| want) else {
            return Ok(None);
        };
        use openh264::formats::YUVSource;
        let (width, height) = decoded.dimensions();
        if width == 0 || height == 0 || (width as u64) * (height as u64) > MAX_PIXELS {
            return Ok(None);
        }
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

impl Decoder for Software {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        DecoderKind {
            name: "openh264",
            hardware: false,
        }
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
        let picture = self.decode_pixels(unit, want, Order::Bgra)?;
        Ok(picture.map(|(width, height, pixels)| Picture::Bgra {
            width,
            height,
            pixels,
        }))
    }

    fn recycle(&mut self, picture: Picture) {
        if let Picture::Bgra { pixels, .. } = picture {
            self.give_back(pixels);
        }
    }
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
}
