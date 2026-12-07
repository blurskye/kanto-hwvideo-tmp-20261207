//! The test clip and the software decoder every native system falls back to.

use kanto_video::clip::Clip;

const CLIP: &[u8] = include_bytes!("data/clip-1280x720.kvc");

#[test]
fn the_clip_is_three_seconds_of_720p_with_a_key_picture_every_second() {
    let clip = Clip::parse(CLIP).expect("the clip parses");
    assert_eq!(clip.config.size, Some((1280, 720)));
    assert_eq!(clip.len(), 90);
    let keys: Vec<usize> = clip
        .units()
        .enumerate()
        .filter(|(_, unit)| unit.key)
        .map(|(index, _)| index)
        .collect();
    assert_eq!(keys, [0, 30, 60]);
}

#[cfg(all(feature = "decode", not(target_arch = "wasm32")))]
mod native {
    use super::CLIP;
    use kanto_video::clip::Clip;
    use kanto_video::{NativeDecoder, Output, Picture};

    /// Decodes the whole clip, a picture wanted only where `want` says; the pictures out.
    fn decode_clip(
        decoder: &mut NativeDecoder,
        want: impl Fn(usize) -> bool,
    ) -> Vec<(usize, (u32, u32))> {
        let clip = Clip::parse(CLIP).unwrap();
        decoder.configure(&clip.config).unwrap();
        let mut pictures = Vec::new();
        for (index, unit) in clip.units().enumerate() {
            if let Some(picture) = decoder.decode(&unit, want(index)).unwrap() {
                if let Picture::Bgra {
                    width,
                    height,
                    pixels,
                } = &picture
                {
                    assert_eq!(pixels.len(), *width as usize * *height as usize * 4);
                }
                pictures.push((index, picture.size()));
                decoder.recycle(picture);
            }
        }
        pictures
    }

    #[test]
    fn the_software_decoder_gives_every_picture_of_the_clip() {
        let mut decoder = kanto_video::open_software(Output::Bgra).expect("OpenH264 starts");
        assert_eq!(decoder.kind().to_string(), "openh264 (software)");
        let pictures = decode_clip(&mut decoder, |_| true);
        assert_eq!(pictures.len(), 90);
        assert!(pictures.iter().all(|(_, size)| *size == (1280, 720)));
    }

    #[test]
    fn unwanted_pictures_are_decoded_but_not_handed_out() {
        let mut decoder = kanto_video::open_software(Output::Bgra).unwrap();
        let pictures = decode_clip(&mut decoder, |index| index % 10 == 9);
        let indexes: Vec<usize> = pictures.iter().map(|(index, _)| *index).collect();
        assert_eq!(indexes, [9, 19, 29, 39, 49, 59, 69, 79, 89]);
    }

    #[test]
    fn the_best_decoder_here_gives_every_picture_of_the_clip() {
        // The video hardware where this machine has one, else OpenH264.
        let mut decoder = kanto_video::open(Output::Bgra).expect("a decoder starts");
        let pictures = decode_clip(&mut decoder, |_| true);
        assert_eq!(
            pictures.len(),
            90,
            "{} gave {} pictures",
            decoder.kind(),
            pictures.len()
        );
        assert!(pictures.iter().all(|(_, size)| *size == (1280, 720)));
    }
}
