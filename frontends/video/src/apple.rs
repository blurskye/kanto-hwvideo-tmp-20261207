//! The parts of Core Foundation, Core Media, Core Video and VideoToolbox the VideoToolbox
//! decoder and encoder use, declared by hand (macOS and iOS).
//!
//! VideoToolbox's option names are looked up when first used: some exist only on newer
//! systems or only on macOS, and a missing one must not stop the app from starting.

// Parts of this serve only the encoder.
#![cfg_attr(not(feature = "encode"), allow(dead_code))]

use std::ffi::CStr;
use std::os::raw::{c_char, c_void};
use std::ptr;
use std::sync::OnceLock;

pub(crate) type CFTypeRef = *const c_void;
pub(crate) type CFStringRef = *const c_void;
pub(crate) type CFDictionaryRef = *const c_void;
pub(crate) type CFArrayRef = *const c_void;
pub(crate) type CFAllocatorRef = *const c_void;
pub(crate) type OSStatus = i32;
pub(crate) type FormatDescriptionRef = *const c_void;
pub(crate) type SampleBufferRef = *mut c_void;
pub(crate) type BlockBufferRef = *mut c_void;
pub(crate) type ImageBufferRef = *mut c_void;
pub(crate) type PixelBufferPoolRef = *mut c_void;
pub(crate) type SessionRef = *mut c_void;

/// Core Media's time: `value / timescale` seconds. Only the frameworks read it.
#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CMTime {
    pub value: i64,
    pub timescale: i32,
    pub flags: u32,
    pub epoch: i64,
}

impl CMTime {
    /// "No time": what makes VTCompressionSessionCompleteFrames finish every frame.
    pub const INVALID: Self = Self {
        value: 0,
        timescale: 0,
        flags: 0,
        epoch: 0,
    };

    pub fn new(value: i64, timescale: i32) -> Self {
        Self {
            value,
            timescale,
            flags: 1,
            epoch: 0,
        }
    }
}

pub(crate) type DecodedCallback = unsafe extern "C" fn(
    context: *mut c_void,
    frame: *mut c_void,
    status: OSStatus,
    flags: u32,
    image: ImageBufferRef,
    time: CMTime,
    duration: CMTime,
);

pub(crate) type EncodedCallback = unsafe extern "C" fn(
    context: *mut c_void,
    frame: *mut c_void,
    status: OSStatus,
    flags: u32,
    sample: SampleBufferRef,
);

/// Only VideoToolbox reads it.
#[allow(dead_code)]
#[repr(C)]
pub(crate) struct DecodedCallbackRecord {
    pub callback: DecodedCallback,
    pub context: *mut c_void,
}

/// The table Core Foundation keeps for dictionaries of Core Foundation values.
#[repr(C)]
pub(crate) struct DictionaryCallbacks {
    _opaque: [u8; 0],
}

/// CMVideoDimensions.
#[repr(C)]
pub(crate) struct VideoDimensions {
    pub width: i32,
    pub height: i32,
}

