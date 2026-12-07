//! Trusted server registry and bounded project/document-scoped LSP sessions.
//! cwd is not a sandbox; configured executables retain daemon OS authority.
mod selection;
#[cfg(test)]
mod tests;
#[cfg(unix)]
pub(crate) use selection::{compatible, select};
#[cfg(unix)]
mod completion;
#[cfg(unix)]
mod definitions;
#[cfg(unix)]
mod diagnostics;
#[cfg(unix)]
mod places;
#[cfg(unix)]
mod positions;
#[cfg(unix)]
mod project_root;
#[cfg(unix)]
mod protocol;
#[cfg(unix)]
mod rename;
#[cfg(unix)]
mod session;
use crate::identity::caller::AuthenticatedCaller;
use kanto_contracts::lsp::{KnownLspServer, LspResult, LspServerConfig};
#[cfg(unix)]
pub(crate) use places::ReadFile;
#[cfg(unix)]
pub(crate) use positions::{line_column, offset_at};
#[cfg(unix)]
pub(crate) use project_root::ProjectRoot;
use serde_json::json;
#[cfg(unix)]
pub(crate) use session::{CheckedOperation, DocumentServer};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub async fn register_server(
    caller: &AuthenticatedCaller,
    config: LspServerConfig,
) -> anyhow::Result<LspResult> {
    save_registration(caller, config, false).await
}

/// Registers a catalog server without replacing an administrator's configuration.
pub async fn register_server_if_absent(
    caller: &AuthenticatedCaller,
    config: LspServerConfig,
) -> anyhow::Result<LspResult> {
    save_registration(caller, config, true).await
}

async fn save_registration(
    caller: &AuthenticatedCaller,
    config: LspServerConfig,
    if_absent: bool,
) -> anyhow::Result<LspResult> {
    validate_config(&config)?;
    let data_dir = caller.resources().data_dir.clone();
    let id = config.id.clone();
    let (_lease, mut staged) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let lease = lock_registry(&data_dir)?;
        let mut registry = decode_registry(&data_dir)?;
        if if_absent {
            anyhow::ensure!(
                registry.iter().all(|existing| existing.id != config.id),
                "LSP server is already registered."
            );
        } else {
            registry.retain(|existing| existing.id != config.id);
        }
        // Finish any saved-ID rewrite that could not be published before this repair.
        rewrite_registry_languages(&mut registry);
        anyhow::ensure!(registry.len() < 32, "LSP registry limit reached.");
        registry.push(config);
        registry.sort_by(|a, b| a.id.cmp(&b.id));
        Ok((lease, stage_registry(&data_dir, &registry)?))
    })
    .await??;
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    staged.publish()?;
    drop(tx);
    Ok(LspResult {
        ok: true,
        output: json!({"message":format!("Registered LSP server `{id}`.")}),
    })
}
fn lock_registry(data_dir: &Path) -> anyhow::Result<fs::File> {
    fs::create_dir_all(data_dir)?;
    #[cfg(unix)]
    {
        let file = fs::File::from(rustix::fs::open(
            data_dir,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )?);
        kanto_platform::private_file::try_lock(&file)?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        Ok(
            kanto_platform::private_file::try_lock_private(&data_dir.join(".kanto-lsp.lock"))?
                .into_file(),
        )
    }
}

fn validate_config(config: &LspServerConfig) -> anyhow::Result<()> {
    anyhow::ensure!(
        !config.id.is_empty()
            && config.id.len() <= 80
            && config
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "Invalid LSP server id."
    );
    anyhow::ensure!(
        !config.language_id.is_empty() && config.language_id.len() <= 80,
        "Invalid LSP language id."
    );
    anyhow::ensure!(
        canonical_registry_language(&config.language_id).is_none(),
        "Use a canonical LSP language id (javascriptreact, typescriptreact or cpp)."
    );
    anyhow::ensure!(
        Path::new(&config.command).is_absolute()
            && config.command.len() <= 4096
            && !config.command.contains('\0'),
        "Configure a trusted absolute LSP executable path."
    );
    anyhow::ensure!(
        config.file_extensions.len() <= 64
            && config
                .file_extensions
                .iter()
                .all(|s| s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric())),
        "Invalid LSP file extensions."
    );
    anyhow::ensure!(
        config.args.len() <= 64
            && config
                .args
                .iter()
                .all(|s| s.len() <= 4096 && !s.contains('\0')),
        "LSP arguments exceed limits."
    );
    anyhow::ensure!(
        config.env.len() <= 32
            && config.env.iter().all(|(k, v)| !k.is_empty()
                && k.len() <= 80
                && !k.contains(['=', '\0'])
                && v.len() <= 4096
                && !v.contains('\0')),
        "LSP environment exceeds limits."
    );
    if let Some(path) = config.env.get("PATH") {
        anyhow::ensure!(
            !path.is_empty() && std::env::split_paths(path).all(|dir| dir.is_absolute()),
            "LSP PATH must contain only absolute directories."
        );
    }
    Ok(())
}
pub(crate) fn resolve_server(
    data_dir: &Path,
    id: &str,
    language: &str,
    path: &str,
) -> anyhow::Result<LspServerConfig> {
    let registry = read_registry(data_dir).map_err(|_| anyhow::anyhow!("Trusted LSP registry is unavailable or invalid; check protected backend configuration."))?;
    selection::select(registry, id, language, path)
}
pub fn read_registry(data_dir: &Path) -> anyhow::Result<Vec<LspServerConfig>> {
    let registry = decode_registry(data_dir)?;
    validate_registry(&registry)?;
    Ok(registry)
}

