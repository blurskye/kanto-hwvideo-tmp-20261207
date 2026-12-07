//! Microphone clips for dictation: 16 kHz, mono, 16-bit WAV. GPUI has no audio input. On
//! Windows and macOS the client's capture (cpal) records the default microphone; on Linux, where
//! cpal needs the ALSA development library to build, this machine's own recorder (PipeWire,
//! PulseAudio, ALSA or SoX) writes the clip into a private WAV file.
use std::time::Duration;

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub use device::{available, Recorder};
pub use kanto_client::audio_capture::{BYTES_PER_SECOND, WAV_HEADER};
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub use system::{available, Recorder};

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod device {
    use kanto_client::audio_capture::{self, Capture};

    /// Whether this machine has a microphone to listen to.
    pub fn available() -> bool {
        audio_capture::available()
    }

    /// A clip being recorded from the default microphone. Dropping it stops listening and
    /// drops what it heard.
    pub struct Recorder(Capture);

    impl Recorder {
        pub fn start() -> std::io::Result<Self> {
            Capture::start().map(Self)
        }

        /// Stop listening and return the clip. This waits for the audio thread; run it off the
        /// UI thread.
        pub fn finish(self) -> std::io::Result<Vec<u8>> {
            self.0.finish()
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod system {
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    /// The recorders tried in turn, each with its arguments for a 16 kHz mono 16-bit WAV.
    const RECORDERS: [(&str, &[&str]); 4] = [
        (
            "pw-record",
            &["--rate", "16000", "--channels", "1", "--format", "s16"],
        ),
        (
            "parecord",
            &[
                "--rate=16000",
                "--channels=1",
                "--format=s16le",
                "--file-format=wav",
            ],
        ),
        (
            "arecord",
            &["-q", "-f", "S16_LE", "-r", "16000", "-c", "1", "-t", "wav"],
        ),
        ("rec", &["-q", "-c", "1", "-r", "16000", "-b", "16"]),
    ];

    /// How long a recorder may take to write its file after it is asked to stop.
    const STOP_WAIT: Duration = Duration::from_secs(3);

    #[cfg(unix)]
    fn is_executable(path: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }

    #[cfg(not(unix))]
    fn is_executable(_: &Path) -> bool {
        false
    }

    /// Whether this machine has a recorder to listen with.
    pub fn available() -> bool {
        program().is_some()
    }

    /// The first recorder on this machine's PATH, with its arguments.
    fn program() -> Option<(PathBuf, &'static [&'static str])> {
        let path = std::env::var_os("PATH")?;
        RECORDERS.iter().find_map(|(name, args)| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(name))
                .find(|candidate| is_executable(candidate))
                .map(|program| (program, *args))
        })
    }

    /// A clip being recorded. Dropping it stops the recorder and deletes the clip.
    pub struct Recorder {
        child: Option<Child>,
        path: PathBuf,
    }

    impl Recorder {
        pub fn start() -> std::io::Result<Self> {
            let (program, args) = program().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "no recorder on this machine")
            })?;
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos());
            let path = std::env::temp_dir().join(format!(
                "kanto-dictation-{}-{stamp}.wav",
                std::process::id()
            ));
            // Your voice: the file exists, readable only by you, before the recorder writes to it.
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(&path)?;
            let mut recorder = Self { child: None, path };
            let child = Command::new(program)
                .args(args)
                .arg(&recorder.path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            recorder.child = Some(child);
            Ok(recorder)
        }

        /// Stop the way Ctrl+C would, so the recorder finishes its WAV file, then read the clip.
        /// This waits for the recorder; run it off the UI thread.
        pub fn finish(mut self) -> std::io::Result<Vec<u8>> {
            if let Some(mut child) = self.child.take() {
                interrupt(&mut child);
                let asked = Instant::now();
                while child.try_wait()?.is_none() {
                    if asked.elapsed() > STOP_WAIT {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            std::fs::read(&self.path)
        }
    }

    #[cfg(unix)]
    fn interrupt(child: &mut Child) {
        let Ok(pid) = i32::try_from(child.id()) else {
            let _ = child.kill();
            return;
        };
        // SAFETY: kill only signals the recorder this Recorder started and has not reaped yet.
        unsafe {
            libc::kill(pid, libc::SIGINT);
        }
    }

    #[cfg(not(unix))]
    fn interrupt(child: &mut Child) {
        let _ = child.kill();
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn every_recorder_writes_a_16khz_mono_clip() {
            for (_, args) in super::RECORDERS {
                assert!(args.iter().any(|arg| arg.contains("16000")));
            }
        }
    }
}

/// The listening row's time: 0:07, 1:32.
pub fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listening_time_reads_as_minutes_and_seconds() {
        assert_eq!(clock(Duration::from_millis(7_400)), "0:07");
        assert_eq!(clock(Duration::from_secs(92)), "1:32");
    }
}
