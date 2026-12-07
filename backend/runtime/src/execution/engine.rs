//! Where a run's shell commands and file tools execute. The admitted run keeps
//! its bot engine or its chat access level. The command supervisor and the file
//! tools only ask the run's engine what to launch and where to read. Host is
//! this computer as the signed-in user; restricted chat engines use Bubblewrap
//! on Linux and Seatbelt on macOS. Engines that have not landed yet refuse
//! their runs rather than moving them to this computer.
use super::command_platform::{self, CommandLane, Platform};
use crate::{projects::scratch::is_scratch_root, runs::context::AdmittedRunRequest};
use anyhow::{bail, ensure, Context, Result};
use kanto_contracts::{bots::EngineConfig, runs::access::AccessScope};
use std::{
    ffi::OsString,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(target_os = "linux")]
pub(crate) mod podman;
#[cfg(any(target_os = "macos", test))]
mod seatbelt;

/// The `--args` payload for saved secrets: NUL-separated `--setenv NAME VALUE`.
pub(crate) fn secret_pairs<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (name, value) in pairs {
        for part in ["--setenv", name, value] {
            bytes.extend_from_slice(part.as_bytes());
            bytes.push(0);
        }
    }
    bytes
}

/// The fixed command search path. Administrator-managed folders only, never model input.
pub(crate) const SAFE_PATH: &str = "/run/current-system/sw/bin:/usr/local/bin:/usr/bin:/bin";
const BWRAP_MISSING: &str = "Install bubblewrap to use Workspace write.";

#[derive(Debug)]
pub(crate) struct BwrapMissing {
    chat: bool,
}

impl std::fmt::Display for BwrapMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.chat {
            BWRAP_MISSING
        } else {
            "Install bubblewrap to use the sandbox"
        })
    }
}

impl std::error::Error for BwrapMissing {}
pub(crate) const SECRETS_REFUSED: &str =
    "Saved secrets can't be used with this bot's engine yet. No command started.";
const COMING_SOON: &str = "Coming soon";
/// Where the bot's private home appears inside the sandbox, and HOME there.
const SANDBOX_HOME: &str = "/home/kanto";
/// System folders the sandbox may read. Everything else is absent, including the
/// user's home, the user runtime directory and the bus sockets under /run.
const READ_ONLY_SYSTEM_PATHS: [&str; 9] = [
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/etc",
    "/opt",
    "/nix/store",
];
const CURRENT_SYSTEM: &str = "/run/current-system";
const FALLBACK_BINARY_DIRECTORIES: [&str; 4] = [
    "/run/current-system/sw/bin",
    "/usr/local/bin",
    "/usr/bin",
    "/bin",
];

/// The real host folders one shell command runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// Every folder the command may change. For now this is only the run's
    /// selected project; project grants for bots add more folders here.
    pub(crate) granted_roots: Vec<PathBuf>,
    /// The working directory. It must be inside one of the granted folders.
    pub(crate) cwd: PathBuf,
}

/// Where file tools read and write. A remote engine adds its own variant when it lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileRoot {
    /// The run's project folder on this computer, reached through the project lease.
    Local,
}

/// What the UI and the run prompt show about an engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Description {
    /// The stable key, the same as the engine's `kind` in stored settings.
    pub(crate) kind: &'static str,
    /// The plain name shown to people.
    pub(crate) label: &'static str,
}

fn describe_config(config: &EngineConfig) -> Description {
    Description {
        kind: config.kind(),
        label: config.label(),
    }
}

/// How saved secrets reach a command under an engine. Values never go in argv.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecretDelivery {
    /// The command inherits them as environment variables.
    Environment,
    /// The engine reads `--setenv` pairs from a descriptor passed with `--args`.
    ArgsFile,
    /// The engine cannot receive them safely, so such a command is refused.
    Unsupported,
    /// The container shell reads a private prelude from stdin, not the Podman client environment.
    #[cfg(target_os = "linux")]
    ContainerStdin,
}

/// The descriptor number that carries a sandbox's secret pairs.
pub(crate) const SECRETS_FD: i32 = 63;

