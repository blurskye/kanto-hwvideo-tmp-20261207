//! A private, timer-paced null sink. No host sound devices or default modules are loaded.
use crate::{
    browser::launch::{Cause, Deadline, Failure, Step, LOG_TARGET},
    execution::json_process::{last_lines, start_tied, StderrTail, LOG_TAIL, TAIL_LIMIT},
};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::process::{Child, Command};

/// PulseAudio opens its socket in well under a second; a slow machine gets this long.
const SOCKET_WAIT: Duration = Duration::from_secs(10);
/// The settings Kanto writes; everything else in the directory is PulseAudio's state.
const SETTINGS: [&str; 3] = ["alsa.conf", "daemon.conf", "client.conf"];

pub(crate) struct Server {
    child: Child,
    tail: StderrTail,
}

impl Server {
    /// Starts the sink, and once more with fresh state when the first try fails. A
    /// browser without it would play timed media too fast, so failing here fails the
    /// launch.
    pub(crate) async fn start(directory: &Path, deadline: &Deadline) -> Result<Self, Failure> {
        let executable = match super::packaged_root() {
            Some(root) => root.join("bin/pulseaudio"),
            None => super::find_executable("pulseaudio").ok_or_else(|| {
                Failure::new(
                    Step::Toolchain,
                    Cause::Missing,
                    "Browser sessions need PulseAudio on this runtime.",
                )
            })?,
        };
        let socket = directory.join("native");
        if socket.as_os_str().len() >= 100 {
            return Err(Failure::new(
                Step::Audio,
                Cause::PathTooLong,
                format!(
                    "The browser audio socket path is too long: {}",
                    socket.display()
                ),
            ));
        }
        if directory.to_string_lossy().contains(char::is_whitespace) {
            return Err(Failure::new(
                Step::Audio,
                Cause::Failed,
                "The browser audio socket path contains spaces.",
            ));
        }
        write_settings(directory, &socket).map_err(|error| {
            Failure::new(
                Step::Audio,
                Cause::of_io(&error),
                format!("The browser audio settings could not be written: {error}"),
            )
        })?;
        let first = match Self::try_start(&executable, directory, &socket, deadline).await {
            Ok(server) => return Ok(server),
            Err(failure) => failure,
        };
        if deadline.expired() {
            return Err(first);
        }
        tracing::warn!(
            target: LOG_TARGET,
            step = Step::Audio.as_str(),
            cause = first.cause.as_str(),
            detail = %first.detail,
            tail = %last_lines(&first.tail, LOG_TAIL),
            "browser audio did not start; trying once more with fresh state"
        );
        forget_state(directory);
        Self::try_start(&executable, directory, &socket, deadline).await
    }

    async fn try_start(
        executable: &Path,
        directory: &Path,
        socket: &Path,
        deadline: &Deadline,
    ) -> Result<Self, Failure> {
        let mut command = Command::new(executable);
        command
            .args([
                "--daemonize=no",
                "--system=no",
                "--use-pid-file=no",
                "--exit-idle-time=-1",
                "--fail=yes",
                "-n",
                "--load=module-null-sink sink_name=browser rate=48000 channels=2",
                &format!(
                    "--load=module-native-protocol-unix socket={} auth-anonymous=1",
                    socket.display()
                ),
            ])
            .env_clear()
            .env("HOME", directory)
            .env("XDG_RUNTIME_DIR", directory)
            .env("PULSE_RUNTIME_PATH", directory)
            .env("PULSE_STATE_PATH", directory)
            .env("PULSE_CONFIG_PATH", directory)
            .env("PULSE_CONFIG", directory.join("daemon.conf"))
            .env("PULSE_CLIENTCONFIG", directory.join("client.conf"))
            .current_dir(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // kill_on_drop also covers cancellation and a failed browser start, and the
        // tie ends the server with the daemon.
        let mut child = start_tied(command).await.map_err(|error| {
            Failure::new(
                Step::Audio,
                Cause::of_io(&error),
                format!("The private browser audio server could not start: {error}"),
            )
        })?;
        let tail = StderrTail::default();
        if let Some(stderr) = child.stderr.take() {
            tail.follow(stderr);
        }
        let mut server = Self { child, tail };
        let until = tokio::time::Instant::now() + deadline.budget(SOCKET_WAIT);
        loop {
            match server.child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => {
                    return Err(server
                        .failure(
                            Cause::Exited,
                            format!("The private browser audio server stopped with {status}."),
                        )
                        .await)
                }
                Err(error) => {
                    server.shutdown().await;
                    return Err(server.failure(Cause::Failed, error).await);
                }
            }
            if socket.exists() {
                return Ok(server);
            }
            if tokio::time::Instant::now() >= until {
                server.shutdown().await;
                return Err(server
                    .failure(
                        Cause::Timeout,
                        "The private browser audio server did not open its socket in time.",
                    )
                    .await);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn failure(&self, cause: Cause, detail: impl std::fmt::Display) -> Failure {
        Failure::new(Step::Audio, cause, detail).with_tail(self.stderr_tail(TAIL_LIMIT).await)
    }

    /// The end of the server's stderr.
    pub(crate) async fn stderr_tail(&self, limit: usize) -> String {
        self.tail.settled(Duration::from_millis(250)).await;
        self.tail.text(limit)
    }

    pub(crate) async fn stopped(&mut self) {
        let _ = self.child.wait().await;
    }

    pub(crate) async fn shutdown(&mut self) {
        let _ = self.child.kill().await;
    }
}

fn write_settings(directory: &Path, socket: &Path) -> std::io::Result<()> {
    // ALSA fallback must not load the host configuration or hardware PCMs.
    std::fs::write(directory.join("alsa.conf"), "pcm.!default { type null }\n")?;
    std::fs::write(
        directory.join("daemon.conf"),
        "daemonize = no\nsystem-instance = no\nuse-pid-file = no\nexit-idle-time = -1\nfail = yes\n",
    )?;
    std::fs::write(
        directory.join("client.conf"),
        format!(
            "autospawn = no\ndefault-server = unix:{}\n",
            socket.display()
        ),
    )
}

/// Removes what a failed server left in `directory`: its socket and saved state. The
/// settings and the owner file stay.
fn forget_state(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        // The owner file tells a later daemon whose folder this is.
        if name == crate::browser::sweep::OWNER_FILE
            || SETTINGS.iter().any(|setting| name == *setting)
        {
            continue;
        }
        let path = entry.path();
        let _ = match entry.file_type() {
            Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(&path),
            _ => std::fs::remove_file(&path),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retry_starts_from_the_settings_alone() {
        let directory =
            std::env::temp_dir().join(format!("kanto-audio-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(directory.join("state")).unwrap();
        write_settings(&directory, &directory.join("native")).unwrap();
        std::fs::write(directory.join("native"), b"").unwrap();
        std::fs::write(directory.join("owner"), b"1 2\n").unwrap();
        std::fs::write(directory.join("state/stream-volumes.tdb"), b"").unwrap();
        forget_state(&directory);
        let mut left: Vec<String> = std::fs::read_dir(&directory)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["alsa.conf", "client.conf", "daemon.conf", "owner"]);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
