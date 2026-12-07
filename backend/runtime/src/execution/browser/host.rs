//! What a browser session needs from the computer it runs on.
//!
//! Linux: `agentfox embed` runs inside a private cage compositor with a PulseAudio null
//! sink, and a person's input goes to the display's own pointer and keyboard.
//! Windows and macOS: `agentfox embed` starts on its own and opens the engine's own
//! hidden window, the engine plays its sound into its own sink and sends it on the
//! picture socket, and a person's input goes to the engine on that socket.
use super::{screen::Screen, BrowserRuntime};
#[cfg(target_os = "linux")]
use crate::browser::launch::{Cause, Step};
use crate::browser::launch::{Deadline, Failure};
use kanto_browser_input::Injector;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
pub(crate) use super::display::{Renderer, RendererChoice};

/// Windows and macOS draw in the engine's own window; there is nothing to choose.
#[cfg(not(target_os = "linux"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Renderer {
    Window,
}

#[cfg(not(target_os = "linux"))]
impl Renderer {
    pub(crate) fn as_str(self) -> &'static str {
        "window"
    }

    pub(crate) fn fallback(self) -> Option<Self> {
        None
    }
}

#[cfg(not(target_os = "linux"))]
#[derive(Default)]
pub(crate) struct RendererChoice;

#[cfg(not(target_os = "linux"))]
impl RendererChoice {
    pub(crate) fn pick(&self) -> Renderer {
        Renderer::Window
    }

    pub(crate) fn gles2_failed(&self) -> bool {
        false
    }
}

/// On Windows and macOS the helper sizes the browser window to the page; on Linux the
/// window fills the display, which `Screen` sizes.
pub(crate) const HELPER_SIZES_WINDOW: bool = cfg!(not(target_os = "linux"));

/// The session's share of this computer: its display tools and, on Linux, its null sink.
pub(crate) struct Host {
    #[cfg(target_os = "linux")]
    cage: PathBuf,
    #[cfg(target_os = "linux")]
    audio: Option<super::audio::Server>,
}

impl Host {
    /// Finds the display tools this computer needs.
    pub(crate) fn find() -> Result<Self, Failure> {
        #[cfg(target_os = "linux")]
        {
            let cage = super::tool("cage").ok_or_else(|| {
                Failure::new(
                    Step::Toolchain,
                    Cause::Missing,
                    "Browser sessions need cage on this runtime.",
                )
            })?;
            Ok(Self { cage, audio: None })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(Self {})
        }
    }

