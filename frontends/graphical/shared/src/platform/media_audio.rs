//! One foreground audio lease. No provider/domain authority, JS or eval.
use kanto_client::connection::ClientError;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
};

#[derive(Default)]
struct OwnerState {
    active: Option<Weak<AtomicBool>>,
    foreground: bool,
    generation: Arc<()>,
}
#[derive(Clone, Default)]
pub(crate) struct MediaOwner(Arc<Mutex<OwnerState>>);
impl MediaOwner {
    pub(crate) fn generation(&self) -> Result<Arc<()>, ClientError> {
        Ok(self
            .0
            .lock()
            .map_err(|_| ClientError::Incompatible)?
            .generation
            .clone())
    }
    pub(crate) fn claim(&self) -> Result<AudioLease, ClientError> {
        self.claim_at(&self.generation()?)
    }
    pub(crate) fn claim_at(&self, generation: &Arc<()>) -> Result<AudioLease, ClientError> {
        let mut active = self.0.lock().map_err(|_| ClientError::Incompatible)?;
        if !Arc::ptr_eq(&active.generation, generation) {
            return Err(ClientError::StaleContext);
        }
        // A stopped worker still owns its physical handle until cleanup completes.
        if !active.foreground || active.active.as_ref().and_then(Weak::upgrade).is_some() {
            return Err(ClientError::InvalidRequest);
        }
        let alive = Arc::new(AtomicBool::new(true));
        active.active = Some(Arc::downgrade(&alive));
        Ok(AudioLease { alive })
    }
    pub(crate) fn interrupt(&self) {
        if let Ok(mut active) = self.0.lock() {
            active.generation = Arc::new(());
            if let Some(alive) = active.active.as_ref().and_then(Weak::upgrade) {
                alive.store(false, Ordering::Release);
            }
        }
    }
    pub(crate) fn set_foreground(&self, foreground: bool) {
        if let Ok(mut active) = self.0.lock() {
            active.foreground = foreground;
            active.generation = Arc::new(());
            if !foreground {
                if let Some(alive) = active.active.as_ref().and_then(Weak::upgrade) {
                    alive.store(false, Ordering::Release)
                }
            }
        }
    }
}
/// Installed once in the app root. Never requests a media permission on mount.
pub(crate) fn foreground(owner: MediaOwner) {
    #[cfg(target_arch = "wasm32")]
    {
        use dioxus::prelude::*;
        let page_owner = owner.clone();
        // Window focus and page visibility decide the lease. The hook keeps the listeners
        // alive until this root unmounts, then removes them.
        let _page = use_hook(move || std::rc::Rc::new(web::PageForeground::attach(page_owner)));
    }
    dioxus::prelude::use_drop(move || owner.set_foreground(false));
}
pub(crate) struct AudioLease {
    alive: Arc<AtomicBool>,
}
impl AudioLease {
    pub(crate) fn active(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
    pub(crate) fn stop(&self) {
        self.alive.store(false, Ordering::Release);
    }
}
impl Drop for AudioLease {
    fn drop(&mut self) {
        self.stop();
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Device {
    pub id: String,
    pub label: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DevicePreferences {
    pub capture: Option<String>,
    pub playback: Option<String>,
}
pub(crate) fn wav(pcm16: &[u8], rate: u32) -> Result<Vec<u8>, ClientError> {
    if pcm16.len() % 2 != 0
        || pcm16.len() > 32 * 1024 * 1024
        || ![16000, 24000, 44100, 48000].contains(&rate)
    {
        return Err(ClientError::InvalidRequest);
    }
    let mut bytes = Vec::with_capacity(44 + pcm16.len());
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + pcm16.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(pcm16.len() as u32).to_le_bytes());
    bytes.extend_from_slice(pcm16);
    Ok(bytes)
}
/// Reads a PCM16 WAV back, so tests can check what `wav` writes.
#[cfg(test)]
fn wav_pcm(bytes: &[u8]) -> Result<(u32, std::ops::Range<usize>), ClientError> {
    if bytes.len() < 44
        || bytes.len() > 32 * 1024 * 1024
        || !bytes.starts_with(b"RIFF")
        || bytes.get(8..12) != Some(b"WAVE")
    {
        return Err(ClientError::InvalidRequest);
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if riff_size != bytes.len() - 8 {
        return Err(ClientError::InvalidRequest);
    }
    let mut offset = 12usize;
    let mut rate = None;
    let mut data = None;
    while offset < bytes.len() {
        let header = bytes
            .get(offset..offset + 8)
            .ok_or(ClientError::InvalidRequest)?;
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let start = offset + 8;
        let end = start
            .checked_add(size)
            .filter(|end| *end <= bytes.len())
            .ok_or(ClientError::InvalidRequest)?;
        offset = end
            .checked_add(size % 2)
            .filter(|padded| *padded <= bytes.len())
            .ok_or(ClientError::InvalidRequest)?;
        match &header[..4] {
            b"fmt " if rate.is_none() => {
                let fmt = &bytes[start..end];
                if fmt.len() < 16
                    || u16::from_le_bytes([fmt[0], fmt[1]]) != 1
                    || u16::from_le_bytes([fmt[2], fmt[3]]) != 1
                    || u16::from_le_bytes([fmt[14], fmt[15]]) != 16
                {
                    return Err(ClientError::Incompatible);
                }
                rate = Some(u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]));
            }
            b"data" if data.is_none() => data = Some(start..end),
            b"fmt " | b"data" => return Err(ClientError::InvalidRequest),
            _ => {}
        }
    }
    let rate = rate
        .filter(|r| [16000, 24000, 44100, 48000].contains(r))
        .ok_or(ClientError::Incompatible)?;
    let data = data
        .filter(|d| !d.is_empty() && d.len() % 2 == 0)
        .ok_or(ClientError::InvalidRequest)?;
    Ok((rate, data))
}
pub(crate) fn support_reason() -> &'static str {
    #[cfg(target_arch = "wasm32")]
    {
        return if web::output_supported() {
            "Can't play audio. Check your browser and speaker settings."
        } else {
            "This browser can't play call audio."
        };
    }
    #[allow(unreachable_code)]
    "Audio isn't available in this build."
}
#[cfg(target_arch = "wasm32")]
mod web;

pub(crate) fn device_selection_supported(capture: bool) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        return web::device_selection_supported(capture);
    }
    #[allow(unreachable_code)]
    {
        let _ = capture;
        false
    }
}