pub(crate) const UTF8: u32 = 0x0800_0100;
pub(crate) const NUMBER_SINT32: isize = 3;
pub(crate) const NUMBER_FLOAT64: isize = 6;
pub(crate) const LOCK_READ_ONLY: u64 = 1;
/// 'avc1'.
pub(crate) const CODEC_H264: u32 = 0x6176_6331;
/// kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange ('420v'): NV12 with luma 16 to 235, as
/// Kanto's streams are encoded, so the decoder writes it without converting. GPUI and
/// Flutter read the range from the format.
pub(crate) const PIXEL_NV12_VIDEO: u32 = 0x3432_3076;
/// 'BGRA'.
pub(crate) const PIXEL_BGRA: u32 = 0x4247_5241;
/// Decode the frame for later ones but hand no picture out.
pub(crate) const DECODE_NO_OUTPUT: u32 = 1 << 1;
/// Decode at the pace of real time, not as fast as possible in the background.
pub(crate) const DECODE_REAL_TIME: u32 = 1 << 2;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub static kCFAllocatorNull: CFAllocatorRef;
    pub static kCFBooleanTrue: CFTypeRef;
    pub static kCFBooleanFalse: CFTypeRef;
    pub static kCFTypeDictionaryKeyCallBacks: DictionaryCallbacks;
    pub static kCFTypeDictionaryValueCallBacks: DictionaryCallbacks;
    pub fn CFRetain(value: CFTypeRef) -> CFTypeRef;
    pub fn CFRelease(value: CFTypeRef);
    pub fn CFEqual(one: CFTypeRef, other: CFTypeRef) -> u8;
    pub fn CFStringCreateWithCString(
        allocator: CFAllocatorRef,
        text: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    pub fn CFNumberCreate(
        allocator: CFAllocatorRef,
        kind: isize,
        value: *const c_void,
    ) -> CFTypeRef;
    pub fn CFDictionaryCreate(
        allocator: CFAllocatorRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        key_callbacks: *const DictionaryCallbacks,
        value_callbacks: *const DictionaryCallbacks,
    ) -> CFDictionaryRef;
    pub fn CFDictionaryGetValue(dictionary: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    pub fn CFDictionaryCreateMutableCopy(
        allocator: CFAllocatorRef,
        capacity: isize,
        dictionary: CFDictionaryRef,
    ) -> *mut c_void;
    pub fn CFDictionarySetValue(dictionary: *mut c_void, key: CFTypeRef, value: CFTypeRef);
    pub fn CFArrayGetCount(array: CFArrayRef) -> isize;
    pub fn CFArrayGetValueAtIndex(array: CFArrayRef, index: isize) -> CFTypeRef;
}

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    pub static kCMSampleAttachmentKey_NotSync: CFStringRef;
    pub static kCMFormatDescriptionExtension_YCbCrMatrix: CFStringRef;
    pub static kCMFormatDescriptionYCbCrMatrix_ITU_R_601_4: CFStringRef;
    pub fn CMFormatDescriptionGetExtensions(format: FormatDescriptionRef) -> CFDictionaryRef;
    pub fn CMVideoFormatDescriptionGetDimensions(format: FormatDescriptionRef) -> VideoDimensions;
    pub fn CMVideoFormatDescriptionCreate(
        allocator: CFAllocatorRef,
        codec: u32,
        width: i32,
        height: i32,
        extensions: CFDictionaryRef,
        out: *mut FormatDescriptionRef,
    ) -> OSStatus;
    pub fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        allocator: CFAllocatorRef,
        count: usize,
        sets: *const *const u8,
        sizes: *const usize,
        length_size: i32,
        out: *mut FormatDescriptionRef,
    ) -> OSStatus;
    pub fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
        format: FormatDescriptionRef,
        index: usize,
        set: *mut *const u8,
        size: *mut usize,
        count: *mut usize,
        length_size: *mut i32,
    ) -> OSStatus;
    pub fn CMBlockBufferCreateWithMemoryBlock(
        allocator: CFAllocatorRef,
        memory: *mut c_void,
        length: usize,
        memory_allocator: CFAllocatorRef,
        custom_source: *const c_void,
        offset: usize,
        data_length: usize,
        flags: u32,
        out: *mut BlockBufferRef,
    ) -> OSStatus;
    pub fn CMBlockBufferGetDataLength(buffer: BlockBufferRef) -> usize;
    pub fn CMBlockBufferCopyDataBytes(
        buffer: BlockBufferRef,
        offset: usize,
        length: usize,
        out: *mut c_void,
    ) -> OSStatus;
    pub fn CMSampleBufferCreateReady(
        allocator: CFAllocatorRef,
        data: BlockBufferRef,
        format: FormatDescriptionRef,
        samples: isize,
        timing_count: isize,
        timing: *const c_void,
        size_count: isize,
        sizes: *const usize,
        out: *mut SampleBufferRef,
    ) -> OSStatus;
    pub fn CMSampleBufferGetDataBuffer(sample: SampleBufferRef) -> BlockBufferRef;
    pub fn CMSampleBufferGetFormatDescription(sample: SampleBufferRef) -> FormatDescriptionRef;
    pub fn CMSampleBufferGetSampleAttachmentsArray(
        sample: SampleBufferRef,
        create: u8,
    ) -> CFArrayRef;
}

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    pub static kCVPixelBufferPixelFormatTypeKey: CFStringRef;
    pub static kCVPixelBufferIOSurfacePropertiesKey: CFStringRef;
    pub static kCVPixelBufferMetalCompatibilityKey: CFStringRef;
    pub static kCVPixelBufferWidthKey: CFStringRef;
    pub static kCVPixelBufferHeightKey: CFStringRef;
    pub fn CVPixelBufferGetWidth(buffer: ImageBufferRef) -> usize;
    pub fn CVPixelBufferGetHeight(buffer: ImageBufferRef) -> usize;
    pub fn CVPixelBufferGetPixelFormatType(buffer: ImageBufferRef) -> u32;
    pub fn CVPixelBufferGetBytesPerRow(buffer: ImageBufferRef) -> usize;
    pub fn CVPixelBufferGetBaseAddress(buffer: ImageBufferRef) -> *mut c_void;
    pub fn CVPixelBufferGetBaseAddressOfPlane(buffer: ImageBufferRef, plane: usize) -> *mut c_void;
    pub fn CVPixelBufferGetBytesPerRowOfPlane(buffer: ImageBufferRef, plane: usize) -> usize;
    pub fn CVPixelBufferLockBaseAddress(buffer: ImageBufferRef, flags: u64) -> i32;
    pub fn CVPixelBufferUnlockBaseAddress(buffer: ImageBufferRef, flags: u64) -> i32;
    pub fn CVPixelBufferCreate(
        allocator: CFAllocatorRef,
        width: usize,
        height: usize,
        format: u32,
        attributes: CFDictionaryRef,
        out: *mut ImageBufferRef,
    ) -> i32;
    pub fn CVPixelBufferPoolCreate(
        allocator: CFAllocatorRef,
        pool_attributes: CFDictionaryRef,
        attributes: CFDictionaryRef,
        out: *mut PixelBufferPoolRef,
    ) -> i32;
    pub fn CVPixelBufferPoolCreatePixelBuffer(
        allocator: CFAllocatorRef,
        pool: PixelBufferPoolRef,
        out: *mut ImageBufferRef,
    ) -> i32;
}

