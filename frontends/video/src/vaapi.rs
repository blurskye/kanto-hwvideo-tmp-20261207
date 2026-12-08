//! VA-API through FFmpeg's hwaccel (Linux). Pictures stay on the GPU. A wanted one goes to
//! the window as dmabufs it samples in place when it can (`vaapi_dmabuf`), else it is read
//! out: as NV12 planes the window converts, or for BGRA output as BGRA when the driver
//! converts on the GPU (Mesa does, in vaGetImage), else as NV12 converted here.

use crate::vaapi_dmabuf::{node_id, Exporter};
use crate::{
    clip, convert, AccessUnit, Copies, DecodeError, Decoder, DecoderKind, NativeDecoder, Output,
    Picture, StreamConfig, WindowGpu, MAX_PIXELS,
};
use ffmpeg_sys_next as ff;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;

/// Picture buffers kept for reuse.
const SPARE: usize = 3;
/// Units in a row that fail before the decoder counts as broken.
const FAILURES: u32 = 3;
/// Pictures shared with the window that can be out of the decoder's surface pool at once
/// (see [`held_pictures`]); the pool grows by this many so decoding never runs out.
const HELD_PICTURES: c_int = held_pictures(1, 1, 1, 2);

/// Shared pictures that can each hold a surface at once: the one being handed from the
/// decoder to the pipeline, the one waiting in the pipeline's slot, the one the window
/// shows, and the window's draws the GPU may still be reading.
const fn held_pictures(handed_over: c_int, waiting: c_int, shown: c_int, drawing: c_int) -> c_int {
    handed_over + waiting + shown + drawing
}

pub(crate) fn open(output: &Output) -> Result<NativeDecoder, String> {
    let window = match output {
        Output::Native(window) => Some(window),
        Output::Bgra => None,
    };
    let mut decoder = Vaapi::new(window)?;
    clip::probe(&mut decoder)?;
    tracing::info!(
        device = %decoder.device.path.display(),
        path = decoder.kind().copies.path,
        "VA-API decodes H.264 here"
    );
    Ok(Box::new(decoder))
}

/// Probes only: decodes the probe picture and exports it as dmabufs the way the zero-copy
/// path does, taking any layout since there is no window to ask. Ok with the layout a
/// window's GPU must sample, or why the picture can't leave that way.
pub(crate) fn probe_zero_copy() -> Result<String, String> {
    let device = Device::open()?;
    let path = device.path.display().to_string();
    let exporter = Exporter::new(device.context, &device.path, None)?;
    let mut decoder = Vaapi::with(device, Mode::Dmabuf(exporter), false)?;
    match clip::probe_picture(&mut decoder)? {
        Picture::Dmabuf(picture) => Ok(format!(
            "dmabuf from {path}, luma modifier {:#x}, chroma modifier {:#x}",
            picture.planes[0].modifier, picture.planes[1].modifier
        )),
        _ => Err(decoder
            .export_failure
            .take()
            .unwrap_or_else(|| "the picture was read out".into())),
    }
}

/// A VA-API device on a GPU render node: `KANTO_VAAPI_DEVICE` when set, else the first.
pub(crate) struct Device {
    pub(crate) context: *mut ff::AVBufferRef,
    pub(crate) path: PathBuf,
}

// FFmpeg's VA-API device is only used from the thread that owns the decoder or encoder.
unsafe impl Send for Device {}

impl Device {
    pub(crate) fn open() -> Result<Self, String> {
        Self::open_on(None)
    }

    /// On the render node `window` names (major, minor) when there is one, so pictures
    /// can be shared with the window's GPU.
    pub(crate) fn open_on(window: Option<(u32, u32)>) -> Result<Self, String> {
        quiet_logs();
        let path = render_node(
            std::env::var("KANTO_VAAPI_DEVICE").ok(),
            render_nodes(),
            window,
        )
        .ok_or("no GPU render node (/dev/dri/renderD*)")?;
        let name = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| "the render node's path holds a NUL byte".to_string())?;
        let mut context = ptr::null_mut();
        let status = unsafe {
            ff::av_hwdevice_ctx_create(
                &mut context,
                ff::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
                name.as_ptr(),
                ptr::null_mut(),
                0,
            )
        };
        if status < 0 {
            return Err(format!(
                "VA-API did not open on {} ({})",
                path.display(),
                error(status)
            ));
        }
        Ok(Self { context, path })
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe { ff::av_buffer_unref(&mut self.context) };
    }
}

