//! Which decoder runs, and the switch to software when the hardware fails while running.
//!
//! The video hardware runs first. When the window draws its pictures where they were
//! decoded it stays (reason "zero-copy"). When they have to be copied out anyway, both
//! decoders are timed once per process (`choice`) and the faster one takes over at the
//! next key picture (reason "measured"). `KANTO_VIDEO_DECODER=hardware` or `software`
//! forces one (reason "forced"). Every choice is logged as one line, target
//! "kanto_video", message "live video decoder chosen".

use std::sync::OnceLock;

use crate::{
    choice, software::Software, AccessUnit, DecodeError, Decoder, DecoderKind, NativeDecoder,
    Output, Picture, StreamConfig,
};

/// The variable that forces a decoder, for measurements.
const FORCE_VARIABLE: &str = "KANTO_VIDEO_DECODER";

pub(crate) fn open(output: Output) -> Option<NativeDecoder> {
    let forced = forced();
    let opened = match forced {
        Some(Force::Software) => Err("software is forced".to_owned()),
        Some(Force::Hardware) | None => hardware(&output),
    };
    let (current, last_resort, measuring) = match opened {
        Ok(decoder) => {
            let kind = decoder.kind();
            let (reason, measuring) =
                hardware_opened(kind, forced.is_some(), zero_copy_asked(&output));
            match reason {
                Some(reason) => log_chosen(kind, reason),
                None => tracing::info!(
                    decoder = %kind,
                    path = kind.copies.path,
                    "live video decodes on the video hardware while both decoders are timed"
                ),
            }
            (decoder, false, measuring)
        }
        Err(why) => {
            let decoder = software(&output)?;
            if forced == Some(Force::Software) {
                log_chosen(decoder.kind(), Reason::Forced);
            } else {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| {
                    tracing::info!("live video has no hardware decoder here ({why})")
                });
                log_chosen(decoder.kind(), Reason::NoHardware);
            }
            (decoder, true, false)
        }
    };
    if measuring {
        choice::start(&output);
    }
    let shown = current.kind();
    Some(Box::new(Switching {
        current,
        output,
        config: None,
        last_resort,
        forced: forced.is_some(),
        measuring,
        shown,
    }))
}

/// OpenH264, onto the window when the output is one.
pub(crate) fn software(output: &Output) -> Option<NativeDecoder> {
    match output {
        #[cfg(target_os = "android")]
        Output::Surface(window) => crate::mediacodec::software_on_surface(window),
        _ => Some(Box::new(Software::new(output)?)),
    }
}

#[cfg(all(target_os = "linux", feature = "vaapi"))]
pub(crate) fn hardware(output: &Output) -> Result<NativeDecoder, String> {
    crate::vaapi::open(output)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn hardware(output: &Output) -> Result<NativeDecoder, String> {
    crate::videotoolbox::open(output)
}

#[cfg(target_os = "windows")]
pub(crate) fn hardware(output: &Output) -> Result<NativeDecoder, String> {
    crate::mediafoundation::open(output)
}

#[cfg(target_os = "android")]
pub(crate) fn hardware(output: &Output) -> Result<NativeDecoder, String> {
    crate::mediacodec::open(output)
}

#[cfg(not(any(
    all(target_os = "linux", feature = "vaapi"),
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "android"
)))]
pub(crate) fn hardware(_output: &Output) -> Result<NativeDecoder, String> {
    Err("this build has no hardware decoder for this system".into())
}

#[cfg(all(target_os = "linux", feature = "vaapi"))]
pub(crate) fn probe_zero_copy() -> Result<String, String> {
    crate::vaapi::probe_zero_copy()
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn probe_zero_copy() -> Result<String, String> {
    crate::videotoolbox::probe_zero_copy()
}

#[cfg(target_os = "windows")]
pub(crate) fn probe_zero_copy() -> Result<String, String> {
    crate::mediafoundation::probe_zero_copy()
}

#[cfg(not(any(
    all(target_os = "linux", feature = "vaapi"),
    target_os = "macos",
    target_os = "ios",
    target_os = "windows"
)))]
pub(crate) fn probe_zero_copy() -> Result<String, String> {
    Err("no picture can stay on the GPU without the app's window here".into())
}

/// A decoder `KANTO_VIDEO_DECODER` forces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Force {
    Hardware,
    Software,
}

/// "hardware" or "software" (any case, spaces ignored) forces that decoder; anything
/// else lets Kanto choose.
fn parse_force(value: &str) -> Option<Force> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("hardware") {
        Some(Force::Hardware)
    } else if value.eq_ignore_ascii_case("software") {
        Some(Force::Software)
    } else {
        None
    }
}

