//! Interface scales and code sizes. The graphical settings and the phone read
//! these, so every frontend offers the same choices.

use std::ops::RangeInclusive;

/// Interface scales, as percentages of the default size.
pub const SCALES: [u16; 6] = [80, 90, 100, 110, 125, 150];
pub const DEFAULT_SCALE: u16 = 100;

/// Code sizes in pixels, for code blocks, command output and diffs.
pub const CODE_SIZES: RangeInclusive<u16> = 10..=18;
pub const DEFAULT_CODE_SIZE: u16 = 12;

/// Whether `scale` is one of the offered interface scales.
pub fn is_scale(scale: u16) -> bool {
    SCALES.contains(&scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_offered_and_the_code_size_range_is_fixed() {
        assert!(is_scale(DEFAULT_SCALE));
        assert!(CODE_SIZES.contains(&DEFAULT_CODE_SIZE));
        assert!(!is_scale(120));
        assert_eq!((*CODE_SIZES.start(), *CODE_SIZES.end()), (10, 18));
    }
}