pub(crate) async fn devices(capture: bool) -> Result<Vec<Device>, ClientError> {
    #[cfg(target_arch = "wasm32")]
    {
        return web::devices(capture).await;
    }
    #[allow(unreachable_code)]
    {
        let _ = capture;
        Err(ClientError::Incompatible)
    }
}
/// Realtime call audio is mono PCM16 at 24 kHz. Browser capture resamples to this rate;
/// a 16 kHz clip is never relabelled as this format.
#[allow(dead_code)] // Read only by the browser capture worker.
pub(crate) const TURN_RATE: u32 = 24_000;

/// One push-to-talk clip. The caller sets `release` when the key is let go, and the clip
/// ends normally. A lease that stops first is a cancellation: an error, so nothing is sent.
pub(crate) async fn capture_turn(
    lease: AudioLease,
    device: Option<String>,
    max_seconds: u16,
    release: Arc<AtomicBool>,
) -> Result<Vec<u8>, ClientError> {
    if !(1..=300).contains(&max_seconds) || !lease.active() {
        return Err(ClientError::InvalidRequest);
    }
    #[cfg(target_arch = "wasm32")]
    {
        return web::capture_turn(lease, device, max_seconds, release).await;
    }
    #[allow(unreachable_code)]
    {
        let _ = (lease, device, max_seconds, release);
        Err(ClientError::Incompatible)
    }
}

/// Browser samples arrive as floats at the device rate. Output is always PCM16 at `TURN_RATE`.
#[allow(dead_code)] // Used only by the browser capture worker.
pub(crate) fn pcm16_turn_from_f32(samples: &[f32], input_hz: u32) -> Vec<u8> {
    let resampled = resample_linear(samples, input_hz, TURN_RATE);
    let mut pcm = Vec::with_capacity(resampled.len() * 2);
    for sample in resampled {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        pcm.extend_from_slice(&value.to_le_bytes());
    }
    pcm
}

