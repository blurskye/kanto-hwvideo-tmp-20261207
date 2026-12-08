//! Decodes the test clip and encodes a moving picture on every path this machine has, and
//! prints one line per path: which decoder or encoder ran, hardware or software, and how
//! long it took. A path the machine does not have is printed as "none", never filled in
//! by the software one. Exits non-zero only when a path that ran gave wrong pictures.
//!
//! It also prints "zero-copy: yes (how)" or "zero-copy: no (why)": whether the video
//! hardware hands a picture over without a copy, as far as the decoder's side shows with no
//! window. GitHub's Windows runners only have WARP, which decodes no video: there the
//! hardware lines and zero-copy say none.
//!
//!     cargo run -p kanto-video --example hwprobe --features encode --release
//!     (add "vaapi" on Linux for VA-API through FFmpeg)

#[path = "../tests/support/mod.rs"]
mod support;

use kanto_video::clip::Clip;
use kanto_video::{encode, NativeDecoder, Output, Picture};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const CLIP: &[u8] = include_bytes!("../tests/data/clip-1280x720.kvc");
const SIZE: (u32, u32) = (1280, 720);
const FPS: u32 = 30;
const BITRATE: u32 = 4_000_000;
const ENCODE_FRAMES: u32 = 90;
/// Pictures kept from each run in memory, to compare hardware with software.
const SAMPLES: [usize; 4] = [0, 29, 45, 89];
/// Below this, a decoded picture is not the clip's picture.
const LOWEST_PSNR: f64 = 25.0;

/// Where a decoder puts its pictures, as the probe names it.
struct Target {
    label: &'static str,
    output: Output,
    /// The decoder hands every wanted picture out before decode returns.
    synchronous: bool,
}

/// What one decoding run of the clip gave.
struct Run {
    name: String,
    #[cfg_attr(
        not(target_os = "android"),
        expect(dead_code, reason = "only Android's zero-copy check reads it")
    )]
    label: &'static str,
    frames: usize,
    times: Vec<Duration>,
    total: Duration,
    samples: Vec<(usize, Vec<u8>)>,
}

fn main() -> ExitCode {
    let clip = Clip::parse(CLIP).expect("the test clip parses");
    let mut errors = Vec::new();
    println!(
        "PROBE {}-{} clip={}x{} units={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        SIZE.0,
        SIZE.1,
        clip.len()
    );
    let surfaces = platform::Surfaces::new();
    let targets = platform::hardware_targets(&surfaces);

    let mut hardware_runs = Vec::new();
    for target in targets {
        match kanto_video::open_hardware(target.output.clone()) {
            Ok(decoder) => {
                if !decoder.kind().hardware {
                    println!("DECODE HARDWARE: none on this machine (the system decoder runs in software)");
                }
                if let Some(run) = decode(decoder, &clip, &target, &surfaces, &mut errors) {
                    hardware_runs.push(run);
                }
            }
            Err(why) => {
                println!("DECODE HARDWARE: none on this machine ({why})");
                break;
            }
        }
    }

    #[cfg(target_os = "android")]
    let zero_copy = match hardware_runs.iter().find(|run| run.label == "surface") {
        Some(run) if run.frames > 0 => {
            Ok(format!("{} decodes onto the window's surface", run.name))
        }
        _ => Err("MediaCodec did not decode onto a surface".to_string()),
    };
    #[cfg(not(target_os = "android"))]
    let zero_copy = kanto_video::probe_zero_copy();
    match zero_copy {
        Ok(how) => println!("zero-copy: yes ({how})"),
        Err(why) => println!("zero-copy: no ({why})"),
    }

    let memory = Target {
        label: "bgra",
        output: Output::Bgra,
        synchronous: true,
    };
    let software = match kanto_video::open_software(Output::Bgra) {
        Some(decoder) => decode(decoder, &clip, &memory, &surfaces, &mut errors),
        None => {
            errors.push("OpenH264 did not start".to_string());
            None
        }
    };
    if let Some(software) = &software {
        for run in hardware_runs.iter().filter(|run| !run.samples.is_empty()) {
            compare(run, software, &mut errors);
        }
    }
    if let Some(target) = platform::software_surface(&surfaces) {
        match kanto_video::open_software(target.output.clone()) {
            Some(decoder) => {
                decode(decoder, &clip, &target, &surfaces, &mut errors);
            }
            None => errors.push("OpenH264 did not start on the window".to_string()),
        }
    }
    match kanto_video::open(platform::hardware_targets(&surfaces).remove(0).output) {
        Some(decoder) => println!("OPEN DECODE picks {}", decoder.kind()),
        None => errors.push("open() gave no decoder".to_string()),
    }

    match encode::open_hardware(SIZE.0, SIZE.1, FPS, BITRATE) {
        Ok(mut encoder) => round_trip(&mut *encoder, &mut errors),
        Err(why) => println!("ENCODE HARDWARE: none on this machine ({why})"),
    }
    match encode::open_software(SIZE.0, SIZE.1, FPS, BITRATE) {
        Some(mut encoder) => round_trip(&mut *encoder, &mut errors),
        None => errors.push("the OpenH264 encoder did not start".to_string()),
    }
    match encode::open(SIZE.0, SIZE.1, FPS, BITRATE) {
        Some(encoder) => println!("OPEN ENCODE picks {}", encoder.kind()),
        None => errors.push("encode::open() gave no encoder".to_string()),
    }

    for error in &errors {
        println!("ERROR {error}");
    }
    if errors.is_empty() {
        println!("RESULT ok");
        ExitCode::SUCCESS
    } else {
        println!("RESULT {} errors", errors.len());
        ExitCode::FAILURE
    }
}

