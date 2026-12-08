//! What a daemon that stopped left behind: display folders in the temp folder, the
//! browser processes still using them, and session scratch folders in the data
//! directory. Swept once when the daemon starts, before any browser opens. Only this
//! user's own private folders are touched, and each is judged by the owner file its
//! daemon wrote, never by its age.
use super::launch::LOG_TARGET;
use std::path::Path;

/// The file in each display folder that names the daemon it belongs to.
pub(crate) const OWNER_FILE: &str = "owner";
/// Display folders are named this and 32 hexadecimal digits.
pub(crate) const DISPLAY_PREFIX: &str = "kanto-browser-";
/// An owner file is one short line.
const OWNER_LIMIT: u64 = 64;

/// The daemon a display folder belongs to: its pid and when that process started, so a
/// reused pid is not mistaken for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Owner {
    pub(crate) pid: u32,
    pub(crate) started: u64,
}

impl Owner {
    pub(crate) fn this_daemon() -> Option<Self> {
        let pid = std::process::id();
        Some(Self {
            pid,
            started: started_at(pid)?,
        })
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_ascii_whitespace();
        let owner = Self {
            pid: words.next()?.parse().ok()?,
            started: words.next()?.parse().ok()?,
        };
        words.next().is_none().then_some(owner)
    }

    pub(crate) fn line(&self) -> String {
        format!("{} {}\n", self.pid, self.started)
    }
}

/// One display folder as the sweep found it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Found {
    /// A folder of this user's, private to them.
    pub(crate) ours: bool,
    /// What its owner file says, when it has a readable one.
    pub(crate) owner: Option<Owner>,
}

/// Whether a display folder was left behind: its daemon is gone, or its pid now belongs
/// to another process. A folder without an owner file stays while a process uses it.
pub(crate) fn stale(
    found: &Found,
    started_at: impl Fn(u32) -> Option<u64>,
    in_use: impl FnOnce() -> bool,
) -> bool {
    if !found.ours {
        return false;
    }
    match found.owner {
        Some(owner) => started_at(owner.pid) != Some(owner.started),
        None => !in_use(),
    }
}

pub(crate) fn is_display_name(name: &str) -> bool {
    name.strip_prefix(DISPLAY_PREFIX)
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Removes what stopped daemons left. Run once at daemon start.
pub(crate) fn run(data_dir: &Path) {
    let (mut folders, mut processes) = (0, 0);
    for root in super::profiles::display_roots() {
        let (removed, killed) = sweep_root(&root);
        folders += removed;
        processes += killed;
    }
    let scratch = sweep_sessions(&data_dir.join("browser").join("sessions"));
    if folders + processes + scratch > 0 {
        tracing::info!(
            target: LOG_TARGET,
            display_dirs = folders,
            processes,
            session_dirs = scratch,
            "removed what stopped browsers left behind"
        );
    }
}

/// Sweeps the display folders in `root`. Returns how many folders were removed and how
/// many processes were ended.
fn sweep_root(root: &Path) -> (usize, usize) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return (0, 0);
    };
    let (mut removed, mut killed) = (0, 0);
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(is_display_name) {
            continue;
        }
        let path = entry.path();
        if !stale(&inspect(&path), started_at, || !users_of(&path).is_empty()) {
            continue;
        }
        killed += end_users(&path);
        match std::fs::remove_dir_all(&path) {
            Ok(()) => removed += 1,
            Err(error) => tracing::warn!(
                target: LOG_TARGET,
                step = "dirs",
                path = %path.display(),
                %error,
                "a browser display folder left behind could not be removed"
            ),
        }
    }
    (removed, killed)
}

/// No session runs yet, so every session scratch folder is left over.
fn sweep_sessions(sessions: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(sessions) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        })
        .filter(|entry| std::fs::remove_dir_all(entry.path()).is_ok())
        .count()
}

fn inspect(path: &Path) -> Found {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return Found {
            ours: false,
            owner: None,
        };
    };
    #[cfg(unix)]
    let ours = {
        use std::os::unix::fs::MetadataExt;
        metadata.is_dir()
            && metadata.uid() == rustix::process::getuid().as_raw()
            && metadata.mode() & 0o777 == 0o700
    };
    // The temp folder is the user's own on Windows.
    #[cfg(not(unix))]
    let ours = metadata.is_dir();
    Found {
        ours,
        owner: ours.then(|| read_owner(path)).flatten(),
    }
}

