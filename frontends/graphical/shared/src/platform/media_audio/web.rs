//! Browser output through Rust `web_sys` AudioContext bindings. The bounded queue is
//! copied into context buffers that are scheduled on the context clock. No authored
//! JavaScript or eval.
use super::{
    next_chunk, pcm16_turn_from_f32, queue_epoch, AudioLease, MediaOwner, PcmJitterQueue,
    FRAME_BYTES, STREAM_CHANNELS, STREAM_RATE,
};
use futures_channel::oneshot;
use kanto_client::connection::ClientError;
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AudioBufferSourceNode, AudioContext, AudioContextState, AudioProcessingEvent,
    ConstrainDomStringParameters, Document, Event, MediaDeviceInfo, MediaDeviceKind, MediaStream,
    MediaStreamAudioSourceNode, MediaStreamConstraints, MediaStreamTrack, MediaTrackConstraints,
    ScriptProcessorNode, Window,
};

/// Buffers may be scheduled this far ahead of the context clock, so a flush can only cancel
/// this much audio that the browser has already been handed.
const LOOKAHEAD_SECONDS: f64 = 0.25;
/// Lead before audio that restarts after an underrun or a flush.
const START_LEAD_SECONDS: f64 = 0.05;
const POLL: Duration = Duration::from_millis(10);
/// A user gesture resumes the context within a few frames. Longer means the browser is
/// refusing or stalling output, so the open attempt fails instead of reporting playback.
const READY_TIMEOUT: Duration = Duration::from_secs(3);

fn media_devices() -> Result<web_sys::MediaDevices, ClientError> {
    web_sys::window()
        .ok_or(ClientError::Incompatible)?
        .navigator()
        .media_devices()
        .map_err(|_| ClientError::Incompatible)
}

fn audio_context_prototype() -> Option<JsValue> {
    let constructor = js_sys::Reflect::get(&js_sys::global(), &"AudioContext".into()).ok()?;
    if !constructor.is_function() {
        return None;
    }
    js_sys::Reflect::get(&constructor, &"prototype".into()).ok()
}

pub(super) fn output_supported() -> bool {
    audio_context_prototype().is_some()
}

pub(super) fn device_selection_supported(capture: bool) -> bool {
    if media_devices().is_err() {
        return false;
    }
    if capture {
        return true;
    }
    // This method isn't in the stable web-sys bindings. Check the actual
    // AudioContext prototype without creating or resuming a context.
    audio_context_prototype().is_some_and(|prototype| sink_setter(&prototype).is_ok())
}

fn sink_setter(context: &JsValue) -> Result<js_sys::Function, ClientError> {
    js_sys::Reflect::get(context, &"setSinkId".into())
        .and_then(|value| value.dyn_into())
        .map_err(|_| ClientError::Incompatible)
}

pub(super) async fn devices(capture: bool) -> Result<Vec<super::Device>, ClientError> {
    let promise = media_devices()?
        .enumerate_devices()
        .map_err(|_| ClientError::Incompatible)?;
    let listed = JsFuture::from(promise)
        .await
        .map_err(|_| ClientError::Forbidden)?;
    let kind = if capture {
        MediaDeviceKind::Audioinput
    } else {
        MediaDeviceKind::Audiooutput
    };
    let fallback = if capture { "Microphone" } else { "Speaker" };
    let mut devices = Vec::new();
    for raw in js_sys::Array::from(&listed).iter() {
        let Ok(device) = raw.dyn_into::<MediaDeviceInfo>() else {
            continue;
        };
        let id = device.device_id();
        if device.kind() != kind || id.is_empty() || id == "default" {
            continue;
        }
        let label = device.label();
        devices.push(super::Device {
            id,
            label: if label.is_empty() {
                format!("{fallback} {}", devices.len() + 1)
            } else {
                label
            },
        });
    }
    Ok(devices)
}

/// Creates the context and returns once the browser reads it as `running`. Call this from
/// the user's gesture. A refusal, a stall or a stopped lease is an error. The `running`
/// state is the only probe, so `Ok` does not prove that sound is audible.
pub(super) async fn stream(
    lease: AudioLease,
    device: Option<String>,
    queue: Arc<Mutex<PcmJitterQueue>>,
) -> Result<(), ClientError> {
    let context = AudioContext::new().map_err(|_| ClientError::Incompatible)?;
    let (ready, started) = oneshot::channel();
    // The worker owns the context even if the route drops the awaiting caller.
    wasm_bindgen_futures::spawn_local(run(lease, context, device, queue, ready));
    started.await.unwrap_or(Err(ClientError::Incompatible))
}

