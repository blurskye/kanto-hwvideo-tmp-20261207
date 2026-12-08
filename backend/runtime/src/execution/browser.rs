//! Physical browser processes: the AgentFox engine and its control plane, `agentfox
//! embed`, running as the session's protocol helper. `host` holds what differs per
//! operating system: on Linux a private cage compositor, on Windows and macOS the
//! engine's own hidden window. `screen` relays the engine's pictures and sound.
//!
//! The browser ships inside the daemon package, as `browser/` beside the daemon program:
//! `agentfox`, the engine (`engine/` on Linux and Windows, `AgentFox.app` on macOS) and,
//! on Linux, cage and the libraries and data the engine brings (`lib/`, `share/`).
// Windows builds the physical layer before its session domain uses it.
#![cfg_attr(not(unix), allow(dead_code))]
#[cfg(target_os = "linux")]
pub(crate) mod display;
#[cfg(target_os = "linux")]
pub(crate) mod flv;
pub(crate) mod helper;
pub(crate) mod host;
pub(crate) mod screen;

use std::path::{Path, PathBuf};

/// The browser folder beside the daemon program.
const PACKAGE_FOLDER: &str = "browser";
#[cfg(windows)]
const AGENTFOX: &[&str] = &["agentfox.exe"];
#[cfg(not(windows))]
const AGENTFOX: &[&str] = &["agentfox"];
#[cfg(windows)]
const ENGINE: &[&str] = &["engine", "agentfox.exe"];
#[cfg(target_os = "macos")]
const ENGINE: &[&str] = &["AgentFox.app", "Contents", "MacOS", "agentfox"];
#[cfg(not(any(windows, target_os = "macos")))]
const ENGINE: &[&str] = &["engine", "agentfox"];

/// The package's environment for the browser's processes: KEY=VALUE lines, with §@ROOT@§
/// for the browser folder and §@RUN@§ for the session's own directory.
#[cfg(target_os = "linux")]
const ENVIRONMENT_FILE: &str = "share/environment";
/// Settings files the package's fontconfig and gdk-pixbuf read, which take only absolute
/// paths: each session writes its own copy, with the paths filled in, to its directory.
#[cfg(target_os = "linux")]
const SESSION_FILES: &[(&str, &str)] = &[
    ("share/fontconfig/fonts.conf.in", "fonts.conf"),
    ("share/gdk-pixbuf/loaders.cache.in", "loaders.cache"),
];
/// The libraries both the browser and the GPU driver load, of which each session uses
/// the newer copy, ours or the system's (kanto-platform's newer_wins).
#[cfg(target_os = "linux")]
const NEWER_WINS: &str = "lib/newer-wins";
/// The package's software GL, which a session uses only on a computer without EGL,
/// GLES or gbm of its own (kanto-platform's software_gl), and the environment laid over
/// `share/environment` then.
#[cfg(target_os = "linux")]
const FALLBACK: &str = "lib/fallback";
#[cfg(target_os = "linux")]
const FALLBACK_ENVIRONMENT_FILE: &str = "share/fallback/environment";

/// One session's browser environment, and whether it uses the package's software GL.
#[derive(Debug)]
pub(crate) struct SessionSetup {
    pub(crate) environment: Vec<(String, String)>,
    pub(crate) software_gl: bool,
}
/// What a development build passes on from the daemon's own environment: the
/// libraries and fonts of the shell it was started from.
#[cfg(target_os = "linux")]
const DEVELOPMENT_PASSED_ON: &[&str] = &["LD_LIBRARY_PATH", "FONTCONFIG_FILE"];

#[cfg(target_os = "linux")]
fn find_executable(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter_map(|directory| std::path::absolute(directory.join(name)).ok())
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Windows has no execute bit: any file can be started.
#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.metadata().is_ok_and(|meta| meta.is_file())
}

