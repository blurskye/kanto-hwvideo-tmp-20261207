//! Android: MediaCodec decoding straight onto the viewer's window (a Flutter texture's
//! surface), and OpenH264 writing onto the same window when there is no MediaCodec
//! decoder. Only wanted pictures reach the window; the rest are decoded and dropped.

use crate::software::{Order, Software};
use crate::{
    AccessUnit, Copies, DecodeError, Decoder, DecoderKind, NativeDecoder, Output, Picture,
    StreamConfig,
};
use std::collections::VecDeque;
use std::ffi::{c_char, c_void, CStr};
use std::ptr::{self, NonNull};
use std::time::{Duration, Instant};

/// Units in a row that fail before the decoder counts as broken.
const FAILURES: u32 = 3;
/// How long a unit's picture may take to come out before decode returns without it.
const PATIENCE: Duration = Duration::from_millis(40);
/// How long to wait for room in the codec's input.
const INPUT_WAIT_US: i64 = 20_000;
/// Presentation times only order the pictures; one step per unit.
const STEP_US: u64 = 16_666;
const TRY_AGAIN_LATER: isize = -1;
const OUTPUT_FORMAT_CHANGED: isize = -2;
const OUTPUT_BUFFERS_CHANGED: isize = -3;
/// MediaFormat.COLOR_STANDARD_BT601_NTSC, COLOR_RANGE_LIMITED and COLOR_TRANSFER_SDR_VIDEO.
const COLOR_STANDARD_BT601: i32 = 4;
const COLOR_RANGE_LIMITED: i32 = 2;
const COLOR_TRANSFER_SDR: i32 = 3;
/// WINDOW_FORMAT_RGBA_8888.
const RGBA_8888: i32 = 1;

// Filled in by MediaCodec; only some fields are read here.
#[allow(dead_code)]
#[repr(C)]
struct BufferInfo {
    offset: i32,
    size: i32,
    time_us: i64,
    flags: u32,
}

/// ANativeWindow_Buffer, filled in by Android; only some fields are read here.
#[allow(dead_code)]
#[repr(C)]
struct WindowBuffer {
    width: i32,
    height: i32,
    /// In pixels.
    stride: i32,
    format: i32,
    bits: *mut c_void,
    reserved: [u32; 6],
}

#[link(name = "android")]
extern "C" {
    fn ANativeWindow_fromSurface(env: *mut c_void, surface: *mut c_void) -> *mut c_void;
    fn ANativeWindow_acquire(window: *mut c_void);
    fn ANativeWindow_release(window: *mut c_void);
    fn ANativeWindow_getWidth(window: *mut c_void) -> i32;
    fn ANativeWindow_getHeight(window: *mut c_void) -> i32;
    fn ANativeWindow_setBuffersGeometry(
        window: *mut c_void,
        width: i32,
        height: i32,
        format: i32,
    ) -> i32;
    fn ANativeWindow_lock(
        window: *mut c_void,
        buffer: *mut WindowBuffer,
        dirty: *mut c_void,
    ) -> i32;
    fn ANativeWindow_unlockAndPost(window: *mut c_void) -> i32;
}

#[link(name = "mediandk")]
extern "C" {
    fn AMediaCodec_createDecoderByType(mime: *const c_char) -> *mut c_void;
    fn AMediaCodec_configure(
        codec: *mut c_void,
        format: *const c_void,
        window: *mut c_void,
        crypto: *mut c_void,
        flags: u32,
    ) -> i32;
    fn AMediaCodec_start(codec: *mut c_void) -> i32;
    fn AMediaCodec_stop(codec: *mut c_void) -> i32;
    fn AMediaCodec_flush(codec: *mut c_void) -> i32;
    fn AMediaCodec_delete(codec: *mut c_void) -> i32;
    fn AMediaCodec_dequeueInputBuffer(codec: *mut c_void, timeout_us: i64) -> isize;
    fn AMediaCodec_getInputBuffer(codec: *mut c_void, index: usize, size: *mut usize) -> *mut u8;
    fn AMediaCodec_queueInputBuffer(
        codec: *mut c_void,
        index: usize,
        offset: libc::off_t,
        size: usize,
        time_us: u64,
        flags: u32,
    ) -> i32;
    fn AMediaCodec_dequeueOutputBuffer(
        codec: *mut c_void,
        info: *mut BufferInfo,
        timeout_us: i64,
    ) -> isize;
    fn AMediaCodec_releaseOutputBuffer(codec: *mut c_void, index: usize, render: bool) -> i32;
    fn AMediaCodec_getOutputFormat(codec: *mut c_void) -> *mut c_void;
    fn AMediaFormat_new() -> *mut c_void;
    fn AMediaFormat_delete(format: *mut c_void) -> i32;
    fn AMediaFormat_setString(format: *mut c_void, name: *const c_char, value: *const c_char);
    fn AMediaFormat_setInt32(format: *mut c_void, name: *const c_char, value: i32);
    fn AMediaFormat_setBuffer(
        format: *mut c_void,
        name: *const c_char,
        data: *const c_void,
        size: usize,
    );
    fn AMediaFormat_getInt32(format: *mut c_void, name: *const c_char, out: *mut i32) -> bool;
}

