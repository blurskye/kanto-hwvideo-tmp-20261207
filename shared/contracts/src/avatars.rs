//! Avatars are bounded raster projections, never URLs or executable markup.
//! This bounds the projection, not the user's original selected photograph.
pub const MAX_BYTES: usize = 16 * 1024;
pub const EDGE: u32 = 128;
pub fn raster(value: &str) -> bool {
    value.len() <= MAX_BYTES
        && (value.starts_with("data:image/jpeg;base64,")
            || value.starts_with("data:image/png;base64,"))
}
