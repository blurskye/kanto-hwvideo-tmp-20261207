//! Live pictures the window draws as surfaces, where the decoder left them: a dmabuf
//! (Linux), a shared D3D11 texture (Windows), a CVPixelBuffer (macOS), or NV12 planes the
//! window uploads once and turns into RGB on its GPU (Linux, Windows). The decoder is told
//! what the window draws before it starts. A way the window fails to draw is dropped,
//! logged once, and the decoder restarts at once on the next best way, from a key picture.

use gpui::{Surface, SurfaceSource, SurfaceSupport, Window};
use kanto_live::{native::Pipeline, DmabufTarget, Output, Picture, WindowGpu};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

/// The ways a picture is drawn as a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    #[cfg(target_os = "linux")]
    Dmabuf,
    #[cfg(target_os = "windows")]
    D3d11,
    #[cfg(target_os = "macos")]
    PixelBuffer,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    Planes,
}

impl Way {
    fn name(self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::Dmabuf => "dmabuf",
            #[cfg(target_os = "windows")]
            Self::D3d11 => "d3d11",
            #[cfg(target_os = "macos")]
            Self::PixelBuffer => "pixelbuffer",
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Self::Planes => "planes",
        }
    }
}

/// Planes pictures kept while the window may still be drawing them, to give their memory
/// back to the decoder once it is done.
#[cfg(any(target_os = "linux", target_os = "windows"))]
const DRAWN: usize = 4;

/// The picture on screen.
struct Shown {
    source: SurfaceSource,
    size: (u32, u32),
    way: Way,
    /// The window was asked to get it ready before its first draw.
    prepared: bool,
}

pub(super) struct Surfaces {
    /// What the decoder may hand this window: the window's own answer once it was asked,
    /// less every way it failed to draw.
    gpu: Option<WindowGpu>,
    /// macOS: pixel buffers still draw.
    #[cfg(target_os = "macos")]
    pixel_buffers: bool,
    /// What the running decoder was started for.
    opened: Option<WindowGpu>,
    /// The pipeline the pictures come from, to restart it.
    video: Weak<Pipeline>,
    shown: Option<Shown>,
    /// Planes the window may still be drawing: width, height and the samples.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    drawn: Vec<(u32, u32, Arc<Vec<u8>>)>,
    /// Names this view's planes pictures to the window, which keeps one texture per name.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    key: u64,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    version: u64,
}

impl Default for Surfaces {
    fn default() -> Self {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        static KEYS: AtomicU64 = AtomicU64::new(1);
        Self {
            gpu: None,
            #[cfg(target_os = "macos")]
            pixel_buffers: true,
            opened: None,
            video: Weak::new(),
            shown: None,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            drawn: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            key: KEYS.fetch_add(1, Ordering::Relaxed),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            version: 0,
        }
    }
}

/// What the decoder may hand a window that says it draws `support`. Dmabufs only when
/// the window samples both planes in some layout.
pub(super) fn window_gpu(support: &SurfaceSupport) -> WindowGpu {
    let dmabuf = support
        .dmabuf
        .as_ref()
        .filter(|dmabuf| !dmabuf.luma_modifiers.is_empty() && !dmabuf.chroma_modifiers.is_empty())
        .map(|dmabuf| DmabufTarget {
            render_node: dmabuf.render_node,
            luma_modifiers: dmabuf.luma_modifiers.clone(),
            chroma_modifiers: dmabuf.chroma_modifiers.clone(),
        });
    WindowGpu {
        dmabuf,
        d3d11_adapter: support.d3d11_adapter,
        planes: support.nv12,
    }
}

/// What a window is taken to draw before it was asked: NV12 planes, which every GPUI
/// renderer here draws on Linux and Windows.
fn assumed() -> WindowGpu {
    WindowGpu {
        planes: cfg!(any(target_os = "linux", target_os = "windows")),
        ..WindowGpu::default()
    }
}