/// The render nodes in /dev/dri, in name order, with their (major, minor).
fn render_nodes() -> Vec<(PathBuf, Option<(u32, u32)>)> {
    let mut nodes: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("renderD"))
        })
        .collect();
    nodes.sort();
    nodes
        .into_iter()
        .map(|path| {
            let id = node_id(&path);
            (path, id)
        })
        .collect()
}

/// The node the setting names, else the window's, else the first one there is.
fn render_node(
    setting: Option<String>,
    nodes: Vec<(PathBuf, Option<(u32, u32)>)>,
    window: Option<(u32, u32)>,
) -> Option<PathBuf> {
    if let Some(path) = setting.filter(|path| !path.trim().is_empty()) {
        return Some(PathBuf::from(path.trim()));
    }
    let windows = window.and_then(|window| {
        nodes
            .iter()
            .find(|(_, id)| *id == Some(window))
            .map(|(path, _)| path.clone())
    });
    windows.or_else(|| nodes.into_iter().next().map(|(path, _)| path))
}

/// FFmpeg writes to stderr; only its errors are worth that.
fn quiet_logs() {
    static QUIET: std::sync::Once = std::sync::Once::new();
    QUIET.call_once(|| unsafe { ff::av_log_set_level(ff::AV_LOG_ERROR as c_int) });
}

/// FFmpeg's words for an error code.
pub(crate) fn error(status: c_int) -> String {
    let mut text = [0 as c_char; 128];
    unsafe {
        ff::av_strerror(status, text.as_mut_ptr(), text.len());
        CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
    }
}

/// Lets FFmpeg write into memory a Vec owns: freeing it is the Vec's job.
pub(crate) unsafe extern "C" fn keep(_opaque: *mut c_void, _data: *mut u8) {}

/// Where a wanted picture goes.
enum Mode {
    /// To the window as dmabufs, without a copy.
    Dmabuf(Exporter),
    /// Read out as NV12 planes the window converts on its GPU.
    Planes,
    /// Read out as BGRA.
    Bgra(Readout),
}

/// How a decoded picture leaves the GPU as BGRA.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Readout {
    /// Not tried yet: the first wanted picture tries BGRA.
    Untried,
    /// The driver converts to BGRA on the GPU.
    Bgra { opaque: bool },
    /// NV12 out, converted here.
    Nv12,
}

struct Vaapi {
    device: Device,
    codec: *mut ff::AVCodecContext,
    /// The picture just decoded, on the GPU.
    frame: *mut ff::AVFrame,
    /// A frame that points into our own memory for a readout.
    target: *mut ff::AVFrame,
    packet: *mut ff::AVPacket,
    headers: Vec<u8>,
    stream: Vec<u8>,
    nv12: Vec<u8>,
    spare: Vec<Vec<u8>>,
    mode: Mode,
    /// The window draws planes: where pictures go when sharing them fails.
    planes: bool,
    failures: u32,
    /// Why the last dmabuf export failed, for the probe.
    export_failure: Option<String>,
}

// The decoder is used by one thread at a time; FFmpeg's contexts allow that.
unsafe impl Send for Vaapi {}

impl Vaapi {
    fn new(window: Option<&WindowGpu>) -> Result<Self, String> {
        let dmabuf = window.and_then(|window| window.dmabuf.as_ref());
        let planes = window.is_some_and(|window| window.planes);
        let device = Device::open_on(dmabuf.and_then(|target| target.render_node))?;
        let mode =
            match dmabuf.map(|target| Exporter::new(device.context, &device.path, Some(target))) {
                Some(Ok(exporter)) => Mode::Dmabuf(exporter),
                Some(Err(why)) => {
                    tracing::info!("VA-API pictures can't be shared with the window ({why})");
                    readback(planes)
                }
                None => readback(planes),
            };
        Self::with(device, mode, planes)
    }

