//! Hardware first, software when there is none or when it fails while running.

use crate::{
    software::Software, AccessUnit, DecodeError, Decoder, DecoderKind, NativeDecoder, Output,
    Picture, StreamConfig,
};

pub(crate) fn open(output: Output) -> Option<NativeDecoder> {
    let (current, last_resort) = match hardware(&output) {
        Ok(decoder) => {
            if decoder.kind().hardware {
                tracing::info!(decoder = %decoder.kind(), "live video decodes on the video hardware");
            } else {
                tracing::info!(decoder = %decoder.kind(), "live video decodes in the system's own software decoder");
            }
            (decoder, false)
        }
        Err(why) => {
            tracing::info!("live video decodes in software: no hardware decoder ({why})");
            (software(&output)?, true)
        }
    };
    Some(Box::new(Switching {
        current,
        output,
        config: None,
        last_resort,
    }))
}

/// OpenH264, onto the window when the output is one.
pub(crate) fn software(output: &Output) -> Option<NativeDecoder> {
    match output {
        #[cfg(target_os = "android")]
        Output::Surface(window) => crate::mediacodec::software_on_surface(window),
        _ => Some(Box::new(Software::new()?)),
    }
}

#[cfg(all(target_os = "linux", feature = "vaapi"))]
pub(crate) fn hardware(output: &Output) -> Result<NativeDecoder, String> {
    crate::vaapi::open(output)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn hardware(output: &Output) -> Result<NativeDecoder, String> {
    crate::videotoolbox::open(output)
}

#[cfg(target_os = "windows")]
pub(crate) fn hardware(output: &Output) -> Result<NativeDecoder, String> {
    crate::mediafoundation::open(output)
}

#[cfg(target_os = "android")]
pub(crate) fn hardware(output: &Output) -> Result<NativeDecoder, String> {
    crate::mediacodec::open(output)
}

#[cfg(not(any(
    all(target_os = "linux", feature = "vaapi"),
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "android"
)))]
pub(crate) fn hardware(_output: &Output) -> Result<NativeDecoder, String> {
    Err("this build has no hardware decoder for this system".into())
}

/// Runs the system's decoder until it breaks, then OpenH264 for the rest of the stream.
struct Switching {
    current: NativeDecoder,
    output: Output,
    config: Option<StreamConfig>,
    /// The current decoder is OpenH264: nothing is left to switch to.
    last_resort: bool,
}

impl Switching {
    fn fall_back(&mut self, why: &str) -> Result<(), DecodeError> {
        if self.last_resort {
            return Err(DecodeError::Broken(why.to_owned()));
        }
        tracing::warn!(
            from = %self.current.kind(),
            "live video decoder failed ({why}); decoding in software from the next key picture"
        );
        let mut software = software(&self.output)
            .ok_or_else(|| DecodeError::Broken(format!("{why}; no software decoder either")))?;
        if let Some(config) = &self.config {
            software.configure(config)?;
        }
        self.current = software;
        self.last_resort = true;
        Ok(())
    }
}

impl Decoder for Switching {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        self.current.kind()
    }

    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError> {
        self.config = Some(config.clone());
        match self.current.configure(config) {
            Err(DecodeError::Broken(why)) => self.fall_back(&why),
            other => other,
        }
    }

    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Picture>, DecodeError> {
        match self.current.decode(unit, want) {
            Err(DecodeError::Broken(why)) => {
                self.fall_back(&why)?;
                // The software decoder starts at the next key picture.
                Err(DecodeError::NeedKey)
            }
            other => other,
        }
    }

    fn recycle(&mut self, picture: Picture) {
        self.current.recycle(picture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A decoder that breaks on its second unit.
    struct Flaky {
        decoded: u32,
        hardware: bool,
    }

    impl Decoder for Flaky {
        type Picture = Picture;
        fn kind(&self) -> DecoderKind {
            DecoderKind {
                name: "flaky",
                hardware: self.hardware,
            }
        }
        fn configure(&mut self, _: &StreamConfig) -> Result<(), DecodeError> {
            Ok(())
        }
        fn decode(&mut self, _: &AccessUnit<'_>, _: bool) -> Result<Option<Picture>, DecodeError> {
            self.decoded += 1;
            if self.decoded > 1 {
                return Err(DecodeError::Broken("gone".into()));
            }
            Ok(None)
        }
    }

    fn switching(hardware: bool) -> Switching {
        Switching {
            current: Box::new(Flaky {
                decoded: 0,
                hardware,
            }),
            output: Output::Bgra,
            config: None,
            last_resort: false,
        }
    }

    #[test]
    fn a_broken_hardware_decoder_hands_over_to_software_once() {
        let mut decoder = switching(true);
        let unit = AccessUnit {
            key: true,
            data: &[0, 0, 0, 1, 0x65],
            length_size: 4,
        };
        assert!(matches!(decoder.decode(&unit, true), Ok(None)));
        assert_eq!(decoder.kind().name, "flaky");
        assert_eq!(
            decoder.decode(&unit, true).err(),
            Some(DecodeError::NeedKey)
        );
        assert_eq!(
            decoder.kind(),
            DecoderKind {
                name: "openh264",
                hardware: false
            }
        );
        assert!(
            decoder.fall_back("again").is_err(),
            "software is the last resort"
        );
    }

    #[test]
    fn a_broken_system_software_decoder_also_hands_over_to_openh264() {
        // Android's own software codec is not the last resort: OpenH264 still is.
        let mut decoder = switching(false);
        let unit = AccessUnit {
            key: true,
            data: &[0, 0, 0, 1, 0x65],
            length_size: 4,
        };
        assert!(matches!(decoder.decode(&unit, true), Ok(None)));
        assert_eq!(
            decoder.decode(&unit, true).err(),
            Some(DecodeError::NeedKey)
        );
        assert_eq!(decoder.kind().name, "openh264");
    }
}