#[link(name = "VideoToolbox", kind = "framework")]
extern "C" {
    pub static kVTCompressionPropertyKey_YCbCrMatrix: CFStringRef;
    pub fn VTDecompressionSessionCreate(
        allocator: CFAllocatorRef,
        format: FormatDescriptionRef,
        decoder_specification: CFDictionaryRef,
        image_attributes: CFDictionaryRef,
        callback: *const DecodedCallbackRecord,
        out: *mut SessionRef,
    ) -> OSStatus;
    pub fn VTDecompressionSessionDecodeFrame(
        session: SessionRef,
        sample: SampleBufferRef,
        flags: u32,
        frame: *mut c_void,
        info: *mut u32,
    ) -> OSStatus;
    pub fn VTDecompressionSessionWaitForAsynchronousFrames(session: SessionRef) -> OSStatus;
    pub fn VTDecompressionSessionCanAcceptFormatDescription(
        session: SessionRef,
        format: FormatDescriptionRef,
    ) -> u8;
    pub fn VTDecompressionSessionInvalidate(session: SessionRef);
    pub fn VTCompressionSessionCreate(
        allocator: CFAllocatorRef,
        width: i32,
        height: i32,
        codec: u32,
        encoder_specification: CFDictionaryRef,
        image_attributes: CFDictionaryRef,
        data_allocator: CFAllocatorRef,
        callback: Option<EncodedCallback>,
        context: *mut c_void,
        out: *mut SessionRef,
    ) -> OSStatus;
    pub fn VTCompressionSessionPrepareToEncodeFrames(session: SessionRef) -> OSStatus;
    pub fn VTCompressionSessionGetPixelBufferPool(session: SessionRef) -> PixelBufferPoolRef;
    pub fn VTCompressionSessionEncodeFrame(
        session: SessionRef,
        image: ImageBufferRef,
        time: CMTime,
        duration: CMTime,
        options: CFDictionaryRef,
        frame: *mut c_void,
        info: *mut u32,
    ) -> OSStatus;
    pub fn VTCompressionSessionCompleteFrames(session: SessionRef, until: CMTime) -> OSStatus;
    pub fn VTCompressionSessionInvalidate(session: SessionRef);
    pub fn VTSessionSetProperty(
        session: SessionRef,
        key: CFStringRef,
        value: CFTypeRef,
    ) -> OSStatus;
    pub fn VTSessionCopyProperty(
        session: SessionRef,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        out: *mut c_void,
    ) -> OSStatus;
}

extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// dlsym's "every image loaded so far" on Apple systems.
const LOADED_IMAGES: *mut c_void = -2isize as *mut c_void;

/// A Core Foundation value this code owns one reference to.
pub(crate) struct Owned(CFTypeRef);

impl Owned {
    /// Takes over a reference from a "Create" or "Copy" call. None for null, without ever
    /// making an `Owned` of it: dropping one would hand null to CFRelease, which crashes.
    pub fn new(value: CFTypeRef) -> Option<Self> {
        if value.is_null() {
            None
        } else {
            Some(Self(value))
        }
    }

