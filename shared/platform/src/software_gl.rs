//! The browser's software GL, for a computer without any: libglvnd's EGL and GLES and
//! Mesa's EGL, gbm and llvmpipe, in the package's `lib/fallback/`. cage links EGL, GLES
//! and gbm, so it cannot start without them even when it draws in software, and the
//! engine draws its pages and WebGL with them.
//!
//! A computer that has all of them (FRONT_ENDS) always uses its own, whatever their
//! version. One that lacks any of them cannot start cage with its own, so its sessions
//! use the package's whole set: glvnd's and Mesa's halves reach into each other, and
//! copies from two builds are never mixed. Only then is `lib/fallback/` put on the
//! session's LD_LIBRARY_PATH, with the variables that point libglvnd and Mesa at it;
//! no RUNPATH outside it names it. The system's copies are found as newer_wins finds
//! them: ld.so.cache, the loader's trusted folders, then NixOS's driver folder.

use crate::newer_wins::System;
use std::path::{Path, PathBuf};

/// What cage links and the engine opens by name.
pub const FRONT_ENDS: [&str; 3] = ["libEGL.so.1", "libGLESv2.so.2", "libgbm.so.1"];

/// One session's choice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    /// The front ends the system has, and where the loader finds them.
    pub system: Vec<(&'static str, PathBuf)>,
    /// The ones it lacks.
    pub missing: Vec<&'static str>,
}

impl Choice {
    /// Whether the session uses the package's software GL.
    pub fn used(&self) -> bool {
        !self.missing.is_empty()
    }
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.used() {
            write!(
                f,
                "GL: the package's software GL (llvmpipe), as the system has no {}",
                self.missing.join(", ")
            )
        } else {
            let found: Vec<String> = self
                .system
                .iter()
                .map(|(soname, path)| format!("{soname} at {}", path.display()))
                .collect();
            write!(f, "GL: the system's, {}", found.join(", "))
        }
    }
}

/// The choice for the package at `package`; a copy inside it is never the system's.
pub fn choose(package: &Path) -> Choice {
    choose_in(package, &System::load())
}

fn choose_in(package: &Path, system: &System) -> Choice {
    let package = std::fs::canonicalize(package).unwrap_or_else(|_| package.to_owned());
    let mut choice = Choice::default();
    for soname in FRONT_ENDS {
        match system.copy(soname, &package) {
            Some((path, _)) => choice.system.push((soname, path)),
            None => choice.missing.push(soname),
        }
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::newer_wins::MACHINE;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kanto-software-gl-{name}-{}-{:x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The ELF header of a library for this machine, which is all a copy needs.
    fn library(path: &Path) {
        let mut header = vec![0u8; 64];
        header[..4].copy_from_slice(b"\x7fELF");
        header[4] = 2;
        header[5] = 1;
        header[18..20].copy_from_slice(&MACHINE.to_le_bytes());
        std::fs::write(path, header).unwrap();
    }

    #[test]
    fn the_package_gl_is_used_only_when_the_system_lacks_a_front_end() {
        let folder = scratch("system");
        let package = scratch("package");
        for soname in FRONT_ENDS {
            library(&folder.join(soname));
        }
        let system = System {
            cache: Vec::new(),
            folders: vec![folder.clone()],
        };
        let choice = choose_in(&package, &system);
        assert!(!choice.used());
        assert_eq!(choice.system.len(), FRONT_ENDS.len());
        std::fs::remove_file(folder.join("libgbm.so.1")).unwrap();
        let choice = choose_in(&package, &system);
        assert!(choice.used());
        assert_eq!(choice.missing, ["libgbm.so.1"]);
        assert_eq!(choice.system.len(), 2);
        // A copy inside the package is never the system's, even where the cache names it.
        library(&package.join("libgbm.so.1"));
        let cached = System {
            cache: vec![("libgbm.so.1".to_owned(), package.join("libgbm.so.1"))],
            folders: vec![folder.clone()],
        };
        assert_eq!(choose_in(&package, &cached).missing, ["libgbm.so.1"]);
        // A file that is no library for this machine is no copy.
        std::fs::write(folder.join("libgbm.so.1"), b"#!/bin/sh\n").unwrap();
        assert_eq!(choose_in(&package, &system).missing, ["libgbm.so.1"]);
        for dir in [folder, package] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
