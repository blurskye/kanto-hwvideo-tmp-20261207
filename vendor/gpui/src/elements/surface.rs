use crate::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    ObjectFit, Pixels, Style, StyleRefinement, Styled, Window,
};
#[cfg(target_os = "macos")]
use core_video::pixel_buffer::CVPixelBuffer;
use refineable::Refineable;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
use std::sync::Arc;

/// A source of a surface's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceSource {
    /// A macOS image buffer from CoreVideo
    #[cfg(target_os = "macos")]
    Surface(CVPixelBuffer),
    /// A YCbCr picture the video hardware decoded, shared as dmabufs.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    Dmabuf(DmabufSurface),
    /// A YCbCr picture in a D3D11 texture shared from another device.
    #[cfg(target_os = "windows")]
    D3d11(D3d11Surface),
    /// An NV12 picture in memory: uploaded once, turned into RGB by the GPU.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
    Nv12(Nv12Surface),
}

#[cfg(target_os = "macos")]
impl From<CVPixelBuffer> for SurfaceSource {
    fn from(value: CVPixelBuffer) -> Self {
        SurfaceSource::Surface(value)
    }
}

impl SurfaceSource {
    /// The picture's size in pixels.
    pub fn size(&self) -> crate::Size<crate::DevicePixels> {
        let (width, height) = match self {
            #[cfg(target_os = "macos")]
            SurfaceSource::Surface(buffer) => (buffer.get_width(), buffer.get_height()),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            SurfaceSource::Dmabuf(surface) => (surface.width as usize, surface.height as usize),
            #[cfg(target_os = "windows")]
            SurfaceSource::D3d11(surface) => (surface.width as usize, surface.height as usize),
            #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
            SurfaceSource::Nv12(surface) => (surface.width as usize, surface.height as usize),
        };
        crate::size((width as i32).into(), (height as i32).into())
    }
}

/// The range a YCbCr picture's samples use. Every picture here is BT.601: the encoders
/// are told BT.601 and the decoders read it so, so only the range differs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum YuvRange {
    /// Luma 16 to 235, chroma 16 to 240 (video range).
    #[default]
    Limited,
    /// Every value from 0 to 255.
    Full,
}

/// The rows of the matrix that turns a BT.601 (Y, Cb, Cr, 1) sample, each read from an
/// 8-bit texture as 0 to 1, into (R, G, B), offsets in the fourth column. The limited
/// one uses the very fractions the CPU conversion used (kanto-video's convert.rs:
/// 298/256, 409/256, 100/256, 208/256, 516/256), so a picture looks the same either way.
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) fn ycbcr_to_rgb(range: YuvRange) -> [[f32; 4]; 3] {
    let (luma, red_cr, green_cb, green_cr, blue_cb, black) = match range {
        YuvRange::Limited => (
            298.0 / 256.0,
            409.0 / 256.0,
            100.0 / 256.0,
            208.0 / 256.0,
            516.0 / 256.0,
            16.0 / 255.0,
        ),
        YuvRange::Full => (1.0, 1.402, 0.344_136, 0.714_136, 1.772, 0.0),
    };
    let half = 128.0 / 255.0;
    let offset = |cb: f32, cr: f32| -luma * black - cb * half - cr * half;
    [
        [luma, 0.0, red_cr, offset(0.0, red_cr)],
        [luma, -green_cb, -green_cr, offset(-green_cb, -green_cr)],
        [luma, blue_cb, 0.0, offset(blue_cb, 0.0)],
    ]
}

/// A plane of a dmabuf picture. The fd belongs to the picture's keep-alive.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmabufPlane {
    /// The dmabuf holding the plane.
    pub fd: i32,
    /// Where the plane starts in it, in bytes.
    pub offset: u32,
    /// Bytes from one row to the next.
    pub pitch: u32,
    /// The DRM format modifier (tiling) of the plane.
    pub modifier: u64,
    /// The plane's size in samples, padding included.
    pub width: u32,
    /// The plane's height in rows, padding included.
    pub height: u32,
}

