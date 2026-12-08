//! A bounded, independently replaceable pair of matcher and attribution engines:
//! the daemon writes it, the engine reads it.

use std::hash::{Hash, Hasher};
use std::sync::LazyLock;

pub const MAX_ENGINE: usize = 64 * 1024 * 1024;
const MAGIC: &[u8] = b"AFAB\x02";

/// The persisted format: adblock's exact version, this layout, and a fingerprint
/// of the FxHasher behind the hash index inside adblock's serialized engines.
/// rustc-hash 1 and 2 hash differently (the engine has 2 through Gecko's shim),
/// so a frame built with another hasher would load and then never match.
pub fn version() -> &'static str {
    static VERSION: LazyLock<String> = LazyLock::new(|| {
        let mut hasher = rustc_hash::FxHasher::default();
        ("agentfox", 0x0123_4567_89ab_cdef_u64).hash(&mut hasher);
        format!(
            "adblock-{}/afab-3/fx-{:016x}",
            env!("AFAB_ADBLOCK_VERSION"),
            hasher.finish()
        )
    });
    &VERSION
}

pub struct Frame<'a> {
    pub tier: u8,
    pub matcher: &'a [u8],
    pub trackers: &'a [u8],
}

impl<'a> Frame<'a> {
    pub fn read(mut bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() > MAX_ENGINE {
            return None;
        }
        bytes = bytes
            .strip_prefix(MAGIC)?
            .strip_prefix(version().as_bytes())?;
        let (&tier, mut bytes) = bytes.split_first()?;
        if !(1..=4).contains(&tier) {
            return None;
        }
        fn take<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
            let (size, rest) = bytes.split_at_checked(4)?;
            let size = u32::from_le_bytes(size.try_into().ok()?) as usize;
            let (engine, rest) = rest.split_at_checked(size)?;
            *bytes = rest;
            (!engine.is_empty()).then_some(engine)
        }
        let matcher = take(&mut bytes)?;
        let trackers = take(&mut bytes)?;
        bytes.is_empty().then_some(Self {
            tier,
            matcher,
            trackers,
        })
    }

    pub fn write(&self) -> Option<Vec<u8>> {
        let size = self
            .matcher
            .len()
            .checked_add(self.trackers.len())?
            .checked_add(MAGIC.len() + version().len() + 9)?;
        if size > MAX_ENGINE
            || !(1..=4).contains(&self.tier)
            || self.matcher.is_empty()
            || self.trackers.is_empty()
        {
            return None;
        }
        let mut bytes = Vec::with_capacity(size);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(version().as_bytes());
        bytes.push(self.tier);
        for engine in [self.matcher, self.trackers] {
            bytes.extend_from_slice(&(engine.len() as u32).to_le_bytes());
            bytes.extend_from_slice(engine);
        }
        Some(bytes)
    }
}
