use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use super::config::private_write;

pub(super) struct RuntimeDir(PathBuf);

impl RuntimeDir {
    pub(super) fn create() -> io::Result<Self> {
        let mut template = b"/tmp/afx-net.XXXXXX\0".to_vec();
        // mkdtemp modifies the NUL-terminated template in place and creates it mode 0700.
        if unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(PathBuf::from(OsStr::from_bytes(
            &template[..template.len() - 1],
        ))))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for RuntimeDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) struct Namespace {
    // The only writer of the holder's stdin is the daemon. EOF also makes it clean up after a crash.
    holder: Child,
    pub(super) dir: RuntimeDir,
    pub(super) pid: u32,
}

impl Namespace {
    pub(super) async fn start() -> Result<Self, String> {
        let dir = RuntimeDir::create().map_err(|e| format!("create network runtime: {e}"))?;
        let nss =
            b"passwd: files\ngroup: files\nshadow: files\nhosts: files dns\nnetworks: files\n";
        for (name, bytes) in [
            ("nsswitch", nss.as_slice()),
            ("hosts", b"127.0.0.1 localhost\n".as_slice()),
            ("empty-file", b"".as_slice()),
        ] {
            private_write(&dir.path().join(name), bytes)
                .map_err(|e| format!("create network overlay: {e}"))?;
        }
        for name in ["empty-dir", "etc-original"] {
            fs::create_dir(dir.path().join(name))
                .map_err(|e| format!("create network overlay: {e}"))?;
        }
        let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        super::strip_agentfox_env(&mut command);
        let mut holder = command
            .arg("__netns-hold")
            .arg(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("start network namespace: {e}"))?;
        let pid = holder.id().ok_or("network namespace holder has no pid")?;
        let mut ready = holder
            .stdout
            .take()
            .ok_or("network namespace readiness pipe missing")?;
        wait_ready(
            &mut ready,
            b'1',
            "network namespace (check unprivileged user namespaces)",
        )
        .await?;
        Ok(Self { holder, dir, pid })
    }

    pub(super) fn command(&self, executable: &Path) -> Result<Command, String> {
        let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        command
            .arg("__netns-exec")
            .arg(self.pid.to_string())
            .arg(self.dir.path())
            .arg(std::process::id().to_string())
            .arg(executable);
        // Keep the explicitly selected display socket (or private Weston socket) but don't
        // advertise host services via environment variables.
        for key in [
            "DBUS_SESSION_BUS_ADDRESS",
            "DBUS_SYSTEM_BUS_ADDRESS",
            "PULSE_SERVER",
            "PIPEWIRE_REMOTE",
            "SSH_AUTH_SOCK",
            "GPG_AGENT_INFO",
            "RES_OPTIONS",
            "LOCALDOMAIN",
            "HOSTALIASES",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "no_proxy",
        ] {
            command.env_remove(key);
        }
        Ok(command)
    }

    pub(super) fn admin(&self, executable: &str) -> Command {
        let mut command = Command::new("nsenter");
        command.args([
            "--target",
            &self.pid.to_string(),
            "--user",
            "--net",
            "--preserve-credentials",
            "--",
            executable,
        ]);
        guarded(&mut command);
        command
    }

    pub(super) async fn ip(&self, args: &[&str]) -> Result<(), String> {
        let mut command = self.admin("ip");
        command.args(args);
        // The arguments are constructed internally, not from credentials.
        quiet_status(&mut command, &format!("ip {}", args.join(" "))).await
    }

    pub(super) async fn stop(mut self) {
        drop(self.holder.stdin.take());
        if tokio::time::timeout(Duration::from_secs(2), self.holder.wait())
            .await
            .is_err()
        {
            let _ = self.holder.kill().await;
        }
    }
}

pub(super) async fn wait_ready(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    byte: u8,
    name: &str,
) -> Result<(), String> {
    match tokio::time::timeout(Duration::from_secs(5), reader.read_u8()).await {
        Ok(Ok(value)) if value == byte => Ok(()),
        _ => Err(format!("{name} did not become ready")),
    }
}

pub(super) fn guarded(command: &mut Command) {
    super::strip_agentfox_env(command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let parent = std::process::id() as libc::pid_t;
    // Only async-signal-safe syscalls in the pre-exec child.
    unsafe {
        command.pre_exec(move || arm_parent_death(parent, libc::SIGKILL));
    }
}

pub(super) async fn quiet_status(command: &mut Command, label: &str) -> Result<(), String> {
    match tokio::time::timeout(Duration::from_secs(5), command.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("{label} failed ({status})")),
        Ok(Err(error)) => Err(format!("{label}: {error}")),
        Err(_) => Err(format!("{label} timed out")),
    }
}

