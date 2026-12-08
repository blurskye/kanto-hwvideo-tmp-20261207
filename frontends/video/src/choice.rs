//! Which decoder runs when the window cannot draw the hardware's pictures where they were
//! decoded. Both decoders then hand the window pictures copied through memory, and which
//! of the two gets a picture there sooner depends on the machine: a laptop's video block
//! can take longer to decode and read out a picture than OpenH264 takes on a fast CPU. So
//! the first decoder that needs the answer times both, once per process, on a thread of
//! its own, and the live decoder applies it at the next key picture.
//!
//! The rule ([`hardware_wins`]): the hardware stays when it is at most 2 ms slower than
//! software for the median picture, because it leaves the CPU to the rest of the app, or
//! when software would not keep up with 60 pictures a second at the stream's size.
//! Otherwise software runs.

use std::sync::{Once, OnceLock};
use std::time::Instant;

use crate::{clip::Clip, fallback, NativeDecoder, Output, WindowGpu};

/// A page of text, headings and pictures at 1280×720, scrolled 16 pixels each picture at
/// 60 pictures a second and encoded the way Kanto's browser stream is (constrained
/// baseline, one key picture, then pictures that refer back): every block moves, as it
/// does while someone scrolls a page.
const CLIP: &[u8] = include_bytes!("../data/scroll-1280x720.kvc");

/// Times each decoder goes through the clip. The first run only warms it up.
const RUNS: usize = 3;

/// Hardware this much slower than software for the median picture still wins: it leaves
/// the CPU to the rest of the app.
const HARDWARE_SLACK_MS: f64 = 2.0;

/// Software slower than this for one picture in twenty, at the stream's size, cannot keep
/// up with 60 pictures a second (16.7 ms each) once the rest of the viewer's work counts.
const FRAME_BUDGET_MS: f64 = 12.0;

/// Both decoders' times for one picture of the clip, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Timings {
    pub hw_p50: f64,
    pub hw_p95: f64,
    pub sw_p50: f64,
    pub sw_p95: f64,
    /// The clip's picture size.
    pub width: u32,
    pub height: u32,
}

impl Timings {
    pub(crate) fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// Whether the hardware decoder should run for a stream of `stream_pixels` pixels a
/// picture. Software's slow pictures are scaled from the clip's size to the stream's.
pub(crate) fn hardware_wins(timings: &Timings, stream_pixels: u64) -> bool {
    let scale = stream_pixels as f64 / timings.pixels().max(1) as f64;
    timings.hw_p50 <= timings.sw_p50 + HARDWARE_SLACK_MS || timings.sw_p95 * scale > FRAME_BUDGET_MS
}

/// The nearest-rank `share` quantile (0 to 1) of `times`, which it sorts. None when there
/// are no times.
pub(crate) fn percentile(times: &mut [f64], share: f64) -> Option<f64> {
    if times.is_empty() {
        return None;
    }
    times.sort_by(f64::total_cmp);
    let rank = (share * times.len() as f64).ceil() as usize;
    Some(times[rank.clamp(1, times.len()) - 1])
}

static STARTED: Once = Once::new();
static RESULT: OnceLock<Result<Timings, String>> = OnceLock::new();

/// Starts timing both decoders on a thread of its own, the first time any decoder in this
/// process asks. They hand their pictures over as the live decoder does for `output`,
/// without the window's zero-copy paths.
pub(crate) fn start(output: &Output) {
    STARTED.call_once(|| {
        let output = copied_out(output);
        let spawned = std::thread::Builder::new()
            .name("kanto-video-timing".into())
            .spawn(move || {
                let _ = RESULT.set(measure(output));
            });
        if let Err(why) = spawned {
            let _ = RESULT.set(Err(format!("no thread to time them on: {why}")));
        }
    });
}

/// The timing's answer once it is in: None while it runs, or before it starts.
pub(crate) fn result() -> Option<&'static Result<Timings, String>> {
    RESULT.get()
}

/// `output` without the paths that keep a picture where it was decoded, since the timing
/// is about the decoders that copy their pictures out. None for a window the decoder
/// draws on itself: timing would draw on it.
fn copied_out(output: &Output) -> Option<Output> {
    match output {
        Output::Bgra => Some(Output::Bgra),
        Output::Native(window) => Some(Output::Native(WindowGpu {
            planes: window.planes,
            ..WindowGpu::default()
        })),
        #[cfg(target_os = "android")]
        Output::Surface(_) => None,
    }
}