/// `KANTO_VIDEO_DECODER`, read and logged once per process.
fn forced() -> Option<Force> {
    static FORCED: OnceLock<Option<Force>> = OnceLock::new();
    *FORCED.get_or_init(|| {
        let value = std::env::var_os(FORCE_VARIABLE)?;
        let value = value.to_string_lossy();
        let force = parse_force(&value);
        let what = match force {
            Some(Force::Hardware) => {
                "live video decodes on the video hardware, software if it fails"
            }
            Some(Force::Software) => "live video decodes in software",
            None => "neither hardware nor software, so Kanto chooses",
        };
        tracing::info!(target: "kanto_video", "{FORCE_VARIABLE}={value:?}: {what}");
        force
    })
}

/// Why a decoder runs, as the "live video decoder chosen" line gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    /// The window draws the hardware's pictures where they were decoded.
    ZeroCopy,
    /// Both decoders were timed here and this one was faster (or the hardware is close
    /// enough, or software is too slow for the stream).
    Measured,
    /// `KANTO_VIDEO_DECODER` asked for it.
    Forced,
    /// There is no hardware decoder, or it did not start.
    NoHardware,
    /// The hardware decoder failed while running.
    HardwareFailed,
    /// The window could draw the hardware's pictures where they were decoded, but that
    /// did not work, so they are copied out.
    ZeroCopyFailed,
}

impl Reason {
    fn as_str(self) -> &'static str {
        match self {
            Self::ZeroCopy => "zero-copy",
            Self::Measured => "measured",
            Self::Forced => "forced",
            Self::NoHardware => "no-hardware",
            Self::HardwareFailed => "hardware-failed",
            Self::ZeroCopyFailed => "zero-copy-failed",
        }
    }
}

fn log_chosen(kind: DecoderKind, reason: Reason) {
    tracing::info!(
        target: "kanto_video",
        decoder = kind.name,
        hardware = kind.hardware,
        zero_copy = kind.zero_copy,
        path = kind.copies.path,
        reason = reason.as_str(),
        "live video decoder chosen"
    );
}

/// The "measured" line, with the timing behind it; -1 for times the timing never got.
fn log_measured(kind: DecoderKind, timings: Option<&choice::Timings>) {
    let time = |pick: fn(&choice::Timings) -> f64| timings.map_or(-1.0, pick);
    tracing::info!(
        target: "kanto_video",
        decoder = kind.name,
        hardware = kind.hardware,
        zero_copy = kind.zero_copy,
        path = kind.copies.path,
        reason = Reason::Measured.as_str(),
        hw_p50_ms = time(|t| t.hw_p50),
        hw_p95_ms = time(|t| t.hw_p95),
        sw_p50_ms = time(|t| t.sw_p50),
        sw_p95_ms = time(|t| t.sw_p95),
        width = timings.map_or(0, |t| t.width),
        height = timings.map_or(0, |t| t.height),
        "live video decoder chosen"
    );
}

/// Whether the window could draw the hardware's pictures where they were decoded.
fn zero_copy_asked(output: &Output) -> bool {
    match output {
        Output::Bgra => false,
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        Output::Native(_) => true,
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        Output::Native(window) => window.dmabuf.is_some() || window.d3d11_adapter.is_some(),
        #[cfg(target_os = "android")]
        Output::Surface(_) => true,
    }
}

/// For a hardware decoder that just opened: why it runs, when that is known already, and
/// whether both decoders still have to be timed.
fn hardware_opened(
    kind: DecoderKind,
    forced: bool,
    zero_copy_asked: bool,
) -> (Option<Reason>, bool) {
    if forced {
        (Some(Reason::Forced), false)
    } else if kind.zero_copy {
        (Some(Reason::ZeroCopy), false)
    } else if zero_copy_asked {
        (Some(Reason::ZeroCopyFailed), true)
    } else {
        (None, true)
    }
}

/// Whether the running decoder stopped handing its pictures over without a copy (a
/// dmabuf export or a shared texture that stopped working).
fn lost_zero_copy(before: DecoderKind, now: DecoderKind) -> bool {
    before.zero_copy && !now.zero_copy && before.name == now.name
}

