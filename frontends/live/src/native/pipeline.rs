//! Decodes the live picture on its own thread, so reading the stream never waits on
//! decoding or drawing. Every part is decoded in order, since later pictures refer to
//! earlier ones, but only the newest picture is handed out and kept: a viewer that draws
//! less often than pictures arrive skips straight to the latest.

use crate::{stats::Stats, stream::Stream};
use kanto_contracts::browser::{
    BrowserStreamEvent, BrowserVideoPart, BrowserVideoScroll, BrowserVideoTiming,
};
use kanto_video::{Decoder, DecoderKind, Output, Picture};
use std::sync::{
    atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    mpsc, Arc, Mutex, MutexGuard, PoisonError,
};

/// Parts waiting to decode before the stream reader holds back; the runtime then gives
/// this viewer a gap and a new key picture, as for any viewer that falls behind.
pub const MAX_BACKLOG: usize = 30;
/// Shown pictures kept for the decoder to reuse.
const SPARE_PICTURES: usize = 3;

/// One picture ready to show, with what the stream said about it.
pub struct LiveFrame {
    pub picture: Picture,
    pub scroll: Option<BrowserVideoScroll>,
    pub timing: Option<BrowserVideoTiming>,
    /// On the pipeline's clock: when its part arrived and when it was decoded.
    pub received: u64,
    pub decoded: u64,
    /// Pictures decoded since the last one taken that will never be shown.
    pub skipped: u32,
}

enum Job {
    Part {
        part: BrowserVideoPart,
        data: String,
        show: bool,
        scroll: Option<BrowserVideoScroll>,
        timing: Option<BrowserVideoTiming>,
        received: u64,
    },
    Gap,
    /// Decode on the best decoder for this output from the next key picture.
    Reopen(Output),
}

type NativeStream = Stream<dyn Decoder<Picture = Picture> + Send>;

#[derive(Default)]
struct Slot {
    /// The newest decoded picture nobody has taken yet.
    frame: Mutex<Option<LiveFrame>>,
    /// Shown pictures given back, for the decoding thread to hand to its decoder.
    spare: Mutex<Vec<Picture>>,
    /// Jobs sent and not yet decoded, and how many of them are shown pictures.
    queued: AtomicUsize,
    queued_shown: AtomicUsize,
    /// Pictures skipped since the last one taken.
    skipped: AtomicU32,
    /// Pictures skipped and taken since the start.
    dropped: AtomicU64,
    shown: AtomicU64,
    /// The stream's own counts after its latest part.
    stats: Mutex<Stats>,
}

impl Slot {
    fn recycle(&self, picture: Picture) {
        // A picture still on the GPU only holds one of the decoder's surfaces: letting it
        // go hands that back at once.
        if !picture.reusable() {
            return;
        }
        let mut spare = lock(&self.spare);
        if spare.len() < SPARE_PICTURES {
            spare.push(picture);
        }
    }

