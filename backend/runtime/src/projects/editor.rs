//! Human editor read/save reuses project grants and descriptor-relative effects.
//! No selected-project fallback and no unconditional write on a stale revision.
use super::{
    effect::{self, LiveAuthority},
    files::{ContentMismatch, InvalidTextFile, ProjectDirectoryUnavailable},
    Directory, Projects,
};
use crate::identity::Principal;
use crate::resources::RuntimeResources;
use anyhow::{ensure, Result};
use kanto_contracts::projects::editor::{
    FileRevision, FileSnapshot, FileTarget, SaveFile, SaveOutcome,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// The authorized target is missing or is not an editable text file.
#[derive(Debug)]
pub struct FileUnavailable;
impl std::fmt::Display for FileUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The file is missing or is not editable text.")
    }
}
impl std::error::Error for FileUnavailable {}

fn project_directory_error(error: anyhow::Error) -> anyhow::Error {
    if error.is::<ProjectDirectoryUnavailable>() {
        error.context(FileUnavailable)
    } else {
        error
    }
}

fn target_error(error: anyhow::Error) -> anyhow::Error {
    use rustix::io::Errno;

    if error.is::<UnsupportedFile>()
        || error.is::<InvalidTextFile>()
        || error.is::<std::string::FromUtf8Error>()
        || matches!(
            error.downcast_ref::<Errno>().copied(),
            Some(Errno::NOENT | Errno::NOTDIR | Errno::LOOP | Errno::NXIO | Errno::ISDIR)
        )
    {
        error.context(FileUnavailable)
    } else {
        error
    }
}

#[derive(Debug)]
pub struct UnsupportedFile;

impl std::fmt::Display for UnsupportedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This file is not supported by the text editor.")
    }
}

impl std::error::Error for UnsupportedFile {}

fn read_text(directory: &Directory, path: &str) -> Result<String> {
    let content = directory
        .read(path)
        .map_err(|error| {
            if error.is::<std::string::FromUtf8Error>() {
                anyhow::Error::new(UnsupportedFile)
            } else {
                error
            }
        })
        .map_err(target_error)?;
    ensure!(!content.contains('\0'), FileUnavailable);
    Ok(content)
}

fn revision(content: impl AsRef<[u8]>) -> FileRevision {
    FileRevision(data_encoding::HEXLOWER.encode(&Sha256::digest(content)))
}
pub(crate) fn snapshot(target: FileTarget, content: String) -> FileSnapshot {
    FileSnapshot {
        target,
        revision: revision(&content),
        content,
    }
}

pub async fn open(
    projects: &Projects,
    principal: &Principal,
    target: FileTarget,
    continuation: LiveAuthority,
) -> Result<FileSnapshot> {
    validate_target(&target)?;
    continuation().await?;
    let directory = Arc::new(
        projects
            .open_authorized(principal, &target.project_directory_id)
            .await
            .map_err(project_directory_error)?,
    );
    let file = read_snapshot(Arc::clone(&directory), target).await?;
    continuation().await?;
    let current = projects
        .open_authorized(principal, &file.target.project_directory_id)
        .await
        .map_err(project_directory_error)?;
    ensure!(
        directory.same_directory(&current)?,
        "Project grant changed before disclosure."
    );
    continuation().await?;
    Ok(file)
}

fn validate_target(target: &FileTarget) -> Result<()> {
    if !target.valid() {
        return Err(super::selection::InvalidProjectInput(
            "Choose a relative project file path.".into(),
        )
        .into());
    }
    Ok(())
}

/// Reads a file from the project root, or from an isolated worker's checkout inside
/// it when one is given. The authorization and the revision are the same either way.
pub(crate) async fn open_in_checkout(
    projects: &Projects,
    principal: &Principal,
    target: FileTarget,
    checkout: Option<&str>,
) -> Result<FileSnapshot> {
    validate_target(&target)?;
    let root = projects
        .open_authorized(principal, &target.project_directory_id)
        .await
        .map_err(project_directory_error)?;
    let directory = match checkout {
        Some(path) => root.subdirectory(path, false)?,
        None => root,
    };
    read_snapshot(Arc::new(directory), target).await
}

async fn read_snapshot(directory: Arc<Directory>, target: FileTarget) -> Result<FileSnapshot> {
    let path = target.path.clone();
    let content = tokio::task::spawn_blocking(move || read_text(&directory, &path)).await??;
    Ok(snapshot(target, content))
}

pub struct ValidatedSaveFile(SaveFile);

impl ValidatedSaveFile {
    pub fn new(request: SaveFile) -> Result<Self> {
        if !request.valid() {
            return Err(super::selection::InvalidProjectInput(
                "Invalid editor target, revision or file size.".into(),
            )
            .into());
        }
        Ok(Self(request))
    }
}

