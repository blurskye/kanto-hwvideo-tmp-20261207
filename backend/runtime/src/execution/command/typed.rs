//! Backend-only hook process inputs. These are not ingress DTOs or authority.
use super::*;
use crate::credentials::named::SecretEnvironment;
use crate::execution::engine::{secret_pairs, Place, SecretDelivery, SECRETS_FD, SECRETS_REFUSED};
use crate::projects::files::descriptor_path;
use anyhow::bail;
use kanto_contracts::secrets::valid_command_environment_slot;
use std::path::Component;

pub const STDIN_LIMIT: usize = 256 * 1024;
#[cfg(target_os = "linux")]
pub(crate) const FORMATTER_STDOUT_LIMIT: usize =
    6 * kanto_contracts::projects::editor::MAX_FILE_BYTES + 1024;
pub const ARGUMENT_BYTES_LIMIT: usize = 64 * 1024;
pub const ARGUMENT_COUNT_LIMIT: usize = 128;
const ENVIRONMENT_BYTES_LIMIT: usize = 128 * 1024;

/// Exact executable and literal argv; event bytes are never interpolated into
/// shell text. An explicitly configured interpreter still requires its actual
/// unsandboxed-process grant. Neither this type nor JSON metadata confers it.
pub struct TypedInvocation {
    executable: PathBuf,
    arguments: Vec<String>,
    cwd: String,
    stdin_json: Vec<u8>,
    event: Value,
    timeout_seconds: u64,
    stdout_limit: usize,
}
impl TypedInvocation {
    pub fn new(
        executable: PathBuf,
        arguments: Vec<String>,
        cwd: String,
        stdin_json: Vec<u8>,
        timeout_seconds: u64,
    ) -> Result<Self> {
        Self::with_limits(
            executable,
            arguments,
            cwd,
            stdin_json,
            timeout_seconds,
            STDIN_LIMIT,
            OUTPUT_LIMIT,
        )
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn formatter(
        executable: PathBuf,
        arguments: Vec<String>,
        cwd: String,
        stdin_json: Vec<u8>,
        timeout_seconds: u64,
    ) -> Result<Self> {
        use kanto_contracts::{hooks::MAX_METADATA_BYTES, projects::editor::MAX_FILE_BYTES};

        // JSON can encode one byte as six (e.g. control characters). Leave
        // room for escaped file identity and revision, event metadata and keys.
        Self::with_limits(
            executable,
            arguments,
            cwd,
            stdin_json,
            timeout_seconds,
            6 * MAX_FILE_BYTES + 2 * MAX_METADATA_BYTES,
            FORMATTER_STDOUT_LIMIT,
        )
    }

    fn with_limits(
        executable: PathBuf,
        arguments: Vec<String>,
        cwd: String,
        stdin_json: Vec<u8>,
        timeout_seconds: u64,
        stdin_limit: usize,
        stdout_limit: usize,
    ) -> Result<Self> {
        let path = executable.to_str().context("Executable must be UTF-8.")?;
        ensure!(
            executable.is_absolute()
                && executable.file_name().is_some()
                && path.len() <= 4096
                && !path.contains('\0')
                && executable
                    .components()
                    .all(|part| matches!(part, Component::RootDir | Component::Normal(_))),
            "Choose an explicit absolute executable without parent traversal or NUL."
        );
        ensure!(
            arguments.len() <= ARGUMENT_COUNT_LIMIT
                && arguments
                    .iter()
                    .all(|value| value.len() <= 16 * 1024 && !value.contains('\0'))
                && arguments.iter().map(|value| value.len() + 1).sum::<usize>()
                    <= ARGUMENT_BYTES_LIMIT,
            "Literal arguments exceed their byte/count bounds or contain NUL."
        );
        ensure!(
            !cwd.is_empty() && !cwd.contains('\0'),
            "Choose a relative working directory without NUL."
        );
        crate::projects::Directory::parts(&cwd)?;
        ensure!(
            (1..=300).contains(&timeout_seconds),
            "Typed checks require a timeout from 1 to 300 seconds within the accepted work budget."
        );
        ensure!(
            !stdin_json.is_empty() && stdin_json.len() <= stdin_limit,
            "Typed JSON stdin must contain 1–{stdin_limit} bytes."
        );
        // Validate but do not reserialize: exact whitespace, Unicode and CRLF
        // belong to the captured event/input. Parser errors can quote content.
        let event = serde_json::from_slice::<Value>(&stdin_json)
            .map_err(|_| anyhow::anyhow!("Typed stdin is not valid bounded JSON."))?;
        ensure!(
            event.is_object(),
            "Typed stdin must be a JSON event object."
        );
        Ok(Self {
            executable,
            arguments,
            cwd,
            stdin_json,
            event,
            timeout_seconds,
            stdout_limit,
        })
    }
}
impl std::fmt::Debug for TypedInvocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Even configured argv/path may accidentally contain a credential;
        // never make ordinary diagnostics another secret readback boundary.
        f.write_str("TypedInvocation([REDACTED])")
    }
}

