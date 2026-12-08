//! Per-chat scratch folders, authorized like project directories but hidden from project pickers.
//! A chat with no project works in its own private folder under the system temp folder.
use crate::{
    identity::Principal,
    projects::{PreparedDirectory, Projects},
    storage::db::{queries::conversations::chat_tools, Database, Transaction},
};
use std::path::{Path, PathBuf};

/// `<system temp>/kanto`, outside the data folder. Canonical, like granted roots
/// (on a Mac the temp folder lies behind the /var -> /private/var link).
fn temp_root() -> &'static Path {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let temp = std::env::temp_dir();
        temp.canonicalize().unwrap_or(temp).join("kanto")
    })
}

/// The folder that holds every chat's temp folder. Tests keep theirs inside their
/// own data folder, so parallel tests never share or count each other's folders.
pub(crate) fn parent(data_dir: &Path) -> PathBuf {
    if cfg!(test) {
        data_dir.join("scratch")
    } else {
        temp_root().to_owned()
    }
}

/// The folder the project picker shows for a chat with no project, e.g. `/tmp/kanto`.
pub fn temp_folder(data_dir: &Path) -> String {
    parent(data_dir).to_string_lossy().into_owned()
}

fn is_folder_name(name: &str) -> bool {
    name.len() == 32 && uuid::Uuid::parse_str(name).is_ok()
}

/// Check whether the canonical project root is a chat's own temp folder.
#[cfg(unix)]
pub(crate) fn is_scratch_root(root: &Path, data: &Path) -> bool {
    root.parent() == Some(parent(data).as_path())
        && root
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_folder_name)
}