/// One way a run's shell commands and file tools execute.
pub(crate) trait Engine: Send + Sync {
    /// The kind and plain name for the UI and the run prompt.
    fn describe(&self) -> Description;
    /// Ready to run now, or the plain reason it cannot be.
    fn health(&self) -> Result<()>;
    fn uses_sandbox_agent(&self) -> bool {
        false
    }
    #[cfg(target_os = "linux")]
    fn container(&self) -> Option<&podman::Container> {
        None
    }
    /// The argv that runs `command` with `/bin/sh -c` inside `place`.
    fn shell_argv(&self, place: &Place, command: &str) -> Result<Vec<OsString>>;
    /// How saved secrets reach this engine's commands.
    fn secret_delivery(&self) -> SecretDelivery {
        SecretDelivery::Unsupported
    }
    /// `shell_argv` for an engine that reads secret pairs from descriptor `fd`.
    fn shell_argv_with_secrets_fd(
        &self,
        _place: &Place,
        _command: &str,
        _fd: i32,
    ) -> Result<Vec<OsString>> {
        bail!("{SECRETS_REFUSED}")
    }
    /// Where file tools reach the project.
    fn file_root(&self) -> Result<FileRoot>;
    /// Whether the runtime may start helper processes, such as language servers,
    /// directly on this computer for this engine.
    fn unsandboxed_helpers_allowed(&self) -> bool;
}

/// This computer as the signed-in user.
struct Host;

impl Engine for Host {
    fn describe(&self) -> Description {
        describe_config(&EngineConfig::Host)
    }
    fn health(&self) -> Result<()> {
        Ok(())
    }
    fn shell_argv(&self, _place: &Place, command: &str) -> Result<Vec<OsString>> {
        Ok(shell(command))
    }
    fn secret_delivery(&self) -> SecretDelivery {
        SecretDelivery::Environment
    }
    fn file_root(&self) -> Result<FileRoot> {
        Ok(FileRoot::Local)
    }
    fn unsandboxed_helpers_allowed(&self) -> bool {
        true
    }
}

/// This computer inside bubblewrap. Chat commands get a separate home;
/// bots keep their own separate writable home.
struct Sandbox {
    network: bool,
    home: SandboxHome,
}

enum SandboxHome {
    Private(PathBuf),
    Chat {
        data_dir: PathBuf,
        database: Option<PathBuf>,
        writable: bool,
    },
}

impl Engine for Sandbox {
    fn describe(&self) -> Description {
        describe_config(&EngineConfig::Sandbox {
            network: self.network,
        })
    }
    fn uses_sandbox_agent(&self) -> bool {
        cfg!(target_os = "linux")
    }
    fn health(&self) -> Result<()> {
        self.require_bubblewrap(bubblewrap()).map(|_| ())
    }
    fn shell_argv(&self, place: &Place, command: &str) -> Result<Vec<OsString>> {
        self.argv(place, command, None)
    }
    fn secret_delivery(&self) -> SecretDelivery {
        SecretDelivery::ArgsFile
    }
    fn shell_argv_with_secrets_fd(
        &self,
        place: &Place,
        command: &str,
        fd: i32,
    ) -> Result<Vec<OsString>> {
        self.argv(place, command, Some(fd))
    }
    fn file_root(&self) -> Result<FileRoot> {
        // File tools stay on this computer. Their project-root checks confine
        // them to the granted folder, whatever the sandbox does to commands.
        Ok(FileRoot::Local)
    }
    fn unsandboxed_helpers_allowed(&self) -> bool {
        false
    }
}

impl Sandbox {
    fn require_bubblewrap(&self, bwrap: Option<PathBuf>) -> Result<PathBuf> {
        bwrap.ok_or_else(|| {
            BwrapMissing {
                chat: matches!(self.home, SandboxHome::Chat { .. }),
            }
            .into()
        })
    }

    /// bubblewrap clears the environment, so saved secrets come in as `--setenv`
    /// pairs read from `secrets_fd` (`--args`). Their values never reach argv.
    fn argv(&self, place: &Place, command: &str, secrets_fd: Option<i32>) -> Result<Vec<OsString>> {
        let bwrap = self.require_bubblewrap(bubblewrap())?;
        let options = self.options(place)?;
        if let SandboxHome::Private(home) = &self.home {
            ensure_private_home(home)?;
        }
        let mut argv = vec![bwrap.into_os_string()];
        argv.extend(options);
        if let Some(fd) = secrets_fd {
            argv.extend(["--args".into(), fd.to_string().into()]);
        }
        argv.push("--".into());
        argv.extend(shell(command));
        Ok(argv)
    }

