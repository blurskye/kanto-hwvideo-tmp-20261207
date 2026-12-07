//! Encoders round-trip through the software decoder: every picture out at its size, key
//! pictures where asked for, and close to what went in.
#![cfg(feature = "encode")]

mod support;

use kanto_video::encode;
use support::round_trip;

const SIZE: (u32, u32) = (320, 240);

#[test]
fn openh264_round_trips_through_openh264() {
    let mut encoder =
        encode::open_software(SIZE.0, SIZE.1, 30, 1_000_000).expect("OpenH264 starts");
    assert_eq!(encoder.kind().to_string(), "openh264 (software)");
    let result = round_trip(&mut *encoder, SIZE, 20, 10).unwrap();
    assert_eq!(
        (result.encoded, result.decoded, result.wrong_sizes),
        (20, 20, 0)
    );
    assert_eq!(result.missed_keys, 0);
    assert!(
        result.lowest_psnr > 30.0,
        "PSNR {:.1} dB",
        result.lowest_psnr
    );
}

#[test]
fn the_best_encoder_here_round_trips_through_openh264() {
    // The video hardware's encoder where this machine has one, else OpenH264.
    let mut encoder = encode::open(SIZE.0, SIZE.1, 30, 1_000_000).expect("an encoder starts");
    let kind = encoder.kind();
    let result = round_trip(&mut *encoder, SIZE, 20, 10).unwrap();
    assert_eq!(
        (result.encoded, result.decoded, result.wrong_sizes),
        (20, 20, 0),
        "{kind}"
    );
    assert_eq!(result.missed_keys, 0, "{kind}");
    assert!(
        result.lowest_psnr > 25.0,
        "{kind}: PSNR {:.1} dB",
        result.lowest_psnr
    );
}

#[test]
fn encoders_refuse_odd_sizes_and_pictures_of_another_size() {
    assert!(encode::open_software(321, 240, 30, 1_000_000).is_none());
    let mut encoder = encode::open_software(SIZE.0, SIZE.1, 30, 1_000_000).unwrap();
    assert!(encoder.encode(&[0; 16], 2, 2, true).is_err());
}
