//! What a viewer's live picture has done so far, for latency reports and logs.

use kanto_video::DecoderKind;

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// The decoder running now.
    pub decoder: Option<DecoderKind>,
    /// Video parts that arrived: configurations, key and delta pictures.
    pub received: u64,
    /// Key and delta pictures the decoder took.
    pub decoded: u64,
    /// Pictures the viewer took to show.
    pub shown: u64,
    /// Pictures never shown: ones dropped while waiting for a key picture, and decoded
    /// ones a newer picture replaced before the viewer took them.
    pub skipped: u64,
    /// Times the viewer asked the runtime for a key picture.
    pub key_requests: u64,
    /// Times the decoder changed while running, such as the video hardware handing over
    /// to software.
    pub fallbacks: u32,
}