    /// The bubblewrap options for one command. Mounts are ordered so that every
    /// mount point is created inside the fresh root, never in a host folder.
    fn options(&self, place: &Place) -> Result<Vec<OsString>> {
        ensure!(
            !place.granted_roots.is_empty()
                && place.granted_roots.iter().all(|root| root.is_absolute())
                && place
                    .granted_roots
                    .iter()
                    .any(|root| place.cwd.starts_with(root)),
            "Sandbox commands must run inside their granted project folder."
        );
        let owner_home = dirs::home_dir()
            .context("Set your home folder before running commands.")?
            .canonicalize()
            .context("Check that your home folder is available.")?;
        self.mount_options(place, &owner_home)
    }

    fn mount_options(&self, place: &Place, owner_home: &Path) -> Result<Vec<OsString>> {
        let text = OsString::from;
        let path = |value: &Path| value.as_os_str().to_owned();
        let mut args = vec![
            text("--unshare-all"),
            text("--die-with-parent"),
            text("--new-session"),
        ];
        if self.network {
            args.push(text("--share-net"));
        }
        args.extend([
            text("--dev"),
            text("/dev"),
            text("--proc"),
            text("/proc"),
            text("--tmpfs"),
            text("/tmp"),
        ]);
        for system in READ_ONLY_SYSTEM_PATHS {
            if Path::new(system).exists() {
                args.extend([text("--ro-bind"), text(system), text(system)]);
            }
        }
        if let Ok(current) = std::fs::canonicalize(CURRENT_SYSTEM) {
            args.extend([text("--ro-bind"), path(&current), text(CURRENT_SYSTEM)]);
        }
        let (home, writable) = match &self.home {
            SandboxHome::Private(source) => {
                let home = PathBuf::from(SANDBOX_HOME);
                ensure!(
                    !place
                        .granted_roots
                        .iter()
                        .any(|root| paths_overlap(root, &home)),
                    "Sandbox commands must run inside their granted project folder."
                );
                args.extend([text("--bind"), path(source), path(&home)]);
                (home, true)
            }
            SandboxHome::Chat { writable, .. } => {
                ensure!(
                    place.granted_roots.iter().all(|root| !mount_conflict(root)),
                    "Choose a project folder away from system folders."
                );
                let home = chat_home(place)?;
                args.extend([text("--dir"), path(&home)]);
                // Cargo gets a private writable cache and a read-only bin mount.
                args.extend([text("--tmpfs"), path(&home.join(".cargo"))]);
                (home, *writable)
            }
        };
        for root in &place.granted_roots {
            mount_project(&mut args, root, writable);
        }
        #[cfg(target_os = "linux")]
        protect_vault_paths(&mut args, place, self.network)?;
        if let SandboxHome::Chat {
            data_dir, database, ..
        } = &self.home
        {
            protect_chat_paths(
                &mut args,
                place,
                owner_home,
                &home,
                data_dir,
                database.as_deref(),
                writable,
            )?;
        }
        #[cfg(unix)]
        if let Some(socket) = ssh_agent::sandbox_mount() {
            ensure!(
                !place.granted_roots.iter().any(|root| {
                    paths_overlap(root, Path::new(ssh_agent::SOCKET_IN_SANDBOX))
                        || paths_overlap(root, &socket)
                }),
                "Project overlaps the run's private SSH agent."
            );
            args.extend([
                text("--ro-bind"),
                path(&socket),
                text(ssh_agent::SOCKET_IN_SANDBOX),
            ]);
        }
        if matches!(self.home, SandboxHome::Chat { .. }) {
            args.extend([
                text("--remount-ro"),
                text("/dev"),
                text("--remount-ro"),
                text("/"),
            ]);
        } else if let Some(ssh) = ssh_directory(owner_home)? {
            mask_ssh(&mut args, place, &ssh, visible(&ssh, place))?;
        }
        args.extend([text("--chdir"), path(&place.cwd)]);
        args.push(text("--clearenv"));
        args.extend([text("--setenv"), text("HOME"), path(&home)]);
        #[cfg(unix)]
        if ssh_agent::sandbox_mount().is_some() {
            args.extend([
                text("--setenv"),
                text("SSH_AUTH_SOCK"),
                text(ssh_agent::SOCKET_IN_SANDBOX),
            ]);
        }
        let mut search = path(&home.join(".cargo/bin"));
        search.push(":");
        search.push(home.join(".local/bin"));
        search.push(":");
        search.push(SAFE_PATH);
        args.extend([text("--setenv"), text("PATH"), search]);
        Ok(args)
    }
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn chat_home(place: &Place) -> Result<PathBuf> {
    // Each fallback is a distinct top-level path, so each project can cover
    // at most one of them. A project at "/" is already refused.
    std::iter::once(PathBuf::from(SANDBOX_HOME))
        .chain((0..=place.granted_roots.len()).map(|n| PathBuf::from(format!("/kanto-home-{n}"))))
        .find(|home| {
            !place
                .granted_roots
                .iter()
                .any(|root| paths_overlap(home, root))
        })
        .context("Choose a project folder that leaves room for the sandbox home.")
}

// Never cover the sandbox's own mounts with a host directory.
fn mount_conflict(path: &Path) -> bool {
    path == Path::new("/tmp")
        || ["/dev", "/proc"]
            .iter()
            .any(|mount| path.starts_with(mount) || Path::new(mount).starts_with(path))
}

fn existing_directory(path: &Path) -> Result<Option<PathBuf>> {
    match path.canonicalize() {
        Ok(path) if path.is_dir() => Ok(Some(path)),
        Ok(_) => Ok(None),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error).context("Check that your private folders can be hidden."),
    }
}