pub(super) enum Invocation {
    // Optional bytes go to the shell's stdin; the command text itself stays fixed.
    // The engine decides what the shell runs under. Typed hooks always run here.
    Shell(RunCommand, Option<Vec<u8>>, Arc<dyn Engine>),
    Typed(TypedInvocation),
}
pub(super) enum Input {
    Closed,
    Bytes(Vec<u8>),
}
impl Invocation {
    pub(super) fn cwd(&self) -> &str {
        match self {
            Self::Shell(request, _, _) => &request.cwd,
            Self::Typed(request) => &request.cwd,
        }
    }
    pub(super) fn timeout_seconds(&self) -> u64 {
        match self {
            Self::Shell(request, _, _) => request.timeout_seconds(),
            Self::Typed(request) => request.timeout_seconds,
        }
    }
    pub(super) fn stdout_limit(&self) -> usize {
        match self {
            Self::Shell(..) => OUTPUT_LIMIT,
            Self::Typed(request) => request.stdout_limit,
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn container(&self) -> Option<&engine::podman::Container> {
        match self {
            Self::Shell(_, _, engine) => engine.container(),
            Self::Typed(_) => None,
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn container_exec(
        &self,
        container: &engine::podman::Container,
        session: &engine::podman::Session,
        place: &Place,
        secrets: Option<&SecretEnvironment>,
    ) -> Result<Command> {
        let Self::Shell(request, input, _) = self else {
            bail!("Container commands need a shell invocation.");
        };
        container.exec(session, place, &request.command, input.is_some(), secrets)
    }

    pub(super) fn apply_arguments(&self, command: &mut Command, place: &Place) -> Result<()> {
        match self {
            Self::Shell(request, input, engine) => {
                let stdin = if input.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                };
                command
                    .args(engine.shell_argv(place, &request.command)?)
                    .stdin(stdin);
            }
            Self::Typed(request) => {
                command
                    .arg(&request.executable)
                    .args(&request.arguments)
                    .stdin(Stdio::piped());
            }
        }
        Ok(())
    }
    /// Add local argv and deliver any validated bindings through the engine's
    /// selected lane. The returned file must stay open until spawn.
    pub(super) fn apply_local_arguments(
        &self,
        command: &mut Command,
        place: &Place,
        secrets: Option<&SecretEnvironment>,
    ) -> Result<Option<File>> {
        let Some(secrets) = secrets.filter(|secrets| !secrets.is_empty()) else {
            self.apply_arguments(command, place)?;
            return Ok(None);
        };
        let Self::Shell(request, input, engine) = self else {
            secrets.apply_to(command);
            self.apply_arguments(command, place)?;
            return Ok(None);
        };
        match engine.secret_delivery() {
            SecretDelivery::Environment => {
                secrets.apply_to(command);
                self.apply_arguments(command, place)?;
                Ok(None)
            }
            SecretDelivery::Unsupported => bail!("{SECRETS_REFUSED}"),
            #[cfg(target_os = "linux")]
            SecretDelivery::ContainerStdin => bail!("Use the owned container command runner."),
            #[cfg(not(target_os = "linux"))]
            SecretDelivery::ArgsFile => bail!("{SECRETS_REFUSED}"),
            #[cfg(target_os = "linux")]
            SecretDelivery::ArgsFile => {
                use std::io::{Seek, Write};

                let memory =
                    rustix::fs::memfd_create("kanto-secrets", rustix::fs::MemfdFlags::CLOEXEC)
                        .context("Saved secrets could not be prepared. No command started.")?;
                let mut file = File::from(memory);
                file.write_all(&secret_pairs(secrets.values()))?;
                file.rewind()?;
                let source = std::os::fd::AsRawFd::as_raw_fd(&file);
                // SAFETY: after fork, only async-signal-safe descriptor operations.
                unsafe {
                    command.pre_exec(move || {
                        let result = if source == SECRETS_FD {
                            // dup2(source, source) would leave CLOEXEC set.
                            libc::fcntl(source, libc::F_SETFD, 0)
                        } else {
                            libc::dup2(source, SECRETS_FD)
                        };
                        if result < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                let stdin = if input.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                };
                command
                    .args(engine.shell_argv_with_secrets_fd(place, &request.command, SECRETS_FD)?)
                    .stdin(stdin);
                Ok(Some(file))
            }
        }
    }
    pub(super) fn reject_resolved_secrets(&self, environment: &SecretEnvironment) -> Result<()> {
        let request = match self {
            Self::Typed(request) => request,
            Self::Shell(command, _, _) => {
                // The command text is model-written and must never carry a resolved value.
                anyhow::ensure!(
                    environment.redact_output(&command.command) == command.command,
                    "A resolved credential appeared in the command text. No command started."
                );
                return Ok(());
            }
        };
        // Do not place known bound values in process listings or event pipes.
        // This catches accidental exact-value copies, not arbitrary encodings;
        // configured argv and public event metadata must be nonsecret by design.
        let safe = |text: &str| environment.redact_output(text) == text;
        ensure!(
            safe(request.executable.to_str().unwrap_or(""))
                && safe(&request.cwd)
                && request.arguments.iter().all(|arg| safe(arg))
                && !json_contains_secret(&request.event, environment),
            "A resolved credential appeared in executable/argv/cwd/event input. Use only its protected environment binding. No command started."
        );
        Ok(())
    }
    pub(super) fn into_input(self) -> Input {
        match self {
            Self::Shell(_, input, _) => input.map_or(Input::Closed, Input::Bytes),
            Self::Typed(request) => Input::Bytes(request.stdin_json),
        }
    }
}

pub(super) fn json_contains_secret(value: &Value, environment: &SecretEnvironment) -> bool {
    let contains = |text: &str| environment.redact_output(text) != text;
    match value {
        Value::String(text) => contains(text),
        Value::Array(values) => values
            .iter()
            .any(|value| json_contains_secret(value, environment)),
        Value::Object(values) => values
            .iter()
            .any(|(key, value)| contains(key) || json_contains_secret(value, environment)),
        _ => false,
    }
}

/// Runs inside the same owned task and process slots as legacy shell tools.
/// `authorize_spawn` is polled AFTER supervisor preflight, immediately before
/// the final lease/stop checks. It must recheck current runtime/principal/run,
/// captured hook/config/target revisions and remaining budgets, and resolve only
/// the exact named-secret consumer bindings. It is NOT client supplied grants.
/// `custody` retains that ORIGINAL authority through physical cleanup, separately
/// from the consumed spawn future. None is only for genuinely unbound commands.
/// Persist accepted invocation/claim before calling. No automatic replay.
pub async fn run_typed(
    owner: &Arc<RuntimeLifecycle>,
    lease: File,
    invocation: TypedInvocation,
    authorize_spawn: impl Future<Output = Result<Option<SecretEnvironment>>> + Send + 'static,
    custody: Option<crate::projects::effect::LiveAuthority>,
    cancelled: impl Future<Output = Result<()>>,
) -> Result<CommandResult> {
    super::start_owned(
        owner,
        lease,
        Invocation::Typed(invocation),
        authorize_spawn,
        custody,
        cancelled,
    )
    .await
}

pub(super) fn validate_environment(environment: &SecretEnvironment) -> Result<()> {
    let mut total = 0usize;
    for (index, (name, value)) in environment.values().enumerate() {
        ensure!(
            valid_command_environment_slot(name) && !value.contains('\0'),
            "Environment binding is a process/supervisor-control slot or contains NUL. No command started."
        );
        total = total
            .saturating_add(name.len())
            .saturating_add(value.len())
            .saturating_add(2);
        ensure!(
            index < 32 && total <= ENVIRONMENT_BYTES_LIMIT,
            "Scoped environment exceeds its byte/count bounds. No command started."
        );
    }
    Ok(())
}

/// Captures the descriptor-bound cwd before any await and verifies the same
/// root/cwd identities again afterwards. Current-directory resolution in the
/// child uses its inherited descriptor before exec closes CLOEXEC handles.
pub(super) struct LeaseDirectory {
    root: PathBuf,
    cwd: File,
}
impl LeaseDirectory {
    pub(super) fn capture(lease: &File, relative: &str) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let metadata = lease.metadata()?;
        ensure!(
            metadata.is_dir() && metadata.nlink() > 0,
            "Project command requires an available directory lease."
        );
        let root = descriptor_path(lease)?;
        ensure!(
            root.is_absolute() && root.parent().is_some(),
            "Project command directory is unavailable."
        );
        let directory = crate::projects::Directory::open(
            root.to_str().context("Project path must be UTF-8.")?,
            &metadata.dev().to_string(),
            &metadata.ino().to_string(),
        )?;
        let cwd = directory.listing_directory(relative)?;
        Ok(Self { root, cwd })
    }
    pub(super) fn revalidate(&self, lease: &File, relative: &str) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let fresh = Self::capture(lease, relative)?;
        let old = self.cwd.metadata()?;
        let current = fresh.cwd.metadata()?;
        ensure!(
            self.root == fresh.root
                && old.nlink() > 0
                && old.dev() == current.dev()
                && old.ino() == current.ino(),
            "Project command directory changed during spawn preparation. No command started."
        );
        Ok(())
    }
    #[cfg(target_os = "linux")]
    pub(super) fn child_path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.cwd.as_raw_fd()))
    }
    /// The real host paths of the project and the working directory, read from
    /// the descriptors this capture already holds. Sandboxes bind these paths.
    pub(super) fn place(&self) -> Result<Place> {
        let cwd = descriptor_path(&self.cwd)?;
        ensure!(
            cwd.starts_with(&self.root),
            "Project command directory is outside its project. No command started."
        );
        Ok(Place {
            // The run's selected project is the only folder granted for now.
            granted_roots: vec![self.root.clone()],
            cwd,
        })
    }
}

#[cfg(target_os = "macos")]
impl LeaseDirectory {
    pub(super) fn child_fd(&self) -> i32 {
        self.cwd.as_raw_fd()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
