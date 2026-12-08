//! VideoToolbox's H.264 encoder (macOS and iOS): a real-time VTCompressionSession on the
//! video hardware, without frame reordering, one access unit out for every picture in.

use super::{check_picture, Encoder, EncoderKind};
use crate::apple::{self, CMTime, Owned};
use std::os::raw::c_void;
use std::ptr;
use std::sync::Mutex;

/// What the callback leaves for `encode` to pick up.
type Slot = Mutex<Option<Result<Vec<u8>, String>>>;

struct Session(apple::SessionRef);

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            apple::VTCompressionSessionInvalidate(self.0);
            apple::CFRelease(self.0.cast_const());
        }
    }
}

pub(super) struct VideoToolbox {
    /// Before `slot`: the session must be gone before the slot its callback writes to is.
    session: Session,
    slot: Box<Slot>,
    size: (u32, u32),
    fps: i32,
    count: i64,
}

// The session's callback only touches the slot, behind its lock; the rest is used by
// one thread at a time.
unsafe impl Send for VideoToolbox {}

/// macOS sessions are made with hardware required; an iOS device encodes H.264 on its
/// hardware. The simulator only counts when VideoToolbox says so.
const HARDWARE_GUARANTEED: bool =
    cfg!(target_os = "macos") || (cfg!(target_os = "ios") && !cfg!(target_abi = "sim"));

impl VideoToolbox {
    pub(super) fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Self, String> {
        let keys = apple::keys();
        let specification = cfg!(target_os = "macos")
            .then(|| apple::dictionary(&[(keys.require_hardware_encoder, apple::boolean(true))]));
        let attributes = unsafe {
            let format = apple::int32(apple::PIXEL_BGRA as i32);
            let surface = apple::dictionary(&[]);
            let (wide, high) = (apple::int32(width as i32), apple::int32(height as i32));
            apple::dictionary(&[
                (apple::kCVPixelBufferPixelFormatTypeKey, format.get()),
                (apple::kCVPixelBufferIOSurfacePropertiesKey, surface.get()),
                (apple::kCVPixelBufferWidthKey, wide.get()),
                (apple::kCVPixelBufferHeightKey, high.get()),
            ])
        };
        let slot: Box<Slot> = Box::default();
        let mut session = ptr::null_mut();
        let status = unsafe {
            apple::VTCompressionSessionCreate(
                ptr::null(),
                width as i32,
                height as i32,
                apple::CODEC_H264,
                specification.as_ref().map_or(ptr::null(), Owned::get),
                attributes.get(),
                ptr::null(),
                Some(encoded),
                (&*slot as *const Slot).cast_mut().cast(),
                &mut session,
            )
        };
        if status != 0 || session.is_null() {
            return Err(format!("no VideoToolbox hardware encoder ({status})"));
        }
        let encoder = Self {
            session: Session(session),
            slot,
            size: (width, height),
            fps: fps as i32,
            count: 0,
        };
        let rate = apple::int32(bitrate.min(i32::MAX as u32) as i32);
        let frames = apple::float64(f64::from(fps));
        let interval = apple::int32(fps.saturating_mul(2).min(i32::MAX as u32) as i32);
        encoder.set(keys.real_time, apple::boolean(true))?;
        encoder.set(keys.allow_frame_reordering, apple::boolean(false))?;
        encoder.set(keys.profile_level, keys.main_auto_level)?;
        encoder.set(keys.average_bit_rate, rate.get())?;
        encoder.set(keys.max_key_frame_interval, interval.get())?;
        // BGRA becomes YCbCr as BT.601, the colours every decoder here reads (see the crate
        // docs); VideoToolbox would pick BT.709 for HD pictures.
        let (matrix, bt601) = unsafe {
            (
                apple::kVTCompressionPropertyKey_YCbCrMatrix,
                apple::kCMFormatDescriptionYCbCrMatrix_ITU_R_601_4,
            )
        };
        encoder.set(matrix, bt601)?;
        // A hint for the rate control only; older encoders do without it.
        if let Err(why) = encoder.set(keys.expected_frame_rate, frames.get()) {
            tracing::debug!("{why}");
        }
        let status = unsafe { apple::VTCompressionSessionPrepareToEncodeFrames(encoder.session.0) };
        if status != 0 {
            return Err(format!(
                "VideoToolbox could not get ready to encode ({status})"
            ));
        }
        let reported = apple::flag(encoder.session.0, keys.using_hardware_encoder);
        if !reported.unwrap_or(HARDWARE_GUARANTEED) {
            return Err("VideoToolbox encodes in software here".into());
        }
        Ok(encoder)
    }

    fn set(&self, key: apple::CFStringRef, value: apple::CFTypeRef) -> Result<(), String> {
        let status = unsafe { apple::VTSessionSetProperty(self.session.0, key, value) };
        if status != 0 {
            return Err(format!(
                "VideoToolbox refused an encoder setting ({status})"
            ));
        }
        Ok(())
    }

