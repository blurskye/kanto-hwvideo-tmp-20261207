//! A hidden cage compositor for the headful browser, never the user's desktop.
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};

/// Where the system's VA-API drivers are, for the package's own libva, whose built-in
/// search path is the build machine's: Debian and Ubuntu, Fedora and openSUSE, Arch,
/// NixOS, then a local build.
#[cfg(target_arch = "aarch64")]
const VIDEO_DRIVERS: &str = "/usr/lib/aarch64-linux-gnu/dri:/usr/lib64/dri:/usr/lib/dri:/run/opengl-driver/lib/dri:/usr/local/lib/dri";
#[cfg(not(target_arch = "aarch64"))]
const VIDEO_DRIVERS: &str = "/usr/lib/x86_64-linux-gnu/dri:/usr/lib64/dri:/usr/lib/dri:/run/opengl-driver/lib/dri:/usr/local/lib/dri";
/// What libva reads to find its driver.
const VIDEO_DRIVER_VARIABLES: [&str; 2] = ["LIBVA_DRIVERS_PATH", "LIBVA_DRIVER_NAME"];

/// How cage draws: on the GPU, or in software, which always works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Renderer {
    Gles2,
    Pixman,
}

impl Renderer {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Gles2 => "gles2",
            Self::Pixman => "pixman",
        }
    }

    /// What a failed display tries next: software, which needs no GPU.
    pub(crate) fn fallback(self) -> Option<Self> {
        match self {
            Self::Gles2 => Some(Self::Pixman),
            Self::Pixman => None,
        }
    }
}

/// The renderer choice of one runtime. The GPU's render node is probed once; once a
/// GPU display failed, every later launch goes straight to software, so a machine
/// whose GPU driver does not work pays for the failed try only once.
#[derive(Default)]
pub(crate) struct RendererChoice {
    /// Whether this user can open a render node.
    usable: OnceLock<bool>,
    gles2_failed: AtomicBool,
}

impl RendererChoice {
    pub(crate) fn pick(&self) -> Renderer {
        self.pick_with(probe_render_node)
    }

    fn pick_with(&self, probe: impl FnOnce() -> bool) -> Renderer {
        if self.gles2_failed.load(Ordering::Acquire) {
            return Renderer::Pixman;
        }
        if *self.usable.get_or_init(probe) {
            Renderer::Gles2
        } else {
            Renderer::Pixman
        }
    }

    /// Remembers that a GPU display failed. True only the first time, so the
    /// fallback is logged once.
    pub(crate) fn gles2_failed(&self) -> bool {
        !self.gles2_failed.swap(true, Ordering::AcqRel)
    }
}

/// True when this user can open one of the GPU's render nodes. A node that exists
/// but cannot be opened (no seat access, not in the render group) means software.
fn probe_render_node() -> bool {
    let Ok(entries) = std::fs::read_dir("/dev/dri") else {
        return false;
    };
    let nodes: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
        .map(|entry| entry.path())
        .collect();
    let opens = nodes.iter().any(|node| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(node)
            .is_ok()
    });
    if !nodes.is_empty() && !opens {
        tracing::info!(
            target: crate::browser::launch::LOG_TARGET,
            nodes = nodes.len(),
            "browser display renders in software: no GPU render node can be opened"
        );
    }
    opens
}

pub(crate) fn environment(directory: &Path, renderer: Renderer) -> Vec<(&'static str, String)> {
    let mut environment = vec![
        ("XDG_RUNTIME_DIR", directory.to_string_lossy().into_owned()),
        ("WLR_BACKENDS", "headless".to_owned()),
        ("WLR_LIBINPUT_NO_DEVICES", "1".to_owned()),
        ("WLR_RENDERER", renderer.as_str().to_owned()),
    ];
    environment.extend(video_drivers(|key| std::env::var(key).ok()));
    environment
}

/// The engine encodes live video on the GPU through VA-API. The browser starts
/// with a clean environment, so the daemon's own driver settings are passed on;
/// without one, libva looks in every system's driver folder.
fn video_drivers(variable: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String)> {
    let mut drivers: Vec<(&'static str, String)> = VIDEO_DRIVER_VARIABLES
        .into_iter()
        .filter_map(|key| {
            variable(key)
                .filter(|value| !value.is_empty())
                .map(|value| (key, value))
        })
        .collect();
    if !drivers.iter().any(|(key, _)| *key == "LIBVA_DRIVERS_PATH") {
        drivers.push(("LIBVA_DRIVERS_PATH", VIDEO_DRIVERS.to_owned()));
    }
    drivers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_render_node_is_probed_once_and_a_failed_gpu_display_is_remembered() {
        let choice = RendererChoice::default();
        let mut probes = 0;
        assert_eq!(
            choice.pick_with(|| {
                probes += 1;
                true
            }),
            Renderer::Gles2
        );
        assert_eq!(
            choice.pick_with(|| {
                probes += 1;
                false
            }),
            Renderer::Gles2
        );
        assert_eq!(probes, 1);
        assert!(choice.gles2_failed());
        // Logged once, and every later launch uses software.
        assert!(!choice.gles2_failed());
        assert_eq!(choice.pick_with(|| true), Renderer::Pixman);

        let without = RendererChoice::default();
        assert_eq!(without.pick_with(|| false), Renderer::Pixman);
        assert_eq!(without.pick_with(|| true), Renderer::Pixman);
    }

    #[test]
    fn video_driver_settings_pass_through_and_every_system_folder_is_the_default() {
        let set = |key: &str| match key {
            "LIBVA_DRIVERS_PATH" => Some("/usr/lib/dri".to_owned()),
            "LIBVA_DRIVER_NAME" => Some("iHD".to_owned()),
            _ => None,
        };
        assert_eq!(
            video_drivers(set),
            [
                ("LIBVA_DRIVERS_PATH", "/usr/lib/dri".to_owned()),
                ("LIBVA_DRIVER_NAME", "iHD".to_owned()),
            ]
        );
        let default = [("LIBVA_DRIVERS_PATH", VIDEO_DRIVERS.to_owned())];
        assert_eq!(video_drivers(|_| None), default);
        assert!(VIDEO_DRIVERS.contains("/run/opengl-driver/lib/dri"));
        // An empty setting counts as none.
        let empty = |key: &str| (key == "LIBVA_DRIVERS_PATH").then(String::new);
        assert_eq!(video_drivers(empty), default);
        let name_only = |key: &str| (key == "LIBVA_DRIVER_NAME").then(|| "radeonsi".to_owned());
        assert_eq!(
            video_drivers(name_only),
            [
                ("LIBVA_DRIVER_NAME", "radeonsi".to_owned()),
                ("LIBVA_DRIVERS_PATH", VIDEO_DRIVERS.to_owned()),
            ]
        );
    }
}
