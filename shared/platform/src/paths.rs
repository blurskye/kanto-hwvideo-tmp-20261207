//! Installation-directory resolution, shared by the daemon and every native client.
//! `scripts/install-user-daemon.py` uses the same rule for its data root.
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// The one Kanto data root: `$KANTO_DATA_DIR` when set, otherwise `kanto` under
/// the XDG data home on Linux and other Unix systems, and `Kanto` in the
/// per-user local app data folder on Windows (`%LOCALAPPDATA%`) and macOS
/// (`~/Library/Application Support`).
pub fn default_data_dir() -> anyhow::Result<PathBuf> {
    #[cfg(any(windows, target_os = "macos"))]
    return app_data_dir(std::env::var_os("KANTO_DATA_DIR"), dirs::data_local_dir);
    #[cfg(not(any(windows, target_os = "macos")))]
    data_dir(
        std::env::var_os("KANTO_DATA_DIR"),
        std::env::var_os("XDG_DATA_HOME"),
        dirs::home_dir,
    )
}

/// The explicit override, or `Kanto` in the platform's local app data folder.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn app_data_dir(
    explicit: Option<OsString>,
    local_data: impl FnOnce() -> Option<PathBuf>,
) -> anyhow::Result<PathBuf> {
    match explicit {
        Some(path) => {
            anyhow::ensure!(
                Path::new(&path).is_absolute(),
                "KANTO_DATA_DIR must be absolute."
            );
            Ok(path.into())
        }
        None => Ok(local_data()
            .filter(|folder| folder.is_absolute())
            .ok_or_else(|| anyhow::anyhow!("The local app data folder is not available."))?
            .join("Kanto")),
    }
}

#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn data_dir(
    explicit: Option<OsString>,
    xdg_data_home: Option<OsString>,
    home: impl FnOnce() -> Option<PathBuf>,
) -> anyhow::Result<PathBuf> {
    match explicit {
        Some(path) => {
            anyhow::ensure!(
                Path::new(&path).is_absolute(),
                "KANTO_DATA_DIR must be absolute."
            );
            Ok(path.into())
        }
        None => xdg_data_dir(xdg_data_home, home),
    }
}

/// `XDG_DATA_HOME/kanto` when `XDG_DATA_HOME` is an absolute path, otherwise
/// `~/.local/share/kanto`. An empty or relative value is ignored, as the XDG
/// base directory specification requires.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn xdg_data_dir(
    xdg_data_home: Option<OsString>,
    home: impl FnOnce() -> Option<PathBuf>,
) -> anyhow::Result<PathBuf> {
    let share = match xdg_data_home.filter(|value| Path::new(value).is_absolute()) {
        Some(value) => PathBuf::from(value),
        None => home()
            .ok_or_else(|| anyhow::anyhow!("Home directory is not available."))?
            .join(".local/share"),
    };
    // Drop benign dots in either derived path without resolving symlinks or
    // removing parent components. Explicit overrides stay untouched.
    let share: PathBuf = share.components().collect();
    Ok(share.join("kanto"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> &'static Path {
        #[cfg(windows)]
        let path = r"C:\";
        #[cfg(not(windows))]
        let path = "/";
        Path::new(path)
    }

    #[test]
    fn absolute_xdg_root_does_not_require_a_home_directory() {
        let share = root().join("srv").join("share");
        assert_eq!(
            xdg_data_dir(Some(share.clone().into_os_string()), || panic!(
                "home must not be resolved"
            ))
            .unwrap(),
            share.join("kanto")
        );
        assert!(xdg_data_dir(None, || None).is_err());
        assert!(xdg_data_dir(Some("relative".into()), || None).is_err());
    }

    #[test]
    fn windows_and_macos_use_the_local_app_data_folder() {
        let local = root()
            .join("Users")
            .join("owner")
            .join("AppData")
            .join("Local");
        assert_eq!(
            app_data_dir(None, || Some(local.clone())).unwrap(),
            local.join("Kanto")
        );
        let explicit = root().join("custom").join("kanto").into_os_string();
        assert_eq!(
            app_data_dir(Some(explicit.clone()), || panic!("not resolved"))
                .unwrap()
                .into_os_string(),
            explicit
        );
        assert!(app_data_dir(Some("relative".into()), || Some(local.clone())).is_err());
        assert!(app_data_dir(None, || None).is_err());
        assert!(app_data_dir(None, || Some("relative".into())).is_err());
    }

    #[test]
    fn default_data_dir_matches_the_installer_rule() {
        let home = || Some(root().join("home").join(".").join("user"));
        let default = root()
            .join("home")
            .join("user")
            .join(".local")
            .join("share")
            .join("kanto")
            .into_os_string();
        let xdg = root().join("srv").join(".").join("share").into_os_string();
        let explicit = root().join("custom").join("kanto").into_os_string();
        assert_eq!(
            data_dir(None, None, home).unwrap().into_os_string(),
            default
        );
        assert_eq!(
            data_dir(Some(explicit.clone()), Some(xdg.clone()), home)
                .unwrap()
                .into_os_string(),
            explicit
        );
        assert!(data_dir(Some("relative".into()), Some(xdg.clone()), home).is_err());
        for ignored in ["", "share"] {
            assert_eq!(
                data_dir(None, Some(ignored.into()), home)
                    .unwrap()
                    .into_os_string(),
                default
            );
        }
        assert_eq!(
            data_dir(None, Some(xdg), home).unwrap().into_os_string(),
            root()
                .join("srv")
                .join("share")
                .join("kanto")
                .into_os_string()
        );
        let explicit_dot = root().join("srv").join(".").join("share").into_os_string();
        assert_eq!(
            data_dir(Some(explicit_dot.clone()), None, home)
                .unwrap()
                .into_os_string(),
            explicit_dot,
            "the custody owner must see the raw explicit path"
        );
    }
}