/// The installed browser. Every path is explicit: nothing searches the host for a
/// browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BrowserRuntime {
    /// AgentFox's control plane. `agentfox embed` is the session's protocol helper.
    pub(crate) agentfox: PathBuf,
    /// The pinned AgentFox engine the helper launches.
    pub(crate) engine: PathBuf,
    /// The private compositor the browser draws in.
    #[cfg(target_os = "linux")]
    pub(crate) cage: Option<PathBuf>,
    /// The packaged browser folder on Linux. Each session sets up its libraries and
    /// settings files from it in a directory of its own (`session_environment`).
    #[cfg(target_os = "linux")]
    pub(crate) package: Option<PathBuf>,
    /// What the browser's processes get besides what the host sets: a development
    /// shell's libraries and fonts, or the package's `share/environment` as written.
    pub(crate) environment: Vec<(String, String)>,
}

impl BrowserRuntime {
    /// A complete development override, or the browser folder shipped beside this
    /// program. Neither downloads anything.
    pub(crate) fn from_installation() -> Option<Self> {
        if ["KANTO_BROWSER_AGENTFOX", "KANTO_BROWSER_ENGINE"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            return Self::from_environment();
        }
        let root = std::env::current_exe().ok()?.parent()?.join(PACKAGE_FOLDER);
        root.is_dir().then(|| Self::from_package(&root))
    }

    /// The browser folder at `root`. Missing pieces are named by `missing`.
    fn from_package(root: &Path) -> Self {
        let under = |parts: &[&str]| {
            parts
                .iter()
                .fold(root.to_owned(), |path, part| path.join(part))
        };
        let runtime = Self {
            agentfox: under(AGENTFOX),
            engine: under(ENGINE),
            #[cfg(target_os = "linux")]
            cage: Some(root.join("cage")),
            #[cfg(target_os = "linux")]
            package: Some(root.to_owned()),
            #[cfg(target_os = "linux")]
            environment: package_environment(root),
            #[cfg(not(target_os = "linux"))]
            environment: Vec::new(),
        };
        tracing::info!(
            target: crate::browser::launch::LOG_TARGET,
            root = %root.display(),
            environment = %runtime.described_environment(),
            "browser sessions use the packaged browser"
        );
        runtime
    }

    /// Read once at installation composition from `KANTO_BROWSER_AGENTFOX` and
    /// `KANTO_BROWSER_ENGINE`, for development. Both must be programs.
    pub(crate) fn from_environment() -> Option<Self> {
        let path = |key: &str| std::path::absolute(std::env::var_os(key)?).ok();
        let runtime = Self {
            agentfox: path("KANTO_BROWSER_AGENTFOX")?,
            engine: path("KANTO_BROWSER_ENGINE")?,
            #[cfg(target_os = "linux")]
            cage: find_executable("cage"),
            #[cfg(target_os = "linux")]
            package: None,
            #[cfg(target_os = "linux")]
            environment: DEVELOPMENT_PASSED_ON
                .iter()
                .filter_map(|key| {
                    let value = std::env::var(key).ok().filter(|value| !value.is_empty())?;
                    Some((key.to_string(), value))
                })
                .collect(),
            #[cfg(not(target_os = "linux"))]
            environment: Vec::new(),
        };
        if !(is_executable(&runtime.agentfox) && is_executable(&runtime.engine)) {
            return None;
        }
        tracing::info!(
            target: crate::browser::launch::LOG_TARGET,
            agentfox = %runtime.agentfox.display(),
            engine = %runtime.engine.display(),
            environment = %runtime.described_environment(),
            "browser sessions use the development browser"
        );
        Some(runtime)
    }

    /// What of the browser is missing now, by name.
    pub(crate) fn missing(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if !is_executable(&self.agentfox) {
            missing.push("agentfox");
        }
        if !is_executable(&self.engine) {
            missing.push("engine");
        }
        #[cfg(target_os = "linux")]
        if !self.cage.as_deref().is_some_and(is_executable) {
            missing.push("cage");
        }
        #[cfg(target_os = "linux")]
        if self
            .package
            .as_ref()
            .is_some_and(|root| !root.join(ENVIRONMENT_FILE).is_file())
        {
            missing.push("share/environment");
        }
        #[cfg(target_os = "linux")]
        if self.package.as_ref().is_some_and(|root| {
            root.join(FALLBACK).is_dir() && !root.join(FALLBACK_ENVIRONMENT_FILE).is_file()
        }) {
            missing.push("share/fallback/environment");
        }
        missing
    }

