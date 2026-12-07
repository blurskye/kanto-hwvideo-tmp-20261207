//! Bounded effects for straight (unpremultiplied) RGBA sampled at the cell grid.
//! Clients own decoding, cover sampling, animation timing, and compositing.
use serde::{Deserialize, Serialize};

pub const MAX_SOURCE_EDGE: u32 = 1600;
const MAX_CELLS: usize = 4_000_000;
const MAX_OUTPUT: usize = 16_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    Ink,
    #[default]
    Original,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pattern {
    #[serde(rename = "2×2")]
    Bayer2,
    #[default]
    #[serde(rename = "4×4")]
    Bayer4,
    #[serde(rename = "8×8")]
    Bayer8,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Effect {
    pub enabled: bool,
    pub style: Style,
    pub pattern: Pattern,
    pub levels: u8,
    pub pixel: u8,
    /// None uses the current palette's ink.
    pub ink: Option<[u8; 3]>,
}
impl Default for Effect {
    fn default() -> Self {
        Self {
            enabled: true,
            style: Style::Original,
            pattern: Pattern::Bayer4,
            levels: 4,
            pixel: 3,
            ink: None,
        }
    }
}
impl Effect {
    pub fn valid(self) -> bool {
        matches!(self.levels, 2 | 3 | 4 | 8) && matches!(self.pixel, 1 | 2 | 3 | 4 | 6)
    }
}
pub const DEFAULT_OPACITY: u8 = 35;
pub fn opacity(percent: u8) -> Option<f64> {
    (10..=100)
        .contains(&percent)
        .then(|| f64::from(percent) / 100.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub columns: usize,
    pub rows: usize,
    pub cell_device_pixels: usize,
}
impl Grid {
    pub fn for_view(width: f64, height: f64, dpr: f64, effect: Effect) -> Option<Self> {
        if !effect.valid()
            || [width, height, dpr]
                .iter()
                .any(|v| !v.is_finite() || *v <= 0.0)
        {
            return None;
        }
        let size = if effect.enabled {
            (f64::from(effect.pixel) * dpr).round().max(1.0)
        } else {
            1.0
        };
        if size > MAX_OUTPUT as f64 {
            return None;
        }
        let grid = Self {
            columns: (width * dpr / size).ceil() as usize,
            rows: (height * dpr / size).ceil() as usize,
            cell_device_pixels: size as usize,
        };
        grid.cells()?;
        Some(grid)
    }

    fn cells(self) -> Option<usize> {
        let count = self.columns.checked_mul(self.rows)?;
        (count > 0 && count <= MAX_CELLS && self.cell_device_pixels > 0).then_some(count)
    }

    pub fn output_dimensions(self, dotted: bool) -> Option<(usize, usize)> {
        self.cells()?;
        let size = self.scale(dotted);
        let width = self.columns.checked_mul(size)?;
        let height = self.rows.checked_mul(size)?;
        (width.checked_mul(height)? <= MAX_OUTPUT).then_some((width, height))
    }

    fn scale(self, dotted: bool) -> usize {
        if dotted && self.cell_device_pixels >= 3 {
            self.cell_device_pixels
        } else {
            1
        }
    }
}

fn grey(rgb: &[u8]) -> f64 {
    0.2126 * f64::from(rgb[0]) + 0.7152 * f64::from(rgb[1]) + 0.0722 * f64::from(rgb[2])
}
fn clamped(value: f64) -> u8 {
    value.round_ties_even().clamp(0.0, 255.0) as u8
}
fn threshold(x: usize, y: usize, side: usize) -> f64 {
    let mut value = 0;
    for bit in 0..side.trailing_zeros() {
        let column = (x >> bit) & 1;
        let row = (y >> bit) & 1;
        value = value * 4 + [0, 2, 3, 1][row * 2 + column];
    }
    (value as f64 + 0.5) / (side * side) as f64
}

/// Apply the mock's quantization, optionally expanding the sampled cells into dots.
/// Apply opacity at compositing time; Original preserves source alpha here.
pub fn transform(
    mut rgba: Vec<u8>,
    grid: Grid,
    effect: Effect,
    palette_ink: [u8; 3],
    gif: bool,
    dotted: bool,
) -> Option<Vec<u8>> {
    let count = grid.cells()?;
    if rgba.len() != count * 4 || !effect.valid() {
        return None;
    }
    let dotted = dotted && effect.enabled;
    let (width, height) = grid.output_dimensions(dotted)?;
    if !effect.enabled {
        return Some(rgba);
    }
    if dotted && effect.style == Style::Original {
        for pixel in rgba.chunks_exact_mut(4) {
            let grey = grey(pixel);
            for channel in &mut pixel[..3] {
                *channel =
                    clamped(128.0 + (grey + (f64::from(*channel) - grey) * 0.65 - 128.0) * 0.72);
            }
        }
    }
    let channels = if effect.style == Style::Ink { 1 } else { 3 };
    let side = match effect.pattern {
        Pattern::Bayer2 => 2,
        Pattern::Bayer4 => 4,
        Pattern::Bayer8 => 8,
        Pattern::Smooth if gif => 4,
        Pattern::Smooth => 0,
    };
    let tone = |pixel: &[u8], channel| {
        if channels == 1 {
            grey(pixel) / 255.0
        } else {
            f64::from(pixel[channel]) / 255.0
        }
    };
    let mut work: Vec<f32> = if side == 0 {
        rgba.chunks_exact(4)
            .flat_map(|pixel| (0..channels).map(move |ch| tone(pixel, ch) as f32))
            .collect()
    } else {
        Vec::new()
    };
    let steps = f64::from(effect.levels - 1);
    let ink = effect.ink.unwrap_or(palette_ink);
    for y in 0..grid.rows {
        let reverse = side == 0 && y % 2 == 1;
        for step in 0..grid.columns {
            let x = if reverse {
                grid.columns - 1 - step
            } else {
                step
            };
            let index = y * grid.columns + x;
            let pixel = &mut rgba[index * 4..index * 4 + 4];
            let shift = if side == 0 {
                0.0
            } else {
                0.5 - threshold(x, y, side)
            };
            for channel in 0..channels {
                let value = if side == 0 {
                    f64::from(work[index * channels + channel])
                } else {
                    tone(pixel, channel)
                };
                let cut = (value * steps + shift).round().clamp(0.0, steps) / steps;
                if side == 0 {
                    for (dx, dy) in [(1, 0), (2, 0), (-1, 1), (0, 1), (1, 1), (0, 2)] {
                        let nx = x as isize + if reverse { -dx } else { dx };
                        let ny = y + dy;
                        if nx >= 0 && (nx as usize) < grid.columns && ny < grid.rows {
                            let sample = (ny * grid.columns + nx as usize) * channels + channel;
                            work[sample] = (f64::from(work[sample]) + (value - cut) / 8.0) as f32;
                        }
                    }
                }
                if channels == 1 {
                    pixel[3] = clamped(f64::from(pixel[3]) * cut);
                } else {
                    pixel[channel] = clamped(cut * 255.0);
                }
            }
            if channels == 1 {
                pixel[..3].copy_from_slice(&ink);
            }
        }
    }

    let size = grid.scale(dotted);
    if size == 1 {
        return Some(rgba);
    }
    let dot = size - ((size as f64 / 3.0).round() as usize).max(1);
    let stride = width * 4;
    let mut out = vec![0; stride * height];
    for row in 0..grid.rows {
        let first = row * size * stride;
        for column in 0..grid.columns {
            let pixel = (row * grid.columns + column) * 4;
            let start = first + column * size * 4;
            for dst in out[start..start + dot * 4].chunks_exact_mut(4) {
                dst.copy_from_slice(&rgba[pixel..pixel + 4]);
            }
        }
        for y in 1..dot {
            out.copy_within(first..first + stride, first + y * stride);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_patterns_preserve_color_alpha_or_replace_with_ink() {
        let grid = Grid {
            columns: 2,
            rows: 1,
            cell_device_pixels: 1,
        };
        for (pattern, first) in [
            (Pattern::Bayer2, 170),
            (Pattern::Bayer4, 170),
            (Pattern::Bayer8, 170),
            (Pattern::Smooth, 85),
        ] {
            let pixels = vec![100, 128, 240, 77, 100, 128, 240, 99];
            let effect = Effect {
                pattern,
                ..Effect::default()
            };
            assert_eq!(
                &transform(pixels.clone(), grid, effect, [1; 3], false, false).unwrap()[..4],
                &[first, 170, 255, 77]
            );
            let ink = Effect {
                style: Style::Ink,
                ..effect
            };
            assert_eq!(
                &transform(pixels, grid, ink, [1; 3], false, false).unwrap()[..3],
                &[1; 3]
            );
        }
    }

    #[test]
    fn invalid_buffer_and_oversized_grid_are_refused() {
        let run = |grid| transform(vec![0; 4], grid, Effect::default(), [0; 3], false, true);
        assert!(run(Grid {
            columns: 2,
            rows: 1,
            cell_device_pixels: 3
        })
        .is_none());
        assert!(run(Grid {
            columns: usize::MAX,
            rows: 1,
            cell_device_pixels: 3
        })
        .is_none());
        assert!(run(Grid {
            columns: 1,
            rows: 1,
            cell_device_pixels: usize::MAX
        })
        .is_none());
    }
}