/// Decodes the whole clip, every picture wanted, and prints the DECODE line.
fn decode(
    mut decoder: NativeDecoder,
    clip: &Clip,
    target: &Target,
    surfaces: &platform::Surfaces,
    errors: &mut Vec<String>,
) -> Option<Run> {
    let name = decoder.kind().to_string();
    if let Err(why) = decoder.configure(&clip.config) {
        errors.push(format!("{name} refused the clip's configuration ({why})"));
        return None;
    }
    let mut run = Run {
        name,
        label: target.label,
        frames: 0,
        times: Vec::new(),
        total: Duration::ZERO,
        samples: Vec::new(),
    };
    let mut failed = 0;
    let started = Instant::now();
    for (index, unit) in clip.units().enumerate() {
        let decoding = Instant::now();
        let result = decoder.decode(&unit, true);
        run.times.push(decoding.elapsed());
        surfaces.take_pictures();
        let picture = match result {
            Ok(Some(picture)) => picture,
            Ok(None) => continue,
            Err(why) => {
                failed += 1;
                if failed == 1 {
                    errors.push(format!("{} failed on unit {index} ({why})", run.name));
                }
                continue;
            }
        };
        run.frames += 1;
        if picture.size() != SIZE {
            let (width, height) = picture.size();
            errors.push(format!(
                "{} gave a {width}x{height} picture for unit {index}",
                run.name
            ));
        }
        if let Picture::Bgra { pixels, .. } = &picture {
            if SAMPLES.contains(&index) {
                run.samples.push((index, pixels.clone()));
            }
        }
        decoder.recycle(picture);
    }
    run.total = started.elapsed();
    let (p50, p95) = percentiles(&mut run.times);
    println!(
        "DECODE {} output={} frames={}/{} p50={:.2}ms p95={:.2}ms total={:.0}ms kind_now={}",
        run.name,
        target.label,
        run.frames,
        clip.len(),
        p50,
        p95,
        run.total.as_secs_f64() * 1000.0,
        decoder.kind(),
    );
    // The clip again with no picture wanted: what reading a picture out adds to the above.
    if decoder.kind().hardware && decoder.configure(&clip.config).is_ok() {
        let mut times = Vec::new();
        for unit in clip.units() {
            let decoding = Instant::now();
            if decoder.decode(&unit, false).is_err() {
                break;
            }
            times.push(decoding.elapsed());
        }
        let (p50, p95) = percentiles(&mut times);
        println!(
            "DECODE {} unread frames={} p50={p50:.2}ms p95={p95:.2}ms",
            run.name,
            times.len()
        );
    }
    if run.frames == 0 || (target.synchronous && run.frames != clip.len()) {
        errors.push(format!(
            "{} gave {} of {} pictures",
            run.name,
            run.frames,
            clip.len()
        ));
    }
    Some(run)
}