/// Cover private data last, even when it lies inside a writable project. A
/// symlink to a private directory must not leave the target visible elsewhere.
fn protect_chat_paths(
    args: &mut Vec<OsString>,
    place: &Place,
    owner_home: &Path,
    sandbox_home: &Path,
    data_dir: &Path,
    database: Option<&Path>,
    writable: bool,
) -> Result<()> {
    const BROWSERS: [&str; 4] = [".mozilla", "google-chrome", "chromium", "BraveSoftware"];
    let mut browsers = vec![owner_home.join(BROWSERS[0])];
    browsers.extend(
        BROWSERS[1..]
            .iter()
            .map(|name| owner_home.join(".config").join(name)),
    );
    let flatpak = owner_home.join(".var/app");
    if let Some(flatpak) = existing_directory(&flatpak)? {
        for app in std::fs::read_dir(flatpak)? {
            let app = app?.path();
            browsers.push(app.join(BROWSERS[0]));
            browsers.extend(
                BROWSERS[1..]
                    .iter()
                    .map(|name| app.join("config").join(name)),
            );
        }
    }
    let mut private = Vec::new();
    let ssh = ssh_directory(owner_home)?;
    if let Some(ssh) = &ssh {
        private.push(ssh.clone());
    }
    if let Some(target) = existing_directory(&owner_home.join(".gnupg"))? {
        private.push(target.clone());
        if visible(&target, place) {
            let target = target.into_os_string();
            args.extend(["--ro-bind".into(), target.clone(), target]);
        }
    }
    let data = existing_directory(data_dir)?;
    // Chats with no project work in their own folder under Kanto's temp folder,
    // which tests keep inside the data folder.
    let temp = existing_directory(&crate::projects::scratch::parent(data_dir))?
        .filter(|temp| data.as_ref().is_none_or(|data| !temp.starts_with(data)));
    let kanto_folders: Vec<&PathBuf> = data.iter().chain(temp.iter()).collect();
    let mut scratch = Vec::new();
    for root in &place.granted_roots {
        if kanto_folders.iter().any(|mask| root.starts_with(mask)) {
            ensure!(
                is_scratch_root(root, data.as_deref().unwrap_or(data_dir)),
                "Choose a project outside Kanto's own folders."
            );
            scratch.push(root);
        }
    }
    // Mask each folder and then restore only this chat's granted temp folder, not its neighbors.
    for mask in &kanto_folders {
        if visible(mask, place) {
            let path = mask.as_os_str().to_owned();
            args.extend(["--tmpfs".into(), path.clone()]);
            for root in scratch.iter().filter(|root| root.starts_with(mask)) {
                mount_project(args, root, writable);
            }
            args.extend(["--remount-ro".into(), path]);
        }
    }
    let visible_after_data_mask = |path: &Path| {
        visible(path, place)
            && kanto_folders.iter().all(|mask| {
                !path.starts_with(mask)
                    || place
                        .granted_roots
                        .iter()
                        .any(|root| root.starts_with(mask) && path.starts_with(root))
            })
    };
    if let Some(database) = database {
        // SQLite can create sidecars after launch; refusing an exposed parent
        // also protects those names without relying on any file's existence.
        ensure!(
            database
                .parent()
                .is_some_and(|parent| !visible_after_data_mask(parent)),
            "Choose a project that does not expose Kanto's database folder."
        );
    }
    if let Some(ssh) = ssh {
        mask_ssh(args, place, &ssh, visible_after_data_mask(&ssh))?;
    }
    let mut hidden = Vec::new();
    for candidate in browsers {
        if let Some(target) = existing_directory(&candidate)? {
            private.push(target.clone());
            ensure!(
                !place
                    .granted_roots
                    .iter()
                    .any(|root| root.starts_with(&target)),
                "Choose a project folder outside browser folders."
            );
            // Folders outside all host mounts are already hidden.
            if visible_after_data_mask(&target) {
                hidden.push(target);
            }
        }
    }
    hidden.sort_unstable();
    let mut masks = Vec::<PathBuf>::new();
    for target in hidden {
        if !masks.iter().any(|parent| target.starts_with(parent)) {
            let path = target.as_os_str().to_owned();
            args.extend(["--tmpfs".into(), path.clone(), "--remount-ro".into(), path]);
            masks.push(target);
        }
    }
    private.extend(data);
    mount_chat_tools(args, owner_home, sandbox_home, &private, database);
    Ok(())
}