impl Surfaces {
    /// The output to start the decoder with. Noted, so a decoder started on a guess is
    /// restarted once the window says what it draws.
    pub(super) fn output(&mut self) -> Output {
        let gpu = self.gpu.clone().unwrap_or_else(assumed);
        self.opened = Some(gpu.clone());
        #[cfg(target_os = "macos")]
        if !self.pixel_buffers {
            return Output::Bgra;
        }
        Output::Native(gpu)
    }

    /// The pipeline started with [`Surfaces::output`].
    pub(super) fn attach(&mut self, video: &Arc<Pipeline>) {
        self.video = Arc::downgrade(video);
    }

    /// Shows `picture` as a surface. Returns a picture to give back to the decoder: planes
    /// the window is done with, or `picture` itself when it is not one to draw this way.
    pub(super) fn show(&mut self, picture: Picture) -> Option<Picture> {
        let size = picture.size();
        let (source, way) = match self.source(picture) {
            Ok(surface) => surface,
            Err(picture) => return Some(picture),
        };
        if !self.allows(way) {
            // The decoder's last pictures before its restart: the window failed this way.
            self.retire(source);
        } else if let Some(old) = self.shown.replace(Shown {
            source,
            size,
            way,
            prepared: false,
        }) {
            self.retire(old.source);
        }
        self.spare()
    }

    /// Takes the picture off screen. Returns planes to give back to the decoder.
    pub(super) fn clear(&mut self) -> Option<Picture> {
        if let Some(old) = self.shown.take() {
            self.retire(old.source);
        }
        self.spare()
    }

    /// The shown picture's size in pixels.
    pub(super) fn size(&self) -> Option<(u32, u32)> {
        self.shown.as_ref().map(|shown| shown.size)
    }

    /// The shown picture as an element.
    pub(super) fn element(&self) -> Option<Surface> {
        self.shown
            .as_ref()
            .map(|shown| gpui::surface(shown.source.clone()))
    }

    /// Before each draw: asks the window what it draws (once), gets a new picture ready,
    /// and drops the way a picture failed to draw.
    pub(super) fn check(&mut self, window: &Window) {
        if self.gpu.is_none() {
            let gpu = window_gpu(&window.surface_support());
            let guessed = self.opened.as_ref().is_some_and(|opened| *opened != gpu);
            self.gpu = Some(gpu);
            if guessed {
                self.reopen("the window draws pictures another way than assumed");
            }
        }
        let mut failed = None;
        if let Some(shown) = self.shown.as_mut().filter(|shown| !shown.prepared) {
            shown.prepared = true;
            if let Err(error) = window.prepare_surface(&shown.source) {
                failed = Some((shown.way, format!("{error:#}")));
            }
        }
        if let Some(why) = window.take_surface_failure() {
            failed = failed.or_else(|| self.shown.as_ref().map(|shown| (shown.way, why)));
        }
        if let Some((way, why)) = failed {
            self.fail(way, &why);
        }
    }

    fn fail(&mut self, way: Way, why: &str) {
        if !self.allows(way) {
            return;
        }
        let why = format!("the window could not draw it as {} ({why})", way.name());
        let gpu = self.gpu.get_or_insert_with(assumed);
        match way {
            #[cfg(target_os = "linux")]
            Way::Dmabuf => gpu.dmabuf = None,
            #[cfg(target_os = "windows")]
            Way::D3d11 => gpu.d3d11_adapter = None,
            #[cfg(target_os = "macos")]
            Way::PixelBuffer => self.pixel_buffers = false,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Way::Planes => gpu.planes = false,
        }
        // It draws nothing: the next way's first picture follows a key picture.
        if let Some(old) = self.shown.take() {
            self.retire(old.source);
        }
        self.reopen(&why);
    }

