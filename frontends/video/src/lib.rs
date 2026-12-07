//! H.264 decoding for the live browser picture. Every native viewer (the desktop app on
//! Linux, Windows and macOS, the phone app on Android and iOS) decodes through [`open`]:
//! the platform's video hardware first, OpenH264 in software when there is none or when
//! the hardware fails while running. The web decodes with WebCodecs in its own platform
//! code behind the same [`Decoder`] trait.
//!
//! Which decoder runs, and how its pictures reach the window, is logged when it is chosen
//! and whenever it changes, and reported by [`Decoder::kind`], so a latency report never
//! mistakes the software fallback for hardware.
//!
//! With [`Output::Native`] a picture stays where it was decoded when the window can draw
//! it from there (a dmabuf on Linux, a shared D3D11 texture on Windows, a CVPixelBuffer on
//! macOS and iOS, the window's own surface on Android). Otherwise it leaves as NV12 planes
//! the window uploads once and turns into RGB on its GPU, so no picture is converted on the
//! CPU. When the hardware has to copy its pictures out, both decoders are timed once per
//! process and the faster one decodes from the next key picture (`choice`).
//!
//! Colours: Kanto's streams name no colour space, and every decoder here reads them as
//! BT.601 limited range, the way OpenH264's conversion does. The hardware paths are told
//! so, VA-API's own BGRA conversion is only used when it gives the same colours, and the
//! windows that draw planes and shared pictures convert with the same matrix, so falling
//! back to software never changes the picture's colours.

pub mod clip;
pub mod h264;

#[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
mod apple;
#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
mod choice;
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
#[cfg(all(target_os = "linux", feature = "vaapi"))]
mod vaapi_dmabuf;
#[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
mod videotoolbox;

pub use h264::{AccessUnit, StreamConfig};
#[cfg(all(feature = "decode", target_os = "android"))]
pub use mediacodec::Window;
#[cfg(all(feature = "decode", target_os = "windows"))]
pub use mediafoundation::SharedTexture;
#[cfg(all(target_os = "linux", feature = "vaapi"))]
pub use vaapi_dmabuf::{Dmabuf, DmabufPlane};
#[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
pub use videotoolbox::PixelBuffer;

/// Which decoder is running, as reports and logs name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecoderKind {
    /// "vaapi", "videotoolbox", "mediafoundation", "mediacodec", "webcodecs" or "openh264".
    pub name: &'static str,
    /// Decoding on the video hardware. False for every software decoder.
    pub hardware: bool,
    /// The picture reaches the window's GPU without passing through the CPU.
    pub zero_copy: bool,
    /// How a picture gets from the decoder to the texture the window draws.
    pub copies: Copies,
}

impl DecoderKind {
    /// A native decoder's kind: zero-copy when no picture passes through the CPU.
    pub const fn new(name: &'static str, hardware: bool, copies: Copies) -> Self {
        Self {
            name,
            hardware,
            zero_copy: copies.cpu_copies == 0 && !copies.cpu_convert,
            copies,
        }
    }
}

/// The viewer's share of a picture's trip, counted the way
/// `kanto_contracts::browser::FrameCopies` counts it: from the decoder's output to the
/// texture the window's draw samples, leaving out the decode and the draw themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Copies {
    /// "dmabuf", "pixelbuffer", "d3d11", "surface", "planes" or "bgra".
    pub path: &'static str,
    /// GPU passes that write a whole new picture (a copy, a colour conversion).
    pub gpu_passes: u8,
    /// Whole pictures moved through the CPU: read back, copied in memory, uploaded.
    pub cpu_copies: u8,
    /// The CPU turns every picture's YCbCr into RGB.
    pub cpu_convert: bool,
}

impl Copies {
    /// A VA-API surface the window imports as two dmabufs and samples where it was decoded.
    pub const DMABUF: Self = Self::new("dmabuf", 0, 0, false);
    /// A CVPixelBuffer VideoToolbox decoded into, sampled by the window's GPU.
    pub const PIXEL_BUFFER: Self = Self::new("pixelbuffer", 0, 0, false);
    /// Decoded straight onto the window's surface (Android).
    pub const SURFACE: Self = Self::new("surface", 0, 0, false);
    /// The decoder's texture copied on the GPU into one the window opens (Windows).
    pub const D3D11: Self = Self::new("d3d11", 1, 0, false);
    /// NV12 read back or copied out of the decoder, then uploaded once by the window,
    /// which turns it into RGB on its GPU.
    pub const PLANES: Self = Self::new("planes", 0, 2, false);

