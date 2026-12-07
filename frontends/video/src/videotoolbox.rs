//! VideoToolbox (macOS and iOS): a VTDecompressionSession on the video hardware. With
//! `Output::Native` pictures stay where they were decoded, in IOSurface-backed NV12 pixel
//! buffers the app draws without copying; with `Output::Bgra` VideoToolbox converts on
//! the GPU and the rows are copied out once.

use crate::apple::{self, Owned};
use crate::{
    clip, AccessUnit, Copies, DecodeError, Decoder, DecoderKind, NativeDecoder, Output, Picture,
    StreamConfig,
};
use std::os::raw::c_void;
use std::ptr::{self, NonNull};
use std::sync::Mutex;

/// Picture buffers kept for reuse (BGRA output).
const SPARE: usize = 3;
/// Units in a row that fail before the decoder counts as broken.
const FAILURES: u32 = 3;

/// The session is gone (the app went to the background, the GPU went away): a new one
/// starts at the next key picture.
const SESSION_LOST: [i32; 4] = [
    -12903, // kVTInvalidSessionErr
    -12913, // kVTVideoDecoderNotAvailableNowErr
    -17690, // kVTVideoDecoderRemovedErr
    -17691, // kVTSessionMalfunctionErr
];

/// A decoded picture VideoToolbox keeps on the GPU: one reference to an IOSurface-backed,
/// Metal-compatible CVPixelBuffer in NV12 (video range, 420v) for `Output::Native`. Cloning
/// takes another reference; dropping gives this one back.
pub struct PixelBuffer(NonNull<c_void>);

// Core Video's pixel buffers are reference counted thread-safely and never change once
// decoded.
unsafe impl Send for PixelBuffer {}

impl PixelBuffer {
    /// Takes a new reference to `buffer`.
    fn retain(buffer: apple::ImageBufferRef) -> Option<Self> {
        let buffer = NonNull::new(buffer)?;
        unsafe { apple::CFRetain(buffer.as_ptr()) };
        Some(Self(buffer))
    }

    /// The CVPixelBufferRef, still owned by this value.
    pub fn as_ptr(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    /// The same pixel buffer as core-video's type (what GPUI's surface element draws),
    /// holding its own reference.
    #[cfg(target_os = "macos")]
    pub fn core_video(&self) -> core_video::pixel_buffer::CVPixelBuffer {
        use core_foundation::base::TCFType;
        unsafe {
            core_video::pixel_buffer::CVPixelBuffer::wrap_under_get_rule(self.0.as_ptr().cast())
        }
    }

    fn size(&self) -> (u32, u32) {
        unsafe {
            (
                apple::CVPixelBufferGetWidth(self.as_ptr()) as u32,
                apple::CVPixelBufferGetHeight(self.as_ptr()) as u32,
            )
        }
    }
}

impl Clone for PixelBuffer {
    fn clone(&self) -> Self {
        unsafe { apple::CFRetain(self.0.as_ptr()) };
        Self(self.0)
    }
}

impl Drop for PixelBuffer {
    fn drop(&mut self) {
        unsafe { apple::CFRelease(self.0.as_ptr()) };
    }
}

/// IOSurface-backed NV12 pixel buffers (video range) for pictures decoded in software, so
/// the window draws them the way it draws the hardware's, converting on its GPU.
pub(crate) struct Nv12Buffers {
    pool: Option<(Owned, (u32, u32))>,
}

// The pool hands out buffers to one thread at a time; Core Video locks inside.
unsafe impl Send for Nv12Buffers {}

impl Nv12Buffers {
    pub(crate) fn new() -> Self {
        Self { pool: None }
    }

