//! Private directories for an owner's browser profiles. The owner is named by a hash, so
//! no account identifier appears in a path. Browser state lives only here: nothing is
//! read from a host Chrome or Firefox profile.
use super::sweep::{Owner, DISPLAY_PREFIX, OWNER_FILE};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The directories one browser session uses, all private to the runtime user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dirs {
    /// The persistent profile: cookies and site storage.
    pub profile: PathBuf,
    /// HOME and the XDG roots of the browser process, so no host home is visible.
    pub home: PathBuf,
    /// Files the browser downloaded. `incoming/` holds files still being written by the
    /// browser; every other entry is a download's file, named by its download id.
    pub downloads: PathBuf,
}

fn owner_root(data_dir: &Path, owner: &str) -> PathBuf {
    let owner_key: String = Sha256::digest(owner.as_bytes())
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    profiles_root(data_dir).join(owner_key)
}

/// The folder every owner's profiles live in. The helper refuses links below it.
pub(super) fn profiles_root(data_dir: &Path) -> PathBuf {
    data_dir.join("browser").join("profiles")
}

/// `path` with every link resolved, as the helper compares paths. A data folder that
/// sits behind a link (a home folder that is itself a link) is then not taken for a
/// link inside a profile.
pub(super) fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    // Windows answers in its long-path form, which the engine does not take.
    #[cfg(windows)]
    if let Some(text) = path.to_str() {
        if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
            return Ok(PathBuf::from(format!(r"\\{share}")));
        }
        if let Some(local) = text.strip_prefix(r"\\?\") {
            return Ok(PathBuf::from(local));
        }
    }
    Ok(path)
}

pub fn dirs(data_dir: &Path, owner: &str, profile: &str) -> Dirs {
    let root = owner_root(data_dir, owner).join(profile);
    Dirs {
        profile: root.join("agentfox"),
        home: root.join("home"),
        downloads: root.join("downloads"),
    }
}

pub(super) fn erase_directory(path: &Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// The engine's history, persisted tabs, and caches can be removed while the
/// profile is offline. Do not remove cookies, credentials, site storage,
/// permissions, or downloads. Firefox keeps history (and bookmarks, which this
/// browser has no way to make) in the places database and recreates it empty.
pub(super) fn clear_browsing_data(dirs: &Dirs) -> Result<()> {
    let profile = &dirs.profile;
    match std::fs::symlink_metadata(profile) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => anyhow::bail!("Invalid browser profile directory."),
        Err(error) => return Err(error.into()),
    }
    for name in [
        "places.sqlite",
        "places.sqlite-wal",
        "places.sqlite-shm",
        "favicons.sqlite",
        "favicons.sqlite-wal",
        "favicons.sqlite-shm",
        "sessionstore.jsonlz4",
        "sessionCheckpoints.json",
    ] {
        match std::fs::remove_file(profile.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    for name in [
        "sessionstore-backups",
        "cache2",
        "startupCache",
        "thumbnails",
    ] {
        erase_directory(&profile.join(name))?;
    }
    Ok(())
}

/// A short, private directory for one session's display, sound and picture sockets.
/// Its owner file names this daemon, so the next daemon to start can tell whether it
/// was left behind.
pub fn display_directory() -> Result<PathBuf> {
    display_directory_in(&display_roots())
}

/// Tries each root in turn: a full or read-only temp folder moves on to the next. The
/// first root's error is the one reported.
fn display_directory_in(roots: &[PathBuf]) -> Result<PathBuf> {
    let mut first_error = None;
    for root in roots {
        match create_display_directory(root) {
            Ok(path) => return Ok(path),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    let error = match first_error {
        Some(error) => anyhow::Error::new(error),
        None => anyhow::anyhow!("No temporary folder has room for browser sockets."),
    };
    Err(error.context("A browser display folder could not be created."))
}

/// Where display folders go. Unix socket and PulseAudio address limits must not depend
/// on the persistent root (or TMPDIR, which can itself be long or hold spaces), so
/// Linux and macOS try /tmp first and Linux then the user's runtime folder.
pub(super) fn display_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(unix)]
    roots.push(PathBuf::from("/tmp"));
    #[cfg(target_os = "linux")]
    roots.extend(std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from));
    #[cfg(not(target_os = "linux"))]
    roots.push(std::env::temp_dir());
    roots.retain(|root| root.is_absolute() && fits_sockets(root));
    roots.dedup();
    roots
}

/// On Linux the sound socket's address must stay under PulseAudio's 100 bytes and hold
/// no spaces. Elsewhere the picture socket checks its own length.
fn fits_sockets(root: &Path) -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    let root = root.to_string_lossy();
    let native = root.len() + "/".len() + DISPLAY_PREFIX.len() + 32 + "/native".len();
    native < 100 && !root.contains(char::is_whitespace)
}