/// One reference to an Android window (ANativeWindow), such as the one behind a Flutter
/// texture's Surface. Cloning takes another reference; dropping gives this one back.
pub struct Window(NonNull<c_void>);

// ANativeWindow is reference counted thread-safely and may be used from any thread.
unsafe impl Send for Window {}
unsafe impl Sync for Window {}

impl Window {
    /// The window behind a Java `android.view.Surface`.
    ///
    /// # Safety
    /// `env` is the calling thread's `JNIEnv*` and `surface` a live reference to a Surface.
    pub unsafe fn from_surface(env: *mut c_void, surface: *mut c_void) -> Option<Window> {
        // The window comes with a reference of its own.
        NonNull::new(ANativeWindow_fromSurface(env, surface)).map(Window)
    }

    /// Takes a new reference to a window the caller holds (an AImageReader's, for one).
    ///
    /// # Safety
    /// `window` is null or a live `ANativeWindow*`.
    pub unsafe fn from_native(window: *mut c_void) -> Option<Window> {
        let window = NonNull::new(window)?;
        ANativeWindow_acquire(window.as_ptr());
        Some(Window(window))
    }

    /// The `ANativeWindow*`, still owned by this value.
    pub fn as_ptr(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    /// The window's size in pixels.
    pub fn size(&self) -> (u32, u32) {
        unsafe {
            (
                ANativeWindow_getWidth(self.as_ptr()).max(0) as u32,
                ANativeWindow_getHeight(self.as_ptr()).max(0) as u32,
            )
        }
    }
}

impl Clone for Window {
    fn clone(&self) -> Self {
        unsafe { ANativeWindow_acquire(self.as_ptr()) };
        Self(self.0)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { ANativeWindow_release(self.as_ptr()) };
    }
}

pub(crate) fn open(output: &Output) -> Result<NativeDecoder, String> {
    let Output::Surface(window) = output else {
        return Err("MediaCodec here decodes onto a window only".into());
    };
    let codec = Codec::create()?;
    let hardware = codec.name.as_deref().is_none_or(hardware_codec);
    let kind = DecoderKind::new("mediacodec", hardware, Copies::SURFACE);
    match &codec.name {
        Some(name) => {
            tracing::info!(codec = %name, hardware = kind.hardware, "MediaCodec decodes H.264")
        }
        None => tracing::info!(
            "MediaCodec decodes H.264 on a codec this Android (before 9) does not name; the first \
             H.264 decoder is the device's own, so it counts as hardware"
        ),
    }
    Ok(Box::new(MediaCodec {
        codec,
        kind,
        window: window.clone(),
        started: None,
        headers: Vec::new(),
        stream: Vec::new(),
        time: 0,
        pending: VecDeque::new(),
        size: (0, 0),
        failures: 0,
    }))
}

/// Software codecs Android ships: everything else is the device's video hardware.
fn hardware_codec(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ![
        "c2.android.",
        "omx.google.",
        "c2.goldfish.",
        "omx.goldfish.",
    ]
    .iter()
    .any(|software| name.starts_with(software))
}

/// One AMediaCodec H.264 decoder and its name (Android 9 and later say it).
struct Codec {
    pointer: NonNull<c_void>,
    name: Option<String>,
}

impl Codec {
    fn create() -> Result<Self, String> {
        let pointer = unsafe { AMediaCodec_createDecoderByType(c"video/avc".as_ptr()) };
        let pointer =
            NonNull::new(pointer).ok_or("this device has no H.264 decoder in MediaCodec")?;
        Ok(Self {
            name: unsafe { codec_name(pointer.as_ptr()) },
            pointer,
        })
    }

