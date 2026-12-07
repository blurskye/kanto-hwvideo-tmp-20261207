//! Rootless Podman: one named, reusable container and one shell at a time per bot.
use super::{
    describe_config, ensure_private_home, locate_on_path, private_home, Description, Engine,
    FileRoot, Place, SecretDelivery, FALLBACK_BINARY_DIRECTORIES, SAFE_PATH, SANDBOX_HOME,
};
use crate::credentials::named::SecretEnvironment;
use crate::resources::{OwnedWork, RuntimeLifecycle};
use anyhow::{bail, ensure, Context, Result};
use kanto_contracts::bots::EngineConfig;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt as _,
    process::Command,
    sync::{Mutex as AsyncMutex, OwnedMutexGuard},
    time::{timeout, Instant},
};

pub(crate) const HOME_PROJECT: &str = "container:home";

pub(crate) fn home_directory(
    data_dir: &Path,
    request: &crate::runs::context::AdmittedRunRequest,
) -> Result<crate::projects::Directory> {
    ensure!(
        matches!(request.engine(), Some(EngineConfig::Container { .. }))
            && request.project_directory_id().is_none()
            && request.connector_delegation.is_none()
            && request.worktree.is_none(),
        "This run can't use the bot's home folder."
    );
    let bot = request.bot_id().context("This run has no bot home.")?;
    let home = private_home(&data_dir.canonicalize()?, bot)?;
    ensure_private_home(&home)?;
    crate::projects::Directory::at(&home)
}

const NOT_READY: &str = "Podman isn't set up on this computer.";
const PULL_FAILED: &str = "Couldn't pull the container image.";
const START_FAILED: &str = "Couldn't start the bot's container.";
const SUBIDS_REQUIRED: &str =
    "This image needs subordinate user IDs. Set up subuid and subgid ranges for your user.";
const IDLE: Duration = Duration::from_secs(10 * 60);
const CONTROL_OUTPUT_LIMIT: u64 = 16 * 1024;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
const PULL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const LABEL: &str = "io.kanto.bot-container";
const PATH: &str = "/home/kanto/.cargo/bin:/home/kanto/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

// No values enter Podman's environment, the OCI exec spec, argv, or a file.
// A sentinel preserves even trailing newlines across command substitution.
const READ_SECRETS: &str = r#"
while IFS= read -r _kanto_name && [ -n "$_kanto_name" ]; do
    IFS= read -r _kanto_value || exit 125
    _kanto_value=$(printf '%b.' "$_kanto_value") || exit 125
    export "$_kanto_name=${_kanto_value%.}" || exit 125
done
unset _kanto_name _kanto_value
exec /bin/sh -c "$1" </dev/null
"#;