    /// Starts what must run before the helper: Linux's private null sink, which the
    /// engine's sound is timed by.
    pub(crate) async fn prepare(
        &mut self,
        display_dir: &Path,
        deadline: &Deadline,
    ) -> Result<(), Failure> {
        #[cfg(target_os = "linux")]
        {
            self.audio = Some(super::audio::Server::start(display_dir, deadline).await?);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (display_dir, deadline);
        Ok(())
    }

    /// The program and arguments that start the helper.
    pub(crate) fn helper(&self, runtime: &BrowserRuntime) -> (PathBuf, Vec<String>) {
        #[cfg(target_os = "linux")]
        {
            (
                self.cage.clone(),
                vec![
                    "--".to_owned(),
                    runtime.agentfox.to_string_lossy().into_owned(),
                    "embed".to_owned(),
                ],
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            (runtime.agentfox.clone(), vec!["embed".to_owned()])
        }
    }

    /// The helper's whole environment. It starts from nothing, so the browser sees none
    /// of the daemon's own settings.
    pub(crate) fn environment(
        &self,
        runtime: &BrowserRuntime,
        home: &Path,
        display_dir: &Path,
        renderer: Renderer,
    ) -> Vec<(&'static str, String)> {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let mut environment = vec![("AGENTFOX_ENGINE_BROWSER", text(&runtime.engine))];
        #[cfg(target_os = "linux")]
        {
            let home = text(home);
            environment.extend([
                ("HOME", home.clone()),
                ("XDG_CONFIG_HOME", format!("{home}/.config")),
                ("XDG_CACHE_HOME", format!("{home}/.cache")),
                ("XDG_DATA_HOME", format!("{home}/.local/share")),
                ("PULSE_SINK", "browser".to_owned()),
                ("ALSA_CONFIG_PATH", text(&display_dir.join("alsa.conf"))),
                ("PULSE_CLIENTCONFIG", text(&display_dir.join("client.conf"))),
                ("JACK_NO_START_SERVER", "1".to_owned()),
                ("JACK_DEFAULT_SERVER", "kanto-no-host-audio".to_owned()),
                ("PIPEWIRE_REMOTE", "kanto-no-host-audio".to_owned()),
                ("PATH", std::env::var("PATH").unwrap_or_default()),
                ("LANG", "C.UTF-8".to_owned()),
                (
                    "PULSE_SERVER",
                    format!("unix:{}", text(&display_dir.join("native"))),
                ),
            ]);
            // The engine finds FFmpeg by library name, as Firefox does on any Linux desktop.
            if let Some(libraries) = &runtime.libraries {
                environment.push(("LD_LIBRARY_PATH", text(libraries)));
            }
            // The toolchain's fonts, on top of the system's own.
            if let Some(fonts) = &runtime.fonts {
                environment.push(("FONTCONFIG_FILE", text(fonts)));
            }
            environment.extend(super::display::environment(display_dir, renderer));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (display_dir, renderer);
            environment.extend([
                ("HOME", text(home)),
                ("AGENTFOX_EMBEDDED_WINDOW", "1".to_owned()),
                // Engine patch 0029: no sound device of the machine is opened.
                ("AGENTFOX_AUDIO_SINK", "1".to_owned()),
            ]);
            #[cfg(target_os = "macos")]
            environment.push(("MOZ_APP_NO_DOCK", "1".to_owned()));
            environment.extend(passed_on());
        }
        environment
    }

    /// The person's input, once the browser runs. On Linux it connects to the display
    /// now, so a display without input devices fails the launch.
    pub(crate) fn input(&self, display_dir: &Path, screen: &Screen) -> std::io::Result<Injector> {
        #[cfg(target_os = "linux")]
        {
            let _ = screen;
            Injector::start(display_dir.to_owned())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = display_dir;
            let input = Injector::engine(screen.input());
            screen.set_acks(Some(input.clone()));
            Ok(input)
        }
    }

    /// Resolves if the null sink stops. Elsewhere there is none, so never.
    pub(crate) async fn stopped(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(audio) = &mut self.audio {
            return audio.stopped().await;
        }
        std::future::pending().await
    }

    /// The end of the null sink's stderr, for the log.
    pub(crate) async fn stderr_tail(&self, limit: usize) -> String {
        #[cfg(target_os = "linux")]
        if let Some(audio) = &self.audio {
            return audio.stderr_tail(limit).await;
        }
        let _ = limit;
        String::new()
    }

    pub(crate) async fn shutdown(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(audio) = &mut self.audio {
            audio.shutdown().await;
        }
    }
}

/// The tools this computer lacks for browser sessions, beyond AgentFox itself.
pub(crate) fn missing_tools() -> Vec<&'static str> {
    #[cfg(target_os = "linux")]
    {
        ["cage", "pulseaudio", "parec", "wlr-randr"]
            .into_iter()
            .filter(|name| super::tool(name).is_none())
            .collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// What the engine needs from the daemon's own environment on Windows and macOS: the
/// system's folders and search path, nothing of the daemon's own settings.
#[cfg(not(target_os = "linux"))]
fn passed_on() -> Vec<(&'static str, String)> {
    #[cfg(windows)]
    const PASSED_ON: &[&str] = &[
        "SystemRoot",
        "SystemDrive",
        "windir",
        "TEMP",
        "TMP",
        "PATH",
        "PATHEXT",
        "ComSpec",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "CommonProgramFiles",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
        "USERNAME",
        "USERDOMAIN",
        "OS",
    ];
    #[cfg(not(windows))]
    const PASSED_ON: &[&str] = &["PATH", "TMPDIR", "USER", "LOGNAME", "LANG"];
    PASSED_ON
        .iter()
        .filter_map(|name| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.is_empty())
                .map(|value| (*name, value))
        })
        .collect()
}
