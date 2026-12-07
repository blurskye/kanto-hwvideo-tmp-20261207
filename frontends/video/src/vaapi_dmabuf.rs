//! VA-API pictures shared with the window as dmabufs (Linux), so its GPU samples each
//! picture where VA-API decoded it. Every wanted picture exports its surface as two layers,
//! R8 luma and GR88 chroma, and keeps a reference to the decoded frame: the decoder can't
//! reuse the surface until the window is done drawing it.
//!
//! libva itself is looked up at run time: FFmpeg's VA-API support has already loaded it.

use crate::{DmabufTarget, MAX_PIXELS};
use ffmpeg_sys_next as ff;
use std::any::Any;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

/// va.h and va_drmcommon.h.
const VA_STATUS_SUCCESS: c_int = 0;
const VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2: u32 = 0x4000_0000;
const VA_EXPORT_SURFACE_READ_ONLY: u32 = 0x0001;
const VA_EXPORT_SURFACE_SEPARATE_LAYERS: u32 = 0x0004;
const VA_FOURCC_NV12: u32 = 0x3231_564E;
/// drm_fourcc.h: one byte (luma), and two bytes with the first in the low byte (Cb, Cr).
const DRM_FORMAT_R8: u32 = 0x2020_3852;
const DRM_FORMAT_GR88: u32 = 0x3838_5247;
const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// A picture VA-API decoded, for the window to sample as two dmabufs. It holds the decoded
/// frame and the exported file descriptors until the last clone of `keep_alive` is gone.
pub struct Dmabuf {
    pub width: u32,
    pub height: u32,
    /// The same for every picture decoded into one surface, and never the same for two
    /// surfaces: the window imports each surface once.
    pub key: u64,
    /// The GPU's render node as (major, minor).
    pub render_node: (u32, u32),
    /// Luma (R8) then chroma (GR88: Cb in the low byte, Cr in the high one).
    pub planes: [DmabufPlane; 2],
    pub keep_alive: Arc<dyn Any + Send + Sync>,
}

/// One plane of a [`Dmabuf`], in texels of its format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmabufPlane {
    /// Owned by the picture's `keep_alive`; the window duplicates it to import it.
    pub fd: RawFd,
    pub offset: u32,
    pub pitch: u32,
    /// The DRM format modifier: how the plane is laid out (tiled, linear, ...).
    pub modifier: u64,
    pub width: u32,
    pub height: u32,
}