pub(super) fn arm_parent_death(parent: libc::pid_t, signal: libc::c_int) -> io::Result<()> {
    cvt(unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, signal) })?;
    if unsafe { libc::getppid() } != parent {
        return Err(io::ErrorKind::BrokenPipe.into());
    }
    Ok(())
}

fn cvt(ret: libc::c_int) -> io::Result<()> {
    if ret == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn user_namespace(uid: u32, gid: u32, outer_uid: u32, outer_gid: u32) -> io::Result<()> {
    cvt(unsafe { libc::unshare(libc::CLONE_NEWUSER) })?;
    fs::write("/proc/self/setgroups", "deny")?;
    fs::write("/proc/self/uid_map", format!("{uid} {outer_uid} 1\n"))?;
    fs::write("/proc/self/gid_map", format!("{gid} {outer_gid} 1\n"))
}

fn runtime_identity(dir: &Path, uid: u32) -> io::Result<(u64, u64)> {
    let valid_name = dir
        .file_name()
        .and_then(OsStr::to_str)
        .and_then(|name| name.strip_prefix("afx-net."))
        .is_some_and(|suffix| {
            suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
    let metadata = fs::symlink_metadata(dir)?;
    if !valid_name
        || dir.parent() != Some(Path::new("/tmp"))
        || !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o777 != 0o700
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "not a private AgentFox network runtime",
        ));
    }
    Ok((metadata.dev(), metadata.ino()))
}

pub(super) fn hold(dir: &Path) -> io::Result<()> {
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let parent = fs::metadata(format!("/proc/{}/exe", unsafe { libc::getppid() }))?;
    let this = fs::metadata("/proc/self/exe")?;
    if (parent.dev(), parent.ino()) != (this.dev(), this.ino()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "network holder requires an AgentFox parent",
        ));
    }
    let identity = runtime_identity(dir, uid)?;
    user_namespace(0, 0, uid, gid)?;
    cvt(unsafe { libc::unshare(libc::CLONE_NEWNET) })?;
    use io::Write;
    io::stdout().write_all(b"1")?;
    io::stdout().flush()?;
    io::copy(&mut io::stdin().lock(), &mut io::sink())?;
    if runtime_identity(dir, 0).is_ok_and(|current| current == identity) {
        let _ = fs::remove_dir_all(dir);
    }
    Ok(())
}

fn mount(source: Option<&Path>, target: &Path, flags: libc::c_ulong) -> io::Result<()> {
    let source = source
        .map(|p| CString::new(p.as_os_str().as_bytes()))
        .transpose()?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    cvt(unsafe {
        libc::mount(
            source.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            target.as_ptr(),
            std::ptr::null(),
            flags,
            std::ptr::null(),
        )
    })
}

fn mirror_etc(original: &Path, etc: &Path, dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(original)? {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(
            name.to_str(),
            Some("resolv.conf" | "nsswitch.conf" | "hosts")
        ) {
            continue;
        }
        // Preserve relative links at their original location. Refer to real
        // files/directories through the private bind of the original tree.
        let target = if entry.file_type()?.is_symlink() {
            fs::read_link(entry.path())?
        } else {
            entry.path()
        };
        symlink(target, etc.join(name))?;
    }
    for (file, source) in [
        ("resolv.conf", "resolv"),
        ("nsswitch.conf", "nsswitch"),
        ("hosts", "hosts"),
    ] {
        symlink(dir.join(source), etc.join(file))?;
    }
    Ok(())
}

fn private_etc(dir: &Path) -> io::Result<()> {
    let etc = Path::new("/etc");
    let original = dir.join("etc-original");
    // Recursive: mounts inherited into an unprivileged user namespace are
    // locked, and a non-recursive bind of a tree with locked submounts (e.g.
    // NixOS /etc with per-directory mounts) fails with EINVAL. The mirrored
    // symlinks below also need those submounts visible through the bind.
    mount(Some(etc), &original, libc::MS_BIND | libc::MS_REC)?;
    cvt(unsafe {
        libc::mount(
            c"tmpfs".as_ptr(),
            c"/etc".as_ptr(),
            c"tmpfs".as_ptr(),
            libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
            c"mode=0755".as_ptr().cast(),
        )
    })?;
    mirror_etc(&original, etc, dir)
}

fn mask(dir: &Path, target: &Path) -> io::Result<()> {
    let target = match fs::canonicalize(target) {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        // A path this user cannot even resolve (e.g. a service account's absent or
        // closed /run/user) is just as closed to the engine, which runs as the same
        // user with fewer capabilities, so there is nothing to hide.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Ok(()),
        Err(error) => return Err(error),
    };
    let empty = if target.is_dir() {
        "empty-dir"
    } else {
        "empty-file"
    };
    mount(Some(&dir.join(empty)), &target, libc::MS_BIND)
}

