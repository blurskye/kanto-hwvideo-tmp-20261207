//! The browser profile folder: where it may live, who owns it, and the locks that
//! keep two browsers out of one profile.

use super::launch::{LaunchCause, LaunchError};
use super::*;

use crate::sys;

#[derive(Debug)]
pub(super) struct BrowserProfile {
    pub(super) path: PathBuf,
    pub(super) lock: Option<File>,
    pub(super) ephemeral: bool,
}

impl Drop for BrowserProfile {
    fn drop(&mut self) {
        self.lock.take();
        if self.ephemeral {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

pub(super) struct BrowserTempDir(pub(super) Option<PathBuf>);

impl BrowserTempDir {
    pub(super) fn create(profile: &Path) -> Result<Self, String> {
        let path = profile.join(".agentfox-tmp");
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if sys::is_link(&metadata)
                    || !metadata.is_dir()
                    || !sys::owned_by_me(&path, &metadata).unwrap_or(false)
                {
                    return Err(format!(
                        "unsafe browser temporary directory: {}",
                        path.display()
                    ));
                }
                fs::remove_dir_all(&path).map_err(|error| {
                    format!(
                        "clear browser temporary directory {}: {error}",
                        path.display()
                    )
                })?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "inspect browser temporary directory {}: {error}",
                    path.display()
                ));
            }
        }
        sys::create_private_dir(&path, false).map_err(|error| {
            format!(
                "create browser temporary directory {}: {error}",
                path.display()
            )
        })?;
        Ok(Self(Some(path)))
    }
}

impl Drop for BrowserTempDir {
    fn drop(&mut self) {
        if let Some(path) = self.0.as_ref() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

pub(super) fn browser_profile(persistent: Option<&Path>) -> Result<BrowserProfile, LaunchError> {
    let (path, ephemeral) = match persistent {
        Some(path) => (checked_profile_path(path)?, false),
        None => {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            (
                std::env::temp_dir().join(format!("agentfox-bidi-{}-{nonce}", std::process::id())),
                true,
            )
        }
    };
    match fs::symlink_metadata(&path) {
        Ok(metadata) => validate_profile(&path, &metadata)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            sys::create_private_dir(&path, true).map_err(|error| {
                LaunchError::other(format!("create profile {}: {error}", path.display()))
            })?;
            let metadata = fs::symlink_metadata(&path).map_err(|error| {
                LaunchError::other(format!("inspect profile {}: {error}", path.display()))
            })?;
            validate_profile(&path, &metadata)?;
        }
        Err(error) => {
            return Err(LaunchError::other(format!(
                "inspect profile {}: {error}",
                path.display()
            )))
        }
    }
    let path = sys::real_path(&path).map_err(|error| {
        LaunchError::other(format!("resolve profile {}: {error}", path.display()))
    })?;
    let lock = lock_profile(&path)?;
    check_engine_lock(&path)?;
    initialize_profile(&path)?;
    Ok(BrowserProfile {
        path,
        lock: Some(lock),
        ephemeral,
    })
}

/// The whole path, every ancestor included, must be free of links. The command
/// line uses this; an embedding host names its profile root and gets
/// [`profile_below_root`] instead.
pub(crate) fn secure_profile_path(path: &Path) -> Result<PathBuf, String> {
    checked_profile_path(path).map_err(String::from)
}

fn checked_profile_path(path: &Path) -> Result<PathBuf, LaunchError> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| {
                LaunchError::other(format!("resolve profile {}: {error}", path.display()))
            })?
            .join(path)
    };
    let mut current = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            return Err(LaunchError::new(
                LaunchCause::BadRequest,
                format!(
                    "profile {} must not contain parent-directory components",
                    path.display()
                ),
            ));
        }
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if sys::is_link(&metadata) => {
                return Err(LaunchError::new(
                    LaunchCause::ProfilePathSymlink,
                    format!(
                        "profile {} must not be a symlink or contain symlinks",
                        path.display()
                    ),
                )
                .with_detail(format!("link={}", current.display())));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(LaunchError::other(format!(
                    "inspect profile {}: {error}",
                    current.display()
                )));
            }
        }
    }
    Ok(path.components().collect())
}