fn read_owner(path: &Path) -> Option<Owner> {
    use std::io::Read as _;
    let file = path.join(OWNER_FILE);
    if !std::fs::symlink_metadata(&file).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(&file)
        .ok()?
        .take(OWNER_LIMIT)
        .read_to_string(&mut text)
        .ok()?;
    Owner::parse(&text)
}

/// When process `pid` started, in the kernel's clock ticks since boot; none when it is
/// not running (a zombie counts as gone).
#[cfg(target_os = "linux")]
pub(crate) fn started_at(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name may hold spaces and parentheses; the fields follow its last ')'.
    let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    // Field 22 of the file; the state just read was field 3.
    fields.nth(18)?.parse().ok()
}

/// When process `pid` started, in microseconds since 1970.
#[cfg(target_os = "macos")]
pub(crate) fn started_at(pid: u32) -> Option<u64> {
    /// A process that exited and was not yet reaped.
    const ZOMBIE: u32 = 5;
    // SAFETY: proc_bsdinfo is plain data; proc_pidinfo writes at most `size` bytes.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let written = unsafe {
        libc::proc_pidinfo(
            libc::c_int::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    if written != size || info.pbi_status == ZOMBIE {
        return None;
    }
    Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

/// When process `pid` started, in 100 ns units since 1601.
#[cfg(windows)]
pub(crate) fn started_at(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    };
    /// The exit code of a process that is still running.
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: the handle is checked, used only here and closed once.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let mut code = 0u32;
        let running = GetExitCodeProcess(process, &mut code) != 0
            && code == STILL_ACTIVE
            && GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        CloseHandle(process);
        running
            .then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }
}

/// This user's processes whose environment or arguments name `dir` or a file in it:
/// the compositor, sound server, helper and engine of that display, and nothing else.
#[cfg(target_os = "linux")]
fn users_of(dir: &Path) -> Vec<u32> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    let uid = rustix::process::getuid().as_raw();
    let me = std::process::id();
    let path = dir.as_os_str().as_bytes();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let process = entry.path();
            if pid == me || std::fs::metadata(&process).ok()?.uid() != uid {
                return None;
            }
            let names = |file: &str| {
                std::fs::read(process.join(file)).is_ok_and(|words| names_path(&words, path))
            };
            (names("environ") || names("cmdline")).then_some(pid)
        })
        .collect()
}

/// Other systems start the helper without a display: when the daemon stops, its job
/// (Windows) or its closed input (macOS) ends the helper and engine.
#[cfg(not(target_os = "linux"))]
fn users_of(_dir: &Path) -> Vec<u32> {
    Vec::new()
}

/// Ends the processes still using `dir`. Returns how many were signalled.
fn end_users(dir: &Path) -> usize {
    #[cfg(target_os = "linux")]
    {
        users_of(dir)
            .into_iter()
            .filter_map(|pid| rustix::process::Pid::from_raw(i32::try_from(pid).ok()?))
            .filter(|pid| {
                rustix::process::kill_process(*pid, rustix::process::Signal::KILL).is_ok()
            })
            .count()
    }
    #[cfg(not(target_os = "linux"))]
    {
        users_of(dir).len()
    }
}

/// The file the helper writes its pid to while it holds a profile.
#[cfg(target_os = "linux")]
const PROFILE_LOCK: &str = ".agentfox.lock";