fn create_display_directory(root: &Path) -> std::io::Result<PathBuf> {
    let path = root.join(format!("{DISPLAY_PREFIX}{:032x}", rand::random::<u128>()));
    create_private(&path)?;
    if let Err(error) = write_owner(&path) {
        let _ = std::fs::remove_dir_all(&path);
        return Err(error);
    }
    Ok(path)
}

fn write_owner(directory: &Path) -> std::io::Result<()> {
    use std::io::Write as _;
    let Some(owner) = Owner::this_daemon() else {
        return Ok(());
    };
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(directory.join(OWNER_FILE))?
        .write_all(owner.line().as_bytes())
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

/// The temp folder and data folder are the user's own on Windows.
#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

/// Temporary files for one browser session, separate from its persistent profile.
pub fn session_directory(data_dir: &Path) -> PathBuf {
    data_dir
        .join("browser")
        .join("sessions")
        .join(format!("{:032x}", rand::random::<u128>()))
}

/// Creates `path` and its parents, owner-only. An existing folder of this user's is
/// made owner-only too, so the helper never refuses a profile that was left open.
pub fn ensure_private(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .with_context(|| "A browser directory could not be created.")?;
        make_private(path).with_context(|| "A browser directory could not be made private.")
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path).with_context(|| "A browser directory could not be created.")
    }
}