async fn select_output(
    context: &AudioContext,
    device: &str,
    lease: &AudioLease,
    deadline: f64,
) -> Result<(), ClientError> {
    let promise = sink_setter(context.as_ref())?
        .call1(context.as_ref(), &device.into())
        .map_err(|_| ClientError::Forbidden)?
        .dyn_into::<js_sys::Promise>()
        .map_err(|_| ClientError::Incompatible)?;
    let (settled, mut outcome) = oneshot::channel();
    // A late promise owns neither the context nor the lease.
    wasm_bindgen_futures::spawn_local(async move {
        let _ = settled.send(JsFuture::from(promise).await.is_ok());
    });
    loop {
        check_startup(lease, deadline)?;
        match outcome.try_recv().unwrap_or(Some(false)) {
            Some(true) => return Ok(()),
            Some(false) => return Err(ClientError::Forbidden),
            None => futures_timer::Delay::new(POLL).await,
        }
    }
}

fn startup_deadline() -> f64 {
    crate::platform::frame::now() + READY_TIMEOUT.as_secs_f64() * 1000.0
}

fn check_startup(lease: &AudioLease, deadline: f64) -> Result<(), ClientError> {
    if !lease.active() {
        return Err(ClientError::StaleContext);
    }
    if crate::platform::frame::now() >= deadline {
        return Err(ClientError::Forbidden);
    }
    Ok(())
}

/// Asks the browser to run the context. The promise is awaited in a detached task, so a
/// settlement that arrives after the worker has stopped never reaches a dropped callback.
/// A synchronous refusal counts as a refusal.
fn resume_context(context: &AudioContext) -> oneshot::Receiver<bool> {
    let (settled, outcome) = oneshot::channel();
    let promise = context.resume();
    wasm_bindgen_futures::spawn_local(async move {
        let accepted = match promise {
            Ok(promise) => JsFuture::from(promise).await.is_ok(),
            Err(_) => false,
        };
        let _ = settled.send(accepted);
    });
    outcome
}

/// Waits until the context reads `running`. A resolved promise alone is not enough. A
/// refusal, the timeout or a stopped lease end the wait with an error. The refusal and the
/// timeout both mean the browser withheld output.
async fn wait_until_running(
    context: &AudioContext,
    resumed: &mut oneshot::Receiver<bool>,
    lease: &AudioLease,
    deadline: f64,
) -> Result<(), ClientError> {
    let mut accepted = None;
    loop {
        check_startup(lease, deadline)?;
        if accepted.is_none() {
            // A sender that vanished without an answer counts as a refusal.
            accepted = resumed.try_recv().unwrap_or(Some(false));
        }
        if accepted == Some(false) {
            return Err(ClientError::Forbidden);
        }
        if context.state() == AudioContextState::Running {
            return Ok(());
        }
        futures_timer::Delay::new(POLL).await;
    }
}

/// Owns the context and the lease until the physical context has closed. The lease ends
/// only after `close` settles, so a new claim cannot overlap audio that is still stopping.
async fn run(
    lease: AudioLease,
    context: AudioContext,
    device: Option<String>,
    queue: Arc<Mutex<PcmJitterQueue>>,
    ready: oneshot::Sender<Result<(), ClientError>>,
) {
    let deadline = startup_deadline();
    let outcome = async {
        check_startup(&lease, deadline)?;
        if let Some(device) = device.filter(|id| id != "default") {
            select_output(&context, &device, &lease, deadline).await?;
        }
        let mut resumed = resume_context(&context);
        wait_until_running(&context, &mut resumed, &lease, deadline).await
    }
    .await;
    let running = outcome.is_ok();
    // A caller that already stopped waiting drops this answer; the output stays owned here.
    let _ = ready.send(outcome);
    if running {
        play(&lease, &context, &queue).await;
    }
    // Ends the flag first so the UI stops reporting playback, then waits for the device.
    lease.stop();
    if let Ok(closing) = context.close() {
        let _ = JsFuture::from(closing).await;
    }
}

