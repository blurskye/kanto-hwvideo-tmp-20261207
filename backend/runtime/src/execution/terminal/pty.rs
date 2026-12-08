//! A shell may only pass its fixed startup gate after its systemd scope and
//! cgroup-v2 limits are observed. No fallback to a bare child/process group.
use super::super::command::{home_and_path, settle_scope, supervisor, system_tool};
use crate::resources::RuntimeLifecycle;
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::terminal::TerminalSize;
use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize};
use rustix::process::{kill_process, Pid, Signal};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::{AsRawFd, BorrowedFd},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

pub(super) struct Pty {
    pub master: Box<dyn portable_pty::MasterPty + Send>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    child: Option<Box<dyn Child + Send + Sync>>,
    lifecycle: Arc<RuntimeLifecycle>,
    pub unit: String,
    pub systemctl: PathBuf,
    pub cleanup: bool,
    // The inherited cwd descriptor is retained even after a directory rename.
    pub _directory: File,
}
pub(super) fn size(value: TerminalSize) -> PtySize {
    PtySize {
        rows: value.rows,
        cols: value.cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}
impl Pty {
    pub fn spawn(
        directory: File,
        dimensions: TerminalSize,
        shell: Option<kanto_contracts::configuration::EditorCommand>,
        lifecycle: Arc<RuntimeLifecycle>,
    ) -> Result<Self> {
        let shell = shell.unwrap_or(kanto_contracts::configuration::EditorCommand {
            executable: "/bin/sh".into(),
            arguments: vec!["-i".into()],
        });
        ensure!(
            rustix::process::getuid().as_raw() != 0
                && rustix::process::getuid() == rustix::process::geteuid(),
            "Terminal requires non-root, non-setuid runtime"
        );
        ensure!(
            directory.metadata()?.is_dir(),
            "Terminal directory unavailable"
        );
        let systemd_run = system_tool("systemd-run")?;
        let systemctl = system_tool("systemctl")?;
        let unit = format!("kanto-terminal-{:032x}.scope", rand::random::<u128>());
        let pair = portable_pty::native_pty_system().openpty(size(dimensions))?;
        let fd = pair
            .master
            .as_raw_fd()
            .context("Linux PTY descriptor unavailable")?;
        // SAFETY: borrowed only for these fcntl calls; master retains ownership.
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
        let flags = rustix::fs::fcntl_getfl(borrowed)?;
        rustix::fs::fcntl_setfl(borrowed, flags | rustix::fs::OFlags::NONBLOCK)?;
        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let mut command = CommandBuilder::new(systemd_run);
        command.env_clear();
        let uid = rustix::process::getuid().as_raw();
        // Share command lookup and the owner's writable home, never credential variables.
        let (home, path) = home_and_path();
        command.env("PATH", path);
        command.env("HOME", home);
        command.env("SHELL", &shell.executable);
        command.env("TERM", "xterm-256color");
        command.env("LANG", "C.UTF-8");
        command.env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"));
        command.env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path=/run/user/{uid}/bus"),
        );
        command.umask(Some(0o077));
        command.cwd(format!("/proc/self/fd/{}", directory.as_raw_fd()));
        command.args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "--expand-environment=no",
        ]);
        command.arg(format!("--unit={unit}"));
        command.args([
            "--property=MemoryMax=2147483648",
            "--property=MemorySwapMax=0",
            "--property=TasksMax=128",
            "--property=CPUQuota=200%",
            "--property=TimeoutStopSec=1",
            "--property=RuntimeMaxSec=86405",
            "--",
            "/bin/sh",
            "-c",
            "unset XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS; kill -STOP $$; exec \"$@\"",
            "kanto-terminal-gate",
        ]);
        // Saved values are positional argv, never interpolated into gate code.
        command.arg(shell.executable);
        command.args(shell.arguments);
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        Ok(Self {
            master: pair.master,
            reader,
            writer,
            child: Some(child),
            lifecycle,
            unit,
            systemctl,
            cleanup: false,
            _directory: directory,
        })
    }
    pub async fn gate_ready(systemctl: PathBuf, unit: String) -> Result<bool> {
        // Does NOT release the gate. Caller rechecks authority after this await.
        let output = tokio::time::timeout(
            Duration::from_secs(1),
            supervisor(&systemctl)
                .args([
                    "--user",
                    "show",
                    "--property=ActiveState",
                    "--property=ControlGroup",
                    "--property=MemoryMax",
                    "--property=MemorySwapMax",
                    "--property=TasksMax",
                    &unit,
                ])
                .output(),
        )
        .await??;
        ensure!(
            output.status.success() && output.stdout.len() <= 8192,
            "Scope status unavailable"
        );
        let text = std::str::from_utf8(&output.stdout)?;
        if !text.lines().any(|v| v == "ActiveState=active") {
            return Ok(false);
        }
        for property in ["MemoryMax=2147483648", "MemorySwapMax=0", "TasksMax=128"] {
            ensure!(
                text.lines().any(|v| v == property),
                "Scope resource enforcement unavailable"
            );
        }
        let group = text
            .lines()
            .find_map(|s| s.strip_prefix("ControlGroup="))
            .context("Scope cgroup unavailable")?;
        ensure!(
            group.starts_with('/') && !group.contains("..") && !group.is_empty(),
            "Invalid scope cgroup"
        );
        let root = Path::new("/sys/fs/cgroup").join(group.trim_start_matches('/'));
        ensure!(
            root.join("cgroup.events").is_file(),
            "cgroup-v2 supervision required"
        );
        let processes = std::fs::read_to_string(root.join("cgroup.procs"))?;
        ensure!(processes.len() <= 8192, "Scope process list exceeded bound");
        for pid in processes.lines() {
            let pid: u32 = pid.parse()?;
            let status = match std::fs::read_to_string(format!("/proc/{pid}/status")) {
                Ok(status) => status,
                // The cgroup's PID snapshot can include an already reaped process.
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(libc::ESRCH) =>
                {
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if status.lines().any(|line| line.starts_with("State:\tT")) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub async fn release_gate(systemctl: PathBuf, unit: String) -> Result<()> {
        let output = tokio::time::timeout(
            Duration::from_secs(1),
            supervisor(&systemctl)
                .args(["--user", "kill", "--kill-whom=all", "--signal=CONT", &unit])
                .status(),
        )
        .await??;
        ensure!(output.success(), "Shell gate could not be released");
        Ok(())
    }
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.as_mut().expect("PTY owns its child").try_wait()
    }
    pub async fn settle(&mut self) -> bool {
        let empty = settle_scope(&self.systemctl, &self.unit).await;
        let child = self.child.as_mut().expect("PTY owns its child");
        if empty {
            kill_unreaped(child.as_mut());
        }
        let reaped = matches!(child.try_wait(), Ok(Some(_)));
        self.cleanup = empty && reaped;
        self.cleanup
    }
}

fn kill_unreaped(child: &mut dyn Child) {
    // No other owner can reap this child between try_wait and the signal.
    if matches!(child.try_wait(), Ok(None)) {
        if let Some(pid) = child.process_id().and_then(|id| Pid::from_raw(id as i32)) {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if self.cleanup {
            return;
        }
        let Some(mut child) = self.child.take() else {
            return;
        };
        kill_unreaped(child.as_mut());
        let systemctl = std::mem::take(&mut self.systemctl);
        let unit = std::mem::take(&mut self.unit);
        // Run the best-effort scope stop outside the blocking pool so it can
        // finish during the lifecycle's abort-join window even under load.
        self.lifecycle.spawn_terminal_cleanup(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            let stop_scope = async {
                if let Ok(mut stop) = supervisor(&systemctl)
                    .args(["--user", "kill", "--kill-whom=all", "--signal=KILL", &unit])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    if !matches!(
                        tokio::time::timeout_at(deadline, stop.wait()).await,
                        Ok(Ok(_))
                    ) {
                        let _ = stop.start_kill();
                        let _ = stop.wait().await;
                    }
                }
            };
            let reap_child = async {
                while matches!(child.try_wait(), Ok(None)) && tokio::time::Instant::now() < deadline
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let _ = tokio::join!(stop_scope, reap_child);
        });
    }
}