#[derive(Clone)]
pub(crate) struct Container {
    program: Option<PathBuf>,
    name: String,
    image: String,
    network: bool,
    home: PathBuf,
    single_id_storage: PathBuf,
    installation_id: String,
    mounts: Vec<Mount>,
    pull: Option<PullStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mount {
    path: PathBuf,
    device: u64,
    inode: u64,
}
impl Mount {
    pub(crate) fn from_directory(directory: &crate::projects::Directory) -> Result<Self> {
        let lease = directory.listing_directory(".")?;
        let root = std::fs::read_link(format!(
            "/proc/self/fd/{}",
            std::os::fd::AsRawFd::as_raw_fd(&lease)
        ))?;
        let metadata = lease.metadata()?;
        let mount = Self {
            path: root,
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        mount.check()?;
        Ok(mount)
    }

    fn check(&self) -> Result<()> {
        crate::projects::Directory::open(
            self.path
                .to_str()
                .context("Container paths must be UTF-8.")?,
            &self.device.to_string(),
            &self.inode.to_string(),
        )?;
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct PullStep {
    pub(crate) database: crate::storage::db::Database,
    pub(crate) run: String,
}
impl PullStep {
    async fn report(&self, event: kanto_contracts::runs::AgentEvent) {
        if let Err(error) =
            crate::runs::events::append_event(&self.database, &self.run, &event).await
        {
            tracing::warn!(%error, "Container image progress could not be recorded");
        }
    }
}

impl Container {
    pub(super) fn new(data_dir: &Path, bot: &str, image: &str, network: bool) -> Result<Self> {
        Self::with_path(
            data_dir,
            bot,
            image,
            network,
            std::env::var_os("PATH").as_deref(),
            &FALLBACK_BINARY_DIRECTORIES,
        )
    }

    fn with_path(
        data_dir: &Path,
        bot: &str,
        image: &str,
        network: bool,
        path: Option<&OsStr>,
        fallback: &[&str],
    ) -> Result<Self> {
        let installation = data_dir.canonicalize()?;
        let home = private_home(&installation, bot)?;
        let digest = Sha256::digest(installation.as_os_str().as_encoded_bytes());
        // Installations on the same account (including disposable daemons) do
        // not adopt or stop one another's containers.
        let installation_id = data_encoding::HEXLOWER.encode(&digest[..8]);
        let name = format!("kanto-{installation_id}-{bot}");
        Ok(Self {
            program: locate_on_path("podman", path, fallback),
            name,
            image: image.to_owned(),
            network,
            home,
            single_id_storage: installation.join("podman-single-id"),
            installation_id,
            mounts: Vec::new(),
            pull: None,
        })
    }

    pub(crate) fn new_desktop(data_dir: &Path, key: &str, image: &str) -> Result<Self> {
        let mut container = Self::new(data_dir, key, image, false)?;
        // The hyphen is not legal in a bot ID. The home is not bot custody.
        container.name = format!("kanto-{}-desktop-{key}", container.installation_id);
        container.home = data_dir
            .canonicalize()?
            .join("desktops")
            .join(key)
            .join("home");
        Ok(container)
    }

    pub(crate) fn desktop_home(&self) -> &Path {
        &self.home
    }

    fn desktop_command(&self, session: &Session, detach: bool, args: &[&str]) -> Command {
        let mut command = session.client.command();
        command.args([
            "exec",
            "--workdir",
            SANDBOX_HOME,
            "--env",
            "HOME=/home/kanto",
        ]);
        if detach {
            command.arg("--detach");
        }
        command
            .args(["--", &self.name, "/usr/local/bin/kanto-desktop"])
            .args(args);
        command
    }

    async fn desktop_call(
        &self,
        session: &Session,
        detach: bool,
        args: &[&str],
        limit: Option<usize>,
    ) -> Result<Vec<u8>> {
        let mut command = self.desktop_command(session, detach, args);
        let (success, output) = crate::execution::command::settlement::observe(
            &mut command,
            Instant::now() + Duration::from_secs(3),
            limit,
        )
        .await?;
        ensure!(success, "Desktop helper did not complete.");
        Ok(output)
    }

    pub(crate) async fn start_desktop(&self, session: &Session) -> Result<()> {
        self.desktop_call(session, true, &["start"], None).await?;
        for _ in 0..24 {
            if self
                .desktop_call(session, false, &["ready"], None)
                .await
                .is_ok()
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(125)).await;
        }
        bail!("Desktop did not open an input window.")
    }

    pub(crate) fn desktop_recording(&self, session: &Session) -> Result<tokio::process::Child> {
        self.desktop_command(session, false, &["video"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Desktop recorder could not start.")
    }

    pub(crate) async fn desktop_frame(&self, session: &Session) -> Result<Vec<u8>> {
        let data = self
            .desktop_call(session, false, &["frame"], Some(512 * 1024))
            .await?;
        ensure!(
            data.starts_with(&[0xFF, 0xD8]) && data.ends_with(&[0xFF, 0xD9]),
            "Desktop frame was not a complete JPEG."
        );
        Ok(data)
    }

    pub(crate) async fn desktop_input(&self, session: &Session, args: &[&str]) -> Result<()> {
        self.desktop_call(session, false, args, None)
            .await
            .map(drop)
    }

    pub(crate) fn with_mounts(mut self, mounts: Vec<Mount>, pull: PullStep) -> Self {
        self.mounts = mounts;
        self.pull = Some(pull);
        self
    }

    fn client(&self) -> Result<Client> {
        let uid = rustix::process::getuid().as_raw();
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
        Ok(Client {
            program: self.program.clone().context(NOT_READY)?,
            name: self.name.clone(),
            runtime_dir,
            storage: None,
        })
    }

    pub(crate) async fn check(&self) -> Result<()> {
        let uid = rustix::process::getuid();
        ensure!(
            !uid.is_root() && uid == rustix::process::geteuid(),
            "{NOT_READY}"
        );
        self.client()?.mapping().await.map(|_| ())
    }

    fn create_args(
        &self,
        place: &Place,
        mapping: Mapping,
        image_id: &str,
        agent: Option<&Path>,
    ) -> Result<(String, Vec<OsString>)> {
        ensure_private_home(&self.home)?;
        let home = Mount::from_directory(&crate::projects::Directory::at(&self.home)?)?;
        let data = self.home.ancestors().nth(3).context(START_FAILED)?;
        let mut mounts = self.mounts.clone();
        for path in &place.granted_roots {
            let mount = Mount::from_directory(&crate::projects::Directory::at(path)?)?;
            if mount != home && !mounts.contains(&mount) {
                mounts.push(mount);
            }
        }
        mounts.sort_by(|a, b| a.path.cmp(&b.path));
        mounts.dedup();
        let mut volumes = vec![volume(&home.path, Path::new(SANDBOX_HOME), "rw,Z")?];
        for mount in &mounts {
            mount.check()?;
            let path = &mount.path;
            super::require_project_outside_ssh(path)?;
            ensure!(
                !super::vault_paths().iter().any(|secret| {
                    secret
                        .canonicalize()
                        .ok()
                        .is_some_and(|secret| super::paths_overlap(path, &secret))
                }) && !path.starts_with(&home.path)
                    && !data.starts_with(path)
                    && (!path.starts_with(data)
                        || path.starts_with(self.home.with_file_name("projects")))
                    && ![
                        "/dev",
                        "/proc",
                        "/sys",
                        SANDBOX_HOME,
                        "/run",
                        "/tmp",
                        "/etc",
                        "/bin",
                        "/usr",
                        "/lib",
                        "/sbin"
                    ]
                    .iter()
                    .any(|reserved| path.starts_with(reserved)
                        && !(reserved == &"/tmp" && path != Path::new("/tmp"))
                        || Path::new(reserved).starts_with(path)),
                "Choose a project folder away from container system folders."
            );
            volumes.push(volume(path, path, "rw,z")?);
            // Do not let the shell rewrite Git's host-side program settings.
            let git = path.join(".git");
            if let Ok(meta) = git.symlink_metadata() {
                if meta.is_file() {
                    volumes.push(volume(&git, &git, "ro,z")?);
                } else if meta.is_dir() {
                    for protected in [git.join("config"), git.join("hooks")] {
                        if protected
                            .symlink_metadata()
                            .is_ok_and(|meta| !meta.is_symlink())
                        {
                            volumes.push(volume(&protected, &protected, "ro,z")?);
                        }
                    }
                }
            }
        }
        if let Some(agent) = agent {
            use std::os::unix::fs::FileTypeExt;
            ensure!(
                agent.symlink_metadata()?.file_type().is_socket()
                    && agent.starts_with(data)
                    && !mounts
                        .iter()
                        .any(|mount| super::paths_overlap(&mount.path, agent)),
                "Couldn't isolate this run's SSH agent."
            );
            volumes.push(volume(
                agent,
                Path::new(super::ssh_agent::SOCKET_IN_SANDBOX),
                "ro,Z",
            )?);
        }
        let mut args = strings(&[
            "create",
            "--pull=never",
            "--cap-drop=all",
            "--security-opt=no-new-privileges",
            "--read-only",
            "--http-proxy=false",
            "--pid=private",
            "--ipc=private",
            "--uts=private",
            "--systemd=false",
            "--image-volume=ignore",
            "--no-healthcheck",
            "--log-driver=none",
            "--restart=no",
            "--init=false",
            "--default-mounts-file=/dev/null",
            "--memory=2g",
            "--memory-swap=2g",
            "--pids-limit=128",
            "--cpus=2",
            "--ulimit=core=0:0",
            "--ulimit=fsize=536870912:536870912",
            "--umask=0077",
            "--workdir=/",
            "--entrypoint=/bin/sh",
        ]);
        match mapping {
            Mapping::Subordinate => args.push("--userns=keep-id".into()),
            // Podman's default rootless namespace maps container root to the
            // signed-in host user. An image's own USER may not be mapped.
            Mapping::SingleId => args.extend(strings(&["--userns=host", "--user=0:0"])),
        }
        if self.network {
            args.push("--network=private".into());
        } else {
            args.push("--network=none".into());
        }
        for volume in volumes {
            args.push("--volume".into());
            args.push(volume);
        }
        // The label binds reuse to all create arguments and directory identities.
        let mut hash = Sha256::new();
        for arg in &args {
            hash.update(arg.as_encoded_bytes());
            hash.update([0]);
        }
        for mount in mounts.iter().chain([&home]) {
            hash.update(mount.device.to_le_bytes());
            hash.update(mount.inode.to_le_bytes());
        }
        hash.update(image_id.as_bytes());
        let spec = data_encoding::HEXLOWER.encode(&hash.finalize());
        args.extend([
            "--name".into(),
            self.name.clone().into(),
            "--label".into(),
            format!("{LABEL}={}:{spec}", self.name).into(),
            "--".into(),
            image_id.into(),
            "-c".into(),
            "exec sleep infinity".into(),
        ]);
        Ok((spec, args))
    }

    fn cwd(&self, place: &Place) -> Result<PathBuf> {
        ensure!(
            place
                .granted_roots
                .iter()
                .any(|root| place.cwd.starts_with(root)),
            "Container commands must run inside a granted folder."
        );
        Ok(match place.cwd.strip_prefix(&self.home) {
            Ok(relative) => Path::new(SANDBOX_HOME).join(relative),
            Err(_) => place.cwd.clone(),
        })
    }

    pub(crate) fn exec(
        &self,
        session: &Session,
        place: &Place,
        command: &str,
        interactive: bool,
        secrets: Option<&SecretEnvironment>,
    ) -> Result<Command> {
        let mut exec = session.client.command();
        exec.arg("exec")
            .arg("--workdir")
            .arg(self.cwd(place)?)
            .arg("--env")
            .arg(format!("HOME={SANDBOX_HOME}"))
            .arg("--env")
            .arg(format!("PATH={PATH}"));
        if session.agent_mounted {
            exec.arg("--env").arg(format!(
                "SSH_AUTH_SOCK={}",
                super::ssh_agent::SOCKET_IN_SANDBOX
            ));
        }
        if interactive || secrets.is_some() {
            exec.args(["--interactive", "--detach-keys="])
                .stdin(Stdio::piped());
        }
        exec.args(["--", &self.name, "/bin/sh", "-c"]);
        if secrets.is_some() {
            exec.args([READ_SECRETS, "kanto", command]);
        } else {
            exec.arg(command);
        }
        Ok(exec)
    }

    pub(crate) async fn lock(&self, owner: &RuntimeLifecycle) -> Result<OwnedMutexGuard<Idle>> {
        Ok(owner.containers.state(&self.name)?.lock_owned().await)
    }

    pub(crate) async fn claim(
        &self,
        owner: &Arc<RuntimeLifecycle>,
        guard: OwnedMutexGuard<Idle>,
    ) -> Result<Session> {
        let state = Arc::clone(OwnedMutexGuard::mutex(&guard));
        let mut client = self.client()?;
        let mapping = client.mapping().await?;
        if mapping == Mapping::SingleId {
            client.storage = Some(Storage {
                graph: self.single_id_storage.clone(),
                runtime: client
                    .runtime_dir
                    .join(format!("kanto-podman-{}", self.installation_id)),
            });
        }
        let mut session = Session {
            client: client.clone(),
            mapping,
            state: guard,
            agent_mounted: false,
        };
        if !session.state.watching {
            let lifecycle = owner.clone();
            owner
                .spawn(
                    OwnedWork::Effect,
                    None,
                    watch_idle(client, state, lifecycle),
                )
                .context("Run stopped. No command started.")?;
            session.state.watching = true;
        }
        Ok(session)
    }

    /// The caller holds the bot's lock through launch and physical settlement.
    pub(crate) async fn prepare(
        &self,
        session: &mut Session,
        place: &Place,
        mut cancelled: std::pin::Pin<&mut impl std::future::Future<Output = Result<()>>>,
    ) -> Result<bool> {
        use kanto_contracts::runs::AgentEvent;
        let client = &session.client;
        match client
            .status(
                strings(&["image", "exists", "--", &self.image]),
                CONTROL_TIMEOUT,
            )
            .await
        {
            Some(status) if status.success() => {}
            Some(status) if status.code() == Some(1) => {
                let step_id = format!("podman-pull-{}", uuid::Uuid::new_v4());
                let name = "Pull container image".to_owned();
                if let Some(step) = &self.pull {
                    step.report(AgentEvent::ToolStarted {
                        call_id: step_id.clone(),
                        name: name.clone(),
                        target: None,
                        presentation_json: None,
                    })
                    .await;
                }
                let pulled = tokio::select! {
                    biased;
                    _ = &mut cancelled => None,
                    result = client.image_operation(strings(&["pull", "--quiet", "--", &self.image]), PULL_TIMEOUT, PULL_FAILED) =>
                        Some(result),
                };
                if let Some(step) = &self.pull {
                    step.report(AgentEvent::ToolResult {
                        call_id: step_id,
                        name,
                        target: None,
                        presentation_json: None,
                        output: match &pulled {
                            Some(Ok(())) => "Container image ready.",
                            Some(Err(message)) => message,
                            None => "Container image pull stopped.",
                        }
                        .into(),
                        ok: matches!(pulled, Some(Ok(()))),
                        outcome: None,
                        duration_ms: None,
                    })
                    .await;
                }
                match pulled {
                    Some(result) => result.map_err(anyhow::Error::msg)?,
                    None => return Ok(false),
                }
            }
            _ => bail!("{START_FAILED}"),
        }
        let image_id = client.image_id(&self.image).await?;
        let agent = super::ssh_agent::sandbox_mount();
        let (spec, args) = self.create_args(place, session.mapping, &image_id, agent.as_deref())?;
        // Mounts cannot change on exec. Binding the socket path into the spec
        // makes a different run (or desktop launch) replace the stale mount.
        session.agent_mounted = false;
        let expected = format!("{}:{spec}", client.name);
        if let Some((label, running)) = client.inspect().await? {
            ensure!(
                label.starts_with(&format!("{}:", client.name)),
                "{START_FAILED}"
            );
            session.state.managed = true;
            if label == expected {
                if running {
                    // A prior launcher may have died without settling the namespace.
                    ensure!(client.stop().await, "{START_FAILED}");
                }
                if tokio::select! { biased; _ = &mut cancelled => true, _ = std::future::ready(()) => false }
                {
                    return Ok(false);
                }
                client.start().await?;
                session.agent_mounted = agent.is_some();
                return Ok(true);
            }
            client
                .success(strings(&["rm", "--force", "--time=0", "--", &client.name]))
                .await?;
        }
        if tokio::select! { biased; _ = &mut cancelled => true, _ = std::future::ready(()) => false }
        {
            return Ok(false);
        }
        // Mark ownership before the operation: even a launcher timeout may have
        // created a container. Every stop independently verifies its label.
        session.state.managed = true;
        client
            .image_operation(args, CONTROL_TIMEOUT, START_FAILED)
            .await
            .map_err(anyhow::Error::msg)?;
        client.start().await?;
        session.agent_mounted = agent.is_some();
        Ok(true)
    }
}

pub(super) const BOT_IMAGE: &str = "docker.io/library/debian:stable";

impl Engine for Container {
    fn describe(&self) -> Description {
        describe_config(&EngineConfig::Container {
            network: self.network,
            desktop: false,
        })
    }
    fn health(&self) -> Result<()> {
        self.client().map(|_| ())
    }
    fn uses_sandbox_agent(&self) -> bool {
        true
    }
    fn container(&self) -> Option<&Container> {
        Some(self)
    }
    fn shell_argv(&self, _place: &Place, _command: &str) -> Result<Vec<OsString>> {
        bail!("Container commands require the owned command runner.")
    }
    fn secret_delivery(&self) -> SecretDelivery {
        SecretDelivery::ContainerStdin
    }
    fn file_root(&self) -> Result<FileRoot> {
        self.health()?;
        Ok(FileRoot::Local)
    }
    fn unsandboxed_helpers_allowed(&self) -> bool {
        false
    }
}

fn volume(source: &Path, target: &Path, options: &str) -> Result<OsString> {
    let source = source.to_str().context("Container paths must be UTF-8.")?;
    let target = target.to_str().context("Container paths must be UTF-8.")?;
    ensure!(
        !source.contains(':') && !target.contains(':'),
        "Container paths cannot contain a colon."
    );
    Ok(format!("{source}:{target}:{options},private,nosuid,nodev").into())
}

fn strings(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

pub(crate) fn secret_input(secrets: &SecretEnvironment) -> Result<Vec<u8>> {
    use std::io::Write;
    let mut input = Vec::new();
    for (name, value) in secrets.values() {
        writeln!(input, "{name}")?;
        for byte in value.bytes() {
            write!(input, "\\0{byte:03o}")?;
        }
        input.push(b'\n');
    }
    input.push(b'\n');
    Ok(input)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mapping {
    Subordinate,
    SingleId,
}

#[derive(serde::Deserialize)]
struct IdMappings {
    uidmap: Vec<IdRange>,
    gidmap: Vec<IdRange>,
}
#[derive(serde::Deserialize)]
struct IdRange {
    container_id: u32,
    size: u32,
}
impl IdMappings {
    fn mode(self) -> Result<Mapping> {
        let has_root = |ranges: &[IdRange]| {
            ranges
                .iter()
                .any(|range| range.container_id == 0 && range.size > 0)
        };
        let has_extra = |ranges: &[IdRange]| {
            ranges
                .iter()
                .any(|range| range.size > 1 || (range.container_id > 0 && range.size > 0))
        };
        ensure!(
            has_root(&self.uidmap) && has_root(&self.gidmap),
            "{NOT_READY}"
        );
        Ok(if has_extra(&self.uidmap) && has_extra(&self.gidmap) {
            Mapping::Subordinate
        } else {
            Mapping::SingleId
        })
    }
}

#[derive(Clone)]
struct Storage {
    graph: PathBuf,
    runtime: PathBuf,
}

#[derive(Clone)]
struct Client {
    program: PathBuf,
    name: String,
    runtime_dir: PathBuf,
    storage: Option<Storage>,
}
impl Client {
    fn command(&self) -> Command {
        let mut command = crate::execution::command::supervisor(&self.program);
        command
            .arg("--remote=false")
            .env("PATH", SAFE_PATH)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir);
        if let Some(storage) = &self.storage {
            // Ownership squashing must never change the user's ordinary store.
            command
                .arg("--root")
                .arg(&storage.graph)
                .arg("--runroot")
                .arg(storage.runtime.join("run"))
                .arg("--tmpdir")
                .arg(storage.runtime.join("tmp"))
                .args([
                    "--storage-driver=vfs",
                    "--storage-opt=vfs.ignore_chown_errors=true",
                ]);
        }
        command
    }

    async fn status(&self, args: Vec<OsString>, deadline: Duration) -> Option<ExitStatus> {
        timeout(
            deadline,
            self.command()
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status(),
        )
        .await
        .ok()?
        .ok()
    }

    async fn read_control(&self, args: Vec<OsString>) -> Option<(ExitStatus, Vec<u8>)> {
        timeout(CONTROL_TIMEOUT, async {
            let mut child = self
                .command()
                .args(args)
                .stderr(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()
                .ok()?;
            let mut stdout = child.stdout.take()?.take(CONTROL_OUTPUT_LIMIT + 1);
            let mut output = Vec::new();
            stdout.read_to_end(&mut output).await.ok()?;
            if output.len() as u64 > CONTROL_OUTPUT_LIMIT {
                return None;
            }
            Some((child.wait().await.ok()?, output))
        })
        .await
        .ok()?
    }

    async fn image_id(&self, image: &str) -> Result<String> {
        let (status, stdout) = self
            .read_control(strings(&[
                "image", "inspect", "--format", "{{.Id}}", "--", image,
            ]))
            .await
            .context(START_FAILED)?;
        ensure!(status.success(), "{START_FAILED}");
        let id = std::str::from_utf8(&stdout)
            .context(START_FAILED)?
            .trim_end();
        let id = id.strip_prefix("sha256:").unwrap_or(id);
        ensure!(
            id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{START_FAILED}"
        );
        Ok(id.to_owned())
    }

    async fn mapping(&self) -> Result<Mapping> {
        let (status, stdout) = self
            .read_control(strings(&[
                "info",
                "--format",
                "{{.Host.Security.Rootless}} {{json .Host.IDMappings}}",
            ]))
            .await
            .context(NOT_READY)?;
        ensure!(status.success(), "{NOT_READY}");
        let mappings = stdout.strip_prefix(b"true ").context(NOT_READY)?;
        serde_json::from_slice::<IdMappings>(mappings)
            .map_err(|_| anyhow::anyhow!(NOT_READY))?
            .mode()
    }

    async fn image_operation(
        &self,
        args: Vec<OsString>,
        deadline: Duration,
        fallback: &'static str,
    ) -> std::result::Result<(), &'static str> {
        if self.storage.is_none() {
            return match self.status(args, deadline).await {
                Some(status) if status.success() => Ok(()),
                _ => Err(fallback),
            };
        }
        // Classify known mapping failures only. Podman's diagnostic text may
        // contain user paths or registry details and never leaves this method.
        let (status, diagnostic) = timeout(deadline, async {
            let mut child = self
                .command()
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .ok()?;
            let mut stderr = child.stderr.take()?;
            let mut prefix = Vec::new();
            (&mut stderr)
                .take(CONTROL_OUTPUT_LIMIT)
                .read_to_end(&mut prefix)
                .await
                .ok()?;
            tokio::io::copy(&mut stderr, &mut tokio::io::sink())
                .await
                .ok()?;
            Some((child.wait().await.ok()?, prefix))
        })
        .await
        .map_err(|_| fallback)?
        .ok_or(fallback)?;
        if status.success() {
            return Ok(());
        }
        let diagnostic = String::from_utf8_lossy(&diagnostic);
        if diagnostic.contains("insufficient UIDs or GIDs")
            || diagnostic.contains("cannot be mapped to a host ID")
            || diagnostic.contains("is not mapped in the user namespace")
        {
            return Err(SUBIDS_REQUIRED);
        }
        Err(fallback)
    }

    async fn success(&self, args: Vec<OsString>) -> Result<()> {
        ensure!(
            self.status(args, CONTROL_TIMEOUT)
                .await
                .is_some_and(|status| status.success()),
            "{START_FAILED}"
        );
        Ok(())
    }

    async fn start(&self) -> Result<()> {
        self.image_operation(
            strings(&["start", "--", &self.name]),
            CONTROL_TIMEOUT,
            START_FAILED,
        )
        .await
        .map_err(anyhow::Error::msg)
    }

    async fn inspect(&self) -> Result<Option<(String, bool)>> {
        let (status, stdout) = self
            .read_control(strings(&[
                "container",
                "inspect",
                "--format",
                r#"{{index .Config.Labels "io.kanto.bot-container"}} {{.State.Running}}"#,
                "--",
                &self.name,
            ]))
            .await
            .context(START_FAILED)?;
        if status.success() {
            let text = std::str::from_utf8(&stdout).context(START_FAILED)?;
            let (label, running) = text.trim_end().rsplit_once(' ').context(START_FAILED)?;
            ensure!(matches!(running, "true" | "false"), "{START_FAILED}");
            return Ok(Some((label.trim().to_owned(), running == "true")));
        }
        let exists = self
            .status(
                strings(&["container", "exists", "--", &self.name]),
                CONTROL_TIMEOUT,
            )
            .await;
        ensure!(
            exists.is_some_and(|status| status.code() == Some(1)),
            "{START_FAILED}"
        );
        Ok(None)
    }

    async fn stop(&self) -> bool {
        match self.inspect().await {
            Ok(None | Some((_, false))) => true,
            Ok(Some((label, true))) if label.starts_with(&format!("{}:", self.name)) => {
                self.status(
                    strings(&["stop", "--time=0", "--", &self.name]),
                    CONTROL_TIMEOUT,
                )
                .await;
                matches!(self.inspect().await, Ok(None | Some((_, false))))
            }
            _ => false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Pool(Mutex<HashMap<String, Weak<AsyncMutex<Idle>>>>);
impl Pool {
    fn state(&self, name: &str) -> Result<Arc<AsyncMutex<Idle>>> {
        let mut entries = self.0.lock().map_err(|_| anyhow::anyhow!(START_FAILED))?;
        entries.retain(|_, state| state.strong_count() > 0);
        if let Some(state) = entries.get(name).and_then(Weak::upgrade) {
            return Ok(state);
        }
        let state = Arc::new(AsyncMutex::new(Idle {
            watching: false,
            managed: false,
            expires: Instant::now() + IDLE,
        }));
        entries.insert(name.to_owned(), Arc::downgrade(&state));
        Ok(state)
    }
}
pub(crate) struct Idle {
    watching: bool,
    managed: bool,
    expires: Instant,
}
pub(crate) struct Session {
    client: Client,
    mapping: Mapping,
    state: OwnedMutexGuard<Idle>,
    agent_mounted: bool,
}
impl Session {
    pub(crate) fn managed(&self) -> bool {
        self.state.managed
    }
    pub(crate) async fn settle(&self) -> bool {
        // Kill the container's PID namespace, not the Podman client. There
        // cannot be another Kanto exec because we still own the per-bot lock.
        self.client.stop().await
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.state.expires = Instant::now() + IDLE;
    }
}
async fn watch_idle(client: Client, state: Arc<AsyncMutex<Idle>>, owner: Arc<RuntimeLifecycle>) {
    loop {
        let expires = {
            let mut idle = state.lock().await;
            if !idle.managed || owner.is_stopping() || idle.expires <= Instant::now() {
                if !idle.managed || client.stop().await {
                    idle.watching = false;
                    return;
                }
                tracing::warn!("Podman container could not be stopped; will retry");
                idle.expires = Instant::now() + Duration::from_secs(5);
            }
            idle.expires
        };
        if owner.is_stopping() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        } else {
            tokio::select! {
                _ = tokio::time::sleep_until(expires) => {},
                _ = owner.wait_for_stop() => {},
            }
        }
    }
}

#[cfg(test)]
mod tests;