/// Schedules queued audio ahead of the context clock until the lease ends or the context
/// stops running. A flush stops whatever is scheduled and restarts after a short lead.
async fn play(lease: &AudioLease, context: &AudioContext, queue: &Mutex<PcmJitterQueue>) {
    let mut schedule = Schedule::default();
    while lease.active() && context.state() == AudioContextState::Running {
        let now = context.current_time();
        schedule.sources.retain(|(end, _)| *end > now);
        let Some(epoch) = queue_epoch(queue) else {
            break;
        };
        if epoch != schedule.epoch {
            schedule.restart(epoch, now);
        }
        schedule.next_start = schedule.next_start.max(now + START_LEAD_SECONDS);
        if schedule.next_start - now > LOOKAHEAD_SECONDS {
            futures_timer::Delay::new(POLL).await;
            continue;
        }
        let Some((read, chunk)) = next_chunk(queue) else {
            break;
        };
        if read != schedule.epoch {
            // A flush landed between the two reads; this chunk is newer than the scheduled audio.
            schedule.restart(read, now);
        }
        if chunk.is_empty() {
            futures_timer::Delay::new(POLL).await;
            continue;
        }
        match schedule_buffer(context, &chunk, schedule.next_start) {
            Ok((end, source)) => {
                schedule.sources.push_back((end, source));
                schedule.next_start = end;
            }
            Err(_) => break,
        }
    }
    schedule.cancel();
}

/// Audio committed to the context clock, and where the next buffer starts.
#[derive(Default)]
struct Schedule {
    epoch: u64,
    next_start: f64,
    /// Each buffer's end time and source, so a flush can stop buffers not yet played.
    sources: VecDeque<(f64, AudioBufferSourceNode)>,
}

impl Schedule {
    /// Stops everything still scheduled; audio read under `epoch` starts after a short lead.
    fn restart(&mut self, epoch: u64, now: f64) {
        self.cancel();
        self.epoch = epoch;
        self.next_start = now + START_LEAD_SECONDS;
    }

    fn cancel(&mut self) {
        for (_, source) in self.sources.drain(..) {
            let _ = source.stop();
        }
    }
}

/// Copies one chunk of interleaved s16le stereo into a context buffer that starts at `when`.
/// Returns where the buffer ends and the source playing it, so a flush can stop it.
fn schedule_buffer(
    context: &AudioContext,
    chunk: &[u8],
    when: f64,
) -> Result<(f64, AudioBufferSourceNode), JsValue> {
    let frames = chunk.len() / FRAME_BYTES;
    let buffer = context.create_buffer(
        u32::from(STREAM_CHANNELS),
        frames as u32,
        STREAM_RATE as f32,
    )?;
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    for frame in chunk.chunks_exact(FRAME_BYTES) {
        left.push(f32::from(i16::from_le_bytes([frame[0], frame[1]])) / 32768.0);
        right.push(f32::from(i16::from_le_bytes([frame[2], frame[3]])) / 32768.0);
    }
    buffer.copy_to_channel(&left, 0)?;
    buffer.copy_to_channel(&right, 1)?;
    let source = context.create_buffer_source()?;
    source.set_buffer(Some(&buffer));
    source.connect_with_audio_node(&context.destination())?;
    source.start_with_when(when)?;
    Ok((when + frames as f64 / f64::from(STREAM_RATE), source))
}