    /// Restarts the decoder for what the window draws now; the pipeline logs `why`.
    fn reopen(&mut self, why: &str) {
        let output = self.output();
        if let Some(video) = self.video.upgrade() {
            video.reopen(output, why);
        }
    }

    /// Whether the window still draws pictures this way.
    fn allows(&self, way: Way) -> bool {
        match way {
            #[cfg(target_os = "linux")]
            Way::Dmabuf => self.gpu.as_ref().is_some_and(|gpu| gpu.dmabuf.is_some()),
            #[cfg(target_os = "windows")]
            Way::D3d11 => self
                .gpu
                .as_ref()
                .is_some_and(|gpu| gpu.d3d11_adapter.is_some()),
            #[cfg(target_os = "macos")]
            Way::PixelBuffer => self.pixel_buffers,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Way::Planes => self.gpu.as_ref().is_none_or(|gpu| gpu.planes),
        }
    }

    /// The surface a decoded picture is drawn as, or the picture back when it is not one.
    fn source(&mut self, picture: Picture) -> Result<(SurfaceSource, Way), Picture> {
        match picture {
            #[cfg(target_os = "linux")]
            Picture::Dmabuf(dmabuf) => {
                let plane = |index: usize| {
                    let plane = &dmabuf.planes[index];
                    gpui::DmabufPlane {
                        fd: plane.fd,
                        offset: plane.offset,
                        pitch: plane.pitch,
                        modifier: plane.modifier,
                        width: plane.width,
                        height: plane.height,
                    }
                };
                let planes = [plane(0), plane(1)];
                let surface = gpui::DmabufSurface {
                    key: dmabuf.key,
                    render_node: dmabuf.render_node,
                    width: dmabuf.width,
                    height: dmabuf.height,
                    planes,
                    range: gpui::YuvRange::Limited,
                    keep_alive: dmabuf.keep_alive,
                };
                Ok((SurfaceSource::Dmabuf(surface), Way::Dmabuf))
            }
            #[cfg(target_os = "windows")]
            Picture::D3d11(texture) => {
                let surface = gpui::D3d11Surface {
                    key: texture.key,
                    handle: texture.handle,
                    adapter: texture.adapter,
                    width: texture.width,
                    height: texture.height,
                    texture_width: texture.texture_width,
                    texture_height: texture.texture_height,
                    format: gpui::D3d11Format::Nv12,
                    range: gpui::YuvRange::Limited,
                    keep_alive: texture.keep_alive,
                };
                Ok((SurfaceSource::D3d11(surface), Way::D3d11))
            }
            #[cfg(target_os = "macos")]
            Picture::PixelBuffer { buffer, .. } => Ok((
                SurfaceSource::Surface(buffer.core_video()),
                Way::PixelBuffer,
            )),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Picture::Planes {
                width,
                height,
                data,
            } => {
                self.version += 1;
                let surface = gpui::Nv12Surface {
                    key: self.key,
                    version: self.version,
                    width,
                    height,
                    range: gpui::YuvRange::Limited,
                    data: Arc::new(data),
                };
                Ok((SurfaceSource::Nv12(surface), Way::Planes))
            }
            picture => Err(picture),
        }
    }