fn ssh_directory(owner_home: &Path) -> Result<Option<PathBuf>> {
    existing_directory(&owner_home.join(".ssh"))
}

fn mask_ssh(args: &mut Vec<OsString>, place: &Place, ssh: &Path, visible: bool) -> Result<()> {
    ensure!(
        !place.granted_roots.iter().any(|root| root.starts_with(ssh)),
        "Choose a project outside the private SSH folder."
    );
    if visible {
        let path = ssh.as_os_str().to_owned();
        args.extend(["--tmpfs".into(), path.clone(), "--remount-ro".into(), path]);
    }
    Ok(())
}

/// File tools are descriptor-relative but are not subject to shell sandbox mounts.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn require_project_outside_ssh(root: &Path) -> Result<()> {
    if let Some(home) = dirs::home_dir() {
        if let Some(ssh) = ssh_directory(&home)? {
            ensure!(
                !paths_overlap(root, &ssh),
                "Choose a project outside the private SSH folder."
            );
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn vault_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    paths.extend(crate::credentials::vault::fallback_directory());
    paths.push(PathBuf::from(format!(
        "/run/user/{}/bus",
        rustix::process::getuid().as_raw()
    )));
    if let Some(runtime) = dirs::runtime_dir() {
        paths.push(runtime.join("bus"));
    }
    if let Ok(az) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        for address in az.split(';') {
            if let Some(fields) = address.strip_prefix("unix:") {
                for field in fields.split(',') {
                    if let Some(path) = field.strip_prefix("path=") {
                        let encoded = path.replace('+', "%2B");
                        if let Some((path, _)) =
                            url::form_urlencoded::parse(encoded.as_bytes()).next()
                        {
                            paths.push(PathBuf::from(path.into_owned()));
                        }
                    }
                }
            }
        }
    }
    paths
}