    /// The environment of one session's browser, set up in `run`, the session's own
    /// private directory. A packaged browser gets `run/newer-wins/` with a link to the
    /// newer copy of each library of `lib/newer-wins/`, its settings files with absolute
    /// paths, and its `share/environment` with `@ROOT@` and `@RUN@` filled in, with
    /// `share/fallback/environment` laid over it when it uses the package's software GL.
    /// A development browser gets its environment as it is.
    pub(crate) fn session_environment(&self, run: &Path) -> std::io::Result<SessionSetup> {
        #[cfg(target_os = "linux")]
        if let Some(root) = &self.package {
            return packaged_session(root, &self.environment, run);
        }
        let _ = run;
        Ok(SessionSetup {
            environment: self.environment.clone(),
            software_gl: false,
        })
    }

    /// The programs, a session's environment and whether it uses the package's software
    /// GL as JSON, for package checks that run the browser without the daemon
    /// (`kanto-daemon --browser-runtime RUN`).
    pub(crate) fn describe(&self, setup: &SessionSetup) -> serde_json::Value {
        let path = |path: &Path| serde_json::Value::from(path.to_string_lossy());
        let environment: serde_json::Map<_, _> = setup
            .environment
            .iter()
            .map(|(key, value)| (key.clone(), value.as_str().into()))
            .collect();
        let mut description = serde_json::json!({
            "agentfox": path(&self.agentfox),
            "engine": path(&self.engine),
            "environment": environment,
            "software_gl": setup.software_gl,
        });
        #[cfg(target_os = "linux")]
        {
            description["cage"] = self.cage.as_deref().map_or(serde_json::Value::Null, path);
        }
        description
    }

