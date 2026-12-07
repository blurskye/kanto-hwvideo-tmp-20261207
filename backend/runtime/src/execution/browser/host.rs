//! What a browser session needs from the computer it runs on.
//!
//! Linux: `agentfox embed` runs inside a private cage compositor, and a person's input
//! goes to the display's own pointer and keyboard.
//! Windows and macOS: `agentfox embed` starts on its own and opens the engine's own
//! hidden window, and a person's input goes to the engine on the picture socket.
//! Everywhere the engine plays its sound into its own sink and sends it on the picture
//! socket (engine patch 0029); no sound device or sound server of the machine is used.
use super::{screen::Screen, BrowserRuntime};
use crate::browser::launch::{Cause, Failure, Step};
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

/// The session's share of this computer: on Linux, its display.
pub(crate) struct Host {
    #[cfg(target_os = "linux")]
    cage: PathBuf,
    /// The session uses the package's software GL (kanto-platform's software_gl).
    #[cfg(target_os = "linux")]
    software_gl: bool,
    /// The browser's environment for this session, set up in its own directory.
    environment: Vec<(String, String)>,
}

impl Host {
    /// Checks the browser is all there and sets it up in `run_dir`, the session's own
    /// private directory, before anything starts.
    pub(crate) fn find(runtime: &BrowserRuntime, run_dir: &Path) -> Result<Self, Failure> {
        let missing = runtime.missing();
        if !missing.is_empty() {
            return Err(Failure::new(
                Step::Toolchain,
                Cause::Missing,
                format!(
                    "Browser sessions need {} on this runtime.",
                    missing.join(", ")
                ),
            ));
        }
        let setup = runtime.session_environment(run_dir).map_err(|error| {
            Failure::new(
                Step::Toolchain,
                Cause::of_io(&error),
                format!("The browser could not be set up for this session: {error}"),
            )
        })?;
        Ok(Self {
            #[cfg(target_os = "linux")]
            cage: runtime.cage.clone().unwrap_or_default(),
            #[cfg(target_os = "linux")]
            software_gl: setup.software_gl,
            environment: setup.environment,
        })
    }

    /// The renderer this session's display uses: `wanted`, but software on the package's
    /// software GL, whose gbm (Mesa 20.3) lacks what cage's GPU renderer needs.
    pub(crate) fn renderer(&self, wanted: Renderer) -> Renderer {
        #[cfg(target_os = "linux")]
        if self.software_gl {
            return Renderer::Pixman;
        }
        wanted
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
    ) -> Vec<(&str, String)> {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let mut environment = vec![
            ("AGENTFOX_ENGINE_BROWSER", text(&runtime.engine)),
            // Engine patch 0029: no sound device of the machine is opened.
            ("AGENTFOX_AUDIO_SINK", "1".to_owned()),
        ];
        #[cfg(target_os = "linux")]
        {
            let home = text(home);
            environment.extend([
                ("HOME", home.clone()),
                ("XDG_CONFIG_HOME", format!("{home}/.config")),
                ("XDG_CACHE_HOME", format!("{home}/.cache")),
                ("XDG_DATA_HOME", format!("{home}/.local/share")),
                ("PATH", std::env::var("PATH").unwrap_or_default()),
                ("LANG", "C.UTF-8".to_owned()),
            ]);
            environment.extend(super::display::environment(display_dir, renderer));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (display_dir, renderer);
            environment.extend([
                ("HOME", text(home)),
                ("AGENTFOX_EMBEDDED_WINDOW", "1".to_owned()),
            ]);
            #[cfg(target_os = "macos")]
            environment.push(("MOZ_APP_NO_DOCK", "1".to_owned()));
            environment.extend(passed_on());
        }
        // The package's libraries and data, or a development shell's.
        environment.extend(
            self.environment
                .iter()
                .map(|(key, value)| (key.as_str(), value.clone())),
        );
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