/// The descriptor-relative file tools do not run inside the shell's mounts.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn require_project_outside_vault(root: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    let private = vault_paths();
    #[cfg(target_os = "macos")]
    let private = crate::credentials::vault::fallback_directory()
        .into_iter()
        .chain(dirs::home_dir().map(|home| home.join("Library/Keychains")))
        .chain([
            PathBuf::from("/Library/Keychains"),
            PathBuf::from("/System/Library/Keychains"),
        ]);
    for candidate in private {
        let target = match candidate.canonicalize() {
            Ok(target) => target,
            Err(error) if unavailable_protected_path(&error) => continue,
            Err(_) => bail!("Couldn't isolate the credential vault."),
        };
        ensure!(
            !paths_overlap(root, &target),
            "Choose a project outside the credential vault."
        );
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn unavailable_protected_path(error: &std::io::Error) -> bool {
    // Linux file tools and bubblewrap run with the daemon's filesystem access.
    // An unsearchable XDG runtime directory can't expose its keyring socket.
    error.kind() == std::io::ErrorKind::NotFound
        || (cfg!(target_os = "linux")
            && error.raw_os_error() == Some(rustix::io::Errno::ACCESS.raw_os_error()))
}

#[cfg(target_os = "linux")]
fn protect_vault_paths(args: &mut Vec<OsString>, place: &Place, shared_net: bool) -> Result<()> {
    if shared_net {
        if let Ok(bus) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
            ensure!(
                bus.split(';')
                    .all(|address| address.starts_with("unix:path=")),
                "Couldn't isolate the credential keyring in this sandbox."
            );
        }
    }
    mask_vault_paths(args, place, vault_paths())
}

#[cfg(target_os = "linux")]
fn mask_vault_paths(
    args: &mut Vec<OsString>,
    place: &Place,
    candidates: impl IntoIterator<Item = PathBuf>,
) -> Result<()> {
    for candidate in candidates {
        let target = match candidate.canonicalize() {
            Ok(target) => target,
            Err(error) if unavailable_protected_path(&error) => continue,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "Couldn't check protected sandbox path {}.",
                        candidate.display()
                    )
                });
            }
        };
        ensure!(
            !place
                .granted_roots
                .iter()
                .any(|root| root.starts_with(&target)),
            "Choose a project outside the credential keyring."
        );
        if visible(&target, place)
            || READ_ONLY_SYSTEM_PATHS
                .iter()
                .any(|root| target.starts_with(root))
        {
            let path = target.as_os_str().to_owned();
            if target.is_dir() {
                args.extend(["--tmpfs".into(), path.clone(), "--remount-ro".into(), path]);
            } else {
                args.extend(["--ro-bind".into(), "/dev/null".into(), path]);
            }
        }
    }
    Ok(())
}

fn mount_chat_tools(
    args: &mut Vec<OsString>,
    owner_home: &Path,
    sandbox_home: &Path,
    private: &[PathBuf],
    database: Option<&Path>,
) {
    // Share executables and installed Rust toolchains, not Cargo config,
    // registry credentials, or arbitrary targets of symlinked directories.
    for relative in [
        ".cargo/bin",
        ".local/bin",
        ".rustup/toolchains",
        ".rustup/settings.toml",
    ] {
        let source = owner_home.join(relative);
        if !source.canonicalize().is_ok_and(|target| target == source)
            || private.iter().any(|path| paths_overlap(&source, path))
            || database.is_some_and(|path| path.starts_with(&source))
        {
            continue;
        }
        let allowed_type = if relative == ".rustup/settings.toml" {
            source.is_file()
        } else {
            source.is_dir()
        };
        if allowed_type {
            args.extend([
                "--ro-bind".into(),
                source.into_os_string(),
                sandbox_home.join(relative).into_os_string(),
            ]);
        }
    }
}

fn visible(path: &Path, place: &Place) -> bool {
    place
        .granted_roots
        .iter()
        .any(|root| path.starts_with(root))
        || READ_ONLY_SYSTEM_PATHS
            .iter()
            .any(|root| path.starts_with(root))
        || path.starts_with(CURRENT_SYSTEM)
}

fn mount_project(args: &mut Vec<OsString>, root: &Path, writable: bool) {
    let path = root.as_os_str().to_owned();
    args.extend([
        if writable { "--bind" } else { "--ro-bind" }.into(),
        path.clone(),
        path,
    ]);
    // Repository config and hooks name programs that Git runs on this computer.
    for protected in [".git/config", ".git/hooks"] {
        let target = root.join(protected);
        if target.exists() {
            let path = target.into_os_string();
            args.extend(["--ro-bind".into(), path.clone(), path]);
        }
    }
}

/// An engine whose lane has not landed. Its runs are refused, never moved to this computer.
struct Unavailable(EngineConfig);

