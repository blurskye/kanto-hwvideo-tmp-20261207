//! The FLV picture stream a bot desktop's FFmpeg records with libx264 (see the
//! `desktop` script in desktop-image). Browser sessions do not use it: their engine
//! sends its own pictures (see `screen`).
use super::screen::{Packet, Sink};
use anyhow::{ensure, Result};
use kanto_contracts::browser::{BrowserVideoEncoder, MAX_VIDEO_DATA};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::{io::AsyncReadExt, sync::Notify};

/// The encoded transport budget, converted to raw H.264 bytes plus the FLV video prefix.
const MAX_TAG: usize = MAX_VIDEO_DATA / 4 * 3 + 5;

/// FLV hands over whole pictures with their lengths, so nothing guesses where one ends.
pub(crate) async fn read_flv(
    output: &mut (impl AsyncReadExt + Unpin),
    shown: &AtomicBool,
    first: &Notify,
    sink: &Sink,
) -> Result<()> {
    let mut header = [0u8; 13];
    output.read_exact(&mut header).await?;
    ensure!(&header[..3] == b"FLV", "The recorder did not send FLV.");
    let mut started = false;
    loop {
        let mut tag = [0u8; 11];
        output.read_exact(&mut tag).await?;
        let size = usize::from(tag[1]) << 16 | usize::from(tag[2]) << 8 | usize::from(tag[3]);
        if size > MAX_TAG {
            // Drain the body and trailer without allocating for an oversized tag.
            let mut discard = [0u8; 8192];
            let mut remaining = size + 4;
            while remaining > 0 {
                let count = remaining.min(discard.len());
                output.read_exact(&mut discard[..count]).await?;
                remaining -= count;
            }
            if tag[0] == 9 {
                sink(Packet::Gap);
            }
            continue;
        }
        // The tag body and the previous-tag-size trailer.
        let mut body = vec![0u8; size + 4];
        output.read_exact(&mut body).await?;
        body.truncate(size);
        if let Some(packet) = video_packet(tag[0], &body, shown.load(Ordering::SeqCst)) {
            if !started && matches!(packet, Packet::Picture { .. }) {
                started = true;
                first.notify_one();
            }
            sink(packet);
        }
    }
}

/// The desktop records in software.
fn desktop_encoder() -> BrowserVideoEncoder {
    BrowserVideoEncoder {
        name: "libx264".to_owned(),
        hardware: false,
        copies: None,
    }
}

/// An FLV video tag holds a frame-type nibble, an AVC packet type and a 3-byte time
/// offset before its H.264 data.
fn video_packet(kind: u8, body: &[u8], shown: bool) -> Option<Packet> {
    if kind != 9 || body.len() < 5 {
        return None;
    }
    let data = body[5..].to_vec();
    Some(match body[1] {
        0 => Packet::Config {
            data,
            encoder: Some(desktop_encoder()),
        },
        1 => Packet::Picture {
            key: body[0] >> 4 == 1,
            hidden: !shown,
            data,
            captured: 0,
            encoded: 0,
            scroll: None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn flv_tags_become_config_and_pictures_hidden_until_shown() {
        let tag = |kind: u8, body: &[u8]| {
            let mut tag = vec![kind, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            tag[1..4].copy_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
            tag.extend_from_slice(body);
            tag.extend_from_slice(&[0, 0, 0, 0]);
            tag
        };
        let mut stream = b"FLV\x01\x01\x00\x00\x00\x09\x00\x00\x00\x00".to_vec();
        stream.extend(tag(18, b"metadata"));
        stream.extend(tag(9, &[0x17, 0, 0, 0, 0, 1, 2]));
        let mut oversized = vec![0; MAX_TAG + 1];
        oversized[..2].copy_from_slice(&[0x17, 1]);
        stream.extend(tag(9, &oversized));
        stream.extend(tag(9, &[0x17, 1, 0, 0, 0, 3]));
        stream.extend(tag(9, &[0x27, 1, 0, 0, 0, 4]));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        let sink: Sink = Arc::new(move |packet| {
            record.lock().unwrap().push(match packet {
                Packet::Config { data, encoder } => {
                    assert_eq!(encoder, Some(desktop_encoder()));
                    format!("config {data:?}")
                }
                Packet::Picture {
                    key, hidden, data, ..
                } => format!("{key} {hidden} {data:?}"),
                Packet::Sound(_) => "sound".into(),
                Packet::Wheel(_) => "wheel".into(),
                Packet::Layer { .. } => "layer".into(),
                Packet::Gap => "gap".into(),
            })
        });
        let shown = AtomicBool::new(false);
        let first = Notify::new();
        let _ = read_flv(&mut stream.as_slice(), &shown, &first, &sink).await;
        assert_eq!(
            *seen.lock().unwrap(),
            ["config [1, 2]", "gap", "true true [3]", "false true [4]"]
        );
    }
}