    pub const fn new(
        path: &'static str,
        gpu_passes: u8,
        cpu_copies: u8,
        cpu_convert: bool,
    ) -> Self {
        Self {
            path,
            gpu_passes,
            cpu_copies,
            cpu_convert,
        }
    }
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

/// Where Linux systems keep their VA-API drivers: Debian and Ubuntu, Fedora, Arch, NixOS,
/// then /usr/local. Kanto ships its own libva, which looks here for the system's driver.
#[cfg(target_os = "linux")]
pub const VA_DRIVER_DIRS: &str = "/usr/lib/x86_64-linux-gnu/dri:/usr/lib64/dri:/usr/lib/dri:/run/opengl-driver/lib/dri:/usr/local/lib/dri";

/// Points the bundled libva at the system's VA-API drivers, unless `LIBVA_DRIVERS_PATH`
/// already says where they are. It changes the environment, so call it first thing in
/// `main`, before any thread starts. With no driver there, the video hardware does not
/// start and live video decodes in software.
#[cfg(target_os = "linux")]
pub fn use_system_va_drivers() {
    if let Some(dirs) = va_drivers_path(std::env::var_os("LIBVA_DRIVERS_PATH").as_deref()) {
        std::env::set_var("LIBVA_DRIVERS_PATH", dirs);
    }
}

/// The value `LIBVA_DRIVERS_PATH` gets, or None to leave the one set (even an empty one).
#[cfg(target_os = "linux")]
fn va_drivers_path(set: Option<&std::ffi::OsStr>) -> Option<&'static str> {
    set.is_none().then_some(VA_DRIVER_DIRS)
}

/// The bytes an NV12 picture of this size takes in [`Picture::Planes`]: `width` luma
/// bytes a row for `height` rows, then `width.div_ceil(2)` Cb and Cr pairs a row for
/// `height.div_ceil(2)` rows, with no padding.
pub const fn planes_len(width: u32, height: u32) -> usize {
    let (width, height) = (width as usize, height as usize);
    width * height + width.div_ceil(2) * 2 * height.div_ceil(2)
}

/// A picture a native decoder hands out.
pub enum Picture {
    /// BGRA, rows top to bottom, `width * 4` bytes each.
    Bgra {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
    /// NV12 in memory, laid out as [`planes_len`] says. The window uploads it once and turns
    /// it into RGB on its GPU.
    #[cfg(all(feature = "decode", any(target_os = "linux", target_os = "windows")))]
    Planes {
        width: u32,
        height: u32,
        data: Vec<u8>,
    },
    /// A VA-API picture the window's GPU samples where it was decoded.
    #[cfg(all(target_os = "linux", feature = "vaapi"))]
    Dmabuf(Dmabuf),
    /// A Media Foundation picture copied on the GPU into a texture the window opens.
    #[cfg(all(feature = "decode", target_os = "windows"))]
    D3d11(SharedTexture),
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
            #[cfg(all(feature = "decode", any(target_os = "linux", target_os = "windows")))]
            Self::Planes { width, height, .. } => (*width, *height),
            #[cfg(all(target_os = "linux", feature = "vaapi"))]
            Self::Dmabuf(picture) => (picture.width, picture.height),
            #[cfg(all(feature = "decode", target_os = "windows"))]
            Self::D3d11(picture) => (picture.width, picture.height),
            #[cfg(all(feature = "decode", any(target_os = "macos", target_os = "ios")))]
            Self::PixelBuffer { width, height, .. } => (*width, *height),
        }
    }

    /// Whether giving the picture back lets the decoder reuse its memory. A picture still
    /// on the GPU only holds the decoder's surface: it is dropped instead, so the surface
    /// goes back to the decoder at once.
    pub fn reusable(&self) -> bool {
        match self {
            Self::Bgra { .. } => true,
            #[cfg(all(feature = "decode", any(target_os = "linux", target_os = "windows")))]
            Self::Planes { .. } => true,
            _ => false,
        }
    }
}

