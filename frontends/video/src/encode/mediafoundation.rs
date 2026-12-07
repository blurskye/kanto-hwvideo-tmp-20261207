//! The GPU's own H.264 encoder through Media Foundation (Windows): the first hardware
//! encoder MFT that takes NV12, in low-latency mode, without B-frames, one access unit
//! out for every picture in.

use super::{check_picture, Encoder, EncoderKind};
use crate::convert;
use crate::mediafoundation::{memory_sample, output_slot, sample_bytes, start, take_output};
use std::time::{Duration, Instant};
use windows::core::{Interface, GUID};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Media::MediaFoundation as mf;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;

/// How long one picture may take before the encoder counts as stuck.
const PATIENCE: Duration = Duration::from_secs(2);

pub(super) struct MediaFoundation {
    transform: mf::IMFTransform,
    /// Hardware encoders run on their own threads and say through events when they take a
    /// picture and when one is ready.
    events: Option<mf::IMFMediaEventGenerator>,
    codec: Option<mf::ICodecAPI>,
    streams: (u32, u32),
    /// The MFT hands out its own output samples; else one of this size is made per picture.
    output_size: Option<u32>,
    /// Input requests the encoder has made that no picture answered yet.
    wanted: u32,
    size: (u32, u32),
    nv12: Vec<u8>,
    step: i64,
    time: i64,
}

// Media Foundation's objects here live in the multithreaded apartment; the encoder is
// used by one thread at a time.
unsafe impl Send for MediaFoundation {}

impl MediaFoundation {
    pub(super) fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Self, String> {
        start()?;
        let (transform, name) = unsafe { hardware_transform()? };
        let mut encoder = Self {
            transform,
            events: None,
            codec: None,
            streams: (0, 0),
            output_size: None,
            wanted: 0,
            size: (width, height),
            nv12: vec![0; width as usize * height as usize * 3 / 2],
            step: 10_000_000 / i64::from(fps),
            time: 0,
        };
        let ready = unsafe { encoder.set_up(width, height, fps, bitrate) };
        ready.map_err(|why| format!("{name} did not start ({why})"))?;
        tracing::info!(encoder = %name, "Media Foundation encodes H.264 on the GPU");
        Ok(encoder)
    }