/// Compares the pictures a hardware run kept with the software run's.
fn compare(hardware: &Run, software: &Run, errors: &mut Vec<String>) {
    let mut lowest = f64::INFINITY;
    for (index, pixels) in &hardware.samples {
        if let Some((_, reference)) = software.samples.iter().find(|(other, _)| other == index) {
            lowest = lowest.min(support::psnr(pixels, reference));
        }
    }
    println!(
        "COMPARE {} vs {} lowest_psnr={lowest:.1}dB",
        hardware.name, software.name
    );
    if lowest < LOWEST_PSNR {
        errors.push(format!(
            "{} pictures differ from OpenH264's ({lowest:.1} dB)",
            hardware.name
        ));
    }
}

/// Encodes the moving pattern, decodes it with OpenH264, and prints the ENCODE and
/// ROUNDTRIP lines.
fn round_trip(encoder: &mut dyn encode::Encoder, errors: &mut Vec<String>) {
    let name = encoder.kind().to_string();
    let started = Instant::now();
    let result = match support::round_trip(encoder, SIZE, ENCODE_FRAMES, FPS) {
        Ok(result) => result,
        Err(why) => {
            errors.push(format!("{name} round trip failed ({why})"));
            return;
        }
    };
    let total = started.elapsed();
    let mut times = result.encode_times.clone();
    let (p50, p95) = percentiles(&mut times);
    println!(
        "ENCODE {name} frames={} p50={p50:.2}ms p95={p95:.2}ms total={:.0}ms bytes={} kbps={:.0}",
        result.encoded,
        total.as_secs_f64() * 1000.0,
        result.bytes,
        result.bytes as f64 * 8.0 / (f64::from(ENCODE_FRAMES) / f64::from(FPS)) / 1000.0,
    );
    println!(
        "ROUNDTRIP {name} -> openh264 frames={}/{} size={}x{} wrong_sizes={} missed_keys={} lowest_psnr={:.1}dB",
        result.decoded, result.encoded, SIZE.0, SIZE.1, result.wrong_sizes, result.missed_keys, result.lowest_psnr,
    );
    if result.decoded != result.encoded || result.wrong_sizes > 0 {
        errors.push(format!(
            "{name}: {} of {} pictures came back at their size",
            result.decoded - result.wrong_sizes,
            result.encoded
        ));
    }
    if result.missed_keys > 0 {
        errors.push(format!("{name} missed {} key pictures", result.missed_keys));
    }
    if result.lowest_psnr < LOWEST_PSNR {
        errors.push(format!(
            "{name} pictures came back at {:.1} dB",
            result.lowest_psnr
        ));
    }
}

/// The median and 95th percentile, in milliseconds.
fn percentiles(times: &mut [Duration]) -> (f64, f64) {
    if times.is_empty() {
        return (0.0, 0.0);
    }
    times.sort();
    let at = |share: usize| {
        times[(times.len() * share / 100).min(times.len() - 1)].as_secs_f64() * 1000.0
    };
    (at(50), at(95))
}

#[cfg(not(target_os = "android"))]
mod platform {
    use super::Target;
    use kanto_video::{Output, WindowGpu};

    /// Only Android decodes onto windows.
    pub struct Surfaces;

    impl Surfaces {
        pub fn new() -> Self {
            Self
        }

        pub fn take_pictures(&self) {}
    }