/// Ends the AgentFox helper holding `profile` when the daemon that started it is gone,
/// with everything else still using its display folder. Returns the holder's pid. A
/// holder whose daemon still runs, this one included, is left alone.
#[cfg(target_os = "linux")]
pub(crate) fn end_abandoned_holder(profile: &Path) -> Option<u32> {
    use rustix::process::{getpgid, kill_process, kill_process_group, Pid, Signal};
    use std::{io::Read as _, os::unix::fs::MetadataExt};
    let mut text = String::new();
    std::fs::File::open(profile.join(PROFILE_LOCK))
        .ok()?
        .take(OWNER_LIMIT)
        .read_to_string(&mut text)
        .ok()?;
    let pid: u32 = text.trim().parse().ok()?;
    if pid == std::process::id() {
        return None;
    }
    let process = Path::new("/proc").join(pid.to_string());
    if std::fs::metadata(&process).ok()?.uid() != rustix::process::getuid().as_raw()
        || !is_embed(&std::fs::read(process.join("cmdline")).ok()?)
    {
        return None;
    }
    let display = display_of(&std::fs::read(process.join("environ")).ok()?)?;
    let found = inspect(&display);
    if found.owner.is_none() || !stale(&found, started_at, || true) {
        return None;
    }
    let holder = Pid::from_raw(i32::try_from(pid).ok()?)?;
    // The helper's group holds its display and engine; never this daemon's own group.
    match getpgid(Some(holder)) {
        Ok(group) if getpgid(None).ok() != Some(group) => {
            let _ = kill_process_group(group, Signal::KILL);
        }
        _ => {
            let _ = kill_process(holder, Signal::KILL);
        }
    }
    end_users(&display);
    let _ = std::fs::remove_dir_all(&display);
    tracing::warn!(
        target: LOG_TARGET,
        step = "profile",
        pid,
        "ended a browser that a stopped Kanto left holding this profile"
    );
    Some(pid)
}

/// Whether NUL-separated `cmdline` is `agentfox embed`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_embed(cmdline: &[u8]) -> bool {
    let mut words = cmdline.split(|byte| *byte == 0);
    let program = words.next().unwrap_or_default();
    let name = program
        .rsplit(|byte| *byte == b'/')
        .next()
        .unwrap_or_default();
    name == b"agentfox" && words.next() == Some(b"embed".as_slice())
}

/// The display folder a helper's NUL-separated `environ` names: its picture socket's.
#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn display_of(environ: &[u8]) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let socket = environ
        .split(|byte| *byte == 0)
        .find_map(|entry| entry.strip_prefix(b"AGENTFOX_VIDEO_SOCKET=".as_slice()))?;
    let folder = Path::new(std::ffi::OsStr::from_bytes(socket)).parent()?;
    (folder.is_absolute() && folder.file_name()?.to_str().is_some_and(is_display_name))
        .then(|| folder.to_owned())
}