/// Save requires the owning runtime and captured live ingress continuation.
/// There is no production save taking only a principal/Directory/request.
/// A trusted principal label alone is not proof of a still-live session/device.
pub async fn save(
    resources: &RuntimeResources,
    principal: &Principal,
    request: ValidatedSaveFile,
    continuation: LiveAuthority,
) -> Result<SaveOutcome> {
    let ValidatedSaveFile(request) = request;
    ensure!(
        !resources.handles.lifecycle.is_stopping(),
        "Runtime stopped; no editor save began."
    );
    ensure!(!request.content.contains('\0'), UnsupportedFile);
    continuation().await?;
    let directory = Arc::new(save_directory(resources, principal, &request.target).await?);
    let resources_owned = resources.clone();
    let principal = principal.clone();
    let target = request.target.clone();
    let frozen = Arc::clone(&directory);
    let authority: LiveAuthority = Arc::new(move || {
        let resources = resources_owned.clone();
        let principal = principal.clone();
        let target = target.clone();
        let frozen = Arc::clone(&frozen);
        let continuation = Arc::clone(&continuation);
        Box::pin(async move {
            continuation().await?;
            let current = save_directory(&resources, &principal, &target).await?;
            ensure!(
                frozen.same_directory(&current)?,
                "Editor project grant no longer matches the frozen directory."
            );
            // Session/device may be revoked while the role/grant reads awaited.
            continuation().await
        })
    });
    let language = resources.handles.language.get().cloned();
    effect::mutate(
        Arc::clone(&resources.handles.lifecycle),
        None,
        directory,
        authority,
        move |directory| {
            let outcome = save_locked(directory, request)?;
            if let (SaveOutcome::Saved { file }, Some(language)) = (&outcome, language) {
                language.file_saved(directory, file);
            }
            Ok(outcome)
        },
    )
    .await
}

async fn save_directory(
    resources: &RuntimeResources,
    principal: &Principal,
    target: &FileTarget,
) -> Result<Directory> {
    Projects::new(resources.store.database.clone())
        .open_authorized(principal, &target.project_directory_id)
        .await
        .map_err(project_directory_error)
}