    unsafe fn set_up(
        &mut self,
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
    ) -> windows::core::Result<()> {
        let transform = self.transform.clone();
        let attributes = transform.GetAttributes()?;
        if attributes.GetUINT32(&mf::MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
            attributes.SetUINT32(&mf::MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            self.events = Some(transform.cast()?);
        }
        let _ = attributes.SetUINT32(&mf::MF_LOW_LATENCY, 1);
        let (mut input, mut output) = ([0u32], [0u32]);
        self.streams = match transform.GetStreamIDs(&mut input, &mut output) {
            Ok(()) => (input[0], output[0]),
            Err(why) if why.code() == E_NOTIMPL => (0, 0),
            Err(why) => return Err(why),
        };
        self.codec = transform.cast::<mf::ICodecAPI>().ok();
        if let Some(codec) = &self.codec {
            let gop = fps.saturating_mul(2);
            let settings: [(&GUID, VARIANT); 5] = [
                (&mf::CODECAPI_AVLowLatencyMode, VARIANT::from(true)),
                (
                    &mf::CODECAPI_AVEncCommonRateControlMode,
                    VARIANT::from(mf::eAVEncCommonRateControlMode_CBR.0 as u32),
                ),
                (&mf::CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bitrate)),
                (&mf::CODECAPI_AVEncMPVGOPSize, VARIANT::from(gop)),
                (
                    &mf::CODECAPI_AVEncMPVDefaultBPictureCount,
                    VARIANT::from(0u32),
                ),
            ];
            for (setting, value) in &settings {
                if let Err(why) = codec.SetValue(*setting, value) {
                    tracing::debug!("the encoder refused a setting ({why})");
                }
            }
        }
        let frame_size = (u64::from(width) << 32) | u64::from(height);
        let frame_rate = (u64::from(fps) << 32) | 1;
        let output_type = mf::MFCreateMediaType()?;
        output_type.SetGUID(&mf::MF_MT_MAJOR_TYPE, &mf::MFMediaType_Video)?;
        output_type.SetGUID(&mf::MF_MT_SUBTYPE, &mf::MFVideoFormat_H264)?;
        output_type.SetUINT32(&mf::MF_MT_AVG_BITRATE, bitrate)?;
        output_type.SetUINT64(&mf::MF_MT_FRAME_SIZE, frame_size)?;
        output_type.SetUINT64(&mf::MF_MT_FRAME_RATE, frame_rate)?;
        output_type.SetUINT64(&mf::MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
        output_type.SetUINT32(
            &mf::MF_MT_INTERLACE_MODE,
            mf::MFVideoInterlace_Progressive.0 as u32,
        )?;
        output_type.SetUINT32(
            &mf::MF_MT_MPEG2_PROFILE,
            mf::eAVEncH264VProfile_Main.0 as u32,
        )?;
        transform.SetOutputType(self.streams.1, &output_type, 0)?;
        let input_type = mf::MFCreateMediaType()?;
        input_type.SetGUID(&mf::MF_MT_MAJOR_TYPE, &mf::MFMediaType_Video)?;
        input_type.SetGUID(&mf::MF_MT_SUBTYPE, &mf::MFVideoFormat_NV12)?;
        input_type.SetUINT64(&mf::MF_MT_FRAME_SIZE, frame_size)?;
        input_type.SetUINT64(&mf::MF_MT_FRAME_RATE, frame_rate)?;
        input_type.SetUINT64(&mf::MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
        input_type.SetUINT32(
            &mf::MF_MT_INTERLACE_MODE,
            mf::MFVideoInterlace_Progressive.0 as u32,
        )?;
        transform.SetInputType(self.streams.0, &input_type, 0)?;
        let info = transform.GetOutputStreamInfo(self.streams.1)?;
        let provides = mf::MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
            | mf::MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32;
        if (info.dwFlags & provides) == 0 {
            self.output_size = Some(info.cbSize.max(width * height * 3 / 2));
        }
        transform.ProcessMessage(mf::MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(mf::MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(())
    }

    /// The next event the encoder sends, waiting until `deadline`.
    unsafe fn next_event(
        &self,
        events: &mf::IMFMediaEventGenerator,
        deadline: Instant,
    ) -> Result<u32, String> {
        loop {
            match events.GetEvent(mf::MF_EVENT_FLAG_NO_WAIT) {
                Ok(event) => return event.GetType().map_err(|why| why.to_string()),
                Err(why) if why.code() == mf::MF_E_NO_EVENTS_AVAILABLE => {
                    if Instant::now() >= deadline {
                        return Err("the encoder stopped answering".into());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(why) => return Err(format!("the encoder failed ({why})")),
            }
        }
    }

    /// One encoded picture from the output stream; None when the encoder has none yet.
    unsafe fn take(&mut self) -> Result<Option<Vec<u8>>, String> {
        loop {
            let provided = match self.output_size {
                Some(size) => Some(
                    memory_sample(&vec![0; size as usize], 0, 0).map_err(|why| why.to_string())?,
                ),
                None => None,
            };
            let mut slots = [output_slot(self.streams.1, provided)];
            let mut status = 0;
            let result = self.transform.ProcessOutput(0, &mut slots, &mut status);
            let sample = take_output(&mut slots[0]);
            match result {
                Ok(()) => {
                    let Some(sample) = sample else {
                        return Ok(None);
                    };
                    return sample_bytes(&sample)
                        .map(Some)
                        .map_err(|why| why.to_string());
                }
                Err(why) if why.code() == mf::MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(why) if why.code() == mf::MF_E_TRANSFORM_STREAM_CHANGE => {
                    // The encoder settled its output format: take it as offered.
                    let kind = self
                        .transform
                        .GetOutputAvailableType(self.streams.1, 0)
                        .map_err(|why| why.to_string())?;
                    self.transform
                        .SetOutputType(self.streams.1, &kind, 0)
                        .map_err(|why| why.to_string())?;
                }
                Err(why) => return Err(format!("the encoder gave nothing ({why})")),
            }
        }
    }

    /// The stream's parameter sets as the output type keeps them (Annex B).
    unsafe fn sequence_header(&self) -> Option<Vec<u8>> {
        let kind = self.transform.GetOutputCurrentType(self.streams.1).ok()?;
        let size = kind.GetBlobSize(&mf::MF_MT_MPEG_SEQUENCE_HEADER).ok()?;
        let mut header = vec![0; size as usize];
        kind.GetBlob(&mf::MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)
            .ok()?;
        Some(header)
    }

    unsafe fn encode_sample(&mut self, sample: &mf::IMFSample) -> Result<Vec<u8>, String> {
        let deadline = Instant::now() + PATIENCE;
        let Some(events) = self.events.clone() else {
            self.transform
                .ProcessInput(self.streams.0, sample, 0)
                .map_err(|why| format!("the encoder refused the picture ({why})"))?;
            return self
                .take()?
                .ok_or_else(|| "the encoder held the picture back".to_string());
        };
        let mut fed = false;
        loop {
            if !fed && self.wanted > 0 {
                self.transform
                    .ProcessInput(self.streams.0, sample, 0)
                    .map_err(|why| format!("the encoder refused the picture ({why})"))?;
                self.wanted -= 1;
                fed = true;
                continue;
            }
            let kind = self.next_event(&events, deadline)?;
            if kind == mf::METransformNeedInput.0 as u32 {
                self.wanted += 1;
            } else if kind == mf::METransformHaveOutput.0 as u32 {
                if let Some(unit) = self.take()? {
                    if fed {
                        return Ok(unit);
                    }
                    tracing::debug!("the encoder gave a picture before this one went in");
                }
            }
        }
    }
}

impl Encoder for MediaFoundation {
    fn kind(&self) -> EncoderKind {
        EncoderKind {
            name: "mediafoundation",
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
        let (wide, high) = (width as usize, height as usize);
        let (luma, chroma) = self.nv12.split_at_mut(wide * high);
        convert::bgra_to_nv12(bgra, wide * 4, (wide, high), luma, wide, chroma, wide);
        let sample =
            memory_sample(&self.nv12, self.time, self.step).map_err(|why| why.to_string())?;
        self.time += self.step;
        unsafe {
            if key {
                match &self.codec {
                    Some(codec) => {
                        if let Err(why) = codec
                            .SetValue(&mf::CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))
                        {
                            tracing::warn!("the encoder refused to make a key picture ({why})");
                        }
                    }
                    None => tracing::warn!("the encoder cannot be asked for a key picture"),
                }
            }
            let mut unit = self.encode_sample(&sample)?;
            if key && !has_parameter_sets(&unit) {
                if let Some(mut header) = self.sequence_header() {
                    header.append(&mut unit);
                    unit = header;
                }
            }
            Ok(unit)
        }
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(mf::MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self
                .transform
                .ProcessMessage(mf::MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(shutdown) = self.transform.cast::<mf::IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

/// The unit carries a sequence parameter set.
fn has_parameter_sets(unit: &[u8]) -> bool {
    crate::h264::annex_b_units(unit).any(|nal| nal[0] & 0x1f == 7)
}

/// The first hardware H.264 encoder MFT that takes NV12 and starts, with its name.
unsafe fn hardware_transform() -> Result<(mf::IMFTransform, String), String> {
    let input = mf::MFT_REGISTER_TYPE_INFO {
        guidMajorType: mf::MFMediaType_Video,
        guidSubtype: mf::MFVideoFormat_NV12,
    };
    let output = mf::MFT_REGISTER_TYPE_INFO {
        guidMajorType: mf::MFMediaType_Video,
        guidSubtype: mf::MFVideoFormat_H264,
    };
    let mut found = std::ptr::null_mut();
    let mut count = 0;
    mf::MFTEnumEx(
        mf::MFT_CATEGORY_VIDEO_ENCODER,
        mf::MFT_ENUM_FLAG_HARDWARE | mf::MFT_ENUM_FLAG_SORTANDFILTER,
        Some(&input),
        Some(&output),
        &mut found,
        &mut count,
    )
    .map_err(|why| format!("no hardware encoders listed ({why})"))?;
    if found.is_null() || count == 0 {
        return Err("no hardware H.264 encoder on this machine".into());
    }
    // Every entry is taken out (and so released) before the list itself is freed.
    let activates: Vec<mf::IMFActivate> = (0..count as usize)
        .filter_map(|index| found.add(index).read())
        .collect();
    CoTaskMemFree(Some(found as *const _));
    let mut failures = Vec::new();
    for activate in activates {
        let name = friendly_name(&activate);
        match activate.ActivateObject::<mf::IMFTransform>() {
            Ok(transform) => return Ok((transform, name)),
            Err(why) => failures.push(format!("{name}: {why}")),
        }
    }
    Err(format!(
        "no hardware H.264 encoder started ({})",
        failures.join("; ")
    ))
}

fn friendly_name(activate: &mf::IMFActivate) -> String {
    unsafe {
        let mut text = windows::core::PWSTR::null();
        let mut length = 0;
        if activate
            .GetAllocatedString(&mf::MFT_FRIENDLY_NAME_Attribute, &mut text, &mut length)
            .is_err()
        {
            return "a hardware encoder".into();
        }
        let name = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const _));
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_sets_are_found_in_annex_b_units() {
        assert!(has_parameter_sets(&[
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 4
        ]));
        assert!(!has_parameter_sets(&[0, 0, 0, 1, 0x65, 4]));
        assert!(!has_parameter_sets(&[]));
    }
}
