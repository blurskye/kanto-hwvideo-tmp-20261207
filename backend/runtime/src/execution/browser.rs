//! Physical browser processes: the AgentFox engine and its control plane, `agentfox
//! embed`, running as the session's protocol helper. `host` holds what differs per
//! operating system: on Linux a private cage compositor and PulseAudio null sink, on
//! Windows and macOS the engine's own hidden window. `screen` relays the engine's
//! pictures.
// Windows builds the physical layer before its session domain uses it.
#![cfg_attr(not(unix), allow(dead_code))]
#[cfg(target_os = "linux")]
pub(crate) mod audio;
#[cfg(target_os = "linux")]
pub(crate) mod display;
#[cfg(target_os = "linux")]
pub(crate) mod flv;
pub(crate) mod helper;
pub(crate) mod host;
pub(crate) mod screen;

use std::path::{Path, PathBuf};

/// A display or sound tool of the packaged toolchain, or else from `PATH`.
#[cfg(target_os = "linux")]
fn tool(name: &str) -> Option<PathBuf> {
    match packaged_root() {
        Some(root) => Some(root.join("bin").join(name)).filter(|path| is_executable(path)),
        None => find_executable(name),
    }
}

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

/// The installed browser toolchain. Every path is explicit: a missing variable leaves
/// browser sessions unavailable rather than searching the host for a browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BrowserRuntime {
    /// AgentFox's control plane. `agentfox embed` is the session's protocol helper.
    pub(crate) agentfox: PathBuf,
    /// The pinned AgentFox engine the helper launches.
    pub(crate) engine: PathBuf,
    /// FFmpeg, whose h264_vaapi (GPU) or libx264 the engine encodes its pictures with.
    /// Without it the engine sends no live pictures and viewers see the slower still
    /// pictures.
    pub(crate) libraries: Option<PathBuf>,
    /// The toolchain's font settings: the system's fonts plus fonts it ships, so pages
    /// render text on a computer with few fonts installed.
    pub(crate) fonts: Option<PathBuf>,
}

impl BrowserRuntime {
    /// A complete development override, or the immutable toolchain shipped with
    /// this executable. Neither path downloads software during runtime startup.
    pub(crate) fn from_installation() -> Option<Self> {
        if ["KANTO_BROWSER_AGENTFOX", "KANTO_BROWSER_ENGINE"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            return Self::from_environment();
        }
        Self::from_packaged_root(&packaged_root()?)
    }

    fn from_packaged_root(root: &Path) -> Option<Self> {
        let mut runtime =
            Self::from_paths(root.join("bin/agentfox"), root.join("bin/agentfox-engine"))?;
        runtime.libraries = Some(root.join("lib")).filter(|libraries| libraries.is_dir());
        runtime.fonts = Some(root.join("etc/fonts/fonts.conf")).filter(|fonts| fonts.is_file());
        Some(runtime)
    }

    /// Read once at installation composition from `KANTO_BROWSER_AGENTFOX`,
    /// `KANTO_BROWSER_ENGINE` and the optional FFmpeg directory `KANTO_BROWSER_LIBRARIES`.
    pub(crate) fn from_environment() -> Option<Self> {
        let mut runtime = Self::from_paths(
            std::env::var_os("KANTO_BROWSER_AGENTFOX").map(PathBuf::from)?,
            std::env::var_os("KANTO_BROWSER_ENGINE").map(PathBuf::from)?,
        )?;
        runtime.libraries = std::env::var_os("KANTO_BROWSER_LIBRARIES")
            .map(PathBuf::from)
            .and_then(|libraries| std::path::absolute(libraries).ok())
            .filter(|libraries| libraries.is_dir());
        Some(runtime)
    }

    /// Both packaged inputs must exist. Without one, browser automation stays
    /// unavailable rather than searching the host for a browser.
    fn from_paths(agentfox: PathBuf, engine: PathBuf) -> Option<Self> {
        // Keep the given paths: the engine finds its own files beside its executable.
        let runtime = Self {
            agentfox: std::path::absolute(agentfox).ok()?,
            engine: std::path::absolute(engine).ok()?,
            libraries: None,
            fonts: None,
        };
        (is_executable(&runtime.agentfox) && is_executable(&runtime.engine)).then_some(runtime)
    }

    /// What of the toolchain is missing now, by name.
    pub(crate) fn missing(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if !is_executable(&self.agentfox) {
            missing.push("agentfox");
        }
        if !is_executable(&self.engine) {
            missing.push("agentfox-engine");
        }
        missing.extend(host::missing_tools());
        missing
    }
}

/// The package descriptor is shipped and integrity checked alongside the daemon.
/// Nix's immutable store owns the toolchain and its transitive native libraries.
#[cfg(unix)]
pub(super) fn packaged_root() -> Option<PathBuf> {
    packaged_root_at(&std::env::current_exe().ok()?)
}

/// Windows has no packaged toolchain yet; the development override names it.
#[cfg(not(unix))]
pub(super) fn packaged_root() -> Option<PathBuf> {
    None
}

#[cfg(unix)]
fn packaged_root_at(executable: &Path) -> Option<PathBuf> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Package {
        version: u32,
        root: PathBuf,
    }
    use rustix::fs::{Mode, OFlags};
    use std::io::Read as _;
    const DESCRIPTOR_LIMIT: u64 = 4096;
    let browser = rustix::fs::open(
        executable.parent()?.join("browser"),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let fd = rustix::fs::openat(
        &browser,
        "toolchain.json",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let file = std::fs::File::from(fd);
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(DESCRIPTOR_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > DESCRIPTOR_LIMIT {
        return None;
    }
    let package: Package = serde_json::from_slice(&bytes).ok()?;
    (package.version == 1
        && package.root.parent() == Some(Path::new("/nix/store"))
        && package.root.is_dir())
    .then_some(package.root)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_missing_packaged_input_leaves_browser_automation_unavailable() {
        let root =
            std::env::temp_dir().join(format!("kanto-browser-runtime-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        let agentfox = root.join("agentfox");
        let engine = root.join("agentfox-engine");
        std::fs::write(&agentfox, b"").unwrap();
        std::fs::set_permissions(&agentfox, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(BrowserRuntime::from_paths(agentfox.clone(), engine.clone()).is_none());
        // An engine that cannot be executed is no engine.
        std::fs::write(&engine, b"").unwrap();
        assert!(BrowserRuntime::from_paths(agentfox.clone(), engine.clone()).is_none());
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(BrowserRuntime::from_paths(agentfox, engine).is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_packaged_toolchain_brings_its_fonts_when_it_has_them() {
        let root =
            std::env::temp_dir().join(format!("kanto-browser-fonts-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        for name in ["agentfox", "agentfox-engine"] {
            let path = root.join("bin").join(name);
            std::fs::write(&path, b"").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert_eq!(BrowserRuntime::from_packaged_root(&root).unwrap().fonts, None);
        std::fs::create_dir_all(root.join("etc/fonts")).unwrap();
        std::fs::write(root.join("etc/fonts/fonts.conf"), b"<fontconfig/>").unwrap();
        assert_eq!(
            BrowserRuntime::from_packaged_root(&root).unwrap().fonts,
            Some(root.join("etc/fonts/fonts.conf"))
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