/// Only a real folder this user owns is changed; a link is left for the helper to refuse.
#[cfg(unix)]
fn make_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.is_dir()
        && metadata.uid() == rustix::process::getuid().as_raw()
        && metadata.mode() & 0o777 != 0o700
    {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_and_profiles_get_separate_private_roots() {
        let data = Path::new("/var/lib/kanto");
        let first = dirs(data, "user-a", "sandbox");
        let second = dirs(data, "user-b", "sandbox");
        let other_profile = dirs(data, "user-a", "work");
        assert_ne!(first.profile, second.profile);
        assert_ne!(first.profile, other_profile.profile);
        assert!(first.profile.starts_with(data.join("browser")));
        assert!(!first.profile.to_string_lossy().contains("user-a"));
        assert!(first.downloads.starts_with(first.profile.parent().unwrap()));
    }

    #[test]
    fn clear_removes_history_and_tabs_but_keeps_sign_ins_and_downloads() {
        let root = std::env::temp_dir().join(format!(
            "kanto-browser-clear-{:032x}",
            rand::random::<u128>()
        ));
        let owner = dirs(&root, "first", "default");
        let other = dirs(&root, "second", "default");
        let profile = owner.profile.clone();
        let other_profile = other.profile.clone();
        for dir in [&profile, &other_profile, &owner.downloads] {
            ensure_private(dir).unwrap();
        }
        for file in [
            "places.sqlite",
            "places.sqlite-wal",
            "sessionstore.jsonlz4",
            "cookies.sqlite",
            "logins.json",
            "key4.db",
            "permissions.sqlite",
        ] {
            std::fs::write(profile.join(file), file).unwrap();
        }
        for dir in ["sessionstore-backups", "cache2", "storage"] {
            ensure_private(&profile.join(dir)).unwrap();
            std::fs::write(profile.join(dir).join("fixture"), dir).unwrap();
        }
        std::fs::write(other_profile.join("places.sqlite"), "another owner").unwrap();
        std::fs::write(owner.downloads.join("saved"), "download").unwrap();
        clear_browsing_data(&owner).unwrap();
        clear_browsing_data(&owner).unwrap();
        for deleted in [
            "places.sqlite",
            "places.sqlite-wal",
            "sessionstore.jsonlz4",
            "sessionstore-backups",
            "cache2",
        ] {
            assert!(!profile.join(deleted).exists(), "{deleted}");
        }
        for retained in [
            "cookies.sqlite",
            "logins.json",
            "key4.db",
            "permissions.sqlite",
            "storage/fixture",
        ] {
            assert!(profile.join(retained).is_file(), "{retained}");
        }
        assert!(owner.downloads.join("saved").is_file());
        assert!(other_profile.join("places.sqlite").is_file());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn audio_sockets_have_short_private_paths() {
        use std::os::unix::fs::PermissionsExt;
        let path = display_directory().unwrap();
        assert!(path.join("native").as_os_str().len() < 100);
        assert!(!path.to_string_lossy().contains(char::is_whitespace));
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let owner = std::fs::read_to_string(path.join(OWNER_FILE)).unwrap();
        assert_eq!(Owner::parse(&owner), Owner::this_daemon());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_temp_folder_that_cannot_hold_one_moves_on_to_the_next() {
        let root =
            std::env::temp_dir().join(format!("kanto-browser-roots-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        // A file where a folder should be, then a folder that does not exist.
        let file = root.join("file");
        std::fs::write(&file, b"").unwrap();
        let path =
            display_directory_in(&[file.clone(), root.join("missing"), root.clone()]).unwrap();
        assert_eq!(path.parent(), Some(root.as_path()));
        assert!(path.join(OWNER_FILE).is_file());
        // When none can, the first root's error is reported.
        let error = display_directory_in(&[root.join("missing"), file]).unwrap_err();
        let io = error.downcast_ref::<std::io::Error>().unwrap();
        assert_eq!(io.kind(), std::io::ErrorKind::NotFound);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_temp_folder_is_a_permission_failure() {
        use crate::browser::launch::{Cause, Failure, Step};
        use std::os::unix::fs::PermissionsExt;
        // The superuser may write anywhere.
        if rustix::process::geteuid().is_root() {
            return;
        }
        let root =
            std::env::temp_dir().join(format!("kanto-browser-locked-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o500)).unwrap();
        let error = display_directory_in(std::slice::from_ref(&root)).unwrap_err();
        assert_eq!(
            Failure::from_error(Step::Dirs, &error).cause,
            Cause::Permission
        );
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn display_roots_keep_socket_addresses_short() {
        assert!(fits_sockets(Path::new("/tmp")));
        assert!(fits_sockets(Path::new("/run/user/1000")));
        assert!(!fits_sockets(Path::new("/run/user/with space")));
        assert!(!fits_sockets(&Path::new("/").join("x".repeat(60))));
    }

    #[cfg(unix)]
    #[test]
    fn private_directories_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let root =
            std::env::temp_dir().join(format!("kanto-browser-profile-{:x}", rand::random::<u64>()));
        let target = root.join("a").join("b");
        ensure_private(&target).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&target), 0o700);
        // A folder an older run left open to others is closed again.
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private(&target).unwrap();
        assert_eq!(mode(&target), 0o700);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_canonical_profile_root_has_no_links() {
        let root =
            std::env::temp_dir().join(format!("kanto-browser-real-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(profiles_root(&root)).unwrap();
        let real = canonical(&profiles_root(&root)).unwrap();
        assert!(real.is_absolute());
        assert!(!real.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(real, canonical(&real).unwrap());
        #[cfg(unix)]
        {
            let link = root.with_extension("link");
            std::os::unix::fs::symlink(&root, &link).unwrap();
            assert_eq!(canonical(&profiles_root(&link)).unwrap(), real);
            std::fs::remove_file(&link).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
