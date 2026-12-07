//! H.264 decoding for the live browser picture. Every native viewer (the desktop app on
//! Linux, Windows and macOS, the phone app on Android and iOS) decodes through [`open`]:
//! the platform's video hardware first, OpenH264 in software when there is none or when
//! the hardware fails while running. The web decodes with WebCodecs in its own platform
//! code behind the same [`Decoder`] trait.
//!
//! Which decoder ran is logged once and reported by [`Decoder::kind`], so a latency
//! report never mistakes the software fallback for hardware.
//!
//! Colours: Kanto's streams name no colour space, and every decoder here reads them as
//! BT.601 limited range, the way OpenH264's conversion does. The hardware paths are told
//! so, and VA-API's own BGRA conversion is only used when it gives the same colours, so
//! falling back to software never changes the picture's colours.

pub mod clip;
pub mod h264;

#[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
mod apple;
#[cfg(any(
    test,
    all(target_os = "linux", feature = "vaapi"),
    all(feature = "encode", target_os = "windows")
))]
mod convert;
#[cfg(all(feature = "encode", not(target_arch = "wasm32")))]
pub mod encode;
#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
mod fallback;
#[cfg(all(feature = "decode", target_os = "android"))]
mod mediacodec;
#[cfg(all(feature = "decode", target_os = "windows"))]
mod mediafoundation;
#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
mod software;
#[cfg(all(target_os = "linux", feature = "vaapi"))]
mod vaapi;
#[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
mod videotoolbox;

pub use h264::{AccessUnit, StreamConfig};
#[cfg(all(feature = "decode", target_os = "android"))]
pub use mediacodec::Window;
#[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
pub use videotoolbox::PixelBuffer;

/// Which decoder is running, as reports and logs name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecoderKind {
    /// "vaapi", "videotoolbox", "mediafoundation", "mediacodec", "webcodecs" or "openh264".
    pub name: &'static str,
    /// Decoding on the video hardware. False for every software decoder.
    pub hardware: bool,
}

impl std::fmt::Display for DecoderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = if self.hardware {
            "hardware"
        } else {
            "software"
        };
        write!(f, "{} ({path})", self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// The decoder lost its place or has not started: only a key picture helps.
    NeedKey,
    /// This decoder cannot go on. A hardware decoder is then replaced by the software one.
    Broken(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedKey => f.write_str("waiting for a key picture"),
            Self::Broken(why) => write!(f, "decoder failed: {why}"),
        }
    }
}

/// One H.264 decoder. The live core feeds it the stream's configuration and then its
/// access units in order; it never sees a picture that refers to one it was not given.
pub trait Decoder {
    /// What a decoded picture is on this platform.
    type Picture;

    fn kind(&self) -> DecoderKind;

    /// A new stream configuration. The next unit it decodes is a key picture.
    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError>;

    /// Decodes one access unit. Returns the picture when `want` is set and the decoder has
    /// one now; with `want` unset the picture is decoded for the ones that refer to it but
    /// never converted. Asynchronous decoders (WebCodecs) return `Ok(None)` and hand
    /// their pictures over through their own callback.
    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Self::Picture>, DecodeError>;

    /// Gives a shown picture back, so its memory can hold a later one.
    fn recycle(&mut self, picture: Self::Picture) {
        drop(picture);
    }
}

/// The largest picture any decoder here hands out, in pixels.
pub const MAX_PIXELS: u64 = 4096 * 4096;

/// A picture a native decoder hands out.
pub enum Picture {
    /// BGRA, rows top to bottom, `width * 4` bytes each.
    Bgra {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
    /// A retained IOSurface-backed CVPixelBuffer (NV12) the app draws without copying.
    #[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
    PixelBuffer {
        width: u32,
        height: u32,
        buffer: PixelBuffer,
    },
    /// Decoded straight onto the viewer's surface (Android); there is nothing to copy.
    Presented { width: u32, height: u32 },
}

impl Picture {
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Bgra { width, height, .. } | Self::Presented { width, height } => {
                (*width, *height)
            }
            #[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
            Self::PixelBuffer { width, height, .. } => (*width, *height),
        }
    }
}

/// Where a native decoder puts its pictures.
#[derive(Clone)]
pub enum Output {
    /// BGRA in memory. Every system can do this.
    Bgra,
    /// The platform's own picture where the viewer draws it without copying: a
    /// CVPixelBuffer on macOS and iOS. Elsewhere the same as `Bgra`.
    Native,
    /// Android: straight onto this window (a Flutter texture's surface).
    #[cfg(all(feature = "decode", target_os = "android"))]
    Surface(Window),
}

/// A native decoder the live core can run on its decoding thread.
pub type NativeDecoder = Box<dyn Decoder<Picture = Picture> + Send>;

/// The best decoder this system has for `output`: its video hardware first, OpenH264 in
/// software when there is none. The decoder replaces a hardware decoder that fails while
/// running with the software one by itself (it then asks for a key picture). Which one
/// runs is logged and given by [`Decoder::kind`]. None only when not even the software
/// decoder starts.
#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
pub fn open(output: Output) -> Option<NativeDecoder> {
    fallback::open(output)
}

/// The video hardware's decoder alone, or why this system has none, for probes that must
/// tell the two paths apart. It does not fall back to software when it fails later.
#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
pub fn open_hardware(output: Output) -> Result<NativeDecoder, String> {
    fallback::hardware(&output)
}

/// The software decoder alone, for checks that compare it with the hardware one.
#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
pub fn open_software(output: Output) -> Option<NativeDecoder> {
    fallback::software(&output)
}