    /// A decoder on `device` that hands its pictures over as `mode` says.
    fn with(device: Device, mode: Mode, planes: bool) -> Result<Self, String> {
        unsafe {
            let codec = ff::avcodec_find_decoder(ff::AVCodecID::AV_CODEC_ID_H264);
            if codec.is_null() {
                return Err("FFmpeg has no H.264 decoder".into());
            }
            if !decodes_on_vaapi(codec) {
                return Err("FFmpeg's H.264 decoder was built without VA-API".into());
            }
            let decoder = Self {
                device,
                codec: ff::avcodec_alloc_context3(codec),
                frame: ff::av_frame_alloc(),
                target: ff::av_frame_alloc(),
                packet: ff::av_packet_alloc(),
                headers: Vec::new(),
                stream: Vec::new(),
                nv12: Vec::new(),
                spare: Vec::new(),
                mode,
                planes,
                failures: 0,
                export_failure: None,
            };
            if decoder.codec.is_null()
                || decoder.frame.is_null()
                || decoder.target.is_null()
                || decoder.packet.is_null()
            {
                return Err("out of memory for the H.264 decoder".into());
            }
            let context = decoder.codec;
            (*context).hw_device_ctx = ff::av_buffer_ref(decoder.device.context);
            (*context).get_format = Some(pick_vaapi);
            // Every picture comes out as soon as it is decoded: the stream never reorders.
            (*context).flags |= ff::AV_CODEC_FLAG_LOW_DELAY as c_int;
            (*context).hwaccel_flags |= ff::AV_HWACCEL_FLAG_IGNORE_LEVEL as c_int;
            (*context).thread_count = 1;
            if matches!(decoder.mode, Mode::Dmabuf(_)) {
                (*context).extra_hw_frames = HELD_PICTURES;
            }
            let status = ff::avcodec_open2(context, codec, ptr::null_mut());
            if status < 0 {
                return Err(format!(
                    "the H.264 decoder did not open ({})",
                    error(status)
                ));
            }
            Ok(decoder)
        }
    }

    /// Sends `self.stream` and takes what comes out.
    unsafe fn decode_stream(&mut self, want: bool) -> Result<Option<Picture>, Failure> {
        (*self.packet).data = self.stream.as_mut_ptr();
        (*self.packet).size = self.stream.len() as c_int;
        let status = ff::avcodec_send_packet(self.codec, self.packet);
        (*self.packet).data = ptr::null_mut();
        (*self.packet).size = 0;
        if status < 0 {
            return Err(Failure::Data(format!(
                "the unit was refused ({})",
                error(status)
            )));
        }
        let mut picture = None;
        loop {
            let status = ff::avcodec_receive_frame(self.codec, self.frame);
            if status == ff::AVERROR(libc::EAGAIN) || status == ff::AVERROR_EOF {
                break;
            }
            if status < 0 {
                return Err(Failure::Data(format!(
                    "decoding failed ({})",
                    error(status)
                )));
            }
            let read = self.read_frame(want);
            ff::av_frame_unref(self.frame);
            if let Some(new) = read? {
                if let Some(old) = picture.replace(new) {
                    self.recycle(old);
                }
            }
        }
        Ok(picture)
    }

    unsafe fn read_frame(&mut self, want: bool) -> Result<Option<Picture>, Failure> {
        let frame = self.frame;
        if (*frame).format != ff::AVPixelFormat::AV_PIX_FMT_VAAPI as c_int {
            return Err(Failure::Broken(
                "FFmpeg decoded on the CPU, not on VA-API".into(),
            ));
        }
        let (width, height) = ((*frame).width, (*frame).height);
        if !want || width <= 0 || height <= 0 || width as u64 * height as u64 > MAX_PIXELS {
            return Ok(None);
        }
        if let Mode::Dmabuf(exporter) = &mut self.mode {
            match exporter.export(frame, width as u32, height as u32) {
                Ok(picture) => return Ok(Some(Picture::Dmabuf(picture))),
                Err(why) => {
                    tracing::info!(
                        "VA-API pictures can't be shared with the window ({why}); reading them out from now on"
                    );
                    self.export_failure = Some(why);
                    self.mode = readback(self.planes);
                }
            }
        }
        let (width, height) = (width as usize, height as usize);
        let mut pixels = self.spare.pop().unwrap_or_default();
        if matches!(self.mode, Mode::Planes) {
            self.read_planes(&mut pixels, width, height)?;
            return Ok(Some(Picture::Planes {
                width: width as u32,
                height: height as u32,
                data: pixels,
            }));
        }
        pixels.resize(width * height * 4, 0);
        let readout = match self.mode {
            Mode::Bgra(readout) => readout,
            _ => Readout::Untried,
        };
        if readout != Readout::Nv12 {
            match self.read_bgra(&mut pixels, width, height) {
                Ok(()) => {
                    if readout == Readout::Untried {
                        self.mode = Mode::Bgra(self.first_bgra(&pixels, width, height)?);
                    }
                    if let Mode::Bgra(Readout::Bgra { opaque }) = self.mode {
                        if !opaque {
                            for pixel in pixels.as_chunks_mut::<4>().0 {
                                pixel[3] = 255;
                            }
                        }
                        return Ok(Some(bgra(width, height, pixels)));
                    }
                }
                Err(why) if readout == Readout::Untried => {
                    tracing::info!(
                        "VA-API reads pictures out as NV12 and converts them here ({why})"
                    );
                    self.mode = Mode::Bgra(Readout::Nv12);
                }
                Err(why) => return Err(Failure::Data(why)),
            }
        }
        self.read_nv12(&mut pixels, width, height)?;
        Ok(Some(bgra(width, height, pixels)))
    }

