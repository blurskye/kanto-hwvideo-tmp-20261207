//! VA-API's H.264 encoder through FFmpeg (h264_vaapi): low delay, no B-frames, one access
//! unit out for every picture in.

use super::{check_picture, Encoder, EncoderKind};
use crate::convert;
use crate::vaapi::{error, Device};
use ffmpeg_sys_next as ff;
use std::os::raw::c_int;
use std::ptr;

pub(super) struct Vaapi {
    _device: Device,
    /// The pool of GPU surfaces pictures are uploaded into.
    frames: *mut ff::AVBufferRef,
    codec: *mut ff::AVCodecContext,
    /// NV12 in memory, converted from BGRA here and then uploaded.
    upload: *mut ff::AVFrame,
    packet: *mut ff::AVPacket,
    size: (u32, u32),
    count: i64,
}

// Used by one thread at a time; FFmpeg's contexts allow that.
unsafe impl Send for Vaapi {}

impl Vaapi {
    pub(super) fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Self, String> {
        let device = Device::open()?;
        unsafe {
            let codec = ff::avcodec_find_encoder_by_name(c"h264_vaapi".as_ptr());
            if codec.is_null() {
                return Err("FFmpeg has no h264_vaapi encoder".into());
            }
            let encoder = Self {
                frames: ff::av_hwframe_ctx_alloc(device.context),
                _device: device,
                codec: ff::avcodec_alloc_context3(codec),
                upload: ff::av_frame_alloc(),
                packet: ff::av_packet_alloc(),
                size: (width, height),
                count: 0,
            };
            if encoder.frames.is_null()
                || encoder.codec.is_null()
                || encoder.upload.is_null()
                || encoder.packet.is_null()
            {
                return Err("out of memory for the VA-API encoder".into());
            }
            let pool = (*encoder.frames).data as *mut ff::AVHWFramesContext;
            (*pool).format = ff::AVPixelFormat::AV_PIX_FMT_VAAPI;
            (*pool).sw_format = ff::AVPixelFormat::AV_PIX_FMT_NV12;
            (*pool).width = width as c_int;
            (*pool).height = height as c_int;
            (*pool).initial_pool_size = 4;
            let status = ff::av_hwframe_ctx_init(encoder.frames);
            if status < 0 {
                return Err(format!(
                    "no VA-API surfaces for {width}x{height} ({})",
                    error(status)
                ));
            }
            let context = encoder.codec;
            (*context).width = width as c_int;
            (*context).height = height as c_int;
            (*context).time_base = ff::AVRational {
                num: 1,
                den: fps as c_int,
            };
            (*context).framerate = ff::AVRational {
                num: fps as c_int,
                den: 1,
            };
            (*context).pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_VAAPI;
            (*context).hw_frames_ctx = ff::av_buffer_ref(encoder.frames);
            (*context).bit_rate = i64::from(bitrate);
            (*context).rc_max_rate = i64::from(bitrate);
            // Two pictures' worth of buffer: the rate holds without delaying pictures.
            (*context).rc_buffer_size =
                (u64::from(bitrate) * 2 / u64::from(fps)).min(i32::MAX as u64) as c_int;
            (*context).gop_size = fps.saturating_mul(2).min(i32::MAX as u32) as c_int;
            (*context).max_b_frames = 0;
            // Main profile (77): what every decoder takes.
            (*context).profile = 77;
            ff::av_opt_set_int((*context).priv_data, c"async_depth".as_ptr(), 1, 0);
            let status = ff::avcodec_open2(context, codec, ptr::null_mut());
            if status < 0 {
                return Err(format!(
                    "the VA-API encoder did not open ({})",
                    error(status)
                ));
            }
            let upload = encoder.upload;
            (*upload).format = ff::AVPixelFormat::AV_PIX_FMT_NV12 as c_int;
            (*upload).width = width as c_int;
            (*upload).height = height as c_int;
            let status = ff::av_frame_get_buffer(upload, 0);
            if status < 0 {
                return Err(format!(
                    "no memory for the upload picture ({})",
                    error(status)
                ));
            }
            Ok(encoder)
        }
    }

    unsafe fn upload(&mut self, bgra: &[u8]) -> Result<*mut ff::AVFrame, String> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let upload = self.upload;
        let (y_stride, uv_stride) = (
            (*upload).linesize[0] as usize,
            (*upload).linesize[1] as usize,
        );
        let luma = std::slice::from_raw_parts_mut((*upload).data[0], y_stride * height);
        let chroma =
            std::slice::from_raw_parts_mut((*upload).data[1], uv_stride * height.div_ceil(2));
        convert::bgra_to_nv12(
            bgra,
            width * 4,
            (width, height),
            luma,
            y_stride,
            chroma,
            uv_stride,
        );
        let mut surface = ff::av_frame_alloc();
        if surface.is_null() {
            return Err("out of memory".into());
        }
        let mut status = ff::av_hwframe_get_buffer(self.frames, surface, 0);
        if status >= 0 {
            status = ff::av_hwframe_transfer_data(surface, upload, 0);
        }
        if status < 0 {
            ff::av_frame_free(&mut surface);
            return Err(format!(
                "the picture did not reach the GPU ({})",
                error(status)
            ));
        }
        Ok(surface)
    }
}

impl Encoder for Vaapi {
    fn kind(&self) -> EncoderKind {
        EncoderKind {
            name: "vaapi",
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
        unsafe {
            let mut surface = self.upload(bgra)?;
            (*surface).pts = self.count;
            if key {
                // An I picture asked for becomes an IDR picture with its parameter sets.
                (*surface).pict_type = ff::AVPictureType::AV_PICTURE_TYPE_I;
            }
            let status = ff::avcodec_send_frame(self.codec, surface);
            ff::av_frame_free(&mut surface);
            if status < 0 {
                return Err(format!(
                    "the encoder refused the picture ({})",
                    error(status)
                ));
            }
            self.count += 1;
            let mut out = Vec::new();
            loop {
                let status = ff::avcodec_receive_packet(self.codec, self.packet);
                if status == ff::AVERROR(libc::EAGAIN) || status == ff::AVERROR_EOF {
                    break;
                }
                if status < 0 {
                    return Err(format!("encoding failed ({})", error(status)));
                }
                let size = (*self.packet).size.max(0) as usize;
                if size > 0 {
                    out.extend_from_slice(std::slice::from_raw_parts((*self.packet).data, size));
                }
                ff::av_packet_unref(self.packet);
            }
            if out.is_empty() {
                return Err("the VA-API encoder held the picture back".into());
            }
            Ok(out)
        }
    }
}

impl Drop for Vaapi {
    fn drop(&mut self) {
        unsafe {
            ff::av_packet_free(&mut self.packet);
            ff::av_frame_free(&mut self.upload);
            ff::avcodec_free_context(&mut self.codec);
            ff::av_buffer_unref(&mut self.frames);
        }
    }
}