/// One push-to-talk clip from the browser microphone. Samples are collected from a
/// ScriptProcessorNode through Rust bindings, with no authored worklet, and converted to
/// 24 kHz PCM16 on stop. The lease ends the clip as a cancellation: nothing is returned.
pub(super) async fn capture_turn(
    lease: AudioLease,
    device: Option<String>,
    max_seconds: u16,
    release: Arc<AtomicBool>,
) -> Result<Vec<u8>, ClientError> {
    let stream = user_media(lease.alive.clone(), device.as_deref()).await?;
    let mut device = CaptureDevice {
        lease: Some(lease),
        stream: Some(stream),
        context: None,
        processor: None,
        source: None,
        callback: None,
    };
    if !device.lease.as_ref().is_some_and(AudioLease::active) {
        return Err(ClientError::StaleContext);
    }
    let context = AudioContext::new().map_err(|_| ClientError::Incompatible)?;
    device.context = Some(context.clone());
    let rate = context.sample_rate() as u32;
    let budget = usize::from(max_seconds) * rate as usize;
    let samples = Rc::new(RefCell::new(Vec::<f32>::new()));
    let collected = samples.clone();
    let on_audio = Closure::wrap(Box::new(move |event: AudioProcessingEvent| {
        let Ok(input) = event.input_buffer() else {
            return;
        };
        let mut chunk = vec![0f32; input.length() as usize];
        if input.copy_from_channel(&mut chunk, 0).is_err() {
            return;
        }
        let mut collected = collected.borrow_mut();
        let room = budget.saturating_sub(collected.len());
        collected.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }) as Box<dyn FnMut(AudioProcessingEvent)>);
    let processor = context
        .create_script_processor_with_buffer_size_and_number_of_input_channels_and_number_of_output_channels(
            4096, 1, 1,
        )
        .map_err(|_| ClientError::Incompatible)?;
    device.processor = Some(processor.clone());
    device.callback = Some(on_audio);
    processor.set_onaudioprocess(Some(
        device.callback.as_ref().unwrap().as_ref().unchecked_ref(),
    ));
    let source = context
        .create_media_stream_source(&device.stream.as_ref().unwrap().stream)
        .map_err(|_| ClientError::Incompatible)?;
    device.source = Some(source.clone());
    source
        .connect_with_audio_node(&processor)
        .map_err(|_| ClientError::Incompatible)?;
    // The processor delivers input only while it is connected to an output.
    processor
        .connect_with_audio_node(&context.destination())
        .map_err(|_| ClientError::Incompatible)?;
    let mut resumed = resume_context(&context);
    let lease = device.lease.as_ref().unwrap();
    let deadline = startup_deadline();
    let outcome = match wait_until_running(&context, &mut resumed, lease, deadline).await {
        Ok(()) => listen(lease, &release, budget, &samples).await,
        Err(error) => Err(error),
    };
    device.close().await;
    outcome?;
    let collected = std::mem::take(&mut *samples.borrow_mut());
    Ok(pcm16_turn_from_f32(&collected, rate))
}

/// Acquired resources belong here immediately, before the next fallible setup
/// step. Drop detaches callbacks and stops tracks synchronously; the close task
/// keeps the physical lease until the context's close promise has settled.
struct CaptureDevice {
    lease: Option<AudioLease>,
    stream: Option<MicrophoneStream>,
    context: Option<AudioContext>,
    processor: Option<ScriptProcessorNode>,
    source: Option<MediaStreamAudioSourceNode>,
    callback: Option<Closure<dyn FnMut(AudioProcessingEvent)>>,
}
impl CaptureDevice {
    fn teardown(&mut self) -> oneshot::Receiver<()> {
        if let Some(processor) = self.processor.take() {
            processor.set_onaudioprocess(None);
            let _ = processor.disconnect();
        }
        if let Some(source) = self.source.take() {
            let _ = source.disconnect();
        }
        self.callback.take();
        drop(self.stream.take());
        let context = self.context.take();
        let lease = self.lease.take();
        if let Some(lease) = &lease {
            lease.stop();
        }
        let (done, finished) = oneshot::channel();
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(context) = context {
                if let Ok(closing) = context.close() {
                    let _ = JsFuture::from(closing).await;
                }
            }
            drop(lease);
            let _ = done.send(());
        });
        finished
    }
    async fn close(mut self) {
        let _ = self.teardown().await;
    }
}
impl Drop for CaptureDevice {
    fn drop(&mut self) {
        if self.lease.is_some() || self.stream.is_some() || self.context.is_some() {
            let _ = self.teardown();
        }
    }
}

/// Waits until the caller releases the key, the budget is full, or the lease stops.
async fn listen(
    lease: &AudioLease,
    release: &AtomicBool,
    budget: usize,
    samples: &RefCell<Vec<f32>>,
) -> Result<(), ClientError> {
    loop {
        if !lease.active() {
            return Err(ClientError::StaleContext);
        }
        if release.load(Ordering::Acquire) || samples.borrow().len() >= budget {
            return Ok(());
        }
        futures_timer::Delay::new(POLL).await;
    }
}