// Update reads must allow replacing an invalid row or duplicate ID. Publication
// still validates every entry in the resulting registry.
fn decode_registry(data_dir: &Path) -> anyhow::Result<Vec<LspServerConfig>> {
    let path = registry_path(data_dir);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink() && metadata.len() <= 256 * 1024,
        "Unsafe or oversized LSP registry."
    );
    // Bound the actual read too: metadata can change after inspection. Unix
    // opens reject symlinks atomically and NONBLOCK avoids a swapped FIFO.
    #[cfg(unix)]
    let file = fs::File::from(rustix::fs::open(
        &path,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::NONBLOCK
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )?);
    #[cfg(not(unix))]
    let file = fs::File::open(&path)?;
    anyhow::ensure!(
        file.metadata()?.is_file(),
        "LSP registry must be a regular file."
    );
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(256 * 1024 + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= 256 * 1024,
        "LSP registry exceeds byte limit."
    );
    let registry: Vec<LspServerConfig> = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(registry.len() <= 32, "LSP registry exceeds limit.");
    Ok(registry)
}
fn validate_registry(registry: &[LspServerConfig]) -> anyhow::Result<()> {
    anyhow::ensure!(registry.len() <= 32, "LSP registry exceeds limit.");
    let mut ids = std::collections::HashSet::new();
    for config in registry {
        validate_config(config)?;
        anyhow::ensure!(
            ids.insert(&config.id),
            "Trusted LSP registry contains duplicate server identities."
        );
    }
    Ok(())
}
pub(crate) fn write_registry(data_dir: &Path, registry: &[LspServerConfig]) -> anyhow::Result<()> {
    stage_registry(data_dir, registry)?.publish()?;
    Ok(())
}

struct StagedRegistry {
    temporary: Option<PathBuf>,
    target: PathBuf,
}

impl StagedRegistry {
    fn publish(&mut self) -> std::io::Result<()> {
        if let Some(temporary) = &self.temporary {
            fs::rename(temporary, &self.target)?;
            self.temporary = None;
        }
        Ok(())
    }
}

impl Drop for StagedRegistry {
    fn drop(&mut self) {
        if let Some(temporary) = &self.temporary {
            let _ = fs::remove_file(temporary);
        }
    }
}

fn stage_registry(data_dir: &Path, registry: &[LspServerConfig]) -> anyhow::Result<StagedRegistry> {
    use std::io::Write;

    validate_registry(registry)?;
    let bytes = serde_json::to_vec_pretty(registry)?;
    anyhow::ensure!(
        bytes.len() <= 256 * 1024,
        "LSP registry exceeds byte limit."
    );
    fs::create_dir_all(data_dir)?;
    let path = registry_path(data_dir);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        anyhow::ensure!(
            meta.is_file() && !meta.file_type().is_symlink(),
            "Unsafe LSP registry path."
        );
    }
    let temporary = data_dir.join(format!(".kanto-lsp-{}", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let staged = StagedRegistry {
        temporary: Some(temporary),
        target: path,
    };
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    result?;
    Ok(staged)
}
fn canonical_registry_language(language: &str) -> Option<&'static str> {
    match language {
        "jsx" => Some("javascriptreact"),
        "tsx" => Some("typescriptreact"),
        "c++" => Some("cpp"),
        _ => None,
    }
}

fn rewrite_registry_languages(registry: &mut [LspServerConfig]) -> bool {
    let mut changed = false;
    for config in registry {
        if let Some(language) = canonical_registry_language(&config.language_id) {
            config.language_id = language.into();
            changed = true;
        }
    }
    changed
}

/// Rewrite saved registrations while the installed runtime has exclusive access,
/// before serving registry reads or accepting registrations.
pub(crate) fn upgrade_registry(data_dir: &Path) -> anyhow::Result<()> {
    let mut registry = decode_registry(data_dir)?;
    if rewrite_registry_languages(&mut registry) {
        write_registry(data_dir, &registry)?;
    }
    Ok(())
}

fn registry_path(data_dir: &Path) -> PathBuf {
    data_dir.join("lsp_servers.json")
}

/// The servers the editor offers, each with the path it has on this machine when it is installed
/// here. The search path is this daemon's own, so every client sees the same answer.
pub fn known_servers() -> Vec<KnownLspServer> {
    let search_path = execution_path();
    selection::KNOWN_SERVERS
        .iter()
        .map(|known| KnownLspServer {
            id: known.id.to_owned(),
            language_id: known.language_id.to_owned(),
            command: known.command.to_owned(),
            args: known.args.iter().map(|arg| (*arg).to_owned()).collect(),
            file_extensions: known
                .file_extensions
                .iter()
                .map(|extension| (*extension).to_owned())
                .collect(),
            path: find_on_path(known.command, &search_path).map(|path| path.display().to_string()),
        })
        .collect()
}

/// Only absolute daemon PATH entries are trusted; never search the project directory.
fn execution_path() -> std::ffi::OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let filtered =
        std::env::join_paths(std::env::split_paths(&path).filter(|dir| dir.is_absolute()))
            .unwrap_or_default();
    #[cfg(unix)]
    if filtered.is_empty() {
        return "/run/current-system/sw/bin:/usr/bin:/bin".into();
    }
    filtered
}

#[cfg(unix)]
fn execution_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let mut env = vec![("PATH".into(), execution_path())];
    for key in [
        "HOME",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "TMPDIR",
        "RUSTUP_HOME",
        "CARGO_HOME",
    ] {
        if let Some(value) = std::env::var_os(key) {
            if Path::new(&value).is_absolute() {
                env.push((key.into(), value));
            }
        }
    }
    env
}

/// The absolute path of `command` among the absolute directories of `search_path`. Links are not
/// resolved, because a rustup proxy must keep its own name to start the right tool.
fn find_on_path(command: &str, search_path: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(search_path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(command))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}
