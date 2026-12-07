//! The pixel conversions the hardware paths still do on the CPU, in BT.601 limited range
//! like OpenH264's own, so every path shows the same colours. Plain loops over whole rows
//! in fixed point, which the compiler vectorizes.

/// NV12 (a Y plane, then one plane of interleaved U and V at half size both ways) to
/// BGRA, `width * 4` bytes a row in `out`. Odd sizes take the last chroma sample.
#[cfg(any(test, all(target_os = "linux", feature = "vaapi")))]
pub(crate) fn nv12_to_bgra(
    y: &[u8],
    y_stride: usize,
    uv: &[u8],
    uv_stride: usize,
    (width, height): (usize, usize),
    out: &mut [u8],
) {
    let chroma_bytes = width.div_ceil(2) * 2;
    for row in 0..height {
        let luma = &y[row * y_stride..][..width];
        let chroma = &uv[(row / 2) * uv_stride..][..chroma_bytes];
        let pixels = &mut out[row * width * 4..][..width * 4];
        let pairs = pixels
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(luma.as_chunks::<2>().0)
            .zip(chroma.as_chunks::<2>().0);
        for ((two, luma), chroma) in pairs {
            let tint = Tint::new(chroma[0], chroma[1]);
            tint.write(luma[0], &mut two[..4]);
            tint.write(luma[1], &mut two[4..]);
        }
        if width % 2 == 1 {
            let last = width - 1;
            let tint = Tint::new(chroma[chroma_bytes - 2], chroma[chroma_bytes - 1]);
            tint.write(luma[last], &mut pixels[last * 4..]);
        }
    }
}

/// One chroma sample's share of red, green and blue, scaled by 256.
#[cfg(any(test, all(target_os = "linux", feature = "vaapi")))]
struct Tint {
    red: i32,
    green: i32,
    blue: i32,
}

#[cfg(any(test, all(target_os = "linux", feature = "vaapi")))]
impl Tint {
    fn new(u: u8, v: u8) -> Self {
        let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
        Self {
            red: 409 * v + 128,
            green: -100 * u - 208 * v + 128,
            blue: 516 * u + 128,
        }
    }

    fn write(&self, luma: u8, pixel: &mut [u8]) {
        let luma = 298 * (i32::from(luma) - 16);
        pixel[0] = clamp((luma + self.blue) >> 8);
        pixel[1] = clamp((luma + self.green) >> 8);
        pixel[2] = clamp((luma + self.red) >> 8);
        pixel[3] = 255;
    }
}

#[cfg(any(test, all(target_os = "linux", feature = "vaapi")))]
fn clamp(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

/// BGRA (`bgra_stride` bytes a row) to NV12: a Y plane of `y_stride` bytes a row, then
/// interleaved U and V of `uv_stride` bytes a row, each the average of a 2×2 block.
#[cfg(any(
    test,
    all(
        feature = "encode",
        any(all(target_os = "linux", feature = "vaapi"), target_os = "windows")
    )
))]
pub(crate) fn bgra_to_nv12(
    bgra: &[u8],
    bgra_stride: usize,
    (width, height): (usize, usize),
    y: &mut [u8],
    y_stride: usize,
    uv: &mut [u8],
    uv_stride: usize,
) {
    for row in 0..height {
        let pixels = &bgra[row * bgra_stride..][..width * 4];
        let luma = &mut y[row * y_stride..][..width];
        for (pixel, luma) in pixels.as_chunks::<4>().0.iter().zip(luma) {
            let (b, g, r) = (
                i32::from(pixel[0]),
                i32::from(pixel[1]),
                i32::from(pixel[2]),
            );
            *luma = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
        }
    }
    for row in 0..height.div_ceil(2) {
        let top = &bgra[2 * row * bgra_stride..][..width * 4];
        let bottom_row = (2 * row + 1).min(height - 1);
        let bottom = &bgra[bottom_row * bgra_stride..][..width * 4];
        let chroma = &mut uv[row * uv_stride..][..width.div_ceil(2) * 2];
        for (column, pair) in chroma.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let left = 2 * column * 4;
            let right = (2 * column + 1).min(width - 1) * 4;
            let mut sum = [0i32; 3];
            for at in [left, right] {
                let column = top[at..at + 3].iter().zip(&bottom[at..at + 3]);
                for (total, (upper, lower)) in sum.iter_mut().zip(column) {
                    *total += i32::from(*upper) + i32::from(*lower);
                }
            }
            let (b, g, r) = (sum[0] / 4, sum[1] / 4, sum[2] / 4);
            pair[0] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
            pair[1] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgra_of(y: u8, u: u8, v: u8) -> [u8; 4] {
        let mut out = [0; 4];
        nv12_to_bgra(&[y], 1, &[u, v], 2, (1, 1), &mut out);
        out
    }

    #[test]
    fn studio_black_white_and_grey_map_to_full_range() {
        assert_eq!(bgra_of(16, 128, 128), [0, 0, 0, 255]);
        assert_eq!(bgra_of(235, 128, 128), [255, 255, 255, 255]);
        assert_eq!(bgra_of(126, 128, 128), [128, 128, 128, 255]);
    }

    #[test]
    fn red_green_and_blue_come_out_in_bgra_order() {
        // BT.601 limited-range red, green and blue.
        let red = bgra_of(81, 90, 240);
        assert!(red[2] > 240 && red[1] < 10 && red[0] < 10, "{red:?}");
        let green = bgra_of(145, 54, 34);
        assert!(
            green[1] > 240 && green[2] < 10 && green[0] < 10,
            "{green:?}"
        );
        let blue = bgra_of(41, 240, 110);
        assert!(blue[0] > 240 && blue[1] < 10 && blue[2] < 10, "{blue:?}");
    }

    #[test]
    fn a_picture_survives_the_trip_through_nv12() {
        for (width, height) in [(16, 8), (7, 5), (1, 1)] {
            let mut bgra = vec![0u8; width * height * 4];
            for (index, pixel) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                // Smooth colours, so 2×2 chroma averaging loses little.
                let (x, y) = (index % width, index / width);
                pixel.copy_from_slice(&[(40 + 8 * x) as u8, (60 + 10 * y) as u8, 120, 255]);
            }
            let y_stride = width + 3;
            let uv_stride = width.div_ceil(2) * 2 + 1;
            let mut luma = vec![0u8; y_stride * height];
            let mut chroma = vec![0u8; uv_stride * height.div_ceil(2)];
            bgra_to_nv12(
                &bgra,
                width * 4,
                (width, height),
                &mut luma,
                y_stride,
                &mut chroma,
                uv_stride,
            );
            let mut back = vec![0u8; width * height * 4];
            nv12_to_bgra(
                &luma,
                y_stride,
                &chroma,
                uv_stride,
                (width, height),
                &mut back,
            );
            for (before, after) in bgra.iter().zip(&back) {
                assert!(
                    before.abs_diff(*after) <= 12,
                    "{width}x{height}: {before} came back as {after}"
                );
            }
        }
    }
}