/// An NV12 picture in GPU memory shared as dmabufs: an R8 luma plane and a GR88 chroma
/// plane (Cb then Cr in each pair), as VA-API exports it with separate layers.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[derive(Clone)]
pub struct DmabufSurface {
    /// Names the GPU memory: a surface with the same key is the same memory, which the
    /// renderer imports once and samples again with whatever it now holds.
    pub key: u64,
    /// The DRM render node (major, minor) of the GPU the picture is in.
    pub render_node: (u32, u32),
    /// The picture's size in pixels; the planes may be larger.
    pub width: u32,
    /// The picture's height in pixels.
    pub height: u32,
    /// Luma, then chroma.
    pub planes: [DmabufPlane; 2],
    /// The range of the samples.
    pub range: YuvRange,
    /// Keeps the fds open and the picture from being written over while it is drawn.
    pub keep_alive: Arc<dyn std::any::Any + Send + Sync>,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl std::fmt::Debug for DmabufSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DmabufSurface")
            .field("key", &self.key)
            .field("render_node", &self.render_node)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("planes", &self.planes)
            .finish()
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl PartialEq for DmabufSurface {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && Arc::ptr_eq(&self.keep_alive, &other.keep_alive)
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl Eq for DmabufSurface {}

/// What a window can draw as surfaces besides CoreVideo buffers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceSupport {
    /// The dmabufs this window's GPU can sample, or None when it can't import any.
    pub dmabuf: Option<DmabufSupport>,
    /// The LUID of the adapter this window draws with (Windows): shared D3D11 textures
    /// must come from a device on it.
    pub d3d11_adapter: Option<u64>,
    /// NV12 pictures in memory ([`Nv12Surface`]) can be drawn.
    pub nv12: bool,
}

/// The dmabufs a window's GPU can sample.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmabufSupport {
    /// The GPU's DRM render node (major, minor), when its driver says.
    pub render_node: Option<(u32, u32)>,
    /// Modifiers an R8 (luma) plane may have.
    pub luma_modifiers: Vec<u64>,
    /// Modifiers a GR88 (chroma) plane may have.
    pub chroma_modifiers: Vec<u64>,
}

/// An NV12 picture in memory: `height` rows of `width` luma bytes, then
/// `(height + 1) / 2` rows of `(width + 1) / 2` Cb, Cr pairs, no padding.
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
#[derive(Clone, Debug)]
pub struct Nv12Surface {
    /// Names the stream: surfaces with the same key share textures.
    pub key: u64,
    /// Changes with every new picture under the key, which is then uploaded once.
    pub version: u64,
    /// The picture's size in pixels.
    pub width: u32,
    /// The picture's height in pixels.
    pub height: u32,
    /// The range of the samples.
    pub range: YuvRange,
    /// The samples.
    pub data: Arc<Vec<u8>>,
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
impl Nv12Surface {
    /// Bytes an NV12 picture of this size takes: 1.5 per pixel, chroma rounded up.
    pub fn len(width: u32, height: u32) -> usize {
        let (width, height) = (width as usize, height as usize);
        width * height + width.div_ceil(2) * 2 * height.div_ceil(2)
    }