    /// Keeps the driver's BGRA conversion only when it gives the colours every decoder here
    /// gives (BT.601, see the crate docs), checked against the NV12 readout converted here:
    /// drivers pick their own colour matrix.
    unsafe fn first_bgra(
        &mut self,
        pixels: &[u8],
        width: usize,
        height: usize,
    ) -> Result<Readout, Failure> {
        let mut reference = vec![0; pixels.len()];
        self.read_nv12(&mut reference, width, height)?;
        if !same_colours(pixels, &reference) {
            tracing::info!(
                "VA-API's BGRA has other colours than BT.601; NV12 is converted here instead"
            );
            return Ok(Readout::Nv12);
        }
        let opaque = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 255);
        tracing::info!(opaque, "VA-API converts pictures to BGRA on the GPU");
        Ok(Readout::Bgra { opaque })
    }

    /// The driver converts on the GPU and FFmpeg copies the result straight into `pixels`.
    unsafe fn read_bgra(
        &mut self,
        pixels: &mut [u8],
        width: usize,
        height: usize,
    ) -> Result<(), String> {
        let target = self.target;
        let buffer = ff::av_buffer_create(
            pixels.as_mut_ptr(),
            pixels.len(),
            Some(keep),
            ptr::null_mut(),
            0,
        );
        if buffer.is_null() {
            return Err("out of memory".into());
        }
        (*target).buf[0] = buffer;
        (*target).data[0] = pixels.as_mut_ptr();
        (*target).linesize[0] = (width * 4) as c_int;
        (*target).format = ff::AVPixelFormat::AV_PIX_FMT_BGRA as c_int;
        (*target).width = width as c_int;
        (*target).height = height as c_int;
        let status = ff::av_hwframe_transfer_data(target, self.frame, 0);
        ff::av_frame_unref(target);
        if status < 0 {
            return Err(format!("no BGRA readout ({})", error(status)));
        }
        Ok(())
    }

    /// NV12 straight into `data`, laid out as [`crate::planes_len`] says: no conversion.
    unsafe fn read_planes(
        &mut self,
        data: &mut Vec<u8>,
        width: usize,
        height: usize,
    ) -> Result<(), Failure> {
        data.resize(crate::planes_len(width as u32, height as u32), 0);
        let luma_bytes = width * height;
        let base = data.as_mut_ptr();
        let target = self.target;
        let buffer = ff::av_buffer_create(base, data.len(), Some(keep), ptr::null_mut(), 0);
        if buffer.is_null() {
            return Err(Failure::Data("out of memory".into()));
        }
        (*target).buf[0] = buffer;
        (*target).data[0] = base;
        (*target).data[1] = base.add(luma_bytes);
        (*target).linesize[0] = width as c_int;
        (*target).linesize[1] = (width.div_ceil(2) * 2) as c_int;
        (*target).format = ff::AVPixelFormat::AV_PIX_FMT_NV12 as c_int;
        (*target).width = width as c_int;
        (*target).height = height as c_int;
        let status = ff::av_hwframe_transfer_data(target, self.frame, 0);
        ff::av_frame_unref(target);
        if status < 0 {
            return Err(Failure::Data(format!(
                "the picture did not leave the GPU ({})",
                error(status)
            )));
        }
        Ok(())
    }

    /// NV12 into our own buffer, then BGRA here.
    unsafe fn read_nv12(
        &mut self,
        pixels: &mut [u8],
        width: usize,
        height: usize,
    ) -> Result<(), Failure> {
        let stride = width.div_ceil(2) * 2;
        let luma_bytes = stride * height;
        self.nv12
            .resize(luma_bytes + stride * height.div_ceil(2), 0);
        let base = self.nv12.as_mut_ptr();
        let target = self.target;
        let buffer = ff::av_buffer_create(base, self.nv12.len(), Some(keep), ptr::null_mut(), 0);
        if buffer.is_null() {
            return Err(Failure::Data("out of memory".into()));
        }
        (*target).buf[0] = buffer;
        (*target).data[0] = base;
        (*target).data[1] = base.add(luma_bytes);
        (*target).linesize[0] = stride as c_int;
        (*target).linesize[1] = stride as c_int;
        (*target).format = ff::AVPixelFormat::AV_PIX_FMT_NV12 as c_int;
        (*target).width = width as c_int;
        (*target).height = height as c_int;
        let status = ff::av_hwframe_transfer_data(target, self.frame, 0);
        ff::av_frame_unref(target);
        if status < 0 {
            return Err(Failure::Data(format!(
                "the picture did not leave the GPU ({})",
                error(status)
            )));
        }
        let (luma, chroma) = self.nv12.split_at(luma_bytes);
        convert::nv12_to_bgra(luma, stride, chroma, stride, (width, height), pixels);
        Ok(())
    }
}