    /// A buffer of this size, its luma and chroma planes written by `fill`, each given
    /// with the length of its rows.
    pub(crate) fn picture(
        &mut self,
        width: u32,
        height: u32,
        fill: impl FnOnce((&mut [u8], usize), (&mut [u8], usize)),
    ) -> Result<PixelBuffer, String> {
        if self
            .pool
            .as_ref()
            .is_none_or(|(_, size)| *size != (width, height))
        {
            self.pool = None;
            self.pool = Some((nv12_pool(width, height)?, (width, height)));
        }
        let pool = self.pool.as_ref().map(|(pool, _)| pool.get());
        let pool = pool.ok_or("no pixel buffer pool")?;
        let mut buffer = ptr::null_mut();
        let status = unsafe {
            apple::CVPixelBufferPoolCreatePixelBuffer(ptr::null(), pool.cast_mut(), &mut buffer)
        };
        // Takes over the reference the pool's "Create" gave.
        let buffer = NonNull::new(buffer)
            .filter(|_| status == 0)
            .map(PixelBuffer)
            .ok_or_else(|| format!("no pixel buffer ({status})"))?;
        unsafe {
            if apple::CVPixelBufferLockBaseAddress(buffer.as_ptr(), 0) != 0 {
                return Err("the pixel buffer did not lock".into());
            }
            let luma = apple::CVPixelBufferGetBaseAddressOfPlane(buffer.as_ptr(), 0).cast::<u8>();
            let chroma = apple::CVPixelBufferGetBaseAddressOfPlane(buffer.as_ptr(), 1).cast::<u8>();
            let luma_row = apple::CVPixelBufferGetBytesPerRowOfPlane(buffer.as_ptr(), 0);
            let chroma_row = apple::CVPixelBufferGetBytesPerRowOfPlane(buffer.as_ptr(), 1);
            if !luma.is_null() && !chroma.is_null() {
                fill(
                    (
                        std::slice::from_raw_parts_mut(luma, luma_row * height as usize),
                        luma_row,
                    ),
                    (
                        std::slice::from_raw_parts_mut(
                            chroma,
                            chroma_row * height.div_ceil(2) as usize,
                        ),
                        chroma_row,
                    ),
                );
            }
            apple::CVPixelBufferUnlockBaseAddress(buffer.as_ptr(), 0);
            if luma.is_null() || chroma.is_null() {
                return Err("the pixel buffer has no planes".into());
            }
        }
        Ok(buffer)
    }
}

/// A pool of NV12 (video range) pixel buffers on IOSurfaces Metal can sample.
fn nv12_pool(width: u32, height: u32) -> Result<Owned, String> {
    unsafe {
        let surface = apple::dictionary(&[]);
        let format = apple::int32(apple::PIXEL_NV12_VIDEO as i32);
        let wide = apple::int32(width as i32);
        let high = apple::int32(height as i32);
        let attributes = apple::dictionary(&[
            (apple::kCVPixelBufferPixelFormatTypeKey, format.get()),
            (apple::kCVPixelBufferWidthKey, wide.get()),
            (apple::kCVPixelBufferHeightKey, high.get()),
            (apple::kCVPixelBufferIOSurfacePropertiesKey, surface.get()),
            (
                apple::kCVPixelBufferMetalCompatibilityKey,
                apple::boolean(true),
            ),
        ]);
        let mut pool = ptr::null_mut();
        let status =
            apple::CVPixelBufferPoolCreate(ptr::null(), ptr::null(), attributes.get(), &mut pool);
        Owned::new(pool.cast_const())
            .filter(|_| status == 0)
            .ok_or_else(|| format!("no pixel buffer pool ({status})"))
    }
}

pub(crate) fn open(output: &Output) -> Result<NativeDecoder, String> {
    let mut decoder = VideoToolbox::new(output);
    clip::probe(&mut decoder)?;
    let session = decoder
        .session
        .as_ref()
        .ok_or("VideoToolbox lost the probe's session")?;
    let reported = apple::flag(session.0, apple::keys().using_hardware_decoder);
    if !on_hardware(reported, HARDWARE_GUARANTEED) {
        return Err("VideoToolbox decodes in software here".into());
    }
    tracing::info!(reported = ?reported, "VideoToolbox decodes H.264 on the video hardware");
    Ok(Box::new(decoder))
}

/// Probes only: decodes the probe picture on the video hardware into a pixel buffer, the
/// way the zero-copy path does. Ok with what came out, or why it did not.
pub(crate) fn probe_zero_copy() -> Result<String, String> {
    let mut decoder = open(&Output::Native(crate::WindowGpu::default()))?;
    match clip::probe_picture(&mut *decoder)? {
        Picture::PixelBuffer { .. } => {
            Ok("pixelbuffer: IOSurface-backed 420v NV12 that Metal samples".into())
        }
        _ => Err("VideoToolbox handed the picture out in memory".into()),
    }
}

/// macOS sessions are made with hardware required; an iOS device decodes H.264 nowhere
/// else. The simulator only counts when VideoToolbox says so.
const HARDWARE_GUARANTEED: bool =
    cfg!(target_os = "macos") || (cfg!(target_os = "ios") && !cfg!(target_abi = "sim"));

/// Whether a session decodes on the video hardware: what VideoToolbox reports, else what
/// the system guarantees.
fn on_hardware(reported: Option<bool>, guaranteed: bool) -> bool {
    reported.unwrap_or(guaranteed)
}

/// What the callback leaves for `decode` to pick up.
#[derive(Default)]
struct Slot {
    picture: Option<PixelBuffer>,
    status: i32,
}

struct Session(apple::SessionRef);

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            apple::VTDecompressionSessionInvalidate(self.0);
            apple::CFRelease(self.0.cast_const());
        }
    }
}