    fn get(&self) -> *mut c_void {
        self.pointer.as_ptr()
    }
}

impl Drop for Codec {
    fn drop(&mut self) {
        unsafe {
            AMediaCodec_stop(self.get());
            AMediaCodec_delete(self.get());
        }
    }
}

/// AMediaCodec_getName, looked up at run time: it only exists from Android 9 (API 28).
unsafe fn codec_name(codec: *mut c_void) -> Option<String> {
    type GetName = unsafe extern "C" fn(*mut c_void, *mut *mut c_char) -> i32;
    type ReleaseName = unsafe extern "C" fn(*mut c_void, *mut c_char);
    let get = libc::dlsym(libc::RTLD_DEFAULT, c"AMediaCodec_getName".as_ptr());
    let release = libc::dlsym(libc::RTLD_DEFAULT, c"AMediaCodec_releaseName".as_ptr());
    if get.is_null() || release.is_null() {
        return None;
    }
    let (get, release): (GetName, ReleaseName) = (
        std::mem::transmute::<*mut c_void, GetName>(get),
        std::mem::transmute::<*mut c_void, ReleaseName>(release),
    );
    let mut name = ptr::null_mut();
    if get(codec, &mut name) != 0 || name.is_null() {
        return None;
    }
    let text = CStr::from_ptr(name).to_string_lossy().into_owned();
    release(codec, name);
    Some(text)
}

struct MediaCodec {
    codec: Codec,
    kind: DecoderKind,
    window: Window,
    /// The size the codec was started for; None before it was.
    started: Option<(u32, u32)>,
    headers: Vec<u8>,
    stream: Vec<u8>,
    time: u64,
    /// Units given to the codec whose picture has not come out yet: time and `want`.
    pending: VecDeque<(u64, bool)>,
    /// The size of the pictures coming out.
    size: (u32, u32),
    failures: u32,
}

// The codec is used by one thread at a time; MediaCodec allows that.
unsafe impl Send for MediaCodec {}

impl MediaCodec {
    /// Configures and starts the codec for a stream of this size and these parameter sets.
    fn start(&mut self, config: &StreamConfig, size: (u32, u32)) -> Result<(), String> {
        unsafe {
            let format = AMediaFormat_new();
            if format.is_null() {
                return Err("out of memory for the codec's format".into());
            }
            AMediaFormat_setString(format, c"mime".as_ptr(), c"video/avc".as_ptr());
            AMediaFormat_setInt32(format, c"width".as_ptr(), size.0 as i32);
            AMediaFormat_setInt32(format, c"height".as_ptr(), size.1 as i32);
            for (key, set) in [
                (c"csd-0", config.sps.first()),
                (c"csd-1", config.pps.first()),
            ] {
                let mut unit = vec![0, 0, 0, 1];
                unit.extend_from_slice(set.map_or(&[][..], |set| set.as_slice()));
                AMediaFormat_setBuffer(format, key.as_ptr(), unit.as_ptr().cast(), unit.len());
            }
            // Pictures out as soon as decoded (Android 11+), at real-time priority.
            AMediaFormat_setInt32(format, c"low-latency".as_ptr(), 1);
            AMediaFormat_setInt32(format, c"priority".as_ptr(), 0);
            // Kanto's streams name no colours: BT.601 limited range, as every decoder here
            // reads them (see the crate docs). Android would read HD pictures as BT.709.
            AMediaFormat_setInt32(format, c"color-standard".as_ptr(), COLOR_STANDARD_BT601);
            AMediaFormat_setInt32(format, c"color-range".as_ptr(), COLOR_RANGE_LIMITED);
            AMediaFormat_setInt32(format, c"color-transfer".as_ptr(), COLOR_TRANSFER_SDR);
            let configured = AMediaCodec_configure(
                self.codec.get(),
                format,
                self.window.as_ptr(),
                ptr::null_mut(),
                0,
            );
            AMediaFormat_delete(format);
            if configured != 0 {
                return Err(format!("MediaCodec refused the stream ({configured})"));
            }
            let started = AMediaCodec_start(self.codec.get());
            if started != 0 {
                return Err(format!("MediaCodec did not start ({started})"));
            }
        }
        self.started = Some(size);
        self.size = size;
        self.pending.clear();
        Ok(())
    }