/// Runs the system's decoder until it breaks, or until timing shows OpenH264 is the better
/// choice, then OpenH264 for the rest of the stream.
struct Switching {
    current: NativeDecoder,
    output: Output,
    config: Option<StreamConfig>,
    /// The current decoder is OpenH264: nothing is left to switch to.
    last_resort: bool,
    /// `KANTO_VIDEO_DECODER` chose the decoder; timing never replaces it.
    forced: bool,
    /// Waiting for the timing to choose between the hardware and software.
    measuring: bool,
    /// The kind last seen, to notice when the running decoder changes how it hands
    /// pictures over.
    shown: DecoderKind,
}

impl Switching {
    fn fall_back(&mut self, why: &str) -> Result<(), DecodeError> {
        if self.last_resort {
            return Err(DecodeError::Broken(why.to_owned()));
        }
        tracing::warn!(
            from = %self.current.kind(),
            "live video decoder failed ({why}); decoding in software from the next key picture"
        );
        let software = self
            .software()
            .ok_or_else(|| DecodeError::Broken(format!("{why}; no software decoder either")))?;
        self.replace(software, Reason::HardwareFailed);
        Ok(())
    }

    /// OpenH264 for this output, set up for the current stream.
    fn software(&self) -> Option<NativeDecoder> {
        let mut software = software(&self.output)?;
        match &self.config {
            Some(config) => software.configure(config).ok().map(|()| software),
            None => Some(software),
        }
    }

    fn replace(&mut self, software: NativeDecoder, reason: Reason) {
        self.current = software;
        self.last_resort = true;
        self.measuring = false;
        self.shown = self.current.kind();
        match reason {
            Reason::Measured => {}
            reason => log_chosen(self.shown, reason),
        }
    }

    /// Applies the timing's answer once it is in. Called only where the stream starts
    /// over (a new configuration, a key picture), so the switch loses no picture.
    fn settle(&mut self) {
        if !self.measuring {
            return;
        }
        let Some(result) = choice::result() else {
            return;
        };
        self.measuring = false;
        let timings = match result {
            Ok(timings) => timings,
            Err(why) => {
                tracing::warn!("timing the live video decoders failed ({why}); the hardware stays");
                log_measured(self.current.kind(), None);
                return;
            }
        };
        let stream_pixels = self
            .config
            .as_ref()
            .and_then(|config| config.size)
            .map_or(timings.pixels(), |(width, height)| {
                u64::from(width) * u64::from(height)
            });
        if choice::hardware_wins(timings, stream_pixels) {
            log_measured(self.current.kind(), Some(timings));
            return;
        }
        match self.software() {
            Some(software) => {
                self.replace(software, Reason::Measured);
                log_measured(self.shown, Some(timings));
            }
            None => {
                tracing::warn!("OpenH264 did not start; the hardware stays");
                log_measured(self.current.kind(), Some(timings));
            }
        }
    }

    /// Logs the running decoder losing its zero-copy path, and has both decoders timed.
    fn note_kind(&mut self) {
        let now = self.current.kind();
        if now == self.shown {
            return;
        }
        if lost_zero_copy(self.shown, now) {
            log_chosen(now, Reason::ZeroCopyFailed);
            if !self.forced && !self.last_resort && !self.measuring {
                self.measuring = true;
                choice::start(&self.output);
            }
        }
        self.shown = now;
    }
}