/// Linear interpolation between neighbouring input samples. It has no anti-alias filter,
/// which is acceptable for speech at this rate. The output length is exact.
#[allow(dead_code)] // Used only by the browser capture worker.
fn resample_linear(input: &[f32], from_hz: u32, to_hz: u32) -> Vec<f32> {
    if input.is_empty() || from_hz == 0 || to_hz == 0 {
        return Vec::new();
    }
    if from_hz == to_hz {
        return input.to_vec();
    }
    let step = f64::from(from_hz) / f64::from(to_hz);
    let length = (input.len() as f64 / step).floor() as usize;
    let last = input.len() - 1;
    (0..length)
        .map(|n| {
            let position = n as f64 * step;
            let index = position.floor() as usize;
            let fraction = (position - index as f64) as f32;
            let current = input[index.min(last)];
            let next = input[(index + 1).min(last)];
            current + (next - current) * fraction
        })
        .collect()
}

/// Continuous remote-browser audio is interleaved signed 16-bit little-endian PCM at
/// 48 kHz stereo. Other formats are refused: stereo is never downmixed or read as mono.
const STREAM_RATE: u32 = 48_000;
const STREAM_CHANNELS: u16 = 2;
const FRAME_BYTES: usize = 4;
/// One output write is 10 ms, so a flush waits at most one write before the output sees it.
#[allow(dead_code)] // Read only by the browser output worker.
const STREAM_CHUNK_BYTES: usize = 1_920;
/// About 1.5 s of audio. A slow output loses its oldest audio and keeps the newest.
const JITTER_BYTES: usize = STREAM_RATE as usize * FRAME_BYTES * 3 / 2;

fn accepts_stream_format(sample_rate: u32, channels: u16) -> bool {
    sample_rate == STREAM_RATE && channels == STREAM_CHANNELS
}

/// Bounded FIFO shared by the UI and one output worker. It holds whole frames only.
#[derive(Default)]
struct PcmJitterQueue {
    bytes: VecDeque<u8>,
    /// Advances on every flush, so an output can tell that audio it read was dropped.
    #[allow(dead_code)] // Read only by the browser output worker.
    epoch: u64,
}

impl PcmJitterQueue {
    /// Returns how many bytes of older audio were discarded to make room.
    fn push(&mut self, pcm16le: &[u8]) -> Result<u64, ClientError> {
        if pcm16le.is_empty() || pcm16le.len() % FRAME_BYTES != 0 {
            return Err(ClientError::InvalidRequest);
        }
        // A chunk larger than the whole queue keeps only its newest audio.
        let (pcm16le, mut discarded) = match pcm16le.len().checked_sub(JITTER_BYTES) {
            Some(excess) => (&pcm16le[excess..], excess),
            None => (pcm16le, 0),
        };
        let overflow = (self.bytes.len() + pcm16le.len()).saturating_sub(JITTER_BYTES);
        // Trim whole frames so the audio that remains stays aligned to channel boundaries.
        let trim = overflow.div_ceil(FRAME_BYTES) * FRAME_BYTES;
        self.bytes.drain(..trim);
        discarded += trim;
        self.bytes.extend(pcm16le);
        Ok(discarded as u64)
    }

    fn clear(&mut self) {
        self.bytes.clear();
        self.epoch += 1;
    }
}

/// Removes the next output chunk and returns the epoch it was queued under.
#[allow(dead_code)] // Read only by the browser output worker.
fn next_chunk(queue: &Mutex<PcmJitterQueue>) -> Option<(u64, Vec<u8>)> {
    let mut queue = queue.lock().ok()?;
    let epoch = queue.epoch;
    let count = queue.bytes.len().min(STREAM_CHUNK_BYTES) / FRAME_BYTES * FRAME_BYTES;
    Some((epoch, queue.bytes.drain(..count).collect()))
}

#[allow(dead_code)] // Read only by the browser output worker.
fn queue_epoch(queue: &Mutex<PcmJitterQueue>) -> Option<u64> {
    Some(queue.lock().ok()?.epoch)
}

/// Continuous output exists only in the browser.
pub(crate) const fn pcm_stream_supported() -> bool {
    cfg!(target_arch = "wasm32")
}

/// One continuous output for remote browser audio. Its worker holds the foreground lease
/// until the device is released; `stop` or dropping this handle ends that work.
pub(crate) struct PcmPlayback {
    queue: Arc<Mutex<PcmJitterQueue>>,
    /// Weak on purpose: the worker's strong lease keeps the owner busy until the device is gone.
    alive: Weak<AtomicBool>,
}