    /// Whether `data` holds a whole picture of the size.
    pub fn is_whole(&self) -> bool {
        self.data.len() >= Self::len(self.width, self.height)
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
impl PartialEq for Nv12Surface {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.version == other.version
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
impl Eq for Nv12Surface {}

/// The pixel layout of a shared D3D11 picture.
#[cfg(target_os = "windows")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum D3d11Format {
    /// DXGI_FORMAT_NV12: read through an R8 and an R8G8 view.
    Nv12,
}

/// A picture in a D3D11 texture another device shares through an NT handle, guarded by
/// a keyed mutex (key 0 on both sides).
#[cfg(target_os = "windows")]
#[derive(Clone)]
pub struct D3d11Surface {
    /// Names the texture: the renderer opens each key once.
    pub key: u64,
    /// The NT handle of the shared texture, valid while `keep_alive` lives.
    pub handle: isize,
    /// The LUID of the adapter the texture is on: `(HighPart as u32) << 32 | LowPart`.
    pub adapter: u64,
    /// The picture's size in pixels; the texture may be larger.
    pub width: u32,
    /// The picture's height in pixels.
    pub height: u32,
    /// The texture's size in pixels.
    pub texture_width: u32,
    /// The texture's height in pixels.
    pub texture_height: u32,
    /// How the samples are laid out.
    pub format: D3d11Format,
    /// The range of the samples.
    pub range: YuvRange,
    /// Keeps the texture and its handle alive while it is drawn.
    pub keep_alive: Arc<dyn std::any::Any + Send + Sync>,
}

#[cfg(target_os = "windows")]
impl std::fmt::Debug for D3d11Surface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("D3d11Surface")
            .field("key", &self.key)
            .field("adapter", &self.adapter)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

#[cfg(target_os = "windows")]
impl PartialEq for D3d11Surface {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && Arc::ptr_eq(&self.keep_alive, &other.keep_alive)
    }
}

#[cfg(target_os = "windows")]
impl Eq for D3d11Surface {}

/// A surface element.
pub struct Surface {
    source: SurfaceSource,
    object_fit: ObjectFit,
    style: StyleRefinement,
}

/// Create a new surface element.
pub fn surface(source: impl Into<SurfaceSource>) -> Surface {
    Surface {
        source: source.into(),
        object_fit: ObjectFit::Contain,
        style: Default::default(),
    }
}

impl Surface {
    /// Set the object fit for the image.
    pub fn object_fit(mut self, object_fit: ObjectFit) -> Self {
        self.object_fit = object_fit;
        self
    }
}

impl Element for Surface {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.refine(&self.style);
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        _: &mut App,
    ) {
        let new_bounds = self.object_fit.get_bounds(bounds, self.source.size());
        // TODO: Add support for corner_radii
        window.paint_surface(new_bounds, self.source.clone());
    }
}

impl IntoElement for Surface {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Styled for Surface {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// The share of a texture the picture covers, when the texture is padded past it.
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) fn plane_share(picture: (u32, u32), texture: (u32, u32)) -> [f32; 2] {
    let share = |shown: u32, whole: u32| {
        if whole == 0 {
            1.0
        } else {
            (shown as f32 / whole as f32).min(1.0)
        }
    };
    [share(picture.0, texture.0), share(picture.1, texture.1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (R, G, B) for 8-bit samples.
    fn rgb(range: YuvRange, y: u8, cb: u8, cr: u8) -> [f32; 3] {
        let sample = [y as f32 / 255.0, cb as f32 / 255.0, cr as f32 / 255.0, 1.0];
        ycbcr_to_rgb(range).map(|row| row.iter().zip(sample).map(|(a, b)| a * b).sum())
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.005)
    }

    #[test]
    fn limited_range_spans_black_to_white() {
        assert!(close(rgb(YuvRange::Limited, 16, 128, 128), [0.0; 3]));
        assert!(close(rgb(YuvRange::Limited, 235, 128, 128), [1.0; 3]));
        let grey = rgb(YuvRange::Limited, 126, 128, 128);
        assert!(
            close(grey, [grey[0]; 3]),
            "neutral chroma stays grey: {grey:?}"
        );
    }

    #[test]
    fn full_range_spans_black_to_white() {
        assert!(close(rgb(YuvRange::Full, 0, 128, 128), [0.0; 3]));
        assert!(close(rgb(YuvRange::Full, 255, 128, 128), [1.0; 3]));
    }

    #[test]
    fn limited_red_matches_the_cpu_conversion() {
        // BT.601 limited red is (81, 90, 240); convert.rs makes it (255, 0, 0) give or take.
        let red = rgb(YuvRange::Limited, 81, 90, 240);
        assert!(close(red, [1.0, 0.0, 0.0]) || (red[0] > 0.99 && red[1] < 0.01 && red[2] < 0.01));
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
    #[test]
    fn padding_is_left_out() {
        assert_eq!(plane_share((1280, 720), (1280, 720)), [1.0, 1.0]);
        assert_eq!(plane_share((1280, 720), (1280, 736)), [1.0, 720.0 / 736.0]);
        assert_eq!(plane_share((10, 10), (0, 0)), [1.0, 1.0]);
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
    #[test]
    fn nv12_takes_one_and_a_half_bytes_a_pixel() {
        assert_eq!(Nv12Surface::len(1280, 720), 1280 * 720 * 3 / 2);
        // Odd sizes round the chroma up.
        assert_eq!(Nv12Surface::len(3, 3), 9 + 4 * 2);
    }
}
