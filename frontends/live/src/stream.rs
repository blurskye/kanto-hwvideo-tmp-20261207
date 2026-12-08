//! What a viewer does with each part of the live picture, whatever decodes it: the stream
//! starts with its configuration, then key and delta pictures. A delta refers to the
//! pictures before it, so after a gap or a decoding failure nothing decodes until the next
//! key picture. The runtime sends one by itself after a configuration and after a gap;
//! when the decoder loses its place otherwise (a broken unit, the video hardware handing
//! over to software), the viewer asks for one, at most every [`KEY_REQUEST_INTERVAL`].

use crate::stats::Stats;
use base64::{engine::general_purpose::STANDARD, Engine};
use kanto_contracts::browser::BrowserVideoPart;
use kanto_video::{AccessUnit, Decoder, StreamConfig};

/// The least time between two requests for a key picture, in microseconds.
pub const KEY_REQUEST_INTERVAL: u64 = 500_000;

/// What one part did.
#[derive(Debug, PartialEq)]
pub struct Step<P> {
    /// The picture to show, when one was wanted and the decoder had it now.
    pub picture: Option<P>,
    /// The decoder took the picture. An asynchronous decoder hands it over later.
    pub decoded: bool,
    /// Ask the runtime for a key picture now.
    pub want_key: bool,
}

impl<P> Step<P> {
    fn nothing(want_key: bool) -> Self {
        Self {
            picture: None,
            decoded: false,
            want_key,
        }
    }
}

/// One viewer's live picture stream and the decoder it runs on.
pub struct Stream<D: Decoder + ?Sized> {
    decoder: Box<D>,
    /// The latest configuration the decoder took, for a decoder that replaces it.
    config: Option<StreamConfig>,
    /// From the latest configuration; None before one, or when it was not usable.
    length_size: Option<usize>,
    /// A key picture decoded since the configuration, a gap or a failure.
    keyed: bool,
    /// The decoder lost its place and a key picture was asked for.
    waiting: bool,
    /// When a key picture was last asked for, on the caller's clock.
    asked: Option<u64>,
    stats: Stats,
}

impl<D: Decoder + ?Sized> Stream<D> {
    pub fn new(decoder: Box<D>) -> Self {
        let stats = Stats {
            decoder: Some(decoder.kind()),
            ..Stats::default()
        };
        Self {
            decoder,
            config: None,
            length_size: None,
            keyed: false,
            waiting: false,
            asked: None,
            stats,
        }
    }

    /// One part as the stream event carries it, in base64. `want`: the picture is to be
    /// shown, so the decoder hands it out. `now`: the caller's clock in microseconds.
    pub fn part(
        &mut self,
        part: BrowserVideoPart,
        data: &str,
        want: bool,
        now: u64,
    ) -> Step<D::Picture> {
        match STANDARD.decode(data) {
            Ok(bytes) => self.part_bytes(part, &bytes, want, now),
            Err(_) => {
                self.stats.received += 1;
                if part == BrowserVideoPart::Config {
                    self.length_size = None;
                }
                self.stats.skipped += u64::from(part != BrowserVideoPart::Config);
                Step::nothing(self.lost(now))
            }
        }
    }

    /// One part's bytes: an avcC record or a length-prefixed access unit.
    pub fn part_bytes(
        &mut self,
        part: BrowserVideoPart,
        data: &[u8],
        want: bool,
        now: u64,
    ) -> Step<D::Picture> {
        self.stats.received += 1;
        match part {
            BrowserVideoPart::Config => self.configure(data, now),
            BrowserVideoPart::Key => self.picture(true, data, want, now),
            BrowserVideoPart::Delta => self.picture(false, data, want, now),
        }
    }

    fn configure(&mut self, data: &[u8], now: u64) -> Step<D::Picture> {
        self.keyed = false;
        let configured = match StreamConfig::from_avcc(data) {
            Some(config) => match self.decoder.configure(&config) {
                Ok(()) => {
                    let length_size = config.length_size;
                    self.config = Some(config);
                    Some(length_size)
                }
                Err(error) => {
                    tracing::warn!(%error, "the live picture's configuration was refused");
                    self.config = None;
                    None
                }
            },
            None => {
                tracing::warn!("the live picture's configuration is not an avcC record");
                None
            }
        };
        self.note_kind();
        self.length_size = configured;
        if configured.is_some() {
            Step::nothing(false)
        } else {
            Step::nothing(self.lost(now))
        }
    }