    pub fn get(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

pub(crate) fn int32(value: i32) -> Owned {
    let number =
        unsafe { CFNumberCreate(ptr::null(), NUMBER_SINT32, (&value as *const i32).cast()) };
    Owned::new(number).expect("Core Foundation is out of memory")
}

pub(crate) fn float64(value: f64) -> Owned {
    let number =
        unsafe { CFNumberCreate(ptr::null(), NUMBER_FLOAT64, (&value as *const f64).cast()) };
    Owned::new(number).expect("Core Foundation is out of memory")
}

/// A dictionary of these keys and values; each value is retained by the dictionary.
pub(crate) fn dictionary(pairs: &[(CFStringRef, CFTypeRef)]) -> Owned {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|pair| pair.0).collect();
    let values: Vec<CFTypeRef> = pairs.iter().map(|pair| pair.1).collect();
    let dictionary = unsafe {
        CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            pairs.len() as isize,
            ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
            ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
        )
    };
    Owned::new(dictionary).expect("Core Foundation is out of memory")
}

pub(crate) fn boolean(value: bool) -> CFTypeRef {
    unsafe {
        if value {
            kCFBooleanTrue
        } else {
            kCFBooleanFalse
        }
    }
}

/// A session's yes-or-no property; None when this system does not report it.
pub(crate) fn flag(session: SessionRef, key: CFStringRef) -> Option<bool> {
    let mut value: CFTypeRef = ptr::null();
    let status = unsafe {
        VTSessionCopyProperty(
            session,
            key,
            ptr::null(),
            (&mut value as *mut CFTypeRef).cast(),
        )
    };
    let value = Owned::new(value).filter(|_| status == 0)?;
    Some(unsafe { CFEqual(value.get(), kCFBooleanTrue) } != 0)
}

/// VideoToolbox's option names, found once.
pub(crate) struct Keys {
    pub require_hardware_decoder: CFStringRef,
    pub using_hardware_decoder: CFStringRef,
    pub require_hardware_encoder: CFStringRef,
    pub using_hardware_encoder: CFStringRef,
    pub real_time: CFStringRef,
    pub allow_frame_reordering: CFStringRef,
    pub profile_level: CFStringRef,
    pub main_auto_level: CFStringRef,
    pub average_bit_rate: CFStringRef,
    pub expected_frame_rate: CFStringRef,
    pub max_key_frame_interval: CFStringRef,
    pub force_key_frame: CFStringRef,
}

// The names are constant strings that live as long as the process.
unsafe impl Send for Keys {}
unsafe impl Sync for Keys {}

pub(crate) fn keys() -> &'static Keys {
    static KEYS: OnceLock<Keys> = OnceLock::new();
    KEYS.get_or_init(|| Keys {
        require_hardware_decoder: key(
            c"kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder",
            c"RequireHardwareAcceleratedVideoDecoder",
        ),
        using_hardware_decoder: key(
            c"kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder",
            c"UsingHardwareAcceleratedVideoDecoder",
        ),
        require_hardware_encoder: key(
            c"kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder",
            c"RequireHardwareAcceleratedVideoEncoder",
        ),
        using_hardware_encoder: key(
            c"kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder",
            c"UsingHardwareAcceleratedVideoEncoder",
        ),
        real_time: key(c"kVTCompressionPropertyKey_RealTime", c"RealTime"),
        allow_frame_reordering: key(
            c"kVTCompressionPropertyKey_AllowFrameReordering",
            c"AllowFrameReordering",
        ),
        profile_level: key(c"kVTCompressionPropertyKey_ProfileLevel", c"ProfileLevel"),
        main_auto_level: key(
            c"kVTProfileLevel_H264_Main_AutoLevel",
            c"H264_Main_AutoLevel",
        ),
        average_bit_rate: key(
            c"kVTCompressionPropertyKey_AverageBitRate",
            c"AverageBitRate",
        ),
        expected_frame_rate: key(
            c"kVTCompressionPropertyKey_ExpectedFrameRate",
            c"ExpectedFrameRate",
        ),
        max_key_frame_interval: key(
            c"kVTCompressionPropertyKey_MaxKeyFrameInterval",
            c"MaxKeyFrameInterval",
        ),
        force_key_frame: key(c"kVTEncodeFrameOptionKey_ForceKeyFrame", c"ForceKeyFrame"),
    })
}

/// The framework's own constant when this system has it, else a string of its value (the
/// same text, as FFmpeg's VideoToolbox code does for older systems).
fn key(symbol: &CStr, value: &CStr) -> CFStringRef {
    unsafe {
        let found = dlsym(LOADED_IMAGES, symbol.as_ptr()) as *const CFStringRef;
        if !found.is_null() && !(*found).is_null() {
            return *found;
        }
        // Kept for the life of the process, like the framework's own constants.
        CFStringCreateWithCString(ptr::null(), value.as_ptr(), UTF8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_is_never_owned() {
        // A null Owned would crash in CFRelease when dropped.
        assert!(Owned::new(ptr::null()).is_none());
    }
}