/// The profile folder named inside `root`, the folder an embedding host keeps
/// its profiles in. Links above the root are the system's business (/home can
/// be a link to /var/home); below it none is allowed. Each folder below the
/// root is opened without following links, starting from the root itself, so
/// a link swapped in mid-walk is refused too. The returned path is spelled
/// through the root's real path, so it has no links anywhere.
pub(crate) fn profile_below_root(root: &Path, profile: &Path) -> Result<PathBuf, LaunchError> {
    if !root.is_absolute() || !profile.is_absolute() {
        return Err(LaunchError::new(
            LaunchCause::BadRequest,
            "The profile folders must be absolute paths.",
        ));
    }
    if profile
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return Err(LaunchError::new(
            LaunchCause::BadRequest,
            "The profile folder must not contain \"..\".",
        ));
    }
    let real_root = sys::real_path(root).map_err(|error| {
        LaunchError::new(
            LaunchCause::BadRequest,
            format!(
                "The profile root {} cannot be opened: {error}",
                root.display()
            ),
        )
    })?;
    let relative = relative_below(root, &real_root, profile).ok_or_else(|| {
        LaunchError::new(
            LaunchCause::BadRequest,
            "The profile folder must be inside the profile root.",
        )
    })?;
    walk_below_root(&real_root, &relative)?;
    Ok(real_root.join(relative))
}

/// The part of `profile` below the root, however the root's ancestors were spelled.
fn relative_below(root: &Path, real_root: &Path, profile: &Path) -> Option<PathBuf> {
    let relative = profile
        .strip_prefix(root)
        .or_else(|_| profile.strip_prefix(real_root))
        .map(Path::to_path_buf)
        .ok()
        .or_else(|| {
            profile.ancestors().skip(1).find_map(|ancestor| {
                let real = sys::real_path(ancestor).ok()?;
                (real == real_root)
                    .then(|| profile.strip_prefix(ancestor).ok().map(Path::to_path_buf))
                    .flatten()
            })
        })?;
    let normal = relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    (normal && relative.components().next().is_some()).then_some(relative)
}

fn symlink_below_root(path: &Path) -> LaunchError {
    LaunchError::new(
        LaunchCause::ProfilePathSymlink,
        "The browser profile folder must not be or contain a link.",
    )
    .with_detail(format!("link={}", path.display()))
}

#[cfg(unix)]
fn walk_below_root(root: &Path, relative: &Path) -> Result<(), LaunchError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let name = |path: &std::ffi::OsStr| {
        CString::new(path.as_bytes()).map_err(|_| {
            LaunchError::new(
                LaunchCause::BadRequest,
                "The profile folder name is not valid.",
            )
        })
    };
    let raw = unsafe {
        libc::open(
            name(root.as_os_str())?.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(LaunchError::other(format!(
            "open profile root {}: {}",
            root.display(),
            io::Error::last_os_error()
        )));
    }
    let mut dir = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut walked = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(LaunchError::new(
                LaunchCause::BadRequest,
                "The profile folder must be inside the profile root.",
            ));
        };
        walked.push(part);
        let part = name(part)?;
        let raw = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                part.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                // The rest is created later, private, by the launch.
                Some(libc::ENOENT) => Ok(()),
                Some(libc::ELOOP) => Err(symlink_below_root(&walked)),
                Some(libc::ENOTDIR) => {
                    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
                    let is_link = unsafe {
                        libc::fstatat(
                            dir.as_raw_fd(),
                            part.as_ptr(),
                            &mut stat,
                            libc::AT_SYMLINK_NOFOLLOW,
                        )
                    } == 0
                        && stat.st_mode & libc::S_IFMT == libc::S_IFLNK;
                    if is_link {
                        Err(symlink_below_root(&walked))
                    } else {
                        Err(LaunchError::new(
                            LaunchCause::BadRequest,
                            format!("{} is not a folder.", walked.display()),
                        ))
                    }
                }
                _ => Err(LaunchError::other(format!(
                    "open {}: {error}",
                    walked.display()
                ))),
            };
        }
        dir = unsafe { OwnedFd::from_raw_fd(raw) };
    }
    Ok(())
}