/// Runs in a fresh, single-threaded process before any Tokio runtime.
pub(super) fn exec(args: &[OsString]) -> Result<(), String> {
    let [pid, dir, broker, executable, rest @ ..] = args else {
        return Err("invalid network exec arguments".into());
    };
    let pid = pid
        .to_str()
        .and_then(|pid| pid.parse::<u32>().ok())
        .ok_or("invalid network namespace pid")?;
    let broker = broker
        .to_str()
        .and_then(|pid| pid.parse::<libc::pid_t>().ok())
        .ok_or("invalid network broker pid")?;
    let dir = Path::new(dir);
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let entry =
        |result: io::Result<()>, stage| result.map_err(|e| format!("network exec {stage}: {e}"));
    let open = |name| {
        File::open(format!("/proc/{pid}/ns/{name}"))
            .map_err(|e| format!("open {name} namespace: {e}"))
    };
    let user = open("user")?;
    let net = open("net")?;
    entry(
        cvt(unsafe { libc::setns(user.as_raw_fd(), libc::CLONE_NEWUSER) }),
        "join user namespace",
    )?;
    entry(
        cvt(unsafe { libc::setns(net.as_raw_fd(), libc::CLONE_NEWNET) }),
        "join net namespace",
    )?;
    entry(
        cvt(unsafe { libc::unshare(libc::CLONE_NEWNS) }),
        "create mount namespace",
    )?;
    entry(
        mount(None, Path::new("/"), libc::MS_REC | libc::MS_PRIVATE),
        "set mount propagation",
    )?;
    for target in [
        "/run/nscd",
        "/var/run/nscd",
        "/run/systemd/resolve",
        "/run/dbus",
        "/var/run/dbus",
        "/run/avahi-daemon",
        "/run/samba",
        "/var/lib/sss/pipes",
    ] {
        entry(mask(dir, Path::new(target)), target)?;
    }
    let canonical_runtime = PathBuf::from(format!("/run/user/{uid}"));
    let env_runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    for runtime in [Some(canonical_runtime.as_path()), env_runtime.as_deref()]
        .into_iter()
        .flatten()
    {
        for socket in ["bus", "pulse", "pipewire-0", "gnupg", "keyring"] {
            entry(mask(dir, &runtime.join(socket)), socket)?;
        }
    }
    // Do not bind to the host resolv.conf target: it may be missing or below a mask.
    entry(private_etc(dir), "install resolver overlay")?;
    drop(user);
    drop(net);

    let signals = Signals::block().map_err(|e| format!("block supervisor signals: {e}"))?;
    entry(
        arm_parent_death(broker, libc::SIGTERM),
        "arm parent death signal",
    )?;
    entry(
        cvt(unsafe { libc::unshare(libc::CLONE_NEWPID) }),
        "create PID namespace",
    )?;
    // pidfd closes the race between forking PID 1 and it arming PDEATHSIG.
    let supervisor = super::pidfd(std::process::id())?;
    signals
        .install_init_handlers()
        .map_err(|e| format!("install init signal handlers: {e}"))?;
    let init = fork()?;
    if init > 0 {
        drop(supervisor);
        return supervise(init, &signals, Reaping::Child);
    }

    entry(
        cvt(unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) }),
        "arm init parent death",
    )?;
    let mut descriptor = libc::pollfd {
        fd: supervisor.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    if unsafe { libc::poll(&mut descriptor, 1, 0) } != 0 {
        return Err("network supervisor exited before init startup".into());
    }
    drop(supervisor);
    // Mount proc as PID 1 while capabilities over the PID namespace are
    // present. Only the process that actually execs the engine drops them.
    entry(
        cvt(unsafe { libc::unshare(libc::CLONE_NEWNS) }),
        "init mount namespace",
    )?;
    entry(
        cvt(unsafe {
            libc::mount(
                c"proc".as_ptr(),
                c"/proc".as_ptr(),
                c"proc".as_ptr(),
                libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                std::ptr::null(),
            )
        }),
        "mount namespace proc",
    )?;
    let engine = fork()?;
    if engine > 0 {
        return supervise(engine, &signals, Reaping::Namespace);
    }
    entry(
        user_namespace(uid, gid, 0, 0),
        "drop network namespace capabilities",
    )?;
    // Restore the executable's normal signal mask/dispositions, not PID 1's.
    entry(signals.restore(), "restore signal mask")?;
    let error = std::process::Command::new(executable).args(rest).exec();
    Err(format!("network exec launch: {error}"))
}

const FORWARDED: [libc::c_int; 4] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGQUIT];

struct Signals {
    wait: libc::sigset_t,
    previous: libc::sigset_t,
}

