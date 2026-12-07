//! Microphone clips for dictation on machines without a system recorder: Windows and macOS
//! capture through cpal. A clip is the same file the Linux recorders write: a 16 kHz, mono,
//! 16-bit WAV. Linux keeps its system recorders (PipeWire, PulseAudio, ALSA or SoX) because cpal
//! there needs the ALSA development library to build.
//!
//! [`Capture`] owns its audio stream on its own thread, so it can be moved to a blocking task to
//! finish. Dropping it stops listening and keeps nothing.

/// Samples per second in a clip.
pub const RATE: u32 = 16_000;
/// One second of the clip: 16 kHz of 2-byte samples.
pub const BYTES_PER_SECOND: usize = RATE as usize * 2;
/// A WAV file's header; a clip no longer than this holds no sound.
pub const WAV_HEADER: usize = 44;
/// Samples kept at most: a clip never grows past what dictation accepts.
pub const MAX_SAMPLES: usize =
    (kanto_contracts::media_settings::DICTATION_MAX_BYTES - WAV_HEADER) / 2;

/// A 16 kHz mono 16-bit WAV file holding `samples`.
pub fn wav(samples: &[i16]) -> Vec<u8> {
    let data = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX - 36);
    let mut file = Vec::with_capacity(WAV_HEADER + samples.len() * 2);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + data).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes()); // PCM
    file.extend_from_slice(&1u16.to_le_bytes()); // mono
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(RATE * 2).to_le_bytes());
    file.extend_from_slice(&2u16.to_le_bytes()); // bytes per frame
    file.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    file.extend_from_slice(b"data");
    file.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        file.extend_from_slice(&sample.to_le_bytes());
    }
    file
}

/// Turns the microphone's frames, at its own rate, into 16 kHz samples. Each sample is the mean
/// of the frames in its slice of time, which keeps speech clear without a filter; a microphone
/// slower than 16 kHz repeats its last sample.
pub struct Downsampler {
    /// Microphone frames per clip sample.
    step: f64,
    /// Frames seen so far, and where the current sample's slice ends.
    frames: u64,
    edge: f64,
    sum: f32,
    count: u32,
    last: i16,
    samples: Vec<i16>,
    limit: usize,
}

impl Downsampler {
    /// For a microphone giving `rate` frames a second, keeping at most `limit` samples.
    pub fn new(rate: u32, limit: usize) -> Self {
        let step = f64::from(rate.max(1)) / f64::from(RATE);
        Self {
            step,
            frames: 0,
            edge: step,
            sum: 0.0,
            count: 0,
            last: 0,
            samples: Vec::new(),
            limit,
        }
    }

    /// One frame, its channels already mixed to one value in -1.0..=1.0.
    pub fn push(&mut self, value: f32) {
        if self.samples.len() >= self.limit {
            return;
        }
        self.sum += if value.is_finite() { value } else { 0.0 };
        self.count += 1;
        self.frames += 1;
        while self.frames as f64 >= self.edge && self.samples.len() < self.limit {
            if self.count > 0 {
                let mean = (self.sum / self.count as f32).clamp(-1.0, 1.0);
                self.last = (mean * f32::from(i16::MAX)).round() as i16;
            }
            self.samples.push(self.last);
            self.sum = 0.0;
            self.count = 0;
            self.edge += self.step;
        }
    }