impl Engine for Unavailable {
    fn describe(&self) -> Description {
        describe_config(&self.0)
    }
    fn health(&self) -> Result<()> {
        bail!("{COMING_SOON}")
    }
    fn shell_argv(&self, _place: &Place, _command: &str) -> Result<Vec<OsString>> {
        bail!("{} No command started.", COMING_SOON)
    }
    fn file_root(&self) -> Result<FileRoot> {
        bail!("{} Nothing was read or changed.", COMING_SOON)
    }
    fn unsandboxed_helpers_allowed(&self) -> bool {
        false
    }
}

fn shell(command: &str) -> Vec<OsString> {
    vec!["/bin/sh".into(), "-c".into(), command.into()]
}

/// The engine for commands that run directly on this computer.
pub(crate) fn host() -> Arc<dyn Engine> {
    Arc::new(Host)
}

/// The engine for an explicit bot setting. A bot's private home is only for that bot.
pub(crate) fn for_engine(
    config: &EngineConfig,
    bot_id: Option<&str>,
    data_dir: &Path,
) -> Result<Arc<dyn Engine>> {
    let engine: Arc<dyn Engine> = match config {
        EngineConfig::Host => host(),
        EngineConfig::Sandbox { network } => {
            let bot = bot_id.context("Sandbox commands need a bot with its own home folder.")?;
            Arc::new(Sandbox {
                network: *network,
                home: SandboxHome::Private(private_home(data_dir, bot)?),
            })
        }
        #[cfg(target_os = "linux")]
        EngineConfig::Container { network, .. } => {
            let bot = bot_id.context("Container commands need a bot with its own home folder.")?;
            Arc::new(podman::Container::new(
                data_dir,
                bot,
                podman::BOT_IMAGE,
                *network,
            )?)
        }
        other => Arc::new(Unavailable(other.clone())),
    };
    Ok(engine)
}

/// Select the engine from admitted settings, never from command arguments.
/// A bot run with no recorded engine is refused.
fn select(
    engine: Option<&EngineConfig>,
    bot_id: Option<&str>,
    access: Option<AccessScope>,
    internet: bool,
    data_dir: &Path,
    database: Option<&Path>,
) -> Result<Arc<dyn Engine>> {
    // A host-backed bot can still edit its project, but only through the same
    // confined shell used by a Workspace write chat.
    let host_workspace_bot =
        access == Some(AccessScope::WorkspaceWrite) && matches!(engine, Some(EngineConfig::Host));
    let explicit_bot_engine = bot_id.is_some() && !host_workspace_bot;
    let lane = command_platform::select(Platform::CURRENT, access, explicit_bot_engine)?;
    match (engine, bot_id, lane) {
        (None, None, CommandLane::Bubblewrap)
        | (Some(EngineConfig::Host), _, CommandLane::Bubblewrap) => Ok(Arc::new(Sandbox {
            network: internet && access != Some(AccessScope::ReadOnly),
            home: SandboxHome::Chat {
                data_dir: data_dir.to_owned(),
                database: database.map(Path::to_owned),
                writable: access == Some(AccessScope::WorkspaceWrite),
            },
        })),
        #[cfg(target_os = "macos")]
        (None, None, CommandLane::Seatbelt)
        | (Some(EngineConfig::Host), _, CommandLane::Seatbelt) => {
            Ok(Arc::new(seatbelt::Seatbelt {
                data_dir: data_dir.to_owned(),
                database: database.map(Path::to_owned),
                network: internet && access != Some(AccessScope::ReadOnly),
                writable: access == Some(AccessScope::WorkspaceWrite),
                temp: std::sync::OnceLock::new(),
            }))
        }
        #[cfg(target_os = "macos")]
        (Some(_), _, CommandLane::Seatbelt) => {
            bail!("Choose this computer to run restricted commands on a Mac.")
        }
        #[cfg(not(target_os = "macos"))]
        (_, _, CommandLane::Seatbelt) => unreachable!("Seatbelt is only selected on macOS"),
        (Some(config), bot, CommandLane::Host) => {
            let mut config = config.clone();
            if let EngineConfig::Sandbox { network } | EngineConfig::Container { network, .. } =
                &mut config
            {
                *network &= internet;
            }
            for_engine(&config, bot, data_dir)
        }
        (None, None, CommandLane::Host) => Ok(host()),
        (None, Some(_), _) => {
            bail!("This bot's engine was not recorded for this run. Start the run again.")
        }
        (Some(_), _, CommandLane::Bubblewrap) => {
            bail!("This run needs a supported command engine.")
        }
    }
}