/// Windows has no open-relative-to-a-folder call in std; each folder below the
/// root is checked for a reparse point (link, junction or mount point) in turn.
#[cfg(windows)]
fn walk_below_root(root: &Path, relative: &Path) -> Result<(), LaunchError> {
    let mut walked = root.to_path_buf();
    for component in relative.components() {
        walked.push(component);
        match fs::symlink_metadata(&walked) {
            Ok(metadata) if sys::is_link(&metadata) => return Err(symlink_below_root(&walked)),
            Ok(metadata) if !metadata.is_dir() => {
                return Err(LaunchError::new(
                    LaunchCause::BadRequest,
                    format!("{} is not a folder.", walked.display()),
                ))
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(LaunchError::other(format!(
                    "inspect {}: {error}",
                    walked.display()
                )))
            }
        }
    }
    Ok(())
}

pub(super) fn validate_profile(path: &Path, metadata: &fs::Metadata) -> Result<(), LaunchError> {
    if sys::is_link(metadata) {
        return Err(LaunchError::new(
            LaunchCause::ProfilePathSymlink,
            format!("profile {} must not be a symlink", path.display()),
        ));
    }
    if !metadata.is_dir() {
        return Err(LaunchError::new(
            LaunchCause::BadRequest,
            format!("profile {} is not a directory", path.display()),
        ));
    }
    let owned = sys::owned_by_me(path, metadata).map_err(|error| {
        LaunchError::other(format!("inspect profile owner {}: {error}", path.display()))
    })?;
    if !owned {
        return Err(LaunchError::new(
            LaunchCause::ProfileOwner,
            format!("profile {} is not owned by this user", path.display()),
        ));
    }
    if let Some(mode) = sys::mode(metadata).filter(|mode| *mode != 0o700) {
        return Err(LaunchError::new(
            LaunchCause::ProfileMode,
            format!(
                "profile {} has mode {mode:03o}; expected 700",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// What a refused lock says about the process holding it. `holder` is the pid
/// the holder wrote; `None` when it wrote none (or it could not be read).
pub(crate) fn holder_detail(holder: Option<u32>, alive: bool) -> String {
    match holder {
        Some(pid) => format!("holder_pid={pid} holder_alive={alive}"),
        None => format!("holder_pid=unknown holder_alive={alive}"),
    }
}

fn written_pid(text: &str) -> Option<u32> {
    text.trim().parse::<u32>().ok().filter(|pid| *pid != 0)
}

pub(super) fn lock_profile(path: &Path) -> Result<File, LaunchError> {
    let lock_path = path.join(PROFILE_LOCK);
    let failed = |action: &str, error: io::Error| {
        LaunchError::other(format!(
            "{action} profile lock {}: {error}",
            lock_path.display()
        ))
    };
    let (mut file, created) = match sys::open_no_follow(
        OpenOptions::new().read(true).write(true).create_new(true),
        &lock_path,
    ) {
        Ok(file) => (file, true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (
            sys::open_no_follow(OpenOptions::new().read(true).write(true), &lock_path)
                .map_err(|error| failed("open", error))?,
            false,
        ),
        Err(error) => return Err(failed("create", error)),
    };
    if created {
        sys::set_file_private(&file).map_err(|error| failed("secure", error))?;
    }
    let metadata = file.metadata().map_err(|error| failed("inspect", error))?;
    let owned = sys::file_owned_by_me(&file).map_err(|error| failed("inspect", error))?;
    if !metadata.is_file() || !owned {
        return Err(LaunchError::new(
            LaunchCause::ProfileOwner,
            format!(
                "profile lock {} must be a regular file owned by this user",
                lock_path.display()
            ),
        ));
    }
    if let Some(mode) = sys::mode(&metadata).filter(|mode| *mode != 0o600) {
        return Err(LaunchError::new(
            LaunchCause::ProfileMode,
            format!(
                "profile lock {} has mode {mode:03o}; expected 600",
                lock_path.display()
            ),
        ));
    }
    match try_lock(&file) {
        Ok(true) => {}
        Ok(false) => {
            let mut text = String::new();
            let _ = io::Read::read_to_string(&mut io::Read::take(&mut file, 64), &mut text);
            let holder = written_pid(&text);
            let alive = holder.is_some_and(sys::process_alive);
            return Err(LaunchError::new(
                LaunchCause::ProfileInUse,
                format!("profile in use: {}", path.display()),
            )
            .with_detail(holder_detail(holder, alive)));
        }
        Err(error) => {
            return Err(LaunchError::other(format!(
                "lock profile {}: {error}",
                path.display()
            )))
        }
    }
    file.set_len(0).map_err(|error| failed("write", error))?;
    io::Seek::seek(&mut file, io::SeekFrom::Start(0)).map_err(|error| failed("write", error))?;
    writeln!(&file, "{}", std::process::id()).map_err(|error| failed("write", error))?;
    Ok(file)
}

/// Takes this process's lock on the open lock file: `false` when someone else
/// holds it. The lock goes with the process, so a killed holder frees it.
#[cfg(unix)]
fn try_lock(file: &File) -> io::Result<bool> {
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(false)
    } else {
        Err(error)
    }
}

/// Locks one byte far past the pid this file holds, so others can still read
/// the pid while the lock is held.
#[cfg(windows)]
fn try_lock(file: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.Anonymous.Anonymous.OffsetHigh = 0x100;
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle() as HANDLE,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut overlapped,
        )
    };
    if locked != 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        Ok(false)
    } else {
        Err(error)
    }
}

/// Firefox keeps its own lock in the profile. When an engine whose embedder died
/// still holds it, a new engine would wait on a "Firefox is already running"
/// prompt nobody can see; say so before starting one.
#[cfg(unix)]
fn check_engine_lock(profile: &Path) -> Result<(), LaunchError> {
    let path = profile.join(".parentlock");
    let file = match sys::open_no_follow(OpenOptions::new().read(true), &path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(LaunchError::other(format!(
                "open {}: {error}",
                path.display()
            )))
        }
    };
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    if unsafe {
        libc::fcntl(
            file.as_raw_fd(),
            libc::F_GETLK,
            &mut lock as *mut libc::flock,
        )
    } == -1
    {
        return Err(LaunchError::other(format!(
            "check {}: {}",
            path.display(),
            io::Error::last_os_error()
        )));
    }
    // l_type and F_UNLCK are i16 on macOS, and i16 and i32 on Linux, where the second
    // conversion changes nothing.
    #[allow(clippy::useless_conversion)]
    let unlocked = i32::from(lock.l_type) == i32::from(libc::F_UNLCK);
    if unlocked {
        return Ok(());
    }
    // A lock taken through an open file description reports no pid.
    let holder = u32::try_from(lock.l_pid).ok().filter(|pid| *pid != 0);
    Err(engine_locked(
        profile,
        holder,
        holder.is_none_or(sys::process_alive),
    ))
}

/// Firefox holds `parent.lock` open without sharing while it runs.
#[cfg(windows)]
fn check_engine_lock(profile: &Path) -> Result<(), LaunchError> {
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
    match OpenOptions::new()
        .read(true)
        .open(profile.join("parent.lock"))
    {
        Ok(_) => Ok(()),
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
            Err(engine_locked(profile, None, true))
        }
        Err(_) => Ok(()),
    }
}