/// What the window that shows the pictures can draw straight from its GPU, so a decoder
/// hands pictures over without copying them. The desktop asks its window; the default is
/// nothing, and then pictures leave as BGRA.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowGpu {
    /// Linux: the dmabufs the window's GPU can sample.
    pub dmabuf: Option<DmabufTarget>,
    /// Windows: the window's adapter, as its LUID `(HighPart as u32) << 32 | LowPart`.
    /// Shared textures are made on it, and the decoder runs on it when it can.
    pub d3d11_adapter: Option<u64>,
    /// The window uploads NV12 planes and turns them into RGB on its GPU.
    pub planes: bool,
}

/// The dmabufs a window on Linux can sample.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmabufTarget {
    /// The GPU's render node as (major, minor), when the window knows it.
    pub render_node: Option<(u32, u32)>,
    /// The layouts (DRM format modifiers) it samples a one-byte luma plane in.
    pub luma_modifiers: Vec<u64>,
    /// The layouts it samples a two-byte Cb and Cr plane in.
    pub chroma_modifiers: Vec<u64>,
}

/// Where a native decoder puts its pictures.
#[derive(Clone)]
pub enum Output {
    /// BGRA in memory. Every system can do this.
    Bgra,
    /// Wherever the window draws the picture with the fewest copies: a CVPixelBuffer on
    /// macOS and iOS; on Linux and Windows a dmabuf or a shared texture when the window can
    /// sample one, else NV12 planes when it draws those, else BGRA.
    Native(WindowGpu),
    /// Android: straight onto this window (a Flutter texture's surface).
    #[cfg(all(feature = "decode", target_os = "android"))]
    Surface(Window),
}

/// A native decoder the live core can run on its decoding thread.
pub type NativeDecoder = Box<dyn Decoder<Picture = Picture> + Send>;

/// The best decoder this system has for `output`: its video hardware when the window can
/// draw its pictures without a copy, else whichever decoder was faster here (the hardware
/// until that is known), OpenH264 in software when there is no hardware. The decoder
/// replaces a hardware decoder that fails while running with the software one by itself
/// (it then asks for a key picture). `KANTO_VIDEO_DECODER=hardware` or `software`
/// forces one, for measurements. Which one runs is logged and given by
/// [`Decoder::kind`]. None only when not even the software decoder starts.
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

/// Probes only: whether the video hardware hands a decoded picture over without a copy,
/// as far as the decoder's side shows with no window: Ok with how, or why not. Linux takes
/// any dmabuf layout (only a window knows the ones its GPU samples), and Windows shares
/// with the first adapter.
#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
pub fn probe_zero_copy() -> Result<String, String> {
    fallback::probe_zero_copy()
}

/// The software decoder alone, for checks that compare it with the hardware one.
#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
pub fn open_software(output: Output) -> Option<NativeDecoder> {
    fallback::software(&output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_takes_one_and_a_half_bytes_a_pixel_rounding_chroma_up() {
        assert_eq!(planes_len(1280, 720), 1280 * 720 * 3 / 2);
        assert_eq!(planes_len(2, 2), 6);
        // An odd size still gives every Cb and Cr pair its own two bytes.
        assert_eq!(planes_len(3, 3), 9 + 4 * 2);
        assert_eq!(planes_len(1, 1), 1 + 2);
        assert_eq!(planes_len(0, 0), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_system_va_drivers_are_used_only_when_nobody_said_where_drivers_are() {
        assert_eq!(va_drivers_path(None), Some(VA_DRIVER_DIRS));
        assert_eq!(va_drivers_path(Some("/opt/dri".as_ref())), None);
        assert_eq!(va_drivers_path(Some("".as_ref())), None);
        let dirs: Vec<_> = VA_DRIVER_DIRS.split(':').collect();
        assert!(dirs.contains(&"/usr/lib/x86_64-linux-gnu/dri"));
        assert!(dirs.contains(&"/run/opengl-driver/lib/dri"));
        assert_eq!(dirs.len(), 5);
    }

    #[test]
    fn a_kind_is_zero_copy_only_when_no_picture_passes_the_cpu() {
        assert!(DecoderKind::new("vaapi", true, Copies::DMABUF).zero_copy);
        assert!(DecoderKind::new("mediafoundation", true, Copies::D3D11).zero_copy);
        assert!(!DecoderKind::new("vaapi", true, Copies::PLANES).zero_copy);
        let converted = Copies::new("bgra", 0, 2, true);
        assert!(!DecoderKind::new("openh264", false, converted).zero_copy);
    }
}
