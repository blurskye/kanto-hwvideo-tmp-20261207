//! H.264 encoders for probes and round-trip checks: the video hardware first (VA-API on
//! Linux, VideoToolbox on macOS and iOS, the GPU's Media Foundation encoder on Windows),
//! OpenH264 in software last. Real time: no B-frames, no reordering, one access unit out
//! for every picture in.

#[cfg(target_os = "windows")]
mod mediafoundation;
mod software;
#[cfg(all(target_os = "linux", feature = "vaapi"))]
mod vaapi;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod videotoolbox;

/// Which encoder is running, as reports and logs name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderKind {
    /// "vaapi", "videotoolbox", "mediafoundation" or "openh264".
    pub name: &'static str,
    /// Encoding on the video hardware. False for OpenH264.
    pub hardware: bool,
}

impl std::fmt::Display for EncoderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = if self.hardware {
            "hardware"
        } else {
            "software"
        };
        write!(f, "{} ({path})", self.name)
    }
}

/// One H.264 encoder for pictures of the size it was opened with.
pub trait Encoder {
    fn kind(&self) -> EncoderKind;

    /// Encodes one BGRA picture (`width * 4` bytes a row) into one Annex B access unit.
    /// `key` asks for a key picture, which then carries the parameter sets.
    fn encode(
        &mut self,
        bgra: &[u8],
        width: u32,
        height: u32,
        key: bool,
    ) -> Result<Vec<u8>, String>;
}

/// The best encoder this system has: its video hardware first, OpenH264 when there is
/// none. `bitrate` is in bits per second. None only when not even OpenH264 starts (it
/// needs an even width and height).
pub fn open(width: u32, height: u32, fps: u32, bitrate: u32) -> Option<Box<dyn Encoder + Send>> {
    match open_hardware(width, height, fps, bitrate) {
        Ok(encoder) => {
            tracing::info!(encoder = %encoder.kind(), "encoding on the video hardware");
            Some(encoder)
        }
        Err(why) => {
            tracing::info!("encoding in software: no hardware encoder ({why})");
            open_software(width, height, fps, bitrate)
        }
    }
}

/// The video hardware's encoder alone, or why this system has none.
pub fn open_hardware(
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
) -> Result<Box<dyn Encoder + Send>, String> {
    check(width, height, fps)?;
    hardware(width, height, fps, bitrate)
}

/// OpenH264 alone.
pub fn open_software(
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
) -> Option<Box<dyn Encoder + Send>> {
    check(width, height, fps).ok()?;
    Some(Box::new(software::Software::new(
        width, height, fps, bitrate,
    )?))
}

/// Sizes every encoder here takes: even, non-zero, within [`crate::MAX_PIXELS`].
fn check(width: u32, height: u32, fps: u32) -> Result<(), String> {
    let pixels = u64::from(width) * u64::from(height);
    if width == 0 || height == 0 || width % 2 == 1 || height % 2 == 1 || pixels > crate::MAX_PIXELS
    {
        return Err(format!(
            "{width}x{height} is not an even size up to the largest picture"
        ));
    }
    if fps == 0 {
        return Err("a frame rate of 0".into());
    }
    Ok(())
}

/// The picture handed to `encode` is the size the encoder was opened with.
fn check_picture(bgra: &[u8], width: u32, height: u32, opened: (u32, u32)) -> Result<(), String> {
    if (width, height) != opened {
        return Err(format!(
            "a {width}x{height} picture for an encoder opened at {}x{}",
            opened.0, opened.1
        ));
    }
    if bgra.len() < width as usize * height as usize * 4 {
        return Err(format!(
            "{} bytes are not a {width}x{height} BGRA picture",
            bgra.len()
        ));
    }
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "vaapi"))]
fn hardware(
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
) -> Result<Box<dyn Encoder + Send>, String> {
    Ok(Box::new(vaapi::Vaapi::new(width, height, fps, bitrate)?))
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn hardware(
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
) -> Result<Box<dyn Encoder + Send>, String> {
    Ok(Box::new(videotoolbox::VideoToolbox::new(
        width, height, fps, bitrate,
    )?))
}

#[cfg(target_os = "windows")]
fn hardware(
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
) -> Result<Box<dyn Encoder + Send>, String> {
    Ok(Box::new(mediafoundation::MediaFoundation::new(
        width, height, fps, bitrate,
    )?))
}

#[cfg(not(any(
    all(target_os = "linux", feature = "vaapi"),
    target_os = "macos",
    target_os = "ios",
    target_os = "windows"
)))]
fn hardware(
    _width: u32,
    _height: u32,
    _fps: u32,
    _bitrate: u32,
) -> Result<Box<dyn Encoder + Send>, String> {
    Err("this build has no hardware encoder for this system".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_pictures_are_checked() {
        assert!(check(1280, 720, 30).is_ok());
        assert!(check(1281, 720, 30).is_err(), "odd width");
        assert!(check(0, 720, 30).is_err());
        assert!(check(8192, 8192, 30).is_err(), "too many pixels");
        assert!(check(64, 64, 0).is_err());
        let picture = vec![0u8; 16 * 4];
        assert!(check_picture(&picture, 4, 4, (4, 4)).is_ok());
        assert!(
            check_picture(&picture, 4, 4, (8, 4)).is_err(),
            "not the opened size"
        );
        assert!(
            check_picture(&picture[..60], 4, 4, (4, 4)).is_err(),
            "short buffer"
        );
    }

    #[test]
    fn kinds_say_hardware_or_software() {
        let kind = EncoderKind {
            name: "openh264",
            hardware: false,
        };
        assert_eq!(kind.to_string(), "openh264 (software)");
        let kind = EncoderKind {
            name: "vaapi",
            hardware: true,
        };
        assert_eq!(kind.to_string(), "vaapi (hardware)");
    }
}