struct VideoToolbox {
    /// Before `slot`: the session must be gone before the slot its callback writes to is.
    session: Option<Session>,
    format: Option<Owned>,
    slot: Box<Mutex<Slot>>,
    native: bool,
    spare: Vec<Vec<u8>>,
    failures: u32,
}

// The session's callback only touches the slot, behind its lock; the rest is used by
// one thread at a time.
unsafe impl Send for VideoToolbox {}

impl VideoToolbox {
    fn new(output: &Output) -> Self {
        Self {
            session: None,
            format: None,
            slot: Box::default(),
            native: matches!(output, Output::Native(_)),
            spare: Vec::new(),
            failures: 0,
        }
    }

    fn start_session(&mut self) -> Result<(), String> {
        self.session = None;
        let format = self.format.as_ref().ok_or("no stream configuration yet")?;
        let keys = apple::keys();
        let specification = cfg!(target_os = "macos")
            .then(|| apple::dictionary(&[(keys.require_hardware_decoder, apple::boolean(true))]));
        let attributes = self.picture_attributes();
        let callback = apple::DecodedCallbackRecord {
            callback: decoded,
            context: (&*self.slot as *const Mutex<Slot>).cast_mut().cast(),
        };
        let mut session = ptr::null_mut();
        let status = unsafe {
            apple::VTDecompressionSessionCreate(
                ptr::null(),
                format.get(),
                specification.as_ref().map_or(ptr::null(), Owned::get),
                attributes.get(),
                &callback,
                &mut session,
            )
        };
        if status != 0 || session.is_null() {
            return Err(format!(
                "no VideoToolbox hardware decoder for this stream ({status})"
            ));
        }
        self.session = Some(Session(session));
        Ok(())
    }

    /// NV12 on an IOSurface that Metal can sample, or BGRA to copy out.
    fn picture_attributes(&self) -> Owned {
        unsafe {
            if self.native {
                let surface = apple::dictionary(&[]);
                let format = apple::int32(apple::PIXEL_NV12_VIDEO as i32);
                apple::dictionary(&[
                    (apple::kCVPixelBufferPixelFormatTypeKey, format.get()),
                    (apple::kCVPixelBufferIOSurfacePropertiesKey, surface.get()),
                    (
                        apple::kCVPixelBufferMetalCompatibilityKey,
                        apple::boolean(true),
                    ),
                ])
            } else {
                let format = apple::int32(apple::PIXEL_BGRA as i32);
                apple::dictionary(&[(apple::kCVPixelBufferPixelFormatTypeKey, format.get())])
            }
        }
    }