    pub fn hardware_targets(_: &Surfaces) -> Vec<Target> {
        let mut targets = vec![Target {
            label: "bgra",
            output: Output::Bgra,
            synchronous: true,
        }];
        if cfg!(any(target_os = "macos", target_os = "ios")) {
            targets.push(Target {
                label: "native",
                output: Output::Native(WindowGpu::default()),
                synchronous: true,
            });
        }
        if cfg!(any(target_os = "linux", target_os = "windows")) {
            // Read out as NV12 for a window that converts it on its GPU.
            targets.push(Target {
                label: "planes",
                output: Output::Native(WindowGpu {
                    planes: true,
                    ..WindowGpu::default()
                }),
                synchronous: true,
            });
        }
        targets
    }

    pub fn software_surface(_: &Surfaces) -> Option<Target> {
        None
    }
}

#[cfg(target_os = "android")]
mod platform {
    use super::{Target, SIZE};
    use kanto_video::{Output, Window};
    use std::ffi::c_void;
    use std::ptr;

    /// AIMAGE_FORMAT_YUV_420_888 and AIMAGE_FORMAT_RGBA_8888.
    const YUV_420_888: i32 = 0x23;
    const RGBA_8888: i32 = 1;

    #[link(name = "mediandk")]
    extern "C" {
        fn AImageReader_new(
            width: i32,
            height: i32,
            format: i32,
            images: i32,
            reader: *mut *mut c_void,
        ) -> i32;
        fn AImageReader_getWindow(reader: *mut c_void, window: *mut *mut c_void) -> i32;
        fn AImageReader_acquireLatestImage(reader: *mut c_void, image: *mut *mut c_void) -> i32;
        fn AImageReader_delete(reader: *mut c_void);
        fn AImage_delete(image: *mut c_void);
    }

    /// An image reader standing in for the viewer's window: decoders draw into it and the
    /// probe throws the pictures away.
    struct Reader(*mut c_void);

    impl Reader {
        fn new(format: i32) -> Option<(Self, Window)> {
            unsafe {
                let mut reader = ptr::null_mut();
                if AImageReader_new(SIZE.0 as i32, SIZE.1 as i32, format, 4, &mut reader) != 0
                    || reader.is_null()
                {
                    return None;
                }
                let reader = Self(reader);
                let mut window = ptr::null_mut();
                if AImageReader_getWindow(reader.0, &mut window) != 0 {
                    return None;
                }
                let window = Window::from_native(window)?;
                Some((reader, window))
            }
        }

        fn take_pictures(&self) {
            unsafe {
                let mut image = ptr::null_mut();
                if AImageReader_acquireLatestImage(self.0, &mut image) == 0 && !image.is_null() {
                    AImage_delete(image);
                }
            }
        }
    }

    impl Drop for Reader {
        fn drop(&mut self) {
            unsafe { AImageReader_delete(self.0) };
        }
    }

    /// One window MediaCodec decodes onto and one OpenH264 writes RGBA into.
    pub struct Surfaces {
        codec: Option<(Reader, Window)>,
        software: Option<(Reader, Window)>,
    }

    impl Surfaces {
        pub fn new() -> Self {
            Self {
                codec: Reader::new(YUV_420_888),
                software: Reader::new(RGBA_8888),
            }
        }

        pub fn take_pictures(&self) {
            for (reader, _) in self.codec.iter().chain(&self.software) {
                reader.take_pictures();
            }
        }
    }

    pub fn hardware_targets(surfaces: &Surfaces) -> Vec<Target> {
        match &surfaces.codec {
            Some((_, window)) => vec![Target {
                label: "surface",
                output: Output::Surface(window.clone()),
                synchronous: false,
            }],
            None => {
                println!("NOTE no image reader window; MediaCodec is tried on memory output");
                vec![Target {
                    label: "bgra",
                    output: Output::Bgra,
                    synchronous: true,
                }]
            }
        }
    }

    pub fn software_surface(surfaces: &Surfaces) -> Option<Target> {
        let (_, window) = surfaces.software.as_ref()?;
        Some(Target {
            label: "surface",
            output: Output::Surface(window.clone()),
            synchronous: false,
        })
    }
}