    fn picture(&mut self, key: bool, data: &[u8], want: bool, now: u64) -> Step<D::Picture> {
        let Some(length_size) = self.length_size.filter(|_| key || self.keyed) else {
            self.stats.skipped += 1;
            // Asked already: ask again once the last request is old, in case it was lost.
            let want_key = self.waiting && self.ask(now);
            return Step::nothing(want_key);
        };
        let unit = AccessUnit {
            key,
            data,
            length_size,
        };
        let decoded = self.decoder.decode(&unit, want);
        self.note_kind();
        match decoded {
            Ok(picture) => {
                if key {
                    self.keyed = true;
                    self.waiting = false;
                }
                self.stats.decoded += 1;
                Step {
                    picture,
                    decoded: true,
                    want_key: false,
                }
            }
            Err(error) => {
                tracing::debug!(%error, key, "a live picture did not decode");
                self.stats.skipped += 1;
                Step::nothing(self.lost(now))
            }
        }
    }

    /// Decodes on `decoder` from now on, set up with the stream's latest configuration, as
    /// when the window can no longer draw pictures the way the old one hands them over.
    /// It starts at a key picture: true when the viewer should ask for one now.
    pub fn replace_decoder(&mut self, decoder: Box<D>, now: u64) -> bool {
        self.decoder = decoder;
        if let Some(config) = &self.config {
            if let Err(error) = self.decoder.configure(config) {
                tracing::warn!(%error, "the new decoder refused the live picture's configuration");
                self.config = None;
                self.length_size = None;
            }
        }
        self.note_kind();
        self.lost(now)
    }

    /// Parts were lost on the way. The runtime follows a gap with a key picture by itself.
    pub fn gap(&mut self) {
        self.keyed = false;
    }

    /// The decoder lost its place outside [`Stream::part`], such as an asynchronous
    /// decoder's error: later pictures wait for a key picture. True when the viewer should
    /// ask for one now.
    pub fn lost(&mut self, now: u64) -> bool {
        self.keyed = false;
        self.waiting = true;
        self.ask(now)
    }

    fn ask(&mut self, now: u64) -> bool {
        if self
            .asked
            .is_some_and(|asked| now.saturating_sub(asked) < KEY_REQUEST_INTERVAL)
        {
            return false;
        }
        self.asked = Some(now);
        self.stats.key_requests += 1;
        true
    }

    /// Notes a decoder that changed while running, such as hardware handing over to
    /// software, or a picture that reaches the window another way.
    fn note_kind(&mut self) {
        let kind = self.decoder.kind();
        if self.stats.decoder == Some(kind) {
            return;
        }
        match self.stats.decoder {
            Some(from) if (from.name, from.hardware) != (kind.name, kind.hardware) => {
                tracing::info!(
                    %from,
                    to = %kind,
                    path = kind.copies.path,
                    "the live picture's decoder changed"
                );
                self.stats.fallbacks += 1;
            }
            Some(from) if from.copies.path != kind.copies.path => tracing::info!(
                decoder = %kind,
                from = from.copies.path,
                to = kind.copies.path,
                "the live picture reaches the window another way"
            ),
            Some(_) => {}
            None => tracing::info!(
                decoder = %kind,
                path = kind.copies.path,
                "the live picture decodes"
            ),
        }
        self.stats.decoder = Some(kind);
    }

    /// Gives a shown picture back, so its memory can hold a later one.
    pub fn recycle(&mut self, picture: D::Picture) {
        self.decoder.recycle(picture);
    }

    pub fn decoder(&self) -> &D {
        &self.decoder
    }