/// VADRMPRIMESurfaceDescriptor (va_drmcommon.h).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Descriptor {
    pub(crate) fourcc: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) num_objects: u32,
    pub(crate) objects: [Object; 4],
    pub(crate) num_layers: u32,
    pub(crate) layers: [Layer; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Object {
    pub(crate) fd: c_int,
    pub(crate) size: u32,
    pub(crate) drm_format_modifier: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Layer {
    pub(crate) drm_format: u32,
    pub(crate) num_planes: u32,
    pub(crate) object_index: [u32; 4],
    pub(crate) offset: [u32; 4],
    pub(crate) pitch: [u32; 4],
}

/// Where one plane of an exported surface is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlaneLayout {
    pub(crate) object: usize,
    pub(crate) offset: u32,
    pub(crate) pitch: u32,
    pub(crate) modifier: u64,
}

/// The luma and chroma planes of an NV12 surface exported as separate layers, or why it
/// can't be drawn as one: another format, a layer split over planes (a compressed layout),
/// or an unknown layout.
pub(crate) fn parse_descriptor(descriptor: &Descriptor) -> Result<[PlaneLayout; 2], String> {
    if descriptor.fourcc != VA_FOURCC_NV12 {
        return Err(format!("the surface is {:#x}, not NV12", descriptor.fourcc));
    }
    let objects = descriptor.num_objects as usize;
    if objects == 0 || objects > descriptor.objects.len() {
        return Err(format!("the surface came in {objects} objects"));
    }
    if descriptor.num_layers != 2 {
        return Err(format!(
            "the surface came in {} layers, not 2",
            descriptor.num_layers
        ));
    }
    let mut planes = [PlaneLayout {
        object: 0,
        offset: 0,
        pitch: 0,
        modifier: 0,
    }; 2];
    for (index, format) in [DRM_FORMAT_R8, DRM_FORMAT_GR88].into_iter().enumerate() {
        let layer = &descriptor.layers[index];
        if layer.drm_format != format {
            return Err(format!(
                "layer {index} is {:#x}, not {format:#x}",
                layer.drm_format
            ));
        }
        if layer.num_planes != 1 {
            return Err(format!(
                "layer {index} has {} planes (a compressed layout)",
                layer.num_planes
            ));
        }
        let object = layer.object_index[0] as usize;
        if object >= objects {
            return Err(format!("layer {index} names object {object} of {objects}"));
        }
        let modifier = descriptor.objects[object].drm_format_modifier;
        if modifier == DRM_FORMAT_MOD_INVALID {
            return Err("the driver gave no layout (modifier)".into());
        }
        if layer.pitch[0] == 0 {
            return Err(format!("layer {index} has no pitch"));
        }
        planes[index] = PlaneLayout {
            object,
            offset: layer.offset[0],
            pitch: layer.pitch[0],
            modifier,
        };
    }
    Ok(planes)
}

/// Whether the window can sample both planes as laid out.
pub(crate) fn samples(target: &DmabufTarget, planes: &[PlaneLayout; 2]) -> bool {
    target.luma_modifiers.contains(&planes[0].modifier)
        && target.chroma_modifiers.contains(&planes[1].modifier)
}

/// Whether the decoder's GPU is the window's, as far as the window knows its own.
pub(crate) fn same_gpu(window: Option<(u32, u32)>, decoder: (u32, u32)) -> bool {
    window.is_none_or(|window| window == decoder)
}

/// A render node's (major, minor).
pub(crate) fn node_id(path: &Path) -> Option<(u32, u32)> {
    let device = std::fs::metadata(path).ok()?.rdev();
    Some((libc::major(device), libc::minor(device)))
}

/// The libva calls used here.
struct Libva {
    export: unsafe extern "C" fn(*mut c_void, c_uint, u32, u32, *mut c_void) -> c_int,
    sync: unsafe extern "C" fn(*mut c_void, c_uint) -> c_int,
    error: unsafe extern "C" fn(c_int) -> *const c_char,
}

impl Libva {
    /// libva as FFmpeg loaded it, once.
    fn get() -> Result<&'static Self, String> {
        static LIBVA: OnceLock<Result<Libva, String>> = OnceLock::new();
        LIBVA.get_or_init(Self::find).as_ref().map_err(Clone::clone)
    }

    fn find() -> Result<Self, String> {
        unsafe {
            let mut library = libc::RTLD_DEFAULT;
            if libc::dlsym(library, c"vaExportSurfaceHandle".as_ptr()).is_null() {
                library = libc::dlopen(c"libva.so.2".as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
                if library.is_null() {
                    return Err("libva is not loaded".into());
                }
            }
            let find = |name: &CStr| {
                let symbol = libc::dlsym(library, name.as_ptr());
                if symbol.is_null() {
                    Err(format!("libva has no {}", name.to_string_lossy()))
                } else {
                    Ok(symbol)
                }
            };
            Ok(Self {
                export: std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(*mut c_void, c_uint, u32, u32, *mut c_void) -> c_int,
                >(find(c"vaExportSurfaceHandle")?),
                sync: std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(*mut c_void, c_uint) -> c_int,
                >(find(c"vaSyncSurface")?),
                error: std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(c_int) -> *const c_char,
                >(find(c"vaErrorStr")?),
            })
        }
    }

    fn describe(&self, status: c_int) -> String {
        let text = unsafe { (self.error)(status) };
        if text.is_null() {
            return format!("VA status {status}");
        }
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }
}

/// AVVAAPIDeviceContext (libavutil/hwcontext_vaapi.h), the VA-API device's `hwctx`.
#[repr(C)]
struct VaapiDevice {
    display: *mut c_void,
    driver_quirks: c_uint,
}

/// Counts every decoder surface pool across the process, so no two surfaces share a key.
static POOLS: AtomicU32 = AtomicU32::new(1);

/// Hands decoded pictures to the window as dmabufs.
pub(crate) struct Exporter {
    libva: &'static Libva,
    display: *mut c_void,
    render_node: (u32, u32),
    /// The layouts the window samples; None for the probe, which takes any.
    target: Option<DmabufTarget>,
    /// Our own reference to the surface pool the last picture came from: while it is held,
    /// a new pool can't take its address, so a new address always means a new pool.
    pool: *mut ff::AVBufferRef,
    generation: u32,
}

impl Exporter {
    /// For pictures from `device` (an AVHWDeviceContext reference) on the render node at
    /// `path`, or why the window can't sample them. With no `target` (probes) any layout
    /// goes.
    pub(crate) fn new(
        device: *mut ff::AVBufferRef,
        path: &Path,
        target: Option<&DmabufTarget>,
    ) -> Result<Self, String> {
        if target.is_some_and(|target| {
            target.luma_modifiers.is_empty() || target.chroma_modifiers.is_empty()
        }) {
            return Err("the window samples no dmabuf layout".into());
        }
        let render_node =
            node_id(path).ok_or_else(|| format!("{} is no device", path.display()))?;
        if !same_gpu(target.and_then(|target| target.render_node), render_node) {
            return Err(format!(
                "the window draws on another GPU than {}",
                path.display()
            ));
        }
        let libva = Libva::get()?;
        let display = unsafe {
            let context = (*device).data.cast::<ff::AVHWDeviceContext>();
            (*(*context).hwctx.cast::<VaapiDevice>()).display
        };
        if display.is_null() {
            return Err("FFmpeg's VA-API device has no display".into());
        }
        Ok(Self {
            libva,
            display,
            render_node,
            target: target.cloned(),
            pool: ptr::null_mut(),
            generation: 0,
        })
    }

    /// The decoded `frame` as a picture the window samples. The frame stays the
    /// decoder's; the picture takes its own reference.
    pub(crate) unsafe fn export(
        &mut self,
        frame: *const ff::AVFrame,
        width: u32,
        height: u32,
    ) -> Result<Dmabuf, String> {
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(format!("a {width}x{height} picture"));
        }
        let pool = (*frame).hw_frames_ctx;
        if pool.is_null() {
            return Err("the picture has no surface pool".into());
        }
        if self.pool.is_null() || (*self.pool).data != (*pool).data {
            ff::av_buffer_unref(&mut self.pool);
            self.pool = ff::av_buffer_ref(pool);
            if self.pool.is_null() {
                return Err("out of memory".into());
            }
            self.generation = POOLS.fetch_add(1, Ordering::Relaxed);
        }
        // FFmpeg keeps a VA-API picture's surface id in data[3].
        let surface = (*frame).data[3] as usize as c_uint;
        let status = (self.libva.sync)(self.display, surface);
        if status != VA_STATUS_SUCCESS {
            return Err(format!(
                "the surface did not finish ({})",
                self.libva.describe(status)
            ));
        }
        let mut descriptor = Descriptor::default();
        let status = (self.libva.export)(
            self.display,
            surface,
            VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2,
            VA_EXPORT_SURFACE_READ_ONLY | VA_EXPORT_SURFACE_SEPARATE_LAYERS,
            (&mut descriptor as *mut Descriptor).cast(),
        );
        if status != VA_STATUS_SUCCESS {
            return Err(format!(
                "the surface was not exported ({})",
                self.libva.describe(status)
            ));
        }
        // Ours from here on, closed with the picture or right away on a failure.
        let objects = (descriptor.num_objects as usize).min(descriptor.objects.len());
        let fds: Vec<OwnedFd> = descriptor.objects[..objects]
            .iter()
            .filter(|object| object.fd >= 0)
            .map(|object| OwnedFd::from_raw_fd(object.fd))
            .collect();
        if fds.len() != objects {
            return Err("the export gave no file for a plane".into());
        }
        let layouts = parse_descriptor(&descriptor)?;
        if self
            .target
            .as_ref()
            .is_some_and(|target| !samples(target, &layouts))
        {
            return Err(format!(
                "the window can't sample the layout (modifiers {:#x} and {:#x})",
                layouts[0].modifier, layouts[1].modifier
            ));
        }
        let frame = ff::av_frame_clone(frame);
        if frame.is_null() {
            return Err("out of memory".into());
        }
        let sizes = [(width, height), (width.div_ceil(2), height.div_ceil(2))];
        let planes = [0, 1].map(|index| {
            let layout = layouts[index];
            DmabufPlane {
                fd: fds[layout.object].as_raw_fd(),
                offset: layout.offset,
                pitch: layout.pitch,
                modifier: layout.modifier,
                width: sizes[index].0,
                height: sizes[index].1,
            }
        });
        Ok(Dmabuf {
            width,
            height,
            key: u64::from(self.generation) << 32 | u64::from(surface),
            render_node: self.render_node,
            planes,
            keep_alive: Arc::new(Exported {
                _frame: Frame(frame),
                _fds: fds,
            }),
        })
    }
}