impl Decoder for Switching {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        self.current.kind()
    }

    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError> {
        self.config = Some(config.clone());
        self.settle();
        match self.current.configure(config) {
            Err(DecodeError::Broken(why)) => self.fall_back(&why),
            other => other,
        }
    }

    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Picture>, DecodeError> {
        if unit.key {
            self.settle();
        }
        let decoded = self.current.decode(unit, want);
        self.note_kind();
        match decoded {
            Err(DecodeError::Broken(why)) => {
                self.fall_back(&why)?;
                // The software decoder starts at the next key picture.
                Err(DecodeError::NeedKey)
            }
            other => other,
        }
    }

    fn recycle(&mut self, picture: Picture) {
        self.current.recycle(picture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Copies;

    const COPIED: Copies = Copies::new("planes", 0, 2, false);

    /// A decoder that breaks on its second unit.
    struct Flaky {
        decoded: u32,
        hardware: bool,
    }

    impl Decoder for Flaky {
        type Picture = Picture;
        fn kind(&self) -> DecoderKind {
            DecoderKind::new("flaky", self.hardware, COPIED)
        }
        fn configure(&mut self, _: &StreamConfig) -> Result<(), DecodeError> {
            Ok(())
        }
        fn decode(&mut self, _: &AccessUnit<'_>, _: bool) -> Result<Option<Picture>, DecodeError> {
            self.decoded += 1;
            if self.decoded > 1 {
                return Err(DecodeError::Broken("gone".into()));
            }
            Ok(None)
        }
    }

    fn switching(hardware: bool) -> Switching {
        let current: NativeDecoder = Box::new(Flaky {
            decoded: 0,
            hardware,
        });
        Switching {
            shown: current.kind(),
            current,
            output: Output::Bgra,
            config: None,
            last_resort: false,
            forced: false,
            measuring: false,
        }
    }

    const UNIT: AccessUnit<'static> = AccessUnit {
        key: false,
        data: &[0, 0, 0, 1, 0x41],
        length_size: 4,
    };

    #[test]
    fn a_broken_hardware_decoder_hands_over_to_software_once() {
        let mut decoder = switching(true);
        assert!(matches!(decoder.decode(&UNIT, true), Ok(None)));
        assert_eq!(decoder.kind().name, "flaky");
        assert_eq!(
            decoder.decode(&UNIT, true).err(),
            Some(DecodeError::NeedKey)
        );
        let kind = decoder.kind();
        assert_eq!((kind.name, kind.hardware), ("openh264", false));
        assert!(
            decoder.fall_back("again").is_err(),
            "software is the last resort"
        );
    }

    #[test]
    fn a_broken_system_software_decoder_also_hands_over_to_openh264() {
        // Android's own software codec is not the last resort: OpenH264 still is.
        let mut decoder = switching(false);
        assert!(matches!(decoder.decode(&UNIT, true), Ok(None)));
        assert_eq!(
            decoder.decode(&UNIT, true).err(),
            Some(DecodeError::NeedKey)
        );
        assert_eq!(decoder.kind().name, "openh264");
    }

    #[test]
    fn only_hardware_or_software_forces_a_decoder() {
        assert_eq!(parse_force("hardware"), Some(Force::Hardware));
        assert_eq!(parse_force(" Software\n"), Some(Force::Software));
        assert_eq!(parse_force("HARDWARE"), Some(Force::Hardware));
        assert_eq!(parse_force(""), None);
        assert_eq!(parse_force("auto"), None);
        assert_eq!(parse_force("vaapi"), None);
    }

    #[test]
    fn a_hardware_decoder_is_timed_only_when_it_copies_its_pictures_out() {
        let zero_copy = DecoderKind::new("vaapi", true, Copies::DMABUF);
        let copied = DecoderKind::new("vaapi", true, COPIED);
        assert_eq!(
            hardware_opened(zero_copy, false, true),
            (Some(Reason::ZeroCopy), false)
        );
        assert_eq!(
            hardware_opened(copied, false, true),
            (Some(Reason::ZeroCopyFailed), true)
        );
        assert_eq!(hardware_opened(copied, false, false), (None, true));
        assert_eq!(
            hardware_opened(copied, true, true),
            (Some(Reason::Forced), false)
        );
        assert_eq!(
            hardware_opened(zero_copy, true, true),
            (Some(Reason::Forced), false)
        );
    }

    #[test]
    fn losing_zero_copy_is_noticed_only_on_the_same_decoder() {
        let dmabuf = DecoderKind::new("vaapi", true, Copies::DMABUF);
        let planes = DecoderKind::new("vaapi", true, COPIED);
        let software = DecoderKind::new("openh264", false, COPIED);
        assert!(lost_zero_copy(dmabuf, planes));
        assert!(!lost_zero_copy(planes, dmabuf));
        assert!(!lost_zero_copy(dmabuf, software));
        assert!(!lost_zero_copy(planes, planes));
    }

    #[test]
    fn the_reasons_read_as_the_log_line_names_them() {
        let all = [
            Reason::ZeroCopy,
            Reason::Measured,
            Reason::Forced,
            Reason::NoHardware,
            Reason::HardwareFailed,
            Reason::ZeroCopyFailed,
        ];
        let names: Vec<_> = all.iter().map(|reason| reason.as_str()).collect();
        assert_eq!(
            names,
            [
                "zero-copy",
                "measured",
                "forced",
                "no-hardware",
                "hardware-failed",
                "zero-copy-failed"
            ]
        );
    }

    #[test]
    fn a_window_that_samples_pictures_in_place_asks_for_zero_copy() {
        assert!(!zero_copy_asked(&Output::Bgra));
        let planes_only = crate::WindowGpu {
            planes: true,
            ..Default::default()
        };
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        assert!(!zero_copy_asked(&Output::Native(planes_only.clone())));
        let shared = crate::WindowGpu {
            d3d11_adapter: Some(1),
            ..planes_only
        };
        assert!(zero_copy_asked(&Output::Native(shared)));
    }
}