/// Make the shared folder, or check the one already there. Like the temp folder
/// itself it is sticky, so no one can rename or remove another person's folder.
#[cfg(unix)]
fn ensure_parent(parent: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    const SHARED: u32 = 0o1777;
    if let Some(above) = parent.parent() {
        std::fs::create_dir_all(above)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(parent) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = std::fs::symlink_metadata(parent)?;
    let mode = metadata.mode() & 0o7777;
    let mine = metadata.uid() == rustix::process::geteuid().as_raw();
    anyhow::ensure!(
        metadata.is_dir() && (mine || metadata.uid() == 0 && mode & 0o1000 != 0),
        "Kanto's temp folder {} belongs to someone else.",
        parent.display()
    );
    if mine && mode != SHARED {
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(SHARED))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_parent(parent: &Path) -> anyhow::Result<()> {
    Ok(std::fs::create_dir_all(parent)?)
}

/// Each chat's folder is readable by its owner only.
fn create_private(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Bind existing chats before capturing file grants; new chats attach the folder when saved.
pub(crate) async fn chat_folder(
    database: &Database,
    data_dir: &Path,
    principal: &Principal,
    chat_id: i64,
) -> anyhow::Result<String> {
    if chat_id > 0 {
        if let Some(id) = chat_tools::scratch_workspace(database, chat_id).await? {
            #[cfg(unix)]
            revive(database, data_dir, principal, &id).await?;
            return Ok(id);
        }
    }
    let prepared = create_folder(data_dir, principal)?;
    let mut commit_attempted = false;
    let result = async {
        let mut tx = database.write_transaction().await?;
        if chat_id > 0 {
            anyhow::ensure!(
                chat_tools::unbound_chat(&mut tx, chat_id).await?,
                "This conversation cannot acquire a scratch workspace."
            );
        }
        let directory = register_folder(&mut tx, principal, &prepared).await?;
        let attached = if chat_id > 0 {
            chat_tools::attach_scratch(&mut tx, &directory, chat_id).await?
        } else {
            directory.clone()
        };
        commit_attempted = true;
        tx.commit().await?;
        anyhow::Ok((directory, attached))
    }
    .await;
    if result.is_err() {
        clean_failed_folder(database, &prepared.directory.path, commit_attempted).await;
    }
    let (directory, attached) = result?;
    if attached != directory {
        remove_unused(database, principal, &directory).await?;
    }
    Ok(attached)
}

/// The person's own hidden folder for dictation clips. It is made once, never tied to a
/// chat and never listed as a project; the clips in it are retired once transcribed.
pub(crate) async fn dictation_folder(
    database: &Database,
    data_dir: &Path,
    principal: &Principal,
) -> anyhow::Result<String> {
    use crate::storage::db::queries::projects::chat_workspace as queries;
    let mut read = database.transaction().await?;
    let saved = queries::dictation_folder_in(&mut read, principal.user_id()).await?;
    read.rollback().await?;
    if let Some(folder) = saved {
        #[cfg(unix)]
        revive(database, data_dir, principal, &folder).await?;
        return Ok(folder);
    }
    let prepared = create_folder(data_dir, principal)?;
    let mut commit_attempted = false;
    let result = async {
        let mut tx = database.write_transaction().await?;
        // A concurrent request may have made one meanwhile; the first one stays.
        if let Some(folder) = queries::dictation_folder_in(&mut tx, principal.user_id()).await? {
            return anyhow::Ok((folder, false));
        }
        let directory = register_folder(&mut tx, principal, &prepared).await?;
        queries::save_dictation_folder(&mut tx, principal.user_id(), &directory).await?;
        commit_attempted = true;
        tx.commit().await?;
        anyhow::Ok((directory, true))
    }
    .await;
    match result {
        Ok((folder, true)) => Ok(folder),
        Ok((folder, false)) => {
            let _ = std::fs::remove_dir(&prepared.directory.path);
            Ok(folder)
        }
        Err(error) => {
            clean_failed_folder(database, &prepared.directory.path, commit_attempted).await;
            Err(error)
        }
    }
}

fn create_folder(data_dir: &Path, principal: &Principal) -> anyhow::Result<PreparedDirectory> {
    let parent = parent(data_dir);
    ensure_parent(&parent)?;
    let path = parent.join(uuid::Uuid::new_v4().simple().to_string());
    create_private(&path)?;
    let prepared = prepare_folder(principal, &path);
    if prepared.is_err() {
        let _ = std::fs::remove_dir(&path);
    }
    prepared
}

fn prepare_folder(principal: &Principal, path: &Path) -> anyhow::Result<PreparedDirectory> {
    let path = path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Kanto's temp folder path must be UTF-8."))?;
    Projects::prepare_registration(principal, path)
}

/// The system empties its temp folder on restart. A chat's missing folder is made
/// again, empty, at the same place; a folder that is there is never touched.
/// Returns whether the recorded folder changed, so callers holding it read it again.
#[cfg(unix)]
async fn revive(
    database: &Database,
    data_dir: &Path,
    principal: &Principal,
    directory: &str,
) -> anyhow::Result<bool> {
    use crate::storage::db::queries::projects::chat_workspace as queries;
    let gone = |path: &str| {
        matches!(
            std::fs::symlink_metadata(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        )
    };
    let mut read = database.transaction().await?;
    let saved = queries::scratch_identity(&mut read, principal.user_id(), directory).await?;
    read.rollback().await?;
    if !saved.is_some_and(|(path, _, _)| gone(&path)) {
        return Ok(false);
    }
    // The writer orders concurrent requests: only the first one makes the folder.
    let mut tx = database.write_transaction().await?;
    let Some((path, device, inode)) =
        queries::scratch_identity(&mut tx, principal.user_id(), directory).await?
    else {
        tx.rollback().await?;
        return Ok(true);
    };
    if !gone(&path) {
        tx.rollback().await?;
        return Ok(true);
    }
    anyhow::ensure!(
        is_scratch_root(Path::new(&path), data_dir),
        "This chat's temp folder is gone."
    );
    ensure_parent(&parent(data_dir))?;
    create_private(Path::new(&path))?;
    let saved = match super::Directory::identity(&path) {
        Ok((new_device, new_inode)) => {
            let from = (path.as_str(), device.as_str(), inode.as_str());
            let to = (path.as_str(), new_device.as_str(), new_inode.as_str());
            match queries::move_scratch(&mut tx, directory, from, to).await {
                Ok(()) => tx.commit().await,
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    if saved.is_err() {
        // An unrecorded folder would look replaced; the next request makes it again.
        let _ = std::fs::remove_dir(&path);
    }
    saved.map(|()| true)
}

/// Upgrade step run at startup: chats' temp folders used to live in `<data>/scratch`,
/// and the system temp folder can change. Each folder moves into `parent` with its
/// files, under the same name. A folder that cannot move stays put and is reported.
#[cfg(unix)]
pub(crate) async fn move_folders(
    database: &Database,
    data_dir: &Path,
    parent: &Path,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::projects::chat_workspace as queries;
    let mut read = database.transaction().await?;
    let folders = queries::scratch_folders(&mut read).await?;
    read.rollback().await?;
    let mut ready = false;
    for (directory, path, device, inode) in folders {
        if Path::new(&path).parent() == Some(parent) {
            continue;
        }
        if !ready {
            ensure_parent(parent)?;
            ready = true;
        }
        let from = (path.as_str(), device.as_str(), inode.as_str());
        if let Err(error) = move_folder(database, parent, &directory, from).await {
            tracing::warn!(%error, "A chat's temp folder could not be moved.");
        }
    }
    let legacy = data_dir.join("scratch");
    if legacy != parent {
        // Only an empty folder is removed; anything left behind stays readable.
        let _ = std::fs::remove_dir(legacy);
    }
    Ok(())
}

#[cfg(unix)]
async fn move_folder(
    database: &Database,
    parent: &Path,
    directory: &str,
    from: (&str, &str, &str),
) -> anyhow::Result<()> {
    use crate::storage::db::queries::projects::chat_workspace as queries;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (old, device, inode) = from;
    let name = Path::new(old)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| is_folder_name(name))
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
    let new = parent.join(name);
    let new_path = new
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Kanto's temp folder path must be UTF-8."))?;
    let intact = super::Directory::open(old, device, inode).is_ok();
    // A rename keeps the folder's identity: an earlier run moved it, then stopped.
    let renamed = !intact && super::Directory::open(new_path, device, inode).is_ok();
    let mut copied = false;
    if !renamed {
        match std::fs::symlink_metadata(&new) {
            // What an interrupted copy left behind; the original is still intact.
            Ok(metadata) => {
                anyhow::ensure!(
                    metadata.is_dir() && metadata.uid() == rustix::process::geteuid().as_raw(),
                    "Kanto's temp folder {} belongs to someone else.",
                    new.display()
                );
                std::fs::remove_dir_all(&new)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if intact {
            match std::fs::rename(old, &new) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
                    create_private(&new)?;
                    copy_tree(Path::new(old), &new)?;
                    copied = true;
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            // A missing or replaced folder starts empty; its old place is left alone.
            create_private(&new)?;
        }
    }
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o700))?;
    let (new_device, new_inode) = super::Directory::identity(new_path)?;
    let mut tx = database.write_transaction().await?;
    queries::move_scratch(
        &mut tx,
        directory,
        from,
        (new_path, &new_device, &new_inode),
    )
    .await?;
    tx.commit().await?;
    if copied {
        std::fs::remove_dir_all(old)?;
    }
    Ok(())
}

/// Copies files, folders and links as they are; links are never followed.
#[cfg(unix)]
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            std::fs::create_dir(&target)?;
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(entry.path())?, &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

async fn register_folder(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    prepared: &PreparedDirectory,
) -> anyhow::Result<String> {
    let directory = Projects::register_in(tx, principal, prepared).await?;
    chat_tools::register_scratch(tx, &directory.id).await?;
    Ok(directory.id)
}

async fn clean_failed_folder(database: &Database, path: &str, commit_attempted: bool) {
    use crate::storage::db::queries::projects::chat_workspace::workspace_path_exists;

    if !commit_attempted {
        // No commit was sent, so a dropped transaction cannot publish the folder.
        let _ = std::fs::remove_dir(path);
        return;
    }
    // A failed commit may not tell us whether it took effect. Acquire a new
    // writer to settle the previous transaction and exclude a concurrent bind.
    if let Ok(mut tx) = database.write_transaction().await {
        if matches!(workspace_path_exists(&mut tx, path).await, Ok(false)) {
            let _ = std::fs::remove_dir(path);
        }
    }
}

/// Only the creator's still-unbound, empty folder may be removed. A concurrent
/// attachment keeps its folder, and a folder containing files is never erased.
pub(crate) async fn remove_unused(
    database: &Database,
    principal: &Principal,
    directory: &str,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::projects::chat_workspace as queries;
    let mut tx = database.write_transaction().await?;
    if let Some(path) =
        queries::unbound_scratch_path(&mut tx, principal.user_id(), directory).await?
    {
        match std::fs::remove_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        queries::delete_unbound_scratch(&mut tx, directory).await?;
    }
    tx.commit().await
}

/// Project/bot chats can read retained scratch files but cannot create a scratch folder.
pub async fn read(
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    chat: i64,
) -> anyhow::Result<Option<kanto_contracts::projects::ChatWorkspace>> {
    anyhow::ensure!(
        chat > 0 && caller.runtime_matches(resources),
        "Invalid chat workspace context."
    );
    let mut tx = resources.store.database.transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    crate::storage::db::queries::settings_context_memory::authorize(
        &mut tx,
        caller.principal().user_id(),
        Some(chat),
    )
    .await?;
    let view = crate::storage::db::queries::projects::chat_workspace::binding(
        &mut tx,
        caller.principal().user_id(),
        chat,
    )
    .await?
    .map(|(view, _, _)| view);
    tx.commit().await?;
    #[cfg(unix)]
    if let Some(view) = &view {
        revive(
            &resources.store.database,
            &resources.data_dir,
            caller.principal(),
            &view.directory_id,
        )
        .await?;
        Projects::new(resources.store.database.clone())
            .frozen_root(caller.principal().user_id(), &view.directory_id)
            .await?;
    }
    caller.verify().await?;
    Ok(view)
}

/// Create a file workspace without starting a model run. Retries reuse the same chat.
pub async fn prepare(
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    request: kanto_contracts::projects::PrepareChatWorkspace,
) -> anyhow::Result<kanto_contracts::projects::ChatWorkspace> {
    use crate::storage::db::queries::{projects::chat_workspace as queries, runs::chat_admission};
    anyhow::ensure!(
        caller.runtime_matches(resources) && request.chat_id >= 0,
        "Invalid chat workspace context."
    );
    anyhow::ensure!(
        !request.operation_id.is_empty()
            && request.operation_id.len() <= 128
            && request
                .operation_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "Invalid workspace request ID."
    );
    let database = &resources.store.database;
    let principal = caller.principal();
    let user = principal.user_id();
    loop {
        let mut tx = database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        if let Some(chat) = queries::prepared(&mut tx, user, &request).await? {
            tx.rollback().await?;
            return read(resources, caller, chat)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Chat workspace is unavailable."));
        }
        let existing = if request.chat_id > 0 {
            crate::storage::db::queries::settings_context_memory::authorize(
                &mut tx,
                user,
                Some(request.chat_id),
            )
            .await?;
            if !chat_tools::unbound_chat(&mut tx, request.chat_id).await? {
                if chat_tools::has_bots(&mut tx, request.chat_id).await? {
                    return Err(super::selection::InvalidProjectInput(
                        "Choose a project for this bot before adding files.".into(),
                    )
                    .into());
                }
                anyhow::bail!("This conversation cannot acquire a scratch workspace.");
            }
            queries::binding(&mut tx, user, request.chat_id).await?
        } else {
            None
        };
        tx.rollback().await?;

        #[cfg(unix)]
        if let Some((view, device, inode)) = &existing {
            let directory = &view.directory_id;
            if revive(database, &resources.data_dir, principal, directory).await? {
                continue;
            }
            super::Directory::open(&view.path, device, inode)?;
        }
        let created = if existing.is_none() {
            Some(create_folder(&resources.data_dir, principal)?)
        } else {
            None
        };
        let mut commit_attempted = false;
        let result = async {
            let mut tx = database.write_transaction().await?;
            caller.verify_in_transaction(&mut tx).await?;
            if let Some(chat) = queries::prepared(&mut tx, user, &request).await? {
                tx.rollback().await?;
                let view = read(resources, caller, chat)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("Chat workspace is unavailable."))?;
                return Ok(Some(view));
            }

            let chat = if request.chat_id == 0 {
                chat_admission::insert_chat(&mut tx, "Files", None).await?
            } else {
                anyhow::ensure!(
                    chat_admission::lock_chat(&mut tx, request.chat_id).await?
                        && chat_tools::unbound_chat(&mut tx, request.chat_id).await?,
                    "This conversation cannot acquire a scratch workspace."
                );
                if queries::binding(&mut tx, user, request.chat_id).await? != existing {
                    // Check the winning folder on disk without holding the writer.
                    tx.rollback().await?;
                    return Ok(None);
                }
                request.chat_id
            };
            let view = if let Some(prepared) = &created {
                let directory = register_folder(&mut tx, principal, prepared).await?;
                anyhow::ensure!(
                    chat_tools::attach_scratch(&mut tx, &directory, chat).await? == directory,
                    "Chat workspace is not authorized."
                );
                queries::binding(&mut tx, user, chat).await?
            } else {
                existing
            }
            .map(|(view, _, _)| view)
            .ok_or_else(|| anyhow::anyhow!("Chat workspace is unavailable."))?;
            queries::accept(&mut tx, user, &request.operation_id, request.chat_id, chat).await?;
            caller.verify_in_transaction(&mut tx).await?;
            commit_attempted = true;
            tx.commit().await?;
            anyhow::Ok(Some(view))
        }
        .await;
        if let Some(prepared) = &created {
            if !commit_attempted || result.is_err() {
                clean_failed_folder(database, &prepared.directory.path, commit_attempted).await;
            }
        }
        if let Some(view) = result? {
            return Ok(view);
        }
    }
}

#[cfg(test)]
mod tests;