/// Below this a BGRA picture is not the BT.601 one: another matrix or range gives about
/// 26 dB on the probe picture, two BT.601 conversions differ far less.
const SAME_COLOURS_DB: f64 = 30.0;

/// Whether two BGRA pictures show the same colours, alpha aside.
fn same_colours(one: &[u8], other: &[u8]) -> bool {
    let mut squares = 0u64;
    let mut samples = 0u64;
    for (a, b) in one.as_chunks::<4>().0.iter().zip(other.as_chunks::<4>().0) {
        for channel in 0..3 {
            let difference = u64::from(a[channel].abs_diff(b[channel]));
            squares += difference * difference;
        }
        samples += 3;
    }
    if squares == 0 {
        return true;
    }
    let mean = squares as f64 / samples as f64;
    10.0 * (255.0 * 255.0 / mean).log10() >= SAME_COLOURS_DB
}

/// Where pictures go once they can't be shared: planes when the window draws them.
fn readback(planes: bool) -> Mode {
    if planes {
        Mode::Planes
    } else {
        Mode::Bgra(Readout::Untried)
    }
}

fn bgra(width: usize, height: usize, pixels: Vec<u8>) -> Picture {
    Picture::Bgra {
        width: width as u32,
        height: height as u32,
        pixels,
    }
}

enum Failure {
    /// This unit failed; a key picture may help.
    Data(String),
    /// VA-API is not decoding at all.
    Broken(String),
}

/// FFmpeg's H.264 decoder lists VA-API among its hardware configurations.
unsafe fn decodes_on_vaapi(codec: *const ff::AVCodec) -> bool {
    let mut index = 0;
    loop {
        let config = ff::avcodec_get_hw_config(codec, index);
        if config.is_null() {
            return false;
        }
        if (*config).device_type == ff::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI
            && (*config).pix_fmt == ff::AVPixelFormat::AV_PIX_FMT_VAAPI
        {
            return true;
        }
        index += 1;
    }
}

/// Takes VA-API and nothing else: a software format would decode on the CPU while still
/// looking like VA-API, so without VA-API the stream fails and the fallback takes over.
unsafe extern "C" fn pick_vaapi(
    _context: *mut ff::AVCodecContext,
    formats: *const ff::AVPixelFormat,
) -> ff::AVPixelFormat {
    let mut at = formats;
    while *at != ff::AVPixelFormat::AV_PIX_FMT_NONE {
        if *at == ff::AVPixelFormat::AV_PIX_FMT_VAAPI {
            return *at;
        }
        at = at.add(1);
    }
    ff::AVPixelFormat::AV_PIX_FMT_NONE
}