    fn described_environment(&self) -> String {
        self.environment
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The package's `share/environment`; nothing when it is missing, which `missing` names.
#[cfg(target_os = "linux")]
fn package_environment(root: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(root.join(ENVIRONMENT_FILE)) else {
        return Vec::new();
    };
    let (environment, unreadable) = parse_environment(&text);
    for line in unreadable {
        tracing::warn!(
            target: crate::browser::launch::LOG_TARGET,
            line,
            "the browser's share/environment has a line that is not KEY=VALUE"
        );
    }
    environment
}

/// KEY=VALUE lines. Blank lines and `#` comments are skipped; any other line is
/// returned apart.
#[cfg(target_os = "linux")]
fn parse_environment(text: &str) -> (Vec<(String, String)>, Vec<&str>) {
    let mut environment = Vec::new();
    let mut unreadable = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once('=') {
            Some((key, value))
                if key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
            {
                environment.push((key.to_owned(), value.to_owned()));
            }
            _ => unreadable.push(line),
        }
    }
    (environment, unreadable)
}

/// `environment` with `over` laid over it: a key both have takes `over`'s value in
/// its place, the others are added at the end.
#[cfg(target_os = "linux")]
fn overlay(
    mut environment: Vec<(String, String)>,
    over: Vec<(String, String)>,
) -> Vec<(String, String)> {
    for (key, value) in over {
        match environment.iter_mut().find(|(known, _)| *known == key) {
            Some(entry) => entry.1 = value,
            None => environment.push((key, value)),
        }
    }
    environment
}

/// One session's setup of the packaged browser at `root` in `run` (see
/// `BrowserRuntime::session_environment`). The library choices are logged in one line
/// at debug, and at info each one where ours is used over a copy the system has, which
/// is worth knowing on an old system, and the package's software GL when it is used.
#[cfg(target_os = "linux")]
fn packaged_session(
    root: &Path,
    environment: &[(String, String)],
    run: &Path,
) -> std::io::Result<SessionSetup> {
    let root_text = settings_path(root)?;
    let run_text = settings_path(run)?;
    let fill = |text: &str| {
        text.replace("@ROOT@", &root_text)
            .replace("@RUN@", &run_text)
    };
    let choice = kanto_platform::newer_wins::choose(&root.join(NEWER_WINS), root);
    for decision in choice
        .decisions
        .iter()
        .filter(|decision| decision.replaces_system())
    {
        tracing::info!(
            target: crate::browser::launch::LOG_TARGET,
            "browser library {decision}"
        );
    }
    tracing::debug!(
        target: crate::browser::launch::LOG_TARGET,
        "browser libraries: {}",
        choice
            .decisions
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    );
    let links = run.join("newer-wins");
    // A start that is tried again sets the links up afresh.
    match std::fs::remove_dir_all(&links) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    choice.link(&links)?;
    for (template, name) in SESSION_FILES {
        match std::fs::read_to_string(root.join(template)) {
            Ok(text) => std::fs::write(run.join(name), fill(&text))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let mut environment = environment.to_vec();
    let software_gl = root.join(FALLBACK).is_dir() && {
        let gl = kanto_platform::software_gl::choose(root);
        if gl.used() {
            tracing::info!(target: crate::browser::launch::LOG_TARGET, "browser {gl}");
        } else {
            tracing::debug!(target: crate::browser::launch::LOG_TARGET, "browser {gl}");
        }
        gl.used()
    };
    if software_gl {
        // `missing` names the file when the package lacks it.
        let text = std::fs::read_to_string(root.join(FALLBACK_ENVIRONMENT_FILE))?;
        let (over, unreadable) = parse_environment(&text);
        for line in unreadable {
            tracing::warn!(
                target: crate::browser::launch::LOG_TARGET,
                line,
                "the browser's share/fallback/environment has a line that is not KEY=VALUE"
            );
        }
        environment = overlay(environment, over);
    }
    Ok(SessionSetup {
        environment: environment
            .iter()
            .map(|(key, value)| (key.clone(), fill(value)))
            .collect(),
        software_gl,
    })
}

/// `path` as text for the settings files and search paths it goes into, which cannot
/// hold every character a path can.
#[cfg(target_os = "linux")]
fn settings_path(path: &Path) -> std::io::Result<String> {
    path.to_str()
        .filter(|text| {
            !text
                .chars()
                .any(|c| c.is_control() || "&<>\"'\\:".contains(c))
        })
        .map(str::to_owned)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "the browser's settings files cannot hold the path {}",
                    path.display()
                ),
            )
        })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("kanto-browser-{name}-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn program(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn missing_pieces_of_the_package_are_named() {
        let root = scratch("package");
        let runtime = BrowserRuntime::from_package(&root);
        #[cfg(target_os = "linux")]
        assert_eq!(
            runtime.missing(),
            ["agentfox", "engine", "cage", "share/environment"]
        );
        #[cfg(not(target_os = "linux"))]
        assert_eq!(runtime.missing(), ["agentfox", "engine"]);
        program(&root.join("agentfox"));
        // An engine that cannot be executed is no engine.
        let engine = ENGINE
            .iter()
            .fold(root.clone(), |path, part| path.join(part));
        std::fs::create_dir_all(engine.parent().unwrap()).unwrap();
        std::fs::write(&engine, b"").unwrap();
        #[cfg(target_os = "linux")]
        {
            program(&root.join("cage"));
            std::fs::create_dir_all(root.join("share")).unwrap();
            std::fs::write(root.join(ENVIRONMENT_FILE), b"").unwrap();
        }
        assert_eq!(runtime.missing(), ["engine"]);
        program(&engine);
        assert!(runtime.missing().is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_environment_file_holds_key_value_lines() {
        let text = "# The browser's environment\n\nLD_LIBRARY_PATH=@RUN@/newer-wins\n  \
                    XDG_DATA_DIRS=@ROOT@/share:/usr/share  \nnot a line\n1ST=x\nEMPTY=\n";
        let (environment, unreadable) = parse_environment(text);
        let pair = |key: &str, value: &str| (key.to_owned(), value.to_owned());
        assert_eq!(
            environment,
            [
                pair("LD_LIBRARY_PATH", "@RUN@/newer-wins"),
                pair("XDG_DATA_DIRS", "@ROOT@/share:/usr/share"),
                pair("EMPTY", ""),
            ]
        );
        assert_eq!(unreadable, ["not a line", "1ST=x"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_fallback_environment_is_laid_over_the_package_one() {
        let pair = |key: &str, value: &str| (key.to_owned(), value.to_owned());
        let (over, _) = parse_environment(
            "# software GL\nLD_LIBRARY_PATH=@RUN@/newer-wins:@ROOT@/lib:@ROOT@/lib/fallback\n\
             LIBGL_DRIVERS_PATH=@ROOT@/lib/fallback/dri\n",
        );
        assert_eq!(
            overlay(
                vec![
                    pair("LD_LIBRARY_PATH", "@RUN@/newer-wins:@ROOT@/lib"),
                    pair("XKB_CONFIG_ROOT", "@ROOT@/share/xkb"),
                ],
                over
            ),
            [
                pair(
                    "LD_LIBRARY_PATH",
                    "@RUN@/newer-wins:@ROOT@/lib:@ROOT@/lib/fallback"
                ),
                pair("XKB_CONFIG_ROOT", "@ROOT@/share/xkb"),
                pair("LIBGL_DRIVERS_PATH", "@ROOT@/lib/fallback/dri"),
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_fallback_without_its_environment_is_missing() {
        let root = scratch("fallback");
        let runtime = BrowserRuntime::from_package(&root);
        std::fs::create_dir_all(root.join(FALLBACK)).unwrap();
        assert!(runtime.missing().contains(&"share/fallback/environment"));
        std::fs::create_dir_all(root.join("share/fallback")).unwrap();
        std::fs::write(root.join(FALLBACK_ENVIRONMENT_FILE), b"").unwrap();
        assert!(!runtime.missing().contains(&"share/fallback/environment"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn each_session_gets_its_links_settings_files_and_environment() {
        let root = scratch("package");
        std::fs::create_dir_all(root.join("share/fontconfig")).unwrap();
        std::fs::create_dir_all(root.join(NEWER_WINS)).unwrap();
        std::fs::write(
            root.join(ENVIRONMENT_FILE),
            "LD_LIBRARY_PATH=@RUN@/newer-wins\nFONTCONFIG_FILE=@RUN@/fonts.conf\n\
             XKB_CONFIG_ROOT=@ROOT@/share/xkb\nGSETTINGS_BACKEND=memory\n",
        )
        .unwrap();
        std::fs::write(
            root.join("share/fontconfig/fonts.conf.in"),
            "<dir>@ROOT@/share/fonts</dir>",
        )
        .unwrap();
        let runtime = BrowserRuntime::from_package(&root);
        let run = scratch("run");
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let pair = |key: &str, value: String| (key.to_owned(), value);
        let setup = runtime.session_environment(&run).unwrap();
        // The package has no lib/fallback/, so it brings no software GL.
        assert!(!setup.software_gl);
        assert_eq!(
            setup.environment,
            [
                pair("LD_LIBRARY_PATH", text(&run.join("newer-wins"))),
                pair("FONTCONFIG_FILE", text(&run.join("fonts.conf"))),
                pair("XKB_CONFIG_ROOT", text(&root.join("share/xkb"))),
                pair("GSETTINGS_BACKEND", "memory".to_owned()),
            ]
        );
        assert_eq!(
            std::fs::read_to_string(run.join("fonts.conf")).unwrap(),
            format!("<dir>{}/share/fonts</dir>", root.display())
        );
        assert!(run.join("newer-wins").is_dir());
        // The package has no loaders.cache template, so none is written.
        assert!(!run.join("loaders.cache").exists());
        // A start that is tried again sets up the same directory again.
        runtime.session_environment(&run).unwrap();
        // A directory whose path the settings files cannot hold is refused.
        let odd = scratch("odd:path");
        assert_eq!(
            runtime.session_environment(&odd).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        for dir in [root, run, odd] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_development_browser_keeps_its_environment() {
        let runtime = BrowserRuntime {
            agentfox: PathBuf::from("/dev/agentfox"),
            engine: PathBuf::from("/dev/engine"),
            #[cfg(target_os = "linux")]
            cage: None,
            #[cfg(target_os = "linux")]
            package: None,
            environment: vec![("FONTCONFIG_FILE".into(), "/shell/fonts.conf".into())],
        };
        let run = scratch("development");
        let setup = runtime.session_environment(&run).unwrap();
        assert_eq!(setup.environment, runtime.environment);
        assert!(!setup.software_gl);
        assert!(!run.join("newer-wins").exists());
        std::fs::remove_dir_all(run).unwrap();
    }
}
