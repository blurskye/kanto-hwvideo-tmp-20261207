//! Whether the stream's sound holds a tone at a given pitch, for the sound check: the
//! stream carries 48 kHz interleaved stereo, which is mixed to one channel and read in
//! 100 ms windows, long enough to tell 440 Hz from 1000 Hz and short enough to time.
use std::f64::consts::TAU;

const RATE: f64 = 48_000.0;
const WINDOW: usize = 4_800;
const STEP: usize = WINDOW / 2;
/// A window this loud is sound, not silence or dither; the page's tones are near 11 000.
const MIN_RMS: f64 = 1_000.0;
/// At least this share of a loud window's energy is at the pitch.
const MIN_SHARE: f64 = 0.5;

/// How much of `samples`' energy is at `pitch` Hz: about 1 for a pure tone at that pitch,
/// near 0 for silence, noise or another pitch. Goertzel over a Hann window; the window puts
/// a quarter of a tone's amplitude times its length at the pitch and keeps 3/16 of its
/// squared amplitude times its length as energy, hence the 3 / n.
pub fn tone_share(samples: &[f64], rate: f64, pitch: f64) -> f64 {
    let n = samples.len();
    if n < 2 {
        return 0.0;
    }
    let coefficient = 2.0 * (TAU * pitch / rate).cos();
    let (mut last, mut before, mut energy) = (0.0, 0.0, 0.0);
    for (index, sample) in samples.iter().enumerate() {
        let window = 0.5 - 0.5 * (TAU * index as f64 / (n - 1) as f64).cos();
        let value = sample * window;
        energy += value * value;
        let next = value + coefficient * last - before;
        before = last;
        last = next;
    }
    if energy <= 0.0 {
        return 0.0;
    }
    let power = last * last + before * before - coefficient * last * before;
    power * 3.0 / (n as f64 * energy)
}

/// What a search through the stream's sound found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Heard {
    /// When the viewer received the end of the first window that was loud and at the pitch.
    pub at: Option<u64>,
    /// The largest share at the pitch over the loud windows, and the loudest window's
    /// level: together they tell a wrong pitch from silence.
    pub share: f64,
    pub rms: f64,
}

/// Looks through `chunks` (when the viewer received each, and its interleaved stereo
/// samples) for the first window that is loud and mostly at `pitch` Hz.
pub fn find(chunks: &[(u64, Vec<i16>)], pitch: f64) -> Heard {
    let mut mono = Vec::new();
    let mut ends = Vec::with_capacity(chunks.len());
    for (received, samples) in chunks {
        mono.extend(
            samples
                .chunks_exact(2)
                .map(|frame| (f64::from(frame[0]) + f64::from(frame[1])) / 2.0),
        );
        ends.push((mono.len(), *received));
    }
    let mut heard = Heard::default();
    let mut start = 0;
    while start + WINDOW <= mono.len() {
        let window = &mono[start..start + WINDOW];
        let rms = (window.iter().map(|sample| sample * sample).sum::<f64>() / WINDOW as f64).sqrt();
        heard.rms = heard.rms.max(rms);
        if rms >= MIN_RMS {
            let share = tone_share(window, RATE, pitch);
            heard.share = heard.share.max(share);
            if share >= MIN_SHARE {
                heard.at = ends
                    .iter()
                    .find(|(end, _)| *end >= start + WINDOW)
                    .map(|(_, received)| *received);
                return heard;
            }
        }
        start += STEP;
    }
    heard
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(pitch: f64, amplitude: f64, frames: usize) -> Vec<f64> {
        (0..frames)
            .map(|index| (index as f64 * pitch * TAU / RATE).sin() * amplitude)
            .collect()
    }

    /// 20 ms stereo chunks with the same sound on both sides, the n-th received at n.
    fn chunks(mono: &[f64]) -> Vec<(u64, Vec<i16>)> {
        mono.chunks(960)
            .enumerate()
            .map(|(n, chunk)| {
                (
                    n as u64,
                    chunk.iter().flat_map(|s| [*s as i16; 2]).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn a_pure_tone_is_all_at_its_pitch() {
        let low = tone(440.0, 10_000.0, WINDOW);
        assert!(tone_share(&low, RATE, 440.0) > 0.95);
        assert!(tone_share(&low, RATE, 1_000.0) < 0.01);
        let high = tone(1_000.0, 10_000.0, WINDOW);
        assert!(tone_share(&high, RATE, 1_000.0) > 0.95);
        assert!(tone_share(&high, RATE, 440.0) < 0.01);
        // The level does not matter, and neither does a rate other than the stream's.
        assert!(tone_share(&tone(440.0, 50.0, WINDOW), RATE, 440.0) > 0.95);
        let other: Vec<f64> = (0..4_410)
            .map(|index| (index as f64 * 440.0 * TAU / 44_100.0).sin())
            .collect();
        assert!(tone_share(&other, 44_100.0, 440.0) > 0.95);
    }

    #[test]
    fn silence_and_noise_are_no_tone() {
        assert_eq!(tone_share(&[0.0; WINDOW], RATE, 440.0), 0.0);
        assert_eq!(tone_share(&[], RATE, 440.0), 0.0);
        let mut seed = 1u32;
        let noise: Vec<f64> = (0..WINDOW)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                f64::from(seed >> 16) - 32_768.0
            })
            .collect();
        assert!(tone_share(&noise, RATE, 440.0) < 0.1);
    }

    #[test]
    fn the_first_loud_window_at_the_pitch_is_found() {
        // 180 ms of silence, then 200 ms of 1000 Hz. The window from 100 ms holds only
        // 20 ms of the tone, at most 0.3 of a full share; the one from 150 ms holds 70 ms
        // of it and ends at 250 ms, in the chunk received at 12.
        let mut mono = vec![0.0; 8_640];
        mono.extend(tone(1_000.0, 10_000.0, 9_600));
        let sound = chunks(&mono);
        let heard = find(&sound, 1_000.0);
        assert_eq!(heard.at, Some(12));
        assert!(heard.share >= MIN_SHARE && heard.rms >= MIN_RMS);
        // Loud but at another pitch: not heard, and the level says it was not silence.
        let other = find(&sound, 440.0);
        assert_eq!(other.at, None);
        assert!(other.share < 0.05 && other.rms > 7_000.0);
        // Silence, or too little sound for one window.
        assert_eq!(find(&chunks(&[0.0; 9_600]), 440.0), Heard::default());
        assert_eq!(
            find(&chunks(&mono[8_640..12_000]), 1_000.0),
            Heard::default()
        );
    }
}