/// The engine for a run's admitted snapshot. Shell launches pass the installed
/// database path; file-only and diagnostic callers do not build shell mounts.
pub(crate) fn for_request(
    request: &AdmittedRunRequest,
    data_dir: &Path,
    database: Option<&Path>,
) -> Result<Arc<dyn Engine>> {
    select(
        request.engine(),
        request.bot_id(),
        request.access_scope(),
        request.internet,
        data_dir,
        database,
    )
}

#[cfg(unix)]
pub(crate) mod ssh_agent;

#[cfg(unix)]
fn uses_sandbox_agent(request: &AdmittedRunRequest, data_dir: &Path) -> bool {
    for_request(request, data_dir, None).is_ok_and(|engine| engine.uses_sandbox_agent())
}

/// Admission refuses a run whose engine is not ready, before anything starts.
pub(crate) async fn check(
    config: &EngineConfig,
    bot_id: Option<&str>,
    data_dir: &Path,
) -> Result<()> {
    let engine = for_engine(config, bot_id, data_dir)?;
    #[cfg(target_os = "linux")]
    if let Some(container) = engine.container() {
        return Box::pin(container.check()).await;
    }
    engine.health()
}

/// The bot's private home folder. Each bot has its own, under the data directory.
pub(crate) fn private_home(data_dir: &Path, bot_id: &str) -> Result<PathBuf> {
    ensure!(
        !bot_id.is_empty()
            && bot_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_'),
        "The bot's identity cannot name a home folder."
    );
    Ok(data_dir.join("bots").join(bot_id).join("home"))
}

/// Map the bot's shell home to its private host directory, never the user's home.
pub(crate) fn bot_project_path(data_dir: &Path, bot: &str, path: &str) -> Result<PathBuf> {
    let home = private_home(data_dir, bot)?;
    let path = path.trim();
    let path = if path == "~" {
        home.clone()
    } else if let Some(suffix) = path.strip_prefix("~/") {
        home.join(suffix)
    } else if let Ok(suffix) = Path::new(path).strip_prefix(SANDBOX_HOME) {
        home.join(suffix)
    } else {
        PathBuf::from(path)
    };
    require_bot_project_home(data_dir, bot, &path)
}

pub(crate) fn require_bot_project_home(data_dir: &Path, bot: &str, path: &Path) -> Result<PathBuf> {
    // A missing folder is a refusal, not a storage fault: keep the I/O error out of
    // the chain, so admission answers 400 with this reason instead of a 500.
    let home = private_home(data_dir, bot)?
        .canonicalize()
        .map_err(|_| anyhow::anyhow!("The bot's home folder is unavailable."))?;
    let path = path
        .canonicalize()
        .map_err(|_| anyhow::anyhow!("Choose an existing project folder."))?;
    ensure!(
        path != home && path.starts_with(home),
        "A project made by a bot must be inside its own home folder."
    );
    Ok(path)
}

/// Creates a bot's private home folder readable only by its owner.
pub(crate) fn ensure_private_home(home: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(home)
        .context("The bot's home folder could not be created.")
}

/// The bubblewrap binary: the first match on PATH, then the fixed system folders.
/// Only absolute PATH folders count, so a relative entry never names a program
/// in the working directory.
fn bubblewrap() -> Option<PathBuf> {
    locate_on_path(
        "bwrap",
        std::env::var_os("PATH").as_deref(),
        &FALLBACK_BINARY_DIRECTORIES,
    )
}

fn locate_on_path(
    name: &str,
    path: Option<&std::ffi::OsStr>,
    fallback: &[&str],
) -> Option<PathBuf> {
    let mut directories: Vec<PathBuf> = path
        .map(|path| {
            std::env::split_paths(&path)
                .filter(|directory| directory.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    directories.extend(fallback.iter().map(PathBuf::from));
    locate(name, &directories)
}

fn locate(name: &str, directories: &[PathBuf]) -> Option<PathBuf> {
    directories
        .iter()
        .filter(|directory| !directory.as_os_str().is_empty())
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests;