impl PcmPlayback {
    /// Claims the foreground lease and starts output. Unsupported formats are refused
    /// before claiming, so a refused request never holds the output.
    pub(crate) async fn open(
        owner: &MediaOwner,
        device: Option<String>,
        sample_rate: u32,
        channels: u16,
    ) -> Result<PcmPlayback, ClientError> {
        if !accepts_stream_format(sample_rate, channels) || !pcm_stream_supported() {
            return Err(ClientError::Incompatible);
        }
        let lease = owner.claim()?;
        let alive = Arc::downgrade(&lease.alive);
        let queue = Arc::new(Mutex::new(PcmJitterQueue::default()));
        // This handle must exist across device opening: cancelling its waiter
        // after the worker's ready ACK still stops the physical output owner.
        let playback = PcmPlayback { queue, alive };
        start_output(lease, device, playback.queue.clone()).await?;
        Ok(playback)
    }

    /// Queues interleaved PCM16LE without blocking. Returns how many older bytes were dropped.
    pub(crate) fn push(&self, pcm16le: &[u8]) -> Result<u64, ClientError> {
        if !self.active() {
            return Err(ClientError::StaleContext);
        }
        self.queue
            .lock()
            .map_err(|_| ClientError::Incompatible)?
            .push(pcm16le)
    }

    /// Discards queued audio that the output has not read yet.
    pub(crate) fn flush(&self) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.clear();
        }
    }

    /// Bytes the jitter queue can take without dropping audio it already holds. Callers pace
    /// against this instead of relying on `push`, which drops the oldest audio when full.
    pub(crate) fn free_bytes(&self) -> usize {
        self.queue
            .lock()
            .map(|queue| JITTER_BYTES.saturating_sub(queue.bytes.len()))
            .unwrap_or(0)
    }

    /// False once the lease was interrupted, the output failed or `stop` ran.
    pub(crate) fn active(&self) -> bool {
        self.alive
            .upgrade()
            .is_some_and(|alive| alive.load(Ordering::Acquire))
    }

    /// Ends the output and drops queued audio. The worker releases the device and then the
    /// lease; calling this again is harmless.
    pub(crate) fn stop(&self) {
        if let Some(alive) = self.alive.upgrade() {
            alive.store(false, Ordering::Release);
        }
        self.flush();
    }
}

