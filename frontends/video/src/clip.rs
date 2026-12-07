//! A recorded H.264 stream as the probes and tests keep it on disk.
//!
//! Layout: the magic `KVC1`, the avcC record's length (u32, big endian) and the record,
//! then for every access unit a flags byte (1 = key picture), its length (u32, big
//! endian) and its NAL units, each behind the record's length prefix.

use crate::{AccessUnit, StreamConfig};
use std::ops::Range;

const MAGIC: &[u8; 4] = b"KVC1";

/// A stream configuration and its access units, in order.
pub struct Clip {
    pub config: StreamConfig,
    data: Vec<u8>,
    units: Vec<(bool, Range<usize>)>,
}

impl Clip {
    /// None when the bytes are not a whole clip or a unit is not whole NAL units.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let rest = bytes.strip_prefix(MAGIC)?;
        let (record, mut at) = take(rest, 4)?;
        let config = StreamConfig::from_avcc(record)?;
        let at_start = MAGIC.len() + 4 + record.len();
        let mut units = Vec::new();
        let mut offset = at_start;
        while !at.is_empty() {
            let flags = at[0];
            let (data, next) = take(&at[1..], 4)?;
            let unit = AccessUnit {
                key: flags & 1 == 1,
                data,
                length_size: config.length_size,
            };
            if !unit.valid() {
                return None;
            }
            let start = offset + 1 + 4;
            units.push((unit.key, start..start + data.len()));
            offset = start + data.len();
            at = next;
        }
        Some(Self {
            config,
            data: bytes.to_vec(),
            units,
        })
    }

    /// Every access unit, in stream order.
    pub fn units(&self) -> impl Iterator<Item = AccessUnit<'_>> + '_ {
        self.units.iter().map(|(key, range)| AccessUnit {
            key: *key,
            data: &self.data[range.clone()],
            length_size: self.config.length_size,
        })
    }

    pub fn len(&self) -> usize {
        self.units.len()
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }
}

/// A big-endian u32 length of `size_bytes` bytes, the bytes it counts and what follows.
fn take(data: &[u8], size_bytes: usize) -> Option<(&[u8], &[u8])> {
    let length = u32::from_be_bytes(data.get(..size_bytes)?.try_into().ok()?) as usize;
    let body = data.get(size_bytes..size_bytes + length)?;
    Some((body, &data[size_bytes + length..]))
}

/// One 128×128 key picture every hardware decoder must turn into a picture before it is
/// trusted: a decoder that opens but cannot decode H.264 fails here, not mid-stream.
#[cfg(any(
    all(target_os = "linux", feature = "vaapi"),
    target_os = "macos",
    target_os = "ios",
    target_os = "windows"
))]
const PROBE: &[u8] = include_bytes!("../tests/data/probe-128x128.kvc");

/// Decodes [`PROBE`] with `decoder` and checks the picture's size. The decoder then
/// needs a new configuration and key picture, as after any stream change.
#[cfg(any(
    all(target_os = "linux", feature = "vaapi"),
    all(
        feature = "decode",
        any(target_os = "macos", target_os = "ios", target_os = "windows")
    )
))]
pub(crate) fn probe<D: crate::Decoder<Picture = crate::Picture> + ?Sized>(
    decoder: &mut D,
) -> Result<(), String> {
    let picture = probe_picture(decoder)?;
    decoder.recycle(picture);
    Ok(())
}

/// Decodes [`PROBE`] with `decoder` and hands its picture over, checked for size.
#[cfg(any(
    all(target_os = "linux", feature = "vaapi"),
    all(
        feature = "decode",
        any(target_os = "macos", target_os = "ios", target_os = "windows")
    )
))]
pub(crate) fn probe_picture<D: crate::Decoder<Picture = crate::Picture> + ?Sized>(
    decoder: &mut D,
) -> Result<crate::Picture, String> {
    let clip = Clip::parse(PROBE).ok_or("the probe picture does not parse")?;
    decoder
        .configure(&clip.config)
        .map_err(|why| format!("the probe stream was refused ({why})"))?;
    for unit in clip.units() {
        match decoder.decode(&unit, true) {
            Ok(Some(picture)) => {
                let size = picture.size();
                if size == (128, 128) {
                    return Ok(picture);
                }
                decoder.recycle(picture);
                return Err(format!(
                    "the probe picture came out {}x{}, not 128x128",
                    size.0, size.1
                ));
            }
            Ok(None) => {}
            Err(why) => return Err(format!("the probe picture did not decode ({why})")),
        }
    }
    Err("the probe picture did not come out".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE_CLIP: &[u8] = include_bytes!("../tests/data/probe-128x128.kvc");

    #[test]
    fn the_probe_clip_is_one_key_picture_of_128_by_128() {
        let clip = Clip::parse(PROBE_CLIP).unwrap();
        assert_eq!(clip.config.size, Some((128, 128)));
        assert_eq!(clip.len(), 1);
        let unit = clip.units().next().unwrap();
        assert!(unit.key);
        assert!(unit.valid());
    }

    #[test]
    fn broken_clips_are_refused() {
        assert!(Clip::parse(b"KVC0").is_none(), "wrong magic");
        assert!(
            Clip::parse(&PROBE_CLIP[..PROBE_CLIP.len() - 1]).is_none(),
            "a cut unit"
        );
        assert!(Clip::parse(&PROBE_CLIP[..20]).is_none(), "a cut record");
        let mut bad = PROBE_CLIP.to_vec();
        let units_start = 8 + u32::from_be_bytes(bad[4..8].try_into().unwrap()) as usize;
        // The first unit's first NAL length now runs past the unit.
        bad[units_start + 5] = 0xff;
        assert!(
            Clip::parse(&bad).is_none(),
            "a unit that is not whole NAL units"
        );
        let header_only = &PROBE_CLIP[..units_start];
        assert!(Clip::parse(header_only).unwrap().is_empty());
    }
}