    /// Decodes `unit` and waits for it; the picture when one was asked for.
    fn decode_now(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<PixelBuffer>, i32> {
        let session = self.session.as_ref().expect("a session to decode on").0;
        let format = self
            .format
            .as_ref()
            .expect("a configuration to decode with")
            .get();
        *self
            .slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Slot::default();
        unsafe {
            // The block points at the unit's bytes without copying; the frame is decoded
            // before this returns, while they are still borrowed.
            let mut block = ptr::null_mut();
            let status = apple::CMBlockBufferCreateWithMemoryBlock(
                ptr::null(),
                unit.data.as_ptr().cast_mut().cast(),
                unit.data.len(),
                apple::kCFAllocatorNull,
                ptr::null(),
                0,
                unit.data.len(),
                0,
                &mut block,
            );
            let block = Owned::new(block.cast_const())
                .filter(|_| status == 0)
                .ok_or(status)?;
            let mut sample = ptr::null_mut();
            let size = unit.data.len();
            let status = apple::CMSampleBufferCreateReady(
                ptr::null(),
                block.get().cast_mut(),
                format,
                1,
                0,
                ptr::null(),
                1,
                &size,
                &mut sample,
            );
            let sample = Owned::new(sample.cast_const())
                .filter(|_| status == 0)
                .ok_or(status)?;
            let flags = apple::DECODE_REAL_TIME | (if want { 0 } else { apple::DECODE_NO_OUTPUT });
            let mut info = 0;
            let status = apple::VTDecompressionSessionDecodeFrame(
                session,
                sample.get().cast_mut(),
                flags,
                ptr::null_mut(),
                &mut info,
            );
            if status != 0 {
                return Err(status);
            }
            apple::VTDecompressionSessionWaitForAsynchronousFrames(session);
        }
        let slot = std::mem::take(
            &mut *self
                .slot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        if slot.status != 0 {
            return Err(slot.status);
        }
        Ok(slot.picture.filter(|_| want))
    }

    fn picture(&mut self, buffer: PixelBuffer) -> Result<Picture, String> {
        let (width, height) = buffer.size();
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > crate::MAX_PIXELS {
            return Err(format!("VideoToolbox gave a {width}x{height} picture"));
        }
        if self.native {
            return Ok(Picture::PixelBuffer {
                width,
                height,
                buffer,
            });
        }
        let mut pixels = self.spare.pop().unwrap_or_default();
        pixels.resize(width as usize * height as usize * 4, 0);
        copy_bgra(&buffer, width as usize, height as usize, &mut pixels)?;
        Ok(Picture::Bgra {
            width,
            height,
            pixels,
        })
    }

    /// A unit that failed: a key picture may help, until too many in a row have failed.
    fn failed(&mut self, why: String) -> DecodeError {
        self.failures += 1;
        if self.failures >= FAILURES {
            return DecodeError::Broken(why);
        }
        tracing::debug!("VideoToolbox unit failed ({why})");
        DecodeError::NeedKey
    }
}

/// The BGRA rows of `buffer` into `out`, without the padding at the end of each row.
fn copy_bgra(
    buffer: &PixelBuffer,
    width: usize,
    height: usize,
    out: &mut [u8],
) -> Result<(), String> {
    let pointer = buffer.as_ptr();
    unsafe {
        if apple::CVPixelBufferGetPixelFormatType(pointer) != apple::PIXEL_BGRA {
            return Err("VideoToolbox did not convert the picture to BGRA".into());
        }
        if apple::CVPixelBufferLockBaseAddress(pointer, apple::LOCK_READ_ONLY) != 0 {
            return Err("the picture could not be read".into());
        }
        let base = apple::CVPixelBufferGetBaseAddress(pointer) as *const u8;
        let stride = apple::CVPixelBufferGetBytesPerRow(pointer);
        let row = width * 4;
        let readable = !base.is_null() && stride >= row;
        if readable {
            for (y, line) in out.chunks_exact_mut(row).take(height).enumerate() {
                line.copy_from_slice(std::slice::from_raw_parts(base.add(y * stride), row));
            }
        }
        apple::CVPixelBufferUnlockBaseAddress(pointer, apple::LOCK_READ_ONLY);
        if !readable {
            return Err("the picture's memory is not BGRA rows".into());
        }
    }
    Ok(())
}

/// VideoToolbox hands each decoded picture here, on a thread of its own.
unsafe extern "C" fn decoded(
    context: *mut c_void,
    _frame: *mut c_void,
    status: i32,
    _flags: u32,
    image: apple::ImageBufferRef,
    _time: apple::CMTime,
    _duration: apple::CMTime,
) {
    let slot = &*(context as *const Mutex<Slot>);
    let mut slot = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    slot.status = status;
    slot.picture = if status == 0 {
        PixelBuffer::retain(image)
    } else {
        None
    };
}

impl Decoder for VideoToolbox {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        let copies = if self.native {
            Copies::PIXEL_BUFFER
        } else {
            // Converted to BGRA on the GPU, copied out, uploaded.
            Copies::new("bgra", 1, 2, false)
        };
        DecoderKind::new("videotoolbox", true, copies)
    }

    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError> {
        let format = format_description(config).map_err(DecodeError::Broken)?;
        let keep = self.session.as_ref().is_some_and(|session| unsafe {
            apple::VTDecompressionSessionCanAcceptFormatDescription(session.0, format.get()) != 0
        });
        self.format = Some(format);
        if !keep {
            self.start_session().map_err(DecodeError::Broken)?;
        }
        Ok(())
    }

    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Picture>, DecodeError> {
        if !unit.valid() {
            return Err(DecodeError::NeedKey);
        }
        if self.session.is_none() {
            if !unit.key || self.format.is_none() {
                return Err(DecodeError::NeedKey);
            }
            self.start_session().map_err(DecodeError::Broken)?;
        }
        match self.decode_now(unit, want) {
            Ok(Some(buffer)) => {
                let picture = self.picture(buffer).map_err(|why| self.failed(why))?;
                self.failures = 0;
                Ok(Some(picture))
            }
            Ok(None) => {
                self.failures = 0;
                Ok(None)
            }
            Err(status) if SESSION_LOST.contains(&status) => {
                tracing::info!(
                    status,
                    "VideoToolbox lost its session; a new one starts at the next key picture"
                );
                self.session = None;
                Err(DecodeError::NeedKey)
            }
            Err(status) => Err(self.failed(format!("VideoToolbox error {status}"))),
        }
    }

    fn recycle(&mut self, picture: Picture) {
        if let Picture::Bgra { pixels, .. } = picture {
            if self.spare.len() < SPARE && pixels.capacity() > 0 {
                self.spare.push(pixels);
            }
        }
    }
}

impl Drop for VideoToolbox {
    fn drop(&mut self) {
        // The session stops calling back before the slot goes.
        self.session = None;
    }
}

/// The stream's parameter sets as Core Media's description of it, saying BT.601: Kanto's
/// streams name no colours and VideoToolbox would read HD pictures as BT.709, so its BGRA
/// would not match the software decoder's (see the crate docs).
fn format_description(config: &StreamConfig) -> Result<Owned, String> {
    let sets: Vec<&Vec<u8>> = config.sps.iter().chain(&config.pps).collect();
    let pointers: Vec<*const u8> = sets.iter().map(|set| set.as_ptr()).collect();
    let sizes: Vec<usize> = sets.iter().map(|set| set.len()).collect();
    let mut format = ptr::null();
    let status = unsafe {
        apple::CMVideoFormatDescriptionCreateFromH264ParameterSets(
            ptr::null(),
            sets.len(),
            pointers.as_ptr(),
            sizes.as_ptr(),
            config.length_size as i32,
            &mut format,
        )
    };
    let format = Owned::new(format)
        .filter(|_| status == 0)
        .ok_or_else(|| format!("Core Media refused the stream's parameter sets ({status})"))?;
    as_bt601(format)
}

/// The same description with BT.601 as its colour matrix.
fn as_bt601(format: Owned) -> Result<Owned, String> {
    unsafe {
        let extensions = apple::CMFormatDescriptionGetExtensions(format.get());
        if extensions.is_null() {
            return Ok(format);
        }
        let marked = Owned::new(
            apple::CFDictionaryCreateMutableCopy(ptr::null(), 0, extensions).cast_const(),
        )
        .ok_or("Core Foundation is out of memory")?;
        apple::CFDictionarySetValue(
            marked.get().cast_mut(),
            apple::kCMFormatDescriptionExtension_YCbCrMatrix,
            apple::kCMFormatDescriptionYCbCrMatrix_ITU_R_601_4,
        );
        let size = apple::CMVideoFormatDescriptionGetDimensions(format.get());
        let mut described = ptr::null();
        let status = apple::CMVideoFormatDescriptionCreate(
            ptr::null(),
            apple::CODEC_H264,
            size.width,
            size.height,
            marked.get(),
            &mut described,
        );
        Owned::new(described)
            .filter(|_| status == 0)
            .ok_or_else(|| format!("Core Media refused the BT.601 description ({status})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_is_what_videotoolbox_reports_else_what_the_system_guarantees() {
        assert!(on_hardware(Some(true), false));
        assert!(!on_hardware(Some(false), true), "a report of software wins");
        assert!(on_hardware(None, true));
        assert!(!on_hardware(None, false), "the simulator without a report");
    }

    #[test]
    fn stream_descriptions_say_bt601() {
        let clip = clip::Clip::parse(include_bytes!("../tests/data/probe-128x128.kvc")).unwrap();
        let format = format_description(&clip.config).unwrap();
        unsafe {
            let size = apple::CMVideoFormatDescriptionGetDimensions(format.get());
            assert_eq!((size.width, size.height), (128, 128));
            let extensions = apple::CMFormatDescriptionGetExtensions(format.get());
            let matrix = apple::CFDictionaryGetValue(
                extensions,
                apple::kCMFormatDescriptionExtension_YCbCrMatrix,
            );
            assert!(!matrix.is_null());
            let bt601 = apple::kCMFormatDescriptionYCbCrMatrix_ITU_R_601_4;
            assert_ne!(apple::CFEqual(matrix, bt601), 0);
        }
    }
}