    /// A pixel buffer from the session's pool holding `bgra`.
    fn picture(&self, bgra: &[u8]) -> Result<Owned, String> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let mut buffer = ptr::null_mut();
        unsafe {
            let pool = apple::VTCompressionSessionGetPixelBufferPool(self.session.0);
            let status = if pool.is_null() {
                apple::CVPixelBufferCreate(
                    ptr::null(),
                    width,
                    height,
                    apple::PIXEL_BGRA,
                    ptr::null(),
                    &mut buffer,
                )
            } else {
                apple::CVPixelBufferPoolCreatePixelBuffer(ptr::null(), pool, &mut buffer)
            };
            let buffer = Owned::new(buffer.cast_const())
                .filter(|_| status == 0)
                .ok_or_else(|| format!("no pixel buffer to encode from ({status})"))?;
            let pointer = buffer.get().cast_mut();
            if apple::CVPixelBufferLockBaseAddress(pointer, 0) != 0 {
                return Err("the pixel buffer could not be written".into());
            }
            let base = apple::CVPixelBufferGetBaseAddress(pointer) as *mut u8;
            let stride = apple::CVPixelBufferGetBytesPerRow(pointer);
            let row = width * 4;
            let writable = !base.is_null() && stride >= row;
            if writable {
                for (y, line) in bgra.chunks_exact(row).take(height).enumerate() {
                    std::slice::from_raw_parts_mut(base.add(y * stride), row).copy_from_slice(line);
                }
            }
            apple::CVPixelBufferUnlockBaseAddress(pointer, 0);
            if !writable {
                return Err("the pixel buffer's memory is not BGRA rows".into());
            }
            Ok(buffer)
        }
    }
}

impl Encoder for VideoToolbox {
    fn kind(&self) -> EncoderKind {
        EncoderKind {
            name: "videotoolbox",
            hardware: true,
        }
    }

    fn encode(
        &mut self,
        bgra: &[u8],
        width: u32,
        height: u32,
        key: bool,
    ) -> Result<Vec<u8>, String> {
        check_picture(bgra, width, height, self.size)?;
        let picture = self.picture(bgra)?;
        let keys = apple::keys();
        let options =
            key.then(|| apple::dictionary(&[(keys.force_key_frame, apple::boolean(true))]));
        *self
            .slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        unsafe {
            let mut info = 0;
            let status = apple::VTCompressionSessionEncodeFrame(
                self.session.0,
                picture.get().cast_mut(),
                CMTime::new(self.count, self.fps),
                CMTime::new(1, self.fps),
                options.as_ref().map_or(ptr::null(), Owned::get),
                ptr::null_mut(),
                &mut info,
            );
            if status != 0 {
                return Err(format!("VideoToolbox refused the picture ({status})"));
            }
            let status = apple::VTCompressionSessionCompleteFrames(self.session.0, CMTime::INVALID);
            if status != 0 {
                return Err(format!(
                    "VideoToolbox did not finish the picture ({status})"
                ));
            }
        }
        self.count += 1;
        self.slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .unwrap_or_else(|| Err("VideoToolbox held the picture back".into()))
    }
}

/// VideoToolbox hands each encoded picture here.
unsafe extern "C" fn encoded(
    context: *mut c_void,
    _frame: *mut c_void,
    status: i32,
    _flags: u32,
    sample: apple::SampleBufferRef,
) {
    let result = if status != 0 {
        Err(format!(
            "VideoToolbox could not encode the picture ({status})"
        ))
    } else if sample.is_null() {
        Err("VideoToolbox dropped the picture".into())
    } else {
        annex_b(sample)
    };
    let slot = &*(context as *const Slot);
    *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(result);
}

/// The sample's NAL units as an Annex B access unit; a key picture gets the stream's
/// parameter sets in front, as VideoToolbox keeps those in the format description.
unsafe fn annex_b(sample: apple::SampleBufferRef) -> Result<Vec<u8>, String> {
    let format = apple::CMSampleBufferGetFormatDescription(sample);
    if format.is_null() {
        return Err("the encoded picture has no format description".into());
    }
    let mut count = 0;
    let mut length_size = 0;
    let status = apple::CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
        format,
        0,
        ptr::null_mut(),
        ptr::null_mut(),
        &mut count,
        &mut length_size,
    );
    if status != 0 {
        return Err(format!(
            "the encoded picture's parameter sets are unreadable ({status})"
        ));
    }
    let mut out = Vec::new();
    if is_key(sample) {
        for index in 0..count {
            let (mut set, mut size) = (ptr::null(), 0);
            let status = apple::CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                format,
                index,
                &mut set,
                &mut size,
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if status != 0 || set.is_null() {
                return Err(format!("parameter set {index} is unreadable ({status})"));
            }
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(std::slice::from_raw_parts(set, size));
        }
    }
    let block = apple::CMSampleBufferGetDataBuffer(sample);
    if block.is_null() {
        return Err("the encoded picture has no data".into());
    }
    let mut data = vec![0u8; apple::CMBlockBufferGetDataLength(block)];
    let status = apple::CMBlockBufferCopyDataBytes(block, 0, data.len(), data.as_mut_ptr().cast());
    if status != 0 {
        return Err(format!("the encoded picture could not be read ({status})"));
    }
    let unit = crate::AccessUnit {
        key: false,
        data: &data,
        length_size: length_size as usize,
    };
    unit.annex_b(&mut out)
        .ok_or("the encoded picture is not whole NAL units")?;
    Ok(out)
}

/// A sample is a key picture unless it is marked "not sync".
unsafe fn is_key(sample: apple::SampleBufferRef) -> bool {
    let attachments = apple::CMSampleBufferGetSampleAttachmentsArray(sample, 0);
    if attachments.is_null() || apple::CFArrayGetCount(attachments) == 0 {
        return true;
    }
    let first = apple::CFArrayGetValueAtIndex(attachments, 0);
    let not_sync = apple::CFDictionaryGetValue(first, apple::kCMSampleAttachmentKey_NotSync);
    not_sync.is_null() || apple::CFEqual(not_sync, apple::kCFBooleanTrue) == 0
}