    pub fn into_samples(self) -> Vec<i16> {
        self.samples
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub use device::{available, Capture};

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod device {
    use super::{wav, Downsampler, MAX_SAMPLES};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{Sample, SampleFormat};
    use std::io::{Error, ErrorKind, Result};
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread::JoinHandle;

    /// Whether this machine has a microphone to listen to.
    pub fn available() -> bool {
        cpal::default_host().default_input_device().is_some()
    }

    /// A clip being recorded from the default microphone.
    pub struct Capture {
        stop: Option<mpsc::Sender<()>>,
        worker: Option<JoinHandle<Result<Vec<i16>>>>,
    }

    impl Capture {
        /// Start listening. Fails at once when there is no microphone or it cannot be opened.
        pub fn start() -> Result<Self> {
            let (ready, opened) = mpsc::channel();
            let (stop, stopped) = mpsc::channel();
            let worker = std::thread::Builder::new()
                .name("kanto-dictation".into())
                .spawn(move || listen(ready, stopped))?;
            match opened.recv() {
                Ok(Ok(())) => Ok(Self {
                    stop: Some(stop),
                    worker: Some(worker),
                }),
                Ok(Err(error)) => {
                    let _ = worker.join();
                    Err(error)
                }
                Err(_) => {
                    let _ = worker.join();
                    Err(Error::other("The microphone stopped before it started."))
                }
            }
        }

        /// Stop listening and return the clip as a 16 kHz mono 16-bit WAV file. This waits for
        /// the audio thread; run it off the UI thread.
        pub fn finish(mut self) -> Result<Vec<u8>> {
            self.stop.take();
            let worker = self
                .worker
                .take()
                .expect("a started capture has its thread");
            let samples = worker
                .join()
                .map_err(|_| Error::other("The microphone thread failed."))??;
            Ok(wav(&samples))
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            self.stop.take();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    /// The audio thread: open the microphone, report whether that worked, then keep the stream
    /// until told to stop (or the capture is dropped) and hand back what it heard.
    fn listen(ready: mpsc::Sender<Result<()>>, stop: mpsc::Receiver<()>) -> Result<Vec<i16>> {
        let sink = Arc::new(Mutex::new(Downsampler::new(16_000, MAX_SAMPLES)));
        let failure = Arc::new(Mutex::new(None::<String>));
        let stream = match open(&sink, &failure) {
            Ok(stream) => stream,
            Err(error) => {
                let _ = ready.send(Err(error));
                return Ok(Vec::new());
            }
        };
        if ready.send(Ok(())).is_err() {
            return Ok(Vec::new());
        }
        // A message or the sender going away both mean stop.
        let _ = stop.recv();
        drop(stream);
        let samples = std::mem::replace(
            &mut *sink
                .lock()
                .map_err(|_| Error::other("The microphone thread failed."))?,
            Downsampler::new(16_000, 0),
        )
        .into_samples();
        // A microphone unplugged partway still gives what it heard; one that gave nothing failed.
        if samples.is_empty() {
            if let Some(failure) = failure.lock().ok().and_then(|failure| failure.clone()) {
                return Err(Error::other(failure));
            }
        }
        Ok(samples)
    }

    fn open(
        sink: &Arc<Mutex<Downsampler>>,
        failure: &Arc<Mutex<Option<String>>>,
    ) -> Result<cpal::Stream> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "This machine has no microphone."))?;
        let supported = device.default_input_config().map_err(Error::other)?;
        let channels = usize::from(supported.channels().max(1));
        *sink
            .lock()
            .map_err(|_| Error::other("The microphone thread failed."))? =
            Downsampler::new(supported.sample_rate(), MAX_SAMPLES);
        let config = supported.config();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, channels, sink, failure),
            SampleFormat::F64 => build::<f64>(&device, config, channels, sink, failure),
            SampleFormat::I8 => build::<i8>(&device, config, channels, sink, failure),
            SampleFormat::I16 => build::<i16>(&device, config, channels, sink, failure),
            SampleFormat::I24 => build::<cpal::I24>(&device, config, channels, sink, failure),
            SampleFormat::I32 => build::<i32>(&device, config, channels, sink, failure),
            SampleFormat::U8 => build::<u8>(&device, config, channels, sink, failure),
            SampleFormat::U16 => build::<u16>(&device, config, channels, sink, failure),
            SampleFormat::U24 => build::<cpal::U24>(&device, config, channels, sink, failure),
            SampleFormat::U32 => build::<u32>(&device, config, channels, sink, failure),
            other => Err(Error::new(
                ErrorKind::Unsupported,
                format!("The microphone's {other:?} samples are not supported."),
            )),
        }?;
        stream.play().map_err(Error::other)?;
        Ok(stream)
    }

    fn build<T>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        channels: usize,
        sink: &Arc<Mutex<Downsampler>>,
        failure: &Arc<Mutex<Option<String>>>,
    ) -> Result<cpal::Stream>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let sink = Arc::clone(sink);
        let failure = Arc::clone(failure);
        device
            .build_input_stream(
                config,
                move |data: &[T], _: &cpal::InputCallbackInfo| {
                    let Ok(mut sink) = sink.lock() else {
                        return;
                    };
                    for frame in data.chunks(channels) {
                        let sum: f32 = frame.iter().map(|value| value.to_sample::<f32>()).sum();
                        sink.push(sum / frame.len() as f32);
                    }
                },
                move |error| {
                    if let Ok(mut failure) = failure.lock() {
                        failure.get_or_insert_with(|| error.to_string());
                    }
                },
                None,
            )
            .map_err(Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_a_16khz_mono_16bit_wav() {
        let file = wav(&[0, 1, -1, i16::MAX]);
        assert_eq!(file.len(), WAV_HEADER + 8);
        assert_eq!(&file[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(file[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(&file[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([file[22], file[23]]), 1);
        assert_eq!(u32::from_le_bytes(file[24..28].try_into().unwrap()), 16_000);
        assert_eq!(
            u32::from_le_bytes(file[28..32].try_into().unwrap()),
            BYTES_PER_SECOND as u32
        );
        assert_eq!(u16::from_le_bytes([file[34], file[35]]), 16);
        assert_eq!(&file[36..40], b"data");
        assert_eq!(u32::from_le_bytes(file[40..44].try_into().unwrap()), 8);
        assert_eq!(&file[44..], &[0, 0, 1, 0, 0xff, 0xff, 0xff, 0x7f]);
    }

    #[test]
    fn any_microphone_rate_becomes_16khz_samples() {
        for rate in [48_000, 44_100, 16_000, 8_000] {
            let mut sink = Downsampler::new(rate, usize::MAX);
            for _ in 0..rate {
                sink.push(0.5);
            }
            let samples = sink.into_samples();
            assert!(
                samples.len().abs_diff(16_000) <= 1,
                "{rate}: {}",
                samples.len()
            );
            assert!(samples.iter().all(|sample| *sample == 16_384), "{rate}");
        }
        // Three 48 kHz frames make one sample, their mean.
        let mut sink = Downsampler::new(48_000, usize::MAX);
        for value in [1.0, 0.0, -0.4, 2.0, f32::NAN, 2.0] {
            sink.push(value);
        }
        assert_eq!(
            sink.into_samples(),
            [(0.2f32 * 32767.0).round() as i16, i16::MAX]
        );
    }

    #[test]
    fn a_clip_stops_growing_at_its_limit() {
        let mut sink = Downsampler::new(16_000, 3);
        for _ in 0..10 {
            sink.push(-1.0);
        }
        assert_eq!(sink.into_samples(), [-i16::MAX; 3]);
    }
}