impl Decoder for Vaapi {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        let copies = match self.mode {
            Mode::Dmabuf(_) => Copies::DMABUF,
            Mode::Planes => Copies::PLANES,
            // The driver converts on the GPU; the BGRA picture is read out and uploaded.
            Mode::Bgra(Readout::Untried | Readout::Bgra { .. }) => Copies::new("bgra", 1, 2, false),
            // NV12 read out, converted here, uploaded.
            Mode::Bgra(Readout::Nv12) => Copies::new("bgra", 0, 2, true),
        };
        DecoderKind::new("vaapi", true, copies)
    }

    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError> {
        self.headers = config.annex_b_headers();
        // The next unit is a key picture: nothing before it is needed.
        unsafe { ff::avcodec_flush_buffers(self.codec) };
        Ok(())
    }

    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Picture>, DecodeError> {
        self.stream.clear();
        if unit.key {
            self.stream.extend_from_slice(&self.headers);
        }
        unit.annex_b(&mut self.stream).ok_or(DecodeError::NeedKey)?;
        match unsafe { self.decode_stream(want) } {
            Ok(picture) => {
                self.failures = 0;
                Ok(picture)
            }
            Err(Failure::Broken(why)) => Err(DecodeError::Broken(why)),
            Err(Failure::Data(why)) => {
                self.failures += 1;
                if self.failures >= FAILURES {
                    return Err(DecodeError::Broken(why));
                }
                tracing::debug!("VA-API unit failed ({why})");
                Err(DecodeError::NeedKey)
            }
        }
    }

    fn recycle(&mut self, picture: Picture) {
        // A shared picture just lets its surface go.
        if let Picture::Bgra { pixels, .. } | Picture::Planes { data: pixels, .. } = picture {
            if self.spare.len() < SPARE && pixels.capacity() > 0 {
                self.spare.push(pixels);
            }
        }
    }
}

impl Drop for Vaapi {
    fn drop(&mut self) {
        unsafe {
            ff::av_packet_free(&mut self.packet);
            ff::av_frame_free(&mut self.target);
            ff::av_frame_free(&mut self.frame);
            ff::avcodec_free_context(&mut self.codec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_counts_as_the_same_picture_only_with_the_same_colours() {
        let picture: Vec<u8> = (0..64 * 64)
            .flat_map(|index| [(index % 256) as u8, (index / 16 % 256) as u8, 200, 255])
            .collect();
        assert!(same_colours(&picture, &picture));
        let rounded: Vec<u8> = picture
            .iter()
            .map(|value| value.saturating_add(1))
            .collect();
        assert!(
            same_colours(&picture, &rounded),
            "one level off is the same"
        );
        let other_alpha: Vec<u8> = picture
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 0])
            .collect();
        assert!(
            same_colours(&picture, &other_alpha),
            "alpha is not a colour"
        );
        let other_green: Vec<u8> = picture
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1].saturating_sub(20), pixel[2], pixel[3]])
            .collect();
        assert!(!same_colours(&picture, &other_green), "green 20 levels off");
    }

    #[test]
    fn the_setting_names_the_render_node_else_the_window_s_else_the_first_one_found() {
        let first = PathBuf::from("/dev/dri/renderD128");
        let second = PathBuf::from("/dev/dri/renderD129");
        let nodes = vec![
            (first.clone(), Some((226, 128))),
            (second.clone(), Some((226, 129))),
        ];
        assert_eq!(render_node(None, nodes.clone(), None), Some(first.clone()));
        assert_eq!(
            render_node(Some(" /dev/dri/renderD129 ".into()), nodes.clone(), None),
            Some(second.clone())
        );
        assert_eq!(
            render_node(Some(String::new()), nodes.clone(), None),
            Some(first.clone())
        );
        assert_eq!(
            render_node(None, nodes.clone(), Some((226, 129))),
            Some(second.clone()),
            "the window's GPU"
        );
        assert_eq!(
            render_node(
                Some("/dev/dri/renderD128".into()),
                nodes.clone(),
                Some((226, 129))
            ),
            Some(first.clone()),
            "the setting wins"
        );
        assert_eq!(
            render_node(None, nodes.clone(), Some((226, 130))),
            Some(first),
            "a window GPU that is not here"
        );
        assert_eq!(render_node(None, Vec::new(), None), None);
    }

    #[test]
    fn the_surface_pool_grows_by_every_picture_that_can_be_held_at_once() {
        assert_eq!(held_pictures(1, 1, 1, 2), 5);
        assert_eq!(HELD_PICTURES, 5);
    }
}