/// Whether NUL-separated `words` name `path` itself or something inside it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn names_path(words: &[u8], path: &[u8]) -> bool {
    !path.is_empty()
        && words.windows(path.len()).enumerate().any(|(at, window)| {
            window == path && matches!(words.get(at + path.len()), None | Some(b'/' | b'\0'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(owner: Option<Owner>) -> Found {
        Found { ours: true, owner }
    }

    #[test]
    fn a_folder_is_left_over_only_when_its_daemon_is_gone() {
        let owner = Owner {
            pid: 4242,
            started: 777,
        };
        let running = |pid: u32| (pid == 4242).then_some(777);
        let never_used = || -> bool { panic!("an owner file decides alone") };
        // Its daemon still runs.
        assert!(!stale(&found(Some(owner)), running, never_used));
        // Its daemon is gone.
        assert!(stale(&found(Some(owner)), |_| None, never_used));
        // Its pid now belongs to a process that started later.
        assert!(stale(&found(Some(owner)), |_| Some(778), never_used));
        // Another user's folder, or one that is not private, is never touched.
        let theirs = Found {
            ours: false,
            owner: Some(owner),
        };
        assert!(!stale(&theirs, |_| None, || false));
        assert!(!stale(
            &Found {
                ours: false,
                owner: None
            },
            |_| None,
            || false
        ));
        // Without an owner file, a folder in use stays and an unused one goes.
        assert!(!stale(&found(None), running, || true));
        assert!(stale(&found(None), running, || false));
    }

    #[test]
    fn owner_files_and_folder_names_are_exact() {
        let owner = Owner {
            pid: 12,
            started: 34,
        };
        assert_eq!(Owner::parse(&owner.line()), Some(owner));
        assert_eq!(Owner::parse("12"), None);
        assert_eq!(Owner::parse("12 34 56"), None);
        assert_eq!(Owner::parse("twelve 34"), None);
        assert!(is_display_name(&format!(
            "{DISPLAY_PREFIX}{:032x}",
            u128::MAX
        )));
        assert!(!is_display_name(&format!("{DISPLAY_PREFIX}{:031x}", 1)));
        assert!(!is_display_name(
            "kanto-browser-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"
        ));
        assert!(!is_display_name("kanto-browser-"));
    }

    #[test]
    fn only_the_folder_itself_or_files_in_it_count_as_named() {
        let dir = b"/tmp/kanto-browser-0123";
        assert!(names_path(
            b"XDG_RUNTIME_DIR=/tmp/kanto-browser-0123\0PATH=/bin",
            dir
        ));
        assert!(names_path(
            b"--server=unix:/tmp/kanto-browser-0123/native\0",
            dir
        ));
        assert!(names_path(b"/tmp/kanto-browser-0123", dir));
        assert!(!names_path(
            b"XDG_RUNTIME_DIR=/tmp/kanto-browser-01234\0",
            dir
        ));
        assert!(!names_path(b"", dir));
        assert!(!names_path(b"anything", b""));
    }

    #[cfg(unix)]
    #[test]
    fn a_profile_holder_is_known_by_its_command_and_display_folder() {
        assert!(is_embed(b"/nix/store/x-agentfox/bin/agentfox\0embed\0"));
        assert!(is_embed(b"agentfox\0embed"));
        assert!(!is_embed(b"/bin/agentfox-engine\0embed\0"));
        assert!(!is_embed(b"/bin/agentfox\0serve\0"));
        assert!(!is_embed(b""));
        let folder = format!("/tmp/{DISPLAY_PREFIX}{:032x}", 9u128);
        let environ = format!("HOME=/h\0AGENTFOX_VIDEO_SOCKET={folder}/video\0PATH=/bin\0");
        assert_eq!(
            display_of(environ.as_bytes()),
            Some(std::path::PathBuf::from(&folder))
        );
        assert_eq!(
            display_of(b"AGENTFOX_VIDEO_SOCKET=/tmp/elsewhere/video\0"),
            None
        );
        assert_eq!(display_of(b"AGENTFOX_VIDEO_SOCKET=video\0"), None);
        assert_eq!(display_of(b"HOME=/h\0"), None);
    }

    #[cfg(unix)]
    #[test]
    fn this_daemon_is_running_and_a_missing_pid_is_not() {
        let me = Owner::this_daemon().unwrap();
        assert_eq!(started_at(me.pid), Some(me.started));
        assert_eq!(started_at(0), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_sweep_removes_only_folders_whose_daemon_is_gone() {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let root =
            std::env::temp_dir().join(format!("kanto-browser-sweep-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        let me = Owner::this_daemon().unwrap();
        let folder = |name: u128, owner: Option<Owner>| {
            let path = root.join(format!("{DISPLAY_PREFIX}{name:032x}"));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            if let Some(owner) = owner {
                std::fs::write(path.join(OWNER_FILE), owner.line()).unwrap();
            }
            path
        };
        let alive = folder(1, Some(me));
        let reused = folder(
            2,
            Some(Owner {
                started: me.started + 1,
                ..me
            }),
        );
        let unowned = folder(3, None);
        let shared = folder(4, None);
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
        let other = root.join("kanto-browser-notes");
        std::fs::create_dir(&other).unwrap();
        assert_eq!(sweep_root(&root), (2, 0));
        assert!(alive.is_dir());
        assert!(!reused.exists());
        assert!(!unowned.exists());
        assert!(shared.is_dir());
        assert!(other.is_dir());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn every_session_scratch_folder_goes_at_start() {
        let root = std::env::temp_dir().join(format!(
            "kanto-browser-sessions-{:x}",
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(root.join(format!("{:032x}", 7u128)).join("screenshots")).unwrap();
        std::fs::create_dir_all(root.join("keep")).unwrap();
        assert_eq!(sweep_sessions(&root), 1);
        assert!(root.join("keep").is_dir());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