    pub fn decoder_mut(&mut self) -> &mut D {
        &mut self.decoder
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_video::{Copies, DecodeError, DecoderKind};

    const HARDWARE: DecoderKind = DecoderKind::new("fake", true, Copies::PLANES);
    const SOFTWARE: DecoderKind = DecoderKind::new("openh264", false, Copies::PLANES);
    /// One SPS and one PPS, four-byte lengths.
    const RECORD: [u8; 14] = [
        1, 0x64, 0, 0x1f, 0xff, 0xe1, 0, 2, 0x67, 0x64, 1, 0, 1, 0x68,
    ];

    /// Hands out each unit's length as its picture.
    struct Fake {
        kind: DecoderKind,
        configured: u32,
        fail: Option<DecodeError>,
        units: Vec<bool>,
        recycled: Vec<usize>,
    }

    impl Decoder for Fake {
        type Picture = usize;
        fn kind(&self) -> DecoderKind {
            self.kind
        }
        fn configure(&mut self, _: &StreamConfig) -> Result<(), DecodeError> {
            self.configured += 1;
            Ok(())
        }
        fn decode(
            &mut self,
            unit: &AccessUnit<'_>,
            want: bool,
        ) -> Result<Option<usize>, DecodeError> {
            if let Some(error) = self.fail.take() {
                return Err(error);
            }
            self.units.push(unit.key);
            Ok(want.then_some(unit.data.len()))
        }
        fn recycle(&mut self, picture: usize) {
            self.recycled.push(picture);
        }
    }

    fn stream() -> Stream<Fake> {
        Stream::new(Box::new(Fake {
            kind: HARDWARE,
            configured: 0,
            fail: None,
            units: Vec::new(),
            recycled: Vec::new(),
        }))
    }

    const KEY: BrowserVideoPart = BrowserVideoPart::Key;
    const DELTA: BrowserVideoPart = BrowserVideoPart::Delta;
    const CONFIG: BrowserVideoPart = BrowserVideoPart::Config;

    #[test]
    fn pictures_decode_from_the_first_key_after_the_configuration() {
        let mut stream = stream();
        // Nothing decodes before a configuration, and nobody asks: it is on its way.
        assert_eq!(
            stream.part_bytes(KEY, &[0; 5], true, 0),
            Step::nothing(false)
        );
        assert_eq!(
            stream.part_bytes(CONFIG, &RECORD, false, 0),
            Step::nothing(false)
        );
        assert_eq!(stream.decoder().configured, 1);
        // A delta before the key refers to pictures this viewer never had.
        assert_eq!(
            stream.part_bytes(DELTA, &[0; 3], true, 0),
            Step::nothing(false)
        );
        let key = stream.part_bytes(KEY, &[0; 5], true, 0);
        assert_eq!(
            (key.picture, key.decoded, key.want_key),
            (Some(5), true, false)
        );
        // A hidden picture decodes for the ones after it but is not handed out.
        let hidden = stream.part_bytes(DELTA, &[0; 3], false, 0);
        assert_eq!((hidden.picture, hidden.decoded), (None, true));
        assert_eq!(stream.part_bytes(DELTA, &[0; 4], true, 0).picture, Some(4));
        assert_eq!(stream.decoder().units, [true, false, false]);
        let stats = stream.stats();
        assert_eq!((stats.received, stats.decoded, stats.skipped), (6, 3, 2));
        assert_eq!((stats.key_requests, stats.fallbacks), (0, 0));
        assert_eq!(stats.decoder, Some(HARDWARE));
        stream.recycle(4);
        assert_eq!(stream.decoder().recycled, [4]);
    }

    #[test]
    fn a_lost_decoder_asks_for_a_key_picture_at_most_every_half_second() {
        let mut stream = stream();
        stream.part_bytes(CONFIG, &RECORD, false, 0);
        stream.part_bytes(KEY, &[0; 5], true, 0);
        stream.decoder_mut().fail = Some(DecodeError::NeedKey);
        let failed = stream.part_bytes(DELTA, &[0; 3], true, 1_000_000);
        assert_eq!(failed, Step::nothing(true));
        // Deltas wait for the key; the request is not repeated before it is old.
        assert_eq!(
            stream.part_bytes(DELTA, &[0; 3], true, 1_100_000),
            Step::nothing(false)
        );
        assert_eq!(
            stream.part_bytes(DELTA, &[0; 3], true, 1_499_999),
            Step::nothing(false)
        );
        // Still waiting half a second later: the request may have been lost, ask again.
        assert_eq!(
            stream.part_bytes(DELTA, &[0; 3], true, 1_500_000),
            Step::nothing(true)
        );
        assert!(stream.part_bytes(KEY, &[0; 5], true, 1_600_000).decoded);
        // The key ended the wait: deltas decode and nobody asks.
        assert!(stream.part_bytes(DELTA, &[0; 3], true, 2_200_000).decoded);
        stream.decoder_mut().fail = Some(DecodeError::Broken("gone".into()));
        assert!(stream.part_bytes(DELTA, &[0; 3], true, 2_300_000).want_key);
        assert_eq!(stream.stats().key_requests, 3);
        // An asynchronous decoder's error counts the same and shares the limit.
        assert!(!stream.lost(2_400_000));
        assert!(stream.lost(2_800_000));
        assert_eq!(
            stream.part_bytes(DELTA, &[0; 3], true, 2_900_000),
            Step::nothing(false)
        );
        assert_eq!(stream.stats().key_requests, 4);
    }

    #[test]
    fn after_a_gap_deltas_wait_for_the_key_the_runtime_sends_without_asking() {
        let mut stream = stream();
        stream.part_bytes(CONFIG, &RECORD, false, 0);
        stream.part_bytes(KEY, &[0; 5], true, 0);
        stream.gap();
        for at in [0, 600_000, 1_200_000] {
            assert_eq!(
                stream.part_bytes(DELTA, &[0; 3], true, at),
                Step::nothing(false)
            );
        }
        assert!(stream.part_bytes(KEY, &[0; 5], true, 1_300_000).decoded);
        assert!(stream.part_bytes(DELTA, &[0; 3], true, 1_300_000).decoded);
        assert_eq!(stream.stats().key_requests, 0);
    }

    #[test]
    fn an_unusable_configuration_or_part_asks_for_a_new_start() {
        let mut stream = stream();
        assert_eq!(
            stream.part_bytes(CONFIG, &RECORD[..9], false, 0),
            Step::nothing(true)
        );
        // Without a configuration even a key picture cannot decode.
        assert_eq!(
            stream.part_bytes(KEY, &[0; 5], true, 100),
            Step::nothing(false)
        );
        assert_eq!(
            stream.part_bytes(KEY, &[0; 5], true, 600_000),
            Step::nothing(true)
        );
        assert_eq!(stream.decoder().configured, 0);
        stream.part_bytes(CONFIG, &RECORD, false, 700_000);
        assert!(stream.part_bytes(KEY, &[0; 5], true, 700_000).decoded);
        // A part that is not base64 is a lost picture.
        assert!(stream.part(DELTA, "not base64!", true, 1_300_000).want_key);
        assert_eq!(
            stream.part(KEY, "AAAAAA==", true, 1_400_000).picture,
            Some(4)
        );
        assert_eq!(stream.stats().received, 7);
    }

    #[test]
    fn a_replaced_decoder_takes_the_configuration_and_starts_at_a_key_picture() {
        let mut stream = stream();
        stream.part_bytes(CONFIG, &RECORD, false, 0);
        stream.part_bytes(KEY, &[0; 5], true, 0);
        let software = Fake {
            kind: SOFTWARE,
            configured: 0,
            fail: None,
            units: Vec::new(),
            recycled: Vec::new(),
        };
        assert!(stream.replace_decoder(Box::new(software), 2_000_000));
        assert_eq!(stream.decoder().configured, 1);
        assert_eq!(stream.stats().decoder, Some(SOFTWARE));
        assert_eq!(stream.stats().fallbacks, 1);
        // The new decoder never saw the pictures a delta refers to.
        assert_eq!(
            stream.part_bytes(DELTA, &[0; 3], true, 2_100_000).picture,
            None
        );
        assert_eq!(
            stream.part_bytes(KEY, &[0; 5], true, 2_200_000).picture,
            Some(5)
        );
        assert_eq!(stream.decoder().units, [true]);
    }

    #[test]
    fn a_decoder_that_changes_while_running_counts_as_a_fallback() {
        let mut stream = stream();
        stream.part_bytes(CONFIG, &RECORD, false, 0);
        stream.part_bytes(KEY, &[0; 5], true, 0);
        stream.decoder_mut().kind = SOFTWARE;
        stream.decoder_mut().fail = Some(DecodeError::NeedKey);
        assert!(stream.part_bytes(DELTA, &[0; 3], true, 0).want_key);
        let stats = stream.stats();
        assert_eq!((stats.decoder, stats.fallbacks), (Some(SOFTWARE), 1));
        assert!(stream.part_bytes(KEY, &[0; 5], true, 0).decoded);
        assert_eq!(stream.stats().fallbacks, 1);
    }
}