    fn skip(&self) {
        self.skipped.fetch_add(1, Ordering::SeqCst);
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

/// Decodes on its own thread with [`kanto_video::open`]; newest picture wins.
pub struct Pipeline {
    jobs: mpsc::Sender<Job>,
    slot: Arc<Slot>,
    clock: fn() -> u64,
}

impl Pipeline {
    /// Starts the decoding thread with the best decoder this system has for `output`.
    /// `ready` runs on that thread when a picture lands in an empty slot; the viewer then
    /// takes it with [`Pipeline::take`]. `want_key` runs there too, at most every 500 ms,
    /// when the decoder needs a key picture it won't get by itself (a fallback, a broken
    /// unit): ask the runtime for one. `clock` stamps arrivals and decodes in microseconds.
    /// None when no decoder starts.
    pub fn start(
        output: Output,
        clock: fn() -> u64,
        ready: impl Fn() + Send + 'static,
        want_key: impl Fn() + Send + 'static,
    ) -> Option<Pipeline> {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let slot = Arc::new(Slot::default());
        let shared = slot.clone();
        let (started, confirm) = mpsc::channel();
        std::thread::Builder::new()
            .name("browser-video".into())
            .spawn(move || {
                let Some(decoder) = kanto_video::open(output) else {
                    let _ = started.send(false);
                    return;
                };
                let mut stream: NativeStream = Stream::new(decoder);
                *lock(&shared.stats) = stream.stats();
                let _ = started.send(true);
                decode_loop(&mut stream, &inbox, &shared, clock, &ready, &want_key);
            })
            .ok()?;
        confirm
            .recv()
            .ok()
            .filter(|started| *started)
            .map(|_| Self { jobs, slot, clock })
    }

    /// Queues a video part or a gap; other events return false. Never waits: base64
    /// decodes on the decoding thread.
    pub fn push(&self, event: BrowserStreamEvent) -> bool {
        match event {
            BrowserStreamEvent::Video {
                part,
                hidden,
                data,
                scroll,
                timing,
                ..
            } => {
                // A configuration is never a picture to show.
                let show = !hidden && part != BrowserVideoPart::Config;
                let job = Job::Part {
                    part,
                    data,
                    show,
                    scroll,
                    timing,
                    received: (self.clock)(),
                };
                self.send(job, show);
                true
            }
            // Parts were lost on the way: later pictures wait for the next key picture.
            BrowserStreamEvent::Gap { .. } => {
                self.send(Job::Gap, false);
                true
            }
            _ => false,
        }
    }

    fn send(&self, job: Job, show: bool) {
        self.slot.queued.fetch_add(1, Ordering::SeqCst);
        if show {
            self.slot.queued_shown.fetch_add(1, Ordering::SeqCst);
        }
        if self.jobs.send(job).is_err() {
            self.slot.queued.fetch_sub(1, Ordering::SeqCst);
            if show {
                self.slot.queued_shown.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    /// The newest picture, once.
    pub fn take(&self) -> Option<LiveFrame> {
        let mut frame = lock(&self.slot.frame).take()?;
        frame.skipped += self.slot.skipped.swap(0, Ordering::SeqCst);
        self.slot.shown.fetch_add(1, Ordering::SeqCst);
        Some(frame)
    }

    /// Gives a shown picture back, so its memory can hold a later one.
    pub fn recycle(&self, picture: Picture) {
        self.slot.recycle(picture);
    }

    /// Restarts decoding on the best decoder for `output`, from the next key picture (asked
    /// for through `want_key`), as when the window failed to draw pictures the way they
    /// come now; `why` is logged. The old decoder stays when no decoder starts for `output`.
    pub fn reopen(&self, output: Output, why: &str) {
        tracing::info!("the live picture's decoder restarts: {why}");
        self.send(Job::Reopen(output), false);
    }

    /// Parts queued and not yet decoded. The stream reader holds back at [`MAX_BACKLOG`].
    pub fn backlog(&self) -> usize {
        self.slot.queued.load(Ordering::SeqCst)
    }

    /// The decoder running now.
    pub fn decoder(&self) -> Option<DecoderKind> {
        lock(&self.slot.stats).decoder
    }

    pub fn stats(&self) -> Stats {
        let mut stats = *lock(&self.slot.stats);
        stats.shown = self.slot.shown.load(Ordering::SeqCst);
        stats.skipped += self.slot.dropped.load(Ordering::SeqCst);
        stats
    }
}

fn decode_loop(
    stream: &mut NativeStream,
    inbox: &mpsc::Receiver<Job>,
    slot: &Slot,
    clock: fn() -> u64,
    ready: &dyn Fn(),
    want_key: &dyn Fn(),
) {
    while let Ok(job) = inbox.recv() {
        let spare = std::mem::take(&mut *lock(&slot.spare));
        for picture in spare {
            stream.recycle(picture);
        }
        let (part, data, show, scroll, timing, received) = match job {
            Job::Part {
                part,
                data,
                show,
                scroll,
                timing,
                received,
            } => (part, data, show, scroll, timing, received),
            Job::Gap => {
                stream.gap();
                slot.queued.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            Job::Reopen(output) => {
                slot.queued.fetch_sub(1, Ordering::SeqCst);
                match kanto_video::open(output) {
                    Some(decoder) => {
                        let ask = stream.replace_decoder(decoder, clock());
                        *lock(&slot.stats) = stream.stats();
                        if ask {
                            want_key();
                        }
                    }
                    None => tracing::warn!(
                        "no decoder starts for the live picture's next way to the window; the current one stays"
                    ),
                }
                continue;
            }
        };
        // A shown picture with a newer one already waiting behind it is decoded, for the
        // pictures that refer to it, but never handed out or shown.
        let newer = show && slot.queued_shown.fetch_sub(1, Ordering::SeqCst) > 1;
        let step = stream.part(part, &data, show && !newer, clock());
        drop(data);
        slot.queued.fetch_sub(1, Ordering::SeqCst);
        if newer && step.decoded {
            slot.skip();
        }
        *lock(&slot.stats) = stream.stats();
        if step.want_key {
            want_key();
        }
        let Some(picture) = step.picture else {
            continue;
        };
        let frame = LiveFrame {
            picture,
            scroll,
            timing,
            received,
            decoded: clock(),
            skipped: 0,
        };
        let replaced = lock(&slot.frame).replace(frame);
        match replaced {
            // Nobody took it in time: the newer picture replaces it unseen.
            Some(old) => {
                slot.skip();
                stream.recycle(old.picture);
            }
            None => ready(),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn bgra(width: u32) -> Picture {
        Picture::Bgra {
            width,
            height: 1,
            pixels: vec![0; 4 * width as usize],
        }
    }

    fn frame(width: u32) -> LiveFrame {
        LiveFrame {
            picture: bgra(width),
            scroll: None,
            timing: None,
            received: 0,
            decoded: 0,
            skipped: 0,
        }
    }

    #[test]
    fn the_slot_keeps_only_the_newest_picture_and_counts_the_rest() {
        let slot = Slot::default();
        assert!(lock(&slot.frame).replace(frame(1)).is_none());
        let old = lock(&slot.frame).replace(frame(2));
        assert_eq!(old.map(|old| old.picture.size().0), Some(1));
        assert_eq!(
            lock(&slot.frame).take().map(|frame| frame.picture.size().0),
            Some(2)
        );
        for width in 0..5 {
            slot.recycle(bgra(width + 1));
        }
        assert_eq!(lock(&slot.spare).len(), SPARE_PICTURES);
        slot.skip();
        slot.skip();
        assert_eq!(slot.skipped.load(Ordering::SeqCst), 2);
        assert_eq!(slot.dropped.load(Ordering::SeqCst), 2);
    }

    fn clock() -> u64 {
        static START: std::sync::LazyLock<std::time::Instant> =
            std::sync::LazyLock::new(std::time::Instant::now);
        u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    fn video(part: BrowserVideoPart, data: &str) -> BrowserStreamEvent {
        BrowserStreamEvent::Video {
            width: 64,
            height: 64,
            part,
            hidden: false,
            data: data.into(),
            scroll: None,
            timing: None,
            encoder: None,
        }
    }

    #[test]
    fn a_stream_the_decoder_cannot_start_asks_for_a_key_picture_on_the_decoding_thread() {
        let (asked, wanted) = mpsc::channel();
        let pipeline = Pipeline::start(
            Output::Bgra,
            clock,
            || {},
            move || {
                let _ = asked.send(std::thread::current().name().map(str::to_owned));
            },
        )
        .expect("the software decoder starts");
        assert!(pipeline.decoder().is_some());
        // Not an avcC record: nothing can decode until the runtime starts the stream again.
        assert!(pipeline.push(video(BrowserVideoPart::Config, "AQID")));
        assert!(pipeline.push(video(BrowserVideoPart::Delta, "AAAAAQ==")));
        assert!(pipeline.push(BrowserStreamEvent::Gap { missed: 1 }));
        let thread = wanted.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(thread.as_deref(), Some("browser-video"));
        assert!(!pipeline.push(BrowserStreamEvent::Sound {
            data: String::new()
        }));
        // The parts drain without a picture; the request is not repeated within 500 ms.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while pipeline.backlog() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(pipeline.backlog(), 0);
        assert!(pipeline.take().is_none());
        let stats = pipeline.stats();
        assert_eq!((stats.received, stats.decoded, stats.shown), (2, 0, 0));
        assert_eq!((stats.skipped, stats.key_requests), (1, 1));
        assert!(wanted.try_recv().is_err());
    }
}