fn measure(output: Option<Output>) -> Result<Timings, String> {
    let output =
        output.ok_or("pictures go straight onto the window, so there is nothing to time")?;
    let clip = Clip::parse(CLIP).ok_or("the timing clip does not parse")?;
    let (width, height) = clip.config.size.ok_or("the timing clip names no size")?;
    let mut hardware = fallback::hardware(&output)?;
    let mut hw = time(&mut hardware, &clip).map_err(|why| format!("{}: {why}", hardware.kind()))?;
    // Only one of them decodes at a time.
    drop(hardware);
    let mut software = fallback::software(&output).ok_or("OpenH264 did not start")?;
    let mut sw = time(&mut software, &clip).map_err(|why| format!("{}: {why}", software.kind()))?;
    let missing = || "no picture was timed".to_owned();
    let timings = Timings {
        hw_p50: percentile(&mut hw, 0.5).ok_or_else(missing)?,
        hw_p95: percentile(&mut hw, 0.95).ok_or_else(missing)?,
        sw_p50: percentile(&mut sw, 0.5).ok_or_else(missing)?,
        sw_p95: percentile(&mut sw, 0.95).ok_or_else(missing)?,
        width,
        height,
    };
    tracing::debug!(?timings, "live video decoders timed");
    Ok(timings)
}

/// Each picture's time after the warm-up run, in milliseconds: decoding it, handing it
/// over and giving it back, as the live viewer does with every picture.
fn time(decoder: &mut NativeDecoder, clip: &Clip) -> Result<Vec<f64>, String> {
    let mut times = Vec::with_capacity(clip.len() * (RUNS - 1));
    let mut pictures = 0;
    for run in 0..RUNS {
        decoder
            .configure(&clip.config)
            .map_err(|why| why.to_string())?;
        for unit in clip.units() {
            let started = Instant::now();
            let picture = decoder.decode(&unit, true).map_err(|why| why.to_string())?;
            if let Some(picture) = picture {
                pictures += 1;
                decoder.recycle(picture);
            }
            if run > 0 {
                times.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    if pictures == 0 {
        return Err("it gave no pictures".into());
    }
    Ok(times)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timings(hw_p50: f64, sw_p50: f64, sw_p95: f64) -> Timings {
        Timings {
            hw_p50,
            hw_p95: hw_p50,
            sw_p50,
            sw_p95,
            width: 1280,
            height: 720,
        }
    }

    const HD: u64 = 1280 * 720;

    #[test]
    fn hardware_up_to_two_ms_slower_than_software_still_wins() {
        assert!(hardware_wins(&timings(3.0, 3.0, 4.0), HD));
        assert!(hardware_wins(&timings(5.0, 3.0, 4.0), HD));
        assert!(!hardware_wins(&timings(5.01, 3.0, 4.0), HD));
        assert!(hardware_wins(&timings(1.0, 3.0, 4.0), HD));
    }

    #[test]
    fn software_that_cannot_keep_up_at_the_stream_size_loses() {
        // 8 ms at 720p is 18 ms at 1080p: over the 12 ms budget.
        assert!(!hardware_wins(&timings(9.0, 4.0, 8.0), HD));
        assert!(hardware_wins(&timings(9.0, 4.0, 8.0), 1920 * 1080));
        // Exactly at the budget is still fast enough.
        assert!(!hardware_wins(&timings(9.0, 4.0, 12.0), HD));
        assert!(hardware_wins(&timings(9.0, 4.0, 12.01), HD));
        // A smaller stream gives software more room.
        assert!(!hardware_wins(&timings(9.0, 4.0, 20.0), HD / 2));
    }

    #[test]
    fn the_nearest_rank_percentile_never_reads_past_the_end() {
        let mut times: Vec<f64> = (1..=20).rev().map(f64::from).collect();
        assert_eq!(percentile(&mut times, 0.5), Some(10.0));
        assert_eq!(percentile(&mut times, 0.95), Some(19.0));
        assert_eq!(percentile(&mut times, 1.0), Some(20.0));
        assert_eq!(percentile(&mut times, 0.0), Some(1.0));
        assert_eq!(percentile(&mut [7.0], 0.95), Some(7.0));
        assert_eq!(percentile(&mut [], 0.5), None);
    }

    #[test]
    fn the_timing_clip_is_a_scrolling_page_at_720p() {
        let clip = Clip::parse(CLIP).expect("the timing clip parses");
        assert_eq!(clip.config.size, Some((1280, 720)));
        assert_eq!(clip.len(), 41);
        assert_eq!(clip.units().filter(|unit| unit.key).count(), 1);
    }

    #[test]
    fn the_timing_never_uses_the_window_s_zero_copy_paths() {
        let window = WindowGpu {
            dmabuf: Some(Default::default()),
            d3d11_adapter: Some(7),
            planes: true,
        };
        let Some(Output::Native(timed)) = copied_out(&Output::Native(window)) else {
            panic!("a window's output stays native");
        };
        assert_eq!(
            timed,
            WindowGpu {
                planes: true,
                ..WindowGpu::default()
            }
        );
        assert!(matches!(copied_out(&Output::Bgra), Some(Output::Bgra)));
    }
}