impl Drop for Exporter {
    fn drop(&mut self) {
        unsafe { ff::av_buffer_unref(&mut self.pool) };
    }
}

// The display and the pool reference are only used by the thread that owns the decoder.
unsafe impl Send for Exporter {}

/// What a shared picture holds: the decoded frame and the exported files.
struct Exported {
    _frame: Frame,
    _fds: Vec<OwnedFd>,
}

/// A reference to a decoded frame, so its surface stays out of the decoder's pool.
struct Frame(*mut ff::AVFrame);

// Dropping the last reference returns the surface to FFmpeg's pool, which locks for it;
// nothing else touches the frame.
unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { ff::av_frame_free(&mut self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Mesa and Intel's driver give for a 1280x720 NV12 surface in one object.
    fn exported() -> Descriptor {
        let mut descriptor = Descriptor {
            fourcc: VA_FOURCC_NV12,
            width: 1280,
            height: 736,
            num_objects: 1,
            num_layers: 2,
            ..Descriptor::default()
        };
        descriptor.objects[0] = Object {
            fd: 7,
            size: 1_441_792,
            drm_format_modifier: 0x0100_0000_0000_0002,
        };
        descriptor.layers[0] = Layer {
            drm_format: DRM_FORMAT_R8,
            num_planes: 1,
            pitch: [1280, 0, 0, 0],
            ..Layer::default()
        };
        descriptor.layers[1] = Layer {
            drm_format: DRM_FORMAT_GR88,
            num_planes: 1,
            offset: [1280 * 736, 0, 0, 0],
            pitch: [1280, 0, 0, 0],
            ..Layer::default()
        };
        descriptor
    }

    #[test]
    fn an_nv12_export_gives_a_luma_and_a_chroma_plane() {
        let planes = parse_descriptor(&exported()).unwrap();
        assert_eq!(
            planes,
            [
                PlaneLayout {
                    object: 0,
                    offset: 0,
                    pitch: 1280,
                    modifier: 0x0100_0000_0000_0002
                },
                PlaneLayout {
                    object: 0,
                    offset: 1280 * 736,
                    pitch: 1280,
                    modifier: 0x0100_0000_0000_0002
                },
            ]
        );
    }

    #[test]
    fn planes_in_two_objects_keep_their_own_layout() {
        let mut descriptor = exported();
        descriptor.num_objects = 2;
        descriptor.objects[1] = Object {
            fd: 8,
            size: 1000,
            drm_format_modifier: 0,
        };
        descriptor.layers[1].object_index[0] = 1;
        descriptor.layers[1].offset[0] = 0;
        let planes = parse_descriptor(&descriptor).unwrap();
        assert_eq!(
            (planes[1].object, planes[1].offset, planes[1].modifier),
            (1, 0, 0)
        );
    }

    #[test]
    fn exports_that_cannot_be_drawn_as_two_planes_are_refused() {
        let mut other_format = exported();
        other_format.fourcc = 0x3031_3050; // P010
        assert!(parse_descriptor(&other_format).is_err());

        let mut one_layer = exported();
        one_layer.num_layers = 1;
        assert!(parse_descriptor(&one_layer).is_err());

        let mut compressed = exported();
        compressed.layers[0].num_planes = 2;
        assert!(parse_descriptor(&compressed).is_err());

        let mut swapped = exported();
        swapped.layers[1].drm_format = 0x3838_4752; // RG88: Cr in the low byte
        assert!(parse_descriptor(&swapped).is_err());

        let mut missing = exported();
        missing.layers[1].object_index[0] = 1;
        assert!(parse_descriptor(&missing).is_err());

        let mut unknown = exported();
        unknown.objects[0].drm_format_modifier = DRM_FORMAT_MOD_INVALID;
        assert!(parse_descriptor(&unknown).is_err());

        let mut no_objects = exported();
        no_objects.num_objects = 0;
        assert!(parse_descriptor(&no_objects).is_err());
    }

    #[test]
    fn the_window_must_sample_both_layouts() {
        let planes = parse_descriptor(&exported()).unwrap();
        let tiled = 0x0100_0000_0000_0002;
        let target = DmabufTarget {
            render_node: None,
            luma_modifiers: vec![0, tiled],
            chroma_modifiers: vec![0, tiled],
        };
        assert!(samples(&target, &planes));
        let linear_chroma = DmabufTarget {
            chroma_modifiers: vec![0],
            ..target.clone()
        };
        assert!(!samples(&linear_chroma, &planes));
    }

    #[test]
    fn an_unknown_window_gpu_counts_as_the_same_one() {
        assert!(same_gpu(None, (226, 128)));
        assert!(same_gpu(Some((226, 128)), (226, 128)));
        assert!(!same_gpu(Some((226, 129)), (226, 128)));
    }

    #[test]
    fn the_descriptor_matches_libva_s_layout() {
        // va_drmcommon.h: 4 x u32, 4 objects of 16 bytes, u32, 4 layers of 56 bytes, then
        // padding to the objects' 8-byte alignment.
        assert_eq!(std::mem::size_of::<Object>(), 16);
        assert_eq!(std::mem::size_of::<Layer>(), 56);
        assert_eq!(std::mem::offset_of!(Descriptor, layers), 84);
        assert_eq!(std::mem::size_of::<Descriptor>(), 312);
    }
}