/// The microphone is requested from the press gesture. A refusal is reported as Forbidden.
async fn user_media(
    physical: Arc<AtomicBool>,
    device: Option<&str>,
) -> Result<MicrophoneStream, ClientError> {
    let devices = media_devices()?;
    let constraints = MediaStreamConstraints::new();
    if let Some(device) = device.filter(|id| *id != "default") {
        let track = MediaTrackConstraints::new();
        let wanted = ConstrainDomStringParameters::new();
        wanted.set_exact_str(device);
        track.set_device_id_constrain_dom_string_parameters(&wanted);
        constraints.set_audio_media_track_constraints(&track);
    } else {
        constraints.set_audio(&JsValue::TRUE);
    }
    let request = devices
        .get_user_media_with_constraints(&constraints)
        .map_err(|_| ClientError::Forbidden)?;
    // getUserMedia cannot be aborted. Its owner must observe a late grant
    // even if the caller/route is dropped, and stop that stream immediately.
    // Keep the physical claim while the permission request is pending too.
    let (ready, received) = oneshot::channel();
    wasm_bindgen_futures::spawn_local(async move {
        let outcome = JsFuture::from(request)
            .await
            .map_err(|_| ClientError::Forbidden)
            .and_then(|value| {
                value
                    .dyn_into::<MediaStream>()
                    .map_err(|_| ClientError::Incompatible)
            });
        let outcome = outcome.and_then(|stream| {
            let stream = MicrophoneStream {
                stream,
                _physical: physical.clone(),
            };
            if physical.load(Ordering::Acquire) {
                Ok(stream)
            } else {
                Err(ClientError::StaleContext)
            }
        });
        // A successful send only enqueues. The guard owns the tracks and claim
        // in the channel too, until the consumer installs it or drops it.
        let _ = ready.send(outcome);
        drop(physical);
    });
    received.await.unwrap_or(Err(ClientError::Incompatible))
}

/// Stops tracks even when an enqueued permission result is never consumed.
/// The physical claim travels with the stream, rather than its sender task.
struct MicrophoneStream {
    stream: MediaStream,
    _physical: Arc<AtomicBool>,
}
impl Drop for MicrophoneStream {
    fn drop(&mut self) {
        stop_tracks(&self.stream);
    }
}

fn stop_tracks(stream: &MediaStream) {
    let tracks = stream.get_tracks();
    for index in 0..tracks.length() {
        tracks
            .get(index)
            .unchecked_into::<MediaStreamTrack>()
            .stop();
    }
}

/// Browser foreground means the window has focus and the page is visible. The listeners
/// are removed when the root's hook drops this value.
pub(super) struct PageForeground {
    window: Window,
    document: Document,
    update: Closure<dyn FnMut(Event)>,
}

impl PageForeground {
    pub(super) fn attach(owner: MediaOwner) -> Option<Self> {
        let window = web_sys::window()?;
        let document = window.document()?;
        owner.set_foreground(page_is_foreground(&document));
        let watched = document.clone();
        let update = Closure::wrap(Box::new(move |_: Event| {
            owner.set_foreground(page_is_foreground(&watched));
        }) as Box<dyn FnMut(Event)>);
        let _ = window.add_event_listener_with_callback("focus", update.as_ref().unchecked_ref());
        let _ = window.add_event_listener_with_callback("blur", update.as_ref().unchecked_ref());
        let _ = document
            .add_event_listener_with_callback("visibilitychange", update.as_ref().unchecked_ref());
        Some(Self {
            window,
            document,
            update,
        })
    }
}

impl Drop for PageForeground {
    fn drop(&mut self) {
        let _ = self
            .window
            .remove_event_listener_with_callback("focus", self.update.as_ref().unchecked_ref());
        let _ = self
            .window
            .remove_event_listener_with_callback("blur", self.update.as_ref().unchecked_ref());
        let _ = self.document.remove_event_listener_with_callback(
            "visibilitychange",
            self.update.as_ref().unchecked_ref(),
        );
    }
}

fn page_is_foreground(document: &Document) -> bool {
    !document.hidden() && document.has_focus().unwrap_or(false)
}