    /// Puts `self.stream` into the codec.
    fn feed(&mut self, want: bool) -> Result<(), String> {
        unsafe {
            let mut index = AMediaCodec_dequeueInputBuffer(self.codec.get(), INPUT_WAIT_US);
            if index < 0 {
                // The codec is full of pictures nobody took yet.
                self.take_pictures(Instant::now())?;
                index = AMediaCodec_dequeueInputBuffer(self.codec.get(), INPUT_WAIT_US);
            }
            if index < 0 {
                return Err(format!("MediaCodec has no room for the unit ({index})"));
            }
            let index = index as usize;
            let mut capacity = 0;
            let buffer = AMediaCodec_getInputBuffer(self.codec.get(), index, &mut capacity);
            let fits = !buffer.is_null() && capacity >= self.stream.len();
            let length = if fits { self.stream.len() } else { 0 };
            if fits {
                ptr::copy_nonoverlapping(self.stream.as_ptr(), buffer, length);
            }
            let queued =
                AMediaCodec_queueInputBuffer(self.codec.get(), index, 0, length, self.time, 0);
            if !fits {
                return Err(format!(
                    "a {} byte unit does not fit MediaCodec's {capacity} byte buffer",
                    self.stream.len()
                ));
            }
            if queued != 0 {
                return Err(format!("MediaCodec refused the unit ({queued})"));
            }
        }
        self.pending.push_back((self.time, want));
        self.time += STEP_US;
        Ok(())
    }

    /// Hands every picture that is out to the window (wanted ones) or drops it, waiting
    /// until `until` for the newest unit's. True when a wanted picture was shown.
    fn take_pictures(&mut self, until: Instant) -> Result<bool, String> {
        let mut shown = false;
        let newest = self.pending.back().map(|pending| pending.0);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let mut info = BufferInfo {
                offset: 0,
                size: 0,
                time_us: 0,
                flags: 0,
            };
            let index = unsafe {
                AMediaCodec_dequeueOutputBuffer(
                    self.codec.get(),
                    &mut info,
                    left.as_micros() as i64,
                )
            };
            match index {
                TRY_AGAIN_LATER => return Ok(shown),
                OUTPUT_FORMAT_CHANGED => self.read_size(),
                OUTPUT_BUFFERS_CHANGED => {}
                index if index < 0 => return Err(format!("MediaCodec failed ({index})")),
                index => {
                    let time = info.time_us as u64;
                    let want = self.settle(time);
                    unsafe {
                        AMediaCodec_releaseOutputBuffer(self.codec.get(), index as usize, want)
                    };
                    shown |= want;
                    if Some(time) == newest {
                        return Ok(shown);
                    }
                }
            }
        }
    }

    /// Forgets the units up to the one at `time`; whether that one was wanted.
    fn settle(&mut self, time: u64) -> bool {
        while let Some((pending, want)) = self.pending.pop_front() {
            if pending == time {
                return want;
            }
        }
        false
    }

    /// The size of the pictures now coming out, cropped.
    fn read_size(&mut self) {
        unsafe {
            let format = AMediaCodec_getOutputFormat(self.codec.get());
            if format.is_null() {
                return;
            }
            let value = |key: &CStr| {
                let mut out = 0;
                AMediaFormat_getInt32(format, key.as_ptr(), &mut out).then_some(out)
            };
            let crop = (
                value(c"crop-left"),
                value(c"crop-top"),
                value(c"crop-right"),
                value(c"crop-bottom"),
            );
            let size = match crop {
                (Some(left), Some(top), Some(right), Some(bottom)) => {
                    Some((right - left + 1, bottom - top + 1))
                }
                _ => value(c"width").zip(value(c"height")),
            };
            if let Some((width, height)) = size.filter(|size| size.0 > 0 && size.1 > 0) {
                self.size = (width as u32, height as u32);
            }
            AMediaFormat_delete(format);
        }
    }
}

impl Decoder for MediaCodec {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        self.kind
    }

    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError> {
        self.headers = config.annex_b_headers();
        let size = config.size.unwrap_or((1280, 720));
        match self.started {
            Some(started) if started == size => {
                // Same size: the parameter sets go in front of the next key picture.
                unsafe { AMediaCodec_flush(self.codec.get()) };
                self.pending.clear();
                Ok(())
            }
            started => {
                if started.is_some() {
                    self.codec = Codec::create().map_err(DecodeError::Broken)?;
                }
                self.start(config, size).map_err(DecodeError::Broken)
            }
        }
    }

    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Picture>, DecodeError> {
        if self.started.is_none() {
            return Err(DecodeError::NeedKey);
        }
        self.stream.clear();
        if unit.key {
            self.stream.extend_from_slice(&self.headers);
        }
        unit.annex_b(&mut self.stream).ok_or(DecodeError::NeedKey)?;
        let result = self
            .feed(want)
            .and_then(|()| self.take_pictures(Instant::now() + PATIENCE));
        match result {
            Ok(shown) => {
                self.failures = 0;
                let (width, height) = self.size;
                Ok((shown && want).then_some(Picture::Presented { width, height }))
            }
            Err(why) => {
                self.failures += 1;
                if self.failures >= FAILURES {
                    return Err(DecodeError::Broken(why));
                }
                tracing::debug!("MediaCodec unit failed ({why})");
                Err(DecodeError::NeedKey)
            }
        }
    }
}

