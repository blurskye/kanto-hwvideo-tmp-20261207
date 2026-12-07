//! What the round-trip tests and the hwprobe example share: a moving test picture, the
//! stream configuration an encoder's first key unit carries, and picture comparison.

// Each user takes only what it needs.
#![allow(dead_code)]

use kanto_video::h264::{annex_b_units, avcc_record};
use kanto_video::StreamConfig;

/// A moving test picture in BGRA: smooth colour bands that slide with `frame` and a white
/// square crossing the picture.
pub fn pattern(frame: u32, width: u32, height: u32, out: &mut Vec<u8>) {
    let (width, height) = (width as usize, height as usize);
    out.resize(width * height * 4, 0);
    let side = (width.min(height) / 4).max(2);
    let square_x = (frame as usize * 12) % (width - side + 1);
    let square_y = (frame as usize * 5) % (height - side + 1);
    for (y, row) in out.chunks_exact_mut(width * 4).enumerate() {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let inside = (square_x..square_x + side).contains(&x)
                && (square_y..square_y + side).contains(&y);
            if inside {
                pixel.copy_from_slice(&[255, 255, 255, 255]);
                continue;
            }
            let wave = (x + frame as usize * 8) % 512;
            let red = if wave < 256 { wave } else { 511 - wave };
            pixel.copy_from_slice(&[
                (x * 255 / width) as u8,
                (y * 255 / height) as u8,
                red as u8,
                255,
            ]);
        }
    }
}

/// An Annex B access unit holds a key (IDR) picture.
pub fn is_key(unit: &[u8]) -> bool {
    annex_b_units(unit).any(|nal| nal[0] & 0x1f == 5)
}

/// The configuration the first sequence and picture parameter sets in an Annex B unit make.
pub fn config_from(unit: &[u8]) -> Option<StreamConfig> {
    let sps = annex_b_units(unit).find(|nal| nal[0] & 0x1f == 7)?;
    let pps = annex_b_units(unit).find(|nal| nal[0] & 0x1f == 8)?;
    StreamConfig::from_avcc(&avcc_record(sps, pps)?)
}

/// Peak signal-to-noise ratio between two BGRA pictures over blue, green and red, in dB.
/// Infinite when they are the same.
pub fn psnr(one: &[u8], other: &[u8]) -> f64 {
    let (mut sum, mut count) = (0u64, 0u64);
    for (a, b) in one.as_chunks::<4>().0.iter().zip(other.as_chunks::<4>().0) {
        for channel in 0..3 {
            let difference = i64::from(a[channel]) - i64::from(b[channel]);
            sum += (difference * difference) as u64;
            count += 1;
        }
    }
    if sum == 0 || count == 0 {
        return f64::INFINITY;
    }
    let mean = sum as f64 / count as f64;
    10.0 * (255.0 * 255.0 / mean).log10()
}

#[cfg(feature = "encode")]
pub use round_trip::round_trip;

#[cfg(feature = "encode")]
mod round_trip {
    use super::{config_from, is_key, pattern, psnr};
    use kanto_video::encode::Encoder;
    use kanto_video::h264::length_prefixed;
    use kanto_video::{AccessUnit, Output, Picture};
    use std::time::{Duration, Instant};

    /// What encoding a moving picture and decoding it again with OpenH264 gave.
    pub struct RoundTrip {
        pub encoded: usize,
        pub decoded: usize,
        /// Pictures that came out at another size than went in.
        pub wrong_sizes: usize,
        /// Key pictures asked for that did not come out as key pictures.
        pub missed_keys: usize,
        /// The worst picture's PSNR against its source, in dB.
        pub lowest_psnr: f64,
        pub bytes: usize,
        pub encode_times: Vec<Duration>,
    }

    /// Encodes `frames` pattern pictures (a key picture every `key_every`) and decodes
    /// every unit with OpenH264, comparing each picture with its source.
    pub fn round_trip(
        encoder: &mut dyn Encoder,
        (width, height): (u32, u32),
        frames: u32,
        key_every: u32,
    ) -> Result<RoundTrip, String> {
        let mut decoder =
            kanto_video::open_software(Output::Bgra).ok_or("OpenH264 did not start")?;
        let mut result = RoundTrip {
            encoded: 0,
            decoded: 0,
            wrong_sizes: 0,
            missed_keys: 0,
            lowest_psnr: f64::INFINITY,
            bytes: 0,
            encode_times: Vec::new(),
        };
        let mut picture = Vec::new();
        let mut configured = false;
        for frame in 0..frames {
            pattern(frame, width, height, &mut picture);
            let key = frame % key_every == 0;
            let started = Instant::now();
            let unit = encoder.encode(&picture, width, height, key)?;
            result.encode_times.push(started.elapsed());
            result.encoded += 1;
            result.bytes += unit.len();
            if key && !is_key(&unit) {
                result.missed_keys += 1;
            }
            if !configured {
                let config =
                    config_from(&unit).ok_or("the first unit carries no parameter sets")?;
                decoder.configure(&config).map_err(|why| why.to_string())?;
                configured = true;
            }
            let data = length_prefixed(&unit);
            let access_unit = AccessUnit {
                key: is_key(&unit),
                data: &data,
                length_size: 4,
            };
            let decoded = decoder
                .decode(&access_unit, true)
                .map_err(|why| format!("picture {frame} did not decode ({why})"))?;
            let Some(decoded) = decoded else { continue };
            result.decoded += 1;
            if decoded.size() != (width, height) {
                result.wrong_sizes += 1;
            } else if let Picture::Bgra { pixels, .. } = &decoded {
                result.lowest_psnr = result.lowest_psnr.min(psnr(pixels, &picture));
            }
            decoder.recycle(decoded);
        }
        Ok(result)
    }
}
