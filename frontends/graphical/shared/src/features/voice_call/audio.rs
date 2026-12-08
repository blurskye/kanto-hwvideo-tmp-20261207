//! Call audio formats. Replies arrive as 24 kHz mono PCM16. The single output owner plays
//! 48 kHz stereo, so each reply sample is held for two frames and copied to both channels.
//! The mapping is exact: no interpolation and no state between chunks.
pub(super) const OUTPUT_RATE: u32 = 48_000;
pub(super) const OUTPUT_CHANNELS: u16 = 2;
/// One pacing piece: 20 ms of the 48 kHz stereo output. Each piece waits for room in the output
/// queue, so pacing never drops audio the queue already holds.
pub(super) const PIECE_BYTES: usize = 3_840;

/// Converts one reply chunk to the output format. The output is exactly four times the input.
pub(super) fn output_pcm(pcm16_mono_24k: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pcm16_mono_24k.len() * 4);
    for sample in pcm16_mono_24k.chunks_exact(2) {
        for _ in 0..2 {
            out.extend_from_slice(sample);
            out.extend_from_slice(sample);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_reply_sample_becomes_two_stereo_frames() {
        assert_eq!(
            output_pcm(&[1, 0, 2, 0]),
            vec![1, 0, 1, 0, 1, 0, 1, 0, 2, 0, 2, 0, 2, 0, 2, 0]
        );
    }

    #[test]
    fn output_is_exact_whole_48k_stereo_frames() {
        // 5 ms of 24 kHz audio is 120 samples, which is 240 stereo frames at 48 kHz.
        let out = output_pcm(&[0; 240]);
        assert_eq!(out.len(), 960);
        assert_eq!(out.len() % 4, 0);
    }
}
