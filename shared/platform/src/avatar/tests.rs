use super::*;

// Real 8x8 RGBA PNG, shared with attachment transfer/profile custody fixtures.
const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAEklEQVR4nGOQ2+f2Hx9mGBkKAADCiEH62MCDAAAAAElFTkSuQmCC";
// One 8x8 baseline grayscale DCT block with DC=0 / EOB=0, independent of image's
// encoder. The complete quantization, Huffman tables, scan and EOI are present.
const JPEG: &str = "data:image/jpeg;base64,/9j/2wBDAAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQH/wAALCAAIAAgBAREA/8QAJgABAAAAAAAAAAAAAAAAAAAAABABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQAAPwA//9k=";

fn pixels(value: &str) -> Vec<u8> {
    STANDARD.decode(value.split_once(',').unwrap().1).unwrap()
}
fn url(mime: &str, bytes: &[u8]) -> String {
    format!("data:image/{mime};base64,{}", STANDARD.encode(bytes))
}
fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut result = (payload.len() as u32).to_be_bytes().to_vec();
    result.extend_from_slice(kind);
    result.extend_from_slice(payload);
    let mut crc = !0u32;
    for byte in &result[4..] {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    result.extend_from_slice(&(!crc).to_be_bytes());
    result
}
fn png_rows(width: u32, height: u32, depth: u8, color: u8, interlace: u8, rows: &[u8]) -> Vec<u8> {
    let mut header = width.to_be_bytes().to_vec();
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[depth, color, 0, 0, interlace]);
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend(chunk(b"IHDR", &header));
    bytes.extend(chunk(b"IDAT", &fdeflate::compress_to_vec(rows)));
    bytes.extend(chunk(b"IEND", &[]));
    bytes
}

#[test]
fn known_png_and_jpeg_decode_all_pixels_without_ui_initialization() {
    for value in [PNG, JPEG] {
        validate_saved(value).unwrap();
        let image = image::load_from_memory(&pixels(value)).unwrap();
        assert_eq!((image.width(), image.height()), (8, 8));
        if value == JPEG {
            assert!(image
                .to_rgb8()
                .pixels()
                .all(|pixel| pixel.0 == [128, 128, 128]));
        }
    }
}

#[test]
fn accepts_static_interlaced_and_16_bit_png() {
    // 8x8 Adam7 RGB pass rows: 4+4+7+14+26+52+100 = 207 bytes.
    let interlaced = png_rows(8, 8, 8, 2, 1, &vec![0; 207]);
    validate_saved(&url("png", &interlaced)).unwrap();
    let rgba16 = png_rows(128, 128, 16, 6, 0, &vec![0; (128 * 8 + 1) * 128]);
    validate_saved(&url("png", &rgba16)).unwrap();
}

#[test]
fn exact_mime_bounded_canonical_base64_and_raster_only() {
    for invalid in [
        "https://remote.invalid/avatar.png",
        "/private/avatar.png",
        "<svg/>",
        "data:image/svg+xml;base64,PHN2Zy8+",
        "data:image/webp;base64,YQ==",
        "data:image/gif;base64,YQ==",
        "data:IMAGE/png;base64,YQ==",
        "data:image/png;charset=utf-8;base64,YQ==",
        "data:image/png;base64,",
        "data:image/png;base64,!!!",
        "data:image/png;base64,YR==",
        "data:image/png;base64,YQ",
        "data:image/png;base64,YQ==\n",
    ] {
        assert!(validate_saved(invalid).is_err(), "accepted {invalid}");
    }
    assert!(validate_saved(&url("jpeg", &pixels(PNG))).is_err());
    assert!(validate_saved(&url("png", &pixels(JPEG))).is_err());
    assert!(validate_saved(&url("png", b"<svg/>")).is_err());
    let padding = MAX_BYTES - PNG.len() + 1;
    assert!(validate_saved(&format!("{PNG}{}", "A".repeat(padding))).is_err());
    // Largest complete base64 URL below MAX_BYTES; the MIME prefix counts.
    let mut bytes = pixels(PNG);
    let target_raw_size = (MAX_BYTES - "data:image/png;base64,".len()) / 4 * 3;
    let extra = target_raw_size - bytes.len() - 12;
    let end = bytes.len() - 12;
    bytes.splice(
        end..end,
        chunk(
            b"tEXt",
            &[b"note\0".as_slice(), &vec![b'a'; extra - 5]].concat(),
        ),
    );
    let value = url("png", &bytes);
    assert!(value.len() <= MAX_BYTES);
    validate_saved(&value).unwrap();
    let too_large = value + "AAAA";
    assert!(too_large.len() > MAX_BYTES);
    assert!(validate_saved(&too_large).is_err());
}

#[test]
fn accepts_edge_budget_and_rejects_larger_dimensions() {
    for format in [ImageFormat::Png, ImageFormat::Jpeg] {
        let mime = if format == ImageFormat::Png {
            "png"
        } else {
            "jpeg"
        };
        for (width, height, accepted) in [
            (EDGE, EDGE, true),
            (EDGE + 1, EDGE, false),
            (EDGE, EDGE + 1, false),
        ] {
            let mut bytes = Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(width, height)
                .write_to(&mut bytes, format)
                .unwrap();
            assert_eq!(
                validate_saved(&url(mime, &bytes.into_inner())).is_ok(),
                accepted
            );
        }
    }
}

#[test]
fn saved_avatars_accept_the_pinned_jpeg_decoders_incomplete_scan_recovery() {
    // Expanding only the frame leaves the second block without entropy data.
    let mut bytes = pixels(JPEG);
    let frame = bytes
        .windows(2)
        .position(|bytes| bytes == b"\xff\xc0")
        .unwrap();
    bytes[frame + 7..frame + 9].copy_from_slice(&16u16.to_be_bytes());
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (16, 8));
    validate_saved(&url("jpeg", &bytes)).unwrap();
}
