//! A bounded, independently replaceable pair of matcher and attribution engines.
//! Keep the C ABI version separate from the persisted frame version.

pub const VERSION: &str = concat!("adblock-", env!("AFAB_ADBLOCK_VERSION"), "/afab-2");
pub const MAX_ENGINE: usize = 64 * 1024 * 1024;
const MAGIC: &[u8] = b"AFAB\x02";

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
            .strip_prefix(VERSION.as_bytes())?;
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

    #[cfg(any(test, not(afab_cdylib)))]
    pub fn write(&self) -> Option<Vec<u8>> {
        let size = self
            .matcher
            .len()
            .checked_add(self.trackers.len())?
            .checked_add(MAGIC.len() + VERSION.len() + 9)?;
        if size > MAX_ENGINE
            || !(1..=4).contains(&self.tier)
            || self.matcher.is_empty()
            || self.trackers.is_empty()
        {
            return None;
        }
        let mut bytes = Vec::with_capacity(size);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(VERSION.as_bytes());
        bytes.push(self.tier);
        for engine in [self.matcher, self.trackers] {
            bytes.extend_from_slice(&(engine.len() as u32).to_le_bytes());
            bytes.extend_from_slice(engine);
        }
        Some(bytes)
    }
}