/// Effect dispatch has already acquired the directory lease and live authority.
fn save_locked(directory: &Directory, request: SaveFile) -> Result<SaveOutcome> {
    // Deleted/unreadable/unsafe files fail honestly; absence is not empty text.
    let before = read_text(directory, &request.target.path)?;
    let current_revision = revision(&before);
    if current_revision != request.expected_revision {
        return Ok(SaveOutcome::Conflict { current_revision });
    }
    // Revalidate exact bytes again immediately before publication. The lease
    // arbitrates Kanto writers, not arbitrary external processes (same existing
    // filesystem guarantee as project edits). Never report a failed publish saved.
    if before != request.content {
        if let Err(error) = directory.write_locked(
            &request.target.path,
            &request.content,
            super::files::ExpectedFile::Content(&before),
        ) {
            if let Some(ContentMismatch(observed)) = error.downcast_ref::<ContentMismatch>() {
                return Ok(SaveOutcome::Conflict {
                    current_revision: revision(observed),
                });
            }
            return Err(target_error(error));
        }
    }
    Ok(SaveOutcome::Saved {
        file: snapshot(request.target, request.content),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    // Filesystem-only probes deliberately acquire the same real lease before
    // using the private publication core. This helper is absent in production.
    fn save_in_directory(directory: &Directory, request: SaveFile) -> Result<SaveOutcome> {
        let _lease = directory.mutation_lease()?;
        save_locked(directory, request)
    }
    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new() -> Self {
            use std::os::unix::fs::PermissionsExt;
            let path = std::env::temp_dir().join(format!(
                "kanto-editor-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn stale_save_cannot_replace_external_changes_or_an_empty_file() {
        let root = Temp::new();
        let path = root.path().to_str().unwrap();
        let (device, inode) = Directory::identity(path).unwrap();
        let directory = Directory::open(path, &device, &inode).unwrap();
        directory.write("file", "日本\r\n").unwrap();
        let target = FileTarget {
            project_directory_id: "grant".into(),
            path: "file".into(),
        };
        let observed = revision("日本\r\n");
        directory.write("file", "external").unwrap();
        let conflict = save_in_directory(
            &directory,
            SaveFile {
                target: target.clone(),
                expected_revision: observed,
                content: "mine".into(),
            },
        )
        .unwrap();
        assert_eq!(
            conflict,
            SaveOutcome::Conflict {
                current_revision: revision("external")
            }
        );
        assert_eq!(directory.read("file").unwrap(), "external");
        let saved = save_in_directory(
            &directory,
            SaveFile {
                target: target.clone(),
                expected_revision: revision("external"),
                content: String::new(),
            },
        )
        .unwrap();
        assert_eq!(
            saved,
            SaveOutcome::Saved {
                file: snapshot(target, String::new())
            }
        );
        assert_eq!(directory.read("file").unwrap(), "");
    }
    #[tokio::test]
    async fn editor_read_save_requires_the_owning_principal_and_does_not_follow_selection() {
        use crate::storage::installed::DurableStore;
        let root = Temp::new();
        let store = DurableStore::connect("sqlite::memory:").await.unwrap();
        store.migrate().await.unwrap();
        store
            .identity()
            .create_initial_admin("editor-owner", "Owner", "fixture-hash", 1)
            .await
            .unwrap();
        let resources =
            RuntimeResources::from_store(store.clone(), &root.path().join("installation")).unwrap();
        let projects = Projects::new(store.database.clone());
        let continuation: LiveAuthority = Arc::new(|| Box::pin(async { Ok(()) }));
        let owner = Principal::verified("editor-owner".into(), "admin".into());
        let other = Principal::verified("editor-other".into(), "admin".into());
        let grant = projects
            .register(&owner, root.path().to_str().unwrap())
            .await
            .unwrap();
        std::fs::write(root.path().join("source"), "original").unwrap();
        std::fs::create_dir(root.path().join("other-project")).unwrap();
        std::fs::write(root.path().join("other-project/source"), "unrelated").unwrap();
        let other_project = projects
            .register(&owner, root.path().join("other-project").to_str().unwrap())
            .await
            .unwrap();
        crate::projects::selection::select(
            &projects.database,
            &owner,
            kanto_contracts::projects::ProjectTarget::Registered(other_project.id.clone()),
            None,
        )
        .await
        .unwrap();
        let target = FileTarget {
            project_directory_id: grant.id,
            path: "source".into(),
        };
        let file = open(&projects, &owner, target.clone(), continuation.clone())
            .await
            .unwrap();
        assert!(
            open(&projects, &other, target.clone(), continuation.clone())
                .await
                .is_err()
        );
        let request = SaveFile {
            target: target.clone(),
            expected_revision: file.revision,
            content: "saved".into(),
        };
        assert!(save(
            &resources,
            &other,
            ValidatedSaveFile::new(request.clone()).unwrap(),
            Arc::clone(&continuation)
        )
        .await
        .is_err());
        assert_eq!(
            std::fs::read_to_string(root.path().join("source")).unwrap(),
            "original"
        );
        assert!(matches!(
            save(
                &resources,
                &owner,
                ValidatedSaveFile::new(request).unwrap(),
                continuation.clone(),
            )
            .await
            .unwrap(),
            SaveOutcome::Saved { .. }
        ));
        assert_eq!(
            open(&projects, &owner, target, continuation)
                .await
                .unwrap()
                .content,
            "saved"
        );
    }
    #[tokio::test]
    async fn moved_or_replaced_project_directory_is_unavailable_to_the_editor() {
        use crate::storage::installed::DurableStore;
        let root = Temp::new();
        let project = root.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("source"), "original").unwrap();
        let store = DurableStore::connect("sqlite::memory:").await.unwrap();
        store.migrate().await.unwrap();
        store
            .identity()
            .create_initial_admin("editor-owner", "Owner", "fixture-hash", 1)
            .await
            .unwrap();
        let resources =
            RuntimeResources::from_store(store.clone(), &root.path().join("installation")).unwrap();
        let projects = Projects::new(store.database.clone());
        let owner = Principal::verified("editor-owner".into(), "admin".into());
        let grant = projects
            .register(&owner, project.to_str().unwrap())
            .await
            .unwrap();
        let target = FileTarget {
            project_directory_id: grant.id,
            path: "source".into(),
        };
        let continuation: LiveAuthority = Arc::new(|| Box::pin(async { Ok(()) }));
        let file = open(&projects, &owner, target.clone(), Arc::clone(&continuation))
            .await
            .unwrap();
        let moved = root.path().join("moved");
        std::fs::rename(&project, &moved).unwrap();
        let save_request = SaveFile {
            target: target.clone(),
            expected_revision: file.revision,
            content: "draft".into(),
        };
        for replaced in [false, true] {
            if replaced {
                std::fs::create_dir(&project).unwrap();
                // Even identical bytes must not authorize a write to a new root.
                std::fs::write(project.join("source"), "original").unwrap();
            }
            let read = open(&projects, &owner, target.clone(), Arc::clone(&continuation)).await;
            assert!(matches!(read, Err(error) if error.is::<FileUnavailable>()));
            let write = save(
                &resources,
                &owner,
                ValidatedSaveFile::new(save_request.clone()).unwrap(),
                Arc::clone(&continuation),
            )
            .await;
            assert!(matches!(write, Err(error) if error.is::<FileUnavailable>()));
        }
        for path in [project, moved] {
            assert_eq!(
                std::fs::read_to_string(path.join("source")).unwrap(),
                "original"
            );
        }
    }
    #[test]
    fn missing_file_is_not_created_by_a_stale_save() {
        let root = Temp::new();
        let path = root.path().to_str().unwrap();
        let (device, inode) = Directory::identity(path).unwrap();
        let directory = Directory::open(path, &device, &inode).unwrap();
        let request = SaveFile {
            target: FileTarget {
                project_directory_id: "grant".into(),
                path: "missing".into(),
            },
            expected_revision: revision(""),
            content: "new".into(),
        };
        assert!(save_in_directory(&directory, request).is_err());
        assert!(!root.path().join("missing").exists());
    }
}