fn engine_locked(profile: &Path, holder: Option<u32>, alive: bool) -> LaunchError {
    LaunchError::new(
        LaunchCause::EngineProfileLocked,
        format!("another browser still holds profile {}", profile.display()),
    )
    .with_detail(holder_detail(holder, alive))
}

pub(super) fn initialize_profile(path: &Path) -> Result<(), LaunchError> {
    let user_js = path.join("user.js");
    let mut file =
        match sys::open_no_follow(OpenOptions::new().write(true).create_new(true), &user_js) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
            Err(error) => {
                return Err(LaunchError::other(format!(
                    "initialize profile {}: {error}",
                    path.display()
                )))
            }
        };
    file.write_all(
        b"user_pref(\"browser.shell.checkDefaultBrowser\", false);\n\
user_pref(\"browser.startup.page\", 0);\n",
    )
    .map_err(|error| LaunchError::other(format!("initialize profile {}: {error}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "agentfox-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        sys::real_path(&root).unwrap()
    }

    #[test]
    fn holder_detail_names_the_pid_and_whether_it_runs() {
        assert_eq!(
            holder_detail(Some(4242), true),
            "holder_pid=4242 holder_alive=true"
        );
        assert_eq!(
            holder_detail(None, false),
            "holder_pid=unknown holder_alive=false"
        );
        assert_eq!(written_pid("1234\n"), Some(1234));
        assert_eq!(written_pid(""), None);
        assert_eq!(written_pid("0\n"), None);
    }

    #[test]
    fn a_held_profile_lock_names_its_living_holder() {
        let root = temp_root("lock-holder");
        let held = lock_profile(&root).unwrap();
        let error = lock_profile(&root).unwrap_err();
        assert_eq!(error.cause, LaunchCause::ProfileInUse);
        assert!(error.message.contains("profile in use"));
        assert_eq!(
            error.detail,
            format!("holder_pid={} holder_alive=true", std::process::id())
        );
        drop(held);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_profile_must_sit_below_the_root() {
        let root = temp_root("below-root");
        for outside in [root.clone(), root.parent().unwrap().join("elsewhere")] {
            let error = profile_below_root(&root, &outside).unwrap_err();
            assert_eq!(error.cause, LaunchCause::BadRequest);
        }
        let error = profile_below_root(&root, &root.join("a/../b")).unwrap_err();
        assert_eq!(error.cause, LaunchCause::BadRequest);
        // A profile that does not exist yet is fine; the launch creates it.
        assert_eq!(
            profile_below_root(&root, &root.join("new/profile")).unwrap(),
            root.join("new/profile")
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_above_the_root_are_allowed_and_links_below_it_refused() {
        let base = temp_root("root-walk");
        // Above the root: the root is reached through a link, as /home -> /var/home.
        let real = base.join("var-home");
        fs::create_dir_all(real.join("kanto/profiles/one")).unwrap();
        std::os::unix::fs::symlink(&real, base.join("home")).unwrap();
        let root = real.join("kanto/profiles");
        let through_link = base.join("home/kanto/profiles/one");
        assert_eq!(
            profile_below_root(&root, &through_link).unwrap(),
            root.join("one")
        );
        assert_eq!(
            profile_below_root(&base.join("home/kanto/profiles"), &through_link).unwrap(),
            root.join("one")
        );
        // Below the root: one folder in the path is a link.
        let outside = base.join("outside");
        fs::create_dir_all(outside.join("profile")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        let error = profile_below_root(&root, &root.join("linked/profile")).unwrap_err();
        assert_eq!(error.cause, LaunchCause::ProfilePathSymlink);
        assert!(error.detail.contains("linked"));
        // The profile folder itself is a link.
        std::os::unix::fs::symlink(outside.join("profile"), root.join("leaf")).unwrap();
        let error = profile_below_root(&root, &root.join("leaf")).unwrap_err();
        assert_eq!(error.cause, LaunchCause::ProfilePathSymlink);
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn profile_checks_name_their_cause() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("profile-cause");
        let profile = root.join("open");
        fs::create_dir(&profile).unwrap();
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o755)).unwrap();
        let error =
            validate_profile(&profile, &fs::symlink_metadata(&profile).unwrap()).unwrap_err();
        assert_eq!(error.cause, LaunchCause::ProfileMode);
        let link = root.join("link");
        std::os::unix::fs::symlink(&profile, &link).unwrap();
        let error = validate_profile(&link, &fs::symlink_metadata(&link).unwrap()).unwrap_err();
        assert_eq!(error.cause, LaunchCause::ProfilePathSymlink);
        let error = checked_profile_path(&link.join("inner")).unwrap_err();
        assert_eq!(error.cause, LaunchCause::ProfilePathSymlink);
        fs::remove_dir_all(&root).unwrap();
    }
}