extern "C" fn init_handler(_: libc::c_int) {}

impl Signals {
    fn block() -> io::Result<Self> {
        // sigemptyset/sigprocmask initialize the respective signal sets.
        let (mut wait, mut previous) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        unsafe {
            cvt(libc::sigemptyset(&mut wait))?;
            for signal in FORWARDED.into_iter().chain([libc::SIGCHLD]) {
                cvt(libc::sigaddset(&mut wait, signal))?;
            }
            cvt(libc::sigprocmask(libc::SIG_BLOCK, &wait, &mut previous))?;
        }
        Ok(Self { wait, previous })
    }

    fn install_init_handlers(&self) -> io::Result<()> {
        for signal in FORWARDED {
            // PID 1 only accepts externally sent signals with a handler.
            if unsafe { libc::signal(signal, init_handler as *const () as libc::sighandler_t) }
                == libc::SIG_ERR
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn restore(&self) -> io::Result<()> {
        for signal in FORWARDED {
            if unsafe { libc::signal(signal, libc::SIG_DFL) } == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
        }
        cvt(unsafe { libc::sigprocmask(libc::SIG_SETMASK, &self.previous, std::ptr::null_mut()) })
    }
}

fn fork() -> Result<libc::pid_t, String> {
    // The hidden entry point has no runtime or other threads.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        Err(format!("fork network init: {}", io::Error::last_os_error()))
    } else {
        Ok(pid)
    }
}

enum Reaping {
    Child,
    Namespace,
}

// In the inner supervisor, reap adopted Firefox grandchildren as well. On
// crash/shutdown the outer supervisor forwards SIGTERM and enforces a deadline.
fn supervise(primary: libc::pid_t, signals: &Signals, reaping: Reaping) -> Result<(), String> {
    let target = match reaping {
        Reaping::Namespace => -1,
        Reaping::Child => primary,
    };
    let mut deadline = None::<std::time::Instant>;
    loop {
        let mut status = 0;
        loop {
            let reaped = unsafe { libc::waitpid(target, &mut status, libc::WNOHANG) };
            if reaped == primary {
                let code = if libc::WIFEXITED(status) {
                    libc::WEXITSTATUS(status)
                } else {
                    128 + libc::WTERMSIG(status)
                };
                // Do not run Rust destructors in the forked supervisors.
                unsafe { libc::_exit(code) }
            }
            if reaped <= 0 {
                break;
            }
        }
        let timeout = deadline.map(|deadline| {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            libc::timespec {
                tv_sec: remaining.as_secs() as libc::time_t,
                tv_nsec: remaining.subsec_nanos().into(),
            }
        });
        let signal = unsafe {
            libc::sigtimedwait(
                &signals.wait,
                std::ptr::null_mut(),
                timeout
                    .as_ref()
                    .map_or(std::ptr::null(), std::ptr::from_ref),
            )
        };
        if FORWARDED.contains(&signal) {
            unsafe {
                libc::kill(primary, signal);
            }
            deadline.get_or_insert_with(|| std::time::Instant::now() + Duration::from_secs(3));
        } else if signal == -1 {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::EINTR) => {}
                Some(libc::EAGAIN) => {
                    unsafe {
                        libc::kill(primary, libc::SIGKILL);
                    }
                    deadline = None; // wait for SIGCHLD and reap the killed child
                }
                _ => return Err(format!("wait for isolated process: {error}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_a_resolved_symlink_even_if_its_target_does_not_exist() {
        let dir = RuntimeDir::create().unwrap();
        let original = dir.path().join("old");
        let etc = dir.path().join("etc");
        fs::create_dir(&original).unwrap();
        fs::create_dir(&etc).unwrap();
        symlink(
            "/run/systemd/resolve/stub-resolv.conf",
            original.join("resolv.conf"),
        )
        .unwrap();
        fs::write(dir.path().join("resolv"), "nameserver 10.99.0.1\n").unwrap();
        fs::write(original.join("localtime"), "timezone").unwrap();
        mirror_etc(&original, &etc, dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(etc.join("resolv.conf")).unwrap(),
            "nameserver 10.99.0.1\n"
        );
        assert_eq!(
            fs::read_to_string(etc.join("localtime")).unwrap(),
            "timezone"
        );
    }

    #[test]
    fn holder_only_accepts_a_real_private_runtime_directory() {
        let dir = RuntimeDir::create().unwrap();
        let uid = unsafe { libc::geteuid() };
        assert!(runtime_identity(dir.path(), uid).is_ok());
        assert!(runtime_identity(Path::new("/tmp"), uid).is_err());
        let child = dir.path().join("afx-net.000000");
        symlink(dir.path(), &child).unwrap();
        assert!(runtime_identity(&child, uid).is_err());
    }
}