impl Drop for PcmPlayback {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_arch = "wasm32")]
async fn start_output(
    lease: AudioLease,
    device: Option<String>,
    queue: Arc<Mutex<PcmJitterQueue>>,
) -> Result<(), ClientError> {
    web::stream(lease, device, queue).await
}
#[cfg(not(target_arch = "wasm32"))]
async fn start_output(
    lease: AudioLease,
    device: Option<String>,
    queue: Arc<Mutex<PcmJitterQueue>>,
) -> Result<(), ClientError> {
    // No physical output exists on this build; `open` has already refused the request.
    let _ = (lease, device, queue);
    Err(ClientError::Incompatible)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_physical_owner_until_stopped_handle_is_dropped() {
        let owner = MediaOwner::default();
        assert!(owner.claim().is_err());
        owner.set_foreground(true);
        let lease = owner.claim().unwrap();
        assert!(owner.claim().is_err());
        owner.interrupt();
        assert!(!lease.active());
        assert!(owner.claim().is_err());
        drop(lease);
        assert!(owner.claim().is_ok());
    }
    #[test]
    fn background_cancels_and_cannot_reacquire_until_return_and_cleanup() {
        let owner = MediaOwner::default();
        owner.set_foreground(true);
        let lease = owner.claim().unwrap();
        owner.set_foreground(false);
        assert!(!lease.active());
        assert!(owner.claim().is_err());
        owner.set_foreground(true);
        assert!(owner.claim().is_err());
        drop(lease);
        assert!(owner.claim().is_ok());
    }
    #[test]
    fn stop_before_claim_and_foreground_aba_reject_pending_acquisition() {
        let owner = MediaOwner::default();
        owner.set_foreground(true);
        let before = owner.generation().unwrap();
        owner.interrupt();
        assert!(owner.claim_at(&before).is_err());
        let before = owner.generation().unwrap();
        owner.set_foreground(false);
        owner.set_foreground(true);
        assert!(owner.claim_at(&before).is_err());
        assert!(owner.claim().is_ok());
    }
    #[test]
    fn stream_accepts_only_48k_stereo() {
        assert!(accepts_stream_format(48_000, 2));
        assert!(!accepts_stream_format(48_000, 1));
        assert!(!accepts_stream_format(44_100, 2));
    }
    #[test]
    fn jitter_queue_refuses_partial_frames_and_drops_oldest_whole_frames() {
        let mut queue = PcmJitterQueue::default();
        assert!(queue.push(&[]).is_err());
        assert!(queue.push(&[1, 2, 3]).is_err());
        assert!(queue.push(&[1, 2]).is_err());
        assert_eq!(queue.push(&vec![1u8; JITTER_BYTES]).unwrap(), 0);
        assert_eq!(queue.push(&[2u8; 8]).unwrap(), 8);
        assert_eq!(queue.bytes.len(), JITTER_BYTES);
        assert!(queue.bytes.iter().rev().take(8).all(|byte| *byte == 2));
    }
    #[test]
    fn jitter_queue_keeps_only_the_newest_audio_of_an_oversized_chunk() {
        let mut queue = PcmJitterQueue::default();
        let mut chunk = vec![1u8; JITTER_BYTES];
        chunk.extend_from_slice(&[2u8; 8]);
        assert_eq!(queue.push(&chunk).unwrap(), 8);
        assert_eq!(queue.bytes.len(), JITTER_BYTES);
        assert!(queue.bytes.iter().rev().take(8).all(|byte| *byte == 2));
    }
    #[test]
    fn flush_discards_queued_audio_and_advances_the_epoch() {
        let queue = Mutex::new(PcmJitterQueue::default());
        queue.lock().unwrap().push(&[7u8; 16]).unwrap();
        queue.lock().unwrap().clear();
        assert_eq!(next_chunk(&queue), Some((1, Vec::new())));
    }
    #[test]
    fn output_chunks_are_whole_frames_no_larger_than_one_write() {
        let queue = Mutex::new(PcmJitterQueue::default());
        queue.lock().unwrap().push(&[3u8; 12]).unwrap();
        assert_eq!(next_chunk(&queue), Some((0, vec![3u8; 12])));
        queue
            .lock()
            .unwrap()
            .push(&vec![4u8; STREAM_CHUNK_BYTES + 4])
            .unwrap();
        assert_eq!(
            next_chunk(&queue).map(|(_, chunk)| chunk.len()),
            Some(STREAM_CHUNK_BYTES)
        );
    }
    #[test]
    fn turn_resampling_is_exact_for_integer_ratios_and_identity_otherwise() {
        let input = [0.0f32, 0.5, 1.0, -1.0];
        assert_eq!(resample_linear(&input, 48_000, 24_000), vec![0.0, 1.0]);
        assert_eq!(resample_linear(&input, 24_000, 24_000), input.to_vec());
        assert!(resample_linear(&[], 48_000, 24_000).is_empty());
    }
    #[test]
    fn turn_pcm_is_little_endian_pcm16_at_full_scale() {
        assert_eq!(
            pcm16_turn_from_f32(&[1.0, -1.0, 2.0], 24_000),
            vec![0xff, 0x7f, 0x01, 0x80, 0xff, 0x7f]
        );
    }
    #[test]
    fn pcm16_wav_roundtrip_is_exact_and_unknown_format_rejects() {
        let pcm = vec![0, 255, 2, 3];
        let bytes = wav(&pcm, 16000).unwrap();
        let (rate, output) = wav_pcm(&bytes).unwrap();
        assert_eq!(rate, 16000);
        assert_eq!(&bytes[output], pcm.as_slice());
        assert!(wav_pcm(b"fake audio").is_err());
        assert!(wav(&[1], 16000).is_err());
    }
    #[test]
    fn hostile_wav_chunk_length_and_stereo_are_rejected() {
        let mut bytes = wav(&[0, 1], 24000).unwrap();
        bytes[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(wav_pcm(&bytes).is_err());
        let mut bytes = wav(&[0, 1], 24000).unwrap();
        bytes[22] = 2;
        assert!(wav_pcm(&bytes).is_err());
    }
}