    /// Keeps a replaced picture's planes until the window is done drawing them; anything
    /// else goes back to the decoder when the window lets go of it.
    fn retire(&mut self, source: SurfaceSource) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if let SurfaceSource::Nv12(planes) = source {
            if self.drawn.len() == DRAWN {
                self.drawn.remove(0);
            }
            self.drawn.push((planes.width, planes.height, planes.data));
            return;
        }
        drop(source);
    }

    /// Planes the window is done with, for the decoder to reuse.
    fn spare(&mut self) -> Option<Picture> {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            let done = self
                .drawn
                .iter()
                .position(|(.., data)| Arc::strong_count(data) == 1)?;
            let (width, height, data) = self.drawn.remove(done);
            let data = Arc::try_unwrap(data).ok()?;
            Some(Picture::Planes {
                width,
                height,
                data,
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::DmabufSupport;

    #[test]
    fn dmabufs_go_to_a_window_only_when_it_samples_both_planes() {
        let support = |luma: Vec<u64>, chroma: Vec<u64>| SurfaceSupport {
            dmabuf: Some(DmabufSupport {
                render_node: Some((226, 128)),
                luma_modifiers: luma,
                chroma_modifiers: chroma,
            }),
            d3d11_adapter: None,
            nv12: true,
        };
        let gpu = window_gpu(&support(vec![0], vec![0, 7]));
        let dmabuf = gpu.dmabuf.expect("both planes sample");
        assert_eq!(dmabuf.render_node, Some((226, 128)));
        assert_eq!(dmabuf.chroma_modifiers, [0, 7]);
        assert!(gpu.planes);
        assert_eq!(window_gpu(&support(vec![0], vec![])).dmabuf, None);
        assert_eq!(window_gpu(&support(vec![], vec![0])).dmabuf, None);
    }

    #[test]
    fn a_window_s_adapter_and_planes_pass_through() {
        let gpu = window_gpu(&SurfaceSupport {
            dmabuf: None,
            d3d11_adapter: Some(42),
            nv12: false,
        });
        assert_eq!(gpu.d3d11_adapter, Some(42));
        assert!(!gpu.planes);
        assert_eq!(gpu.dmabuf, None);
    }

    #[test]
    fn a_decoder_starts_on_the_guess_until_the_window_says() {
        let mut surfaces = Surfaces::default();
        let Output::Native(gpu) = surfaces.output() else {
            panic!("a window's decoder writes native pictures");
        };
        assert_eq!(gpu, assumed());
        assert_eq!(surfaces.opened, Some(assumed()));
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn planes_go_back_to_the_decoder_once_the_window_lets_go() {
        let mut surfaces = Surfaces::default();
        let planes = |width| Picture::Planes {
            width,
            height: 2,
            // Two rows: luma, then one row of Cb, Cr pairs.
            data: vec![0; 3 * width as usize],
        };
        assert!(surfaces.show(planes(2)).is_none());
        assert_eq!(surfaces.size(), Some((2, 2)));
        // The window still draws the first picture: nothing comes back yet.
        let drawing = surfaces.element().expect("a picture is shown");
        assert!(surfaces.show(planes(4)).is_none());
        drop(drawing);
        let Some(Picture::Planes { width, data, .. }) = surfaces.show(planes(6)) else {
            panic!("the first picture's planes come back");
        };
        assert_eq!((width, data.len()), (2, 6));
        assert_eq!(surfaces.size(), Some((6, 2)));
        assert!(matches!(
            surfaces.clear(),
            Some(Picture::Planes { width: 4, .. })
        ));
        assert_eq!(surfaces.size(), None);
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn a_way_the_window_failed_is_dropped_and_its_last_pictures_are_not_shown() {
        let mut surfaces = Surfaces::default();
        surfaces.gpu = Some(assumed());
        surfaces.fail(Way::Planes, "no NV12 here");
        assert_eq!(surfaces.gpu.as_ref().map(|gpu| gpu.planes), Some(false));
        let Output::Native(gpu) = surfaces.output() else {
            panic!("still native");
        };
        assert!(!gpu.planes);
        let picture = Picture::Planes {
            width: 2,
            height: 2,
            data: vec![0; 6],
        };
        surfaces.show(picture);
        assert_eq!(surfaces.size(), None);
    }

    #[test]
    fn a_bgra_picture_is_not_a_surface() {
        let mut surfaces = Surfaces::default();
        let picture = Picture::Bgra {
            width: 1,
            height: 1,
            pixels: vec![0; 4],
        };
        assert!(matches!(surfaces.show(picture), Some(Picture::Bgra { .. })));
        assert_eq!(surfaces.size(), None);
    }
}