/// OpenH264 writing its pictures onto `window`: the fallback when MediaCodec has no
/// decoder or fails.
pub(crate) fn software_on_surface(window: &Window) -> Option<NativeDecoder> {
    Some(Box::new(OnSurface {
        software: Software::new(&Output::Bgra)?,
        window: window.clone(),
        geometry: None,
    }))
}

struct OnSurface {
    software: Software,
    window: Window,
    /// The buffer size the window was last set to.
    geometry: Option<(u32, u32)>,
}

impl OnSurface {
    /// Writes an RGBA picture onto the window. False when the window would not take it.
    fn present(&mut self, width: u32, height: u32, pixels: &[u8]) -> bool {
        let window = self.window.as_ptr();
        unsafe {
            if self.geometry != Some((width, height)) {
                if ANativeWindow_setBuffersGeometry(window, width as i32, height as i32, RGBA_8888)
                    != 0
                {
                    return false;
                }
                self.geometry = Some((width, height));
            }
            let mut buffer = WindowBuffer {
                width: 0,
                height: 0,
                stride: 0,
                format: 0,
                bits: ptr::null_mut(),
                reserved: [0; 6],
            };
            if ANativeWindow_lock(window, &mut buffer, ptr::null_mut()) != 0 {
                return false;
            }
            let fits = !buffer.bits.is_null()
                && buffer.stride >= buffer.width
                && buffer.width > 0
                && buffer.height > 0;
            if fits {
                let target_stride = buffer.stride as usize * 4;
                let rows = (height as usize).min(buffer.height as usize);
                let target =
                    std::slice::from_raw_parts_mut(buffer.bits.cast::<u8>(), target_stride * rows);
                let row_bytes = (width as usize).min(buffer.width as usize) * 4;
                copy_rows(
                    pixels,
                    width as usize * 4,
                    target,
                    target_stride,
                    row_bytes,
                    rows,
                );
            }
            ANativeWindow_unlockAndPost(window);
            fits
        }
    }
}

/// Copies `rows` rows of `row_bytes` bytes between buffers whose rows are these strides apart.
fn copy_rows(
    source: &[u8],
    source_stride: usize,
    target: &mut [u8],
    target_stride: usize,
    row_bytes: usize,
    rows: usize,
) {
    for (from, to) in source
        .chunks(source_stride)
        .zip(target.chunks_mut(target_stride))
        .take(rows)
    {
        to[..row_bytes].copy_from_slice(&from[..row_bytes]);
    }
}

impl Decoder for OnSurface {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        // Converted to RGBA in memory, then copied into the window's buffer.
        DecoderKind::new("openh264", false, Copies::new("surface", 0, 2, true))
    }

    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError> {
        self.software.configure(config)
    }

    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Picture>, DecodeError> {
        let Some((width, height, pixels)) = self.software.decode_pixels(unit, want, Order::Rgba)?
        else {
            return Ok(None);
        };
        let shown = self.present(width, height, &pixels);
        self.software.give_back(pixels);
        if !shown {
            tracing::debug!("the window did not take the picture");
            return Ok(None);
        }
        Ok(Some(Picture::Presented { width, height }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_software_codecs_are_not_hardware() {
        assert!(!hardware_codec("c2.android.avc.decoder"));
        assert!(!hardware_codec("OMX.google.h264.decoder"));
        assert!(
            !hardware_codec("c2.goldfish.h264.decoder"),
            "the emulator's codec"
        );
        assert!(hardware_codec("c2.qti.avc.decoder"));
        assert!(hardware_codec("OMX.Exynos.avc.dec"));
    }

    #[test]
    fn rows_are_copied_between_strides() {
        let source = [1, 2, 3, 4, 5, 6];
        let mut target = [0; 8];
        copy_rows(&source, 3, &mut target, 4, 2, 2);
        assert_eq!(target, [1, 2, 0, 0, 4, 5, 0, 0]);
    }
}
