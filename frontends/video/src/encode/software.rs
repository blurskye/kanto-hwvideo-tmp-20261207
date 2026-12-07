//! OpenH264's encoder: the last resort on every system.

use super::{check_picture, Encoder, EncoderKind};
use openh264::encoder::{
    BitRate, EncoderConfig, FrameRate, IntraFramePeriod, RateControlMode, UsageType,
};
use openh264::formats::{BgraSliceU8, YUVBuffer};
use openh264::OpenH264API;

pub(super) struct Software {
    encoder: openh264::encoder::Encoder,
    yuv: YUVBuffer,
    size: (u32, u32),
    started: bool,
}

impl Software {
    pub(super) fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> Option<Self> {
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bitrate))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(false)
            .intra_frame_period(IntraFramePeriod::from_num_frames(fps.saturating_mul(2)));
        let encoder =
            openh264::encoder::Encoder::with_api_config(OpenH264API::from_source(), config).ok()?;
        Some(Self {
            encoder,
            yuv: YUVBuffer::new(width as usize, height as usize),
            size: (width, height),
            started: false,
        })
    }
}

impl Encoder for Software {
    fn kind(&self) -> EncoderKind {
        EncoderKind {
            name: "openh264",
            hardware: false,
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
        let pixels = &bgra[..width as usize * height as usize * 4];
        self.yuv
            .read_bgra8(BgraSliceU8::new(pixels, (width as usize, height as usize)));
        // The first picture is a key picture anyway; before it the encoder is not set up.
        if key && self.started {
            self.encoder.force_intra_frame();
        }
        let stream = self
            .encoder
            .encode(&self.yuv)
            .map_err(|why| format!("OpenH264 did not encode the picture ({why})"))?;
        self.started = true;
        Ok(stream.to_vec())
    }
}
