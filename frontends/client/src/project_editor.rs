//! Typed editor transport. Never falls back to unconditional workspace writes.
use crate::{
    connection::ClientError,
    service::{ServiceConnection, Transport},
};
use kanto_contracts::projects::editor::{
    FileSnapshot, FileTarget, SaveFile, SaveOutcome, MAX_FILE_BYTES,
};
use std::future::Future;

pub trait EditorConnection {
    fn open_file(
        &self,
        target: FileTarget,
    ) -> impl Future<Output = Result<FileSnapshot, ClientError>>;
    fn save_file(
        &self,
        request: SaveFile,
    ) -> impl Future<Output = Result<SaveOutcome, ClientError>>;
}
impl<T: Transport> EditorConnection for ServiceConnection<T> {
    async fn open_file(&self, target: FileTarget) -> Result<FileSnapshot, ClientError> {
        if !target.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let file: FileSnapshot = self
            .json(
                "/api/projects/editor/open",
                serde_json::json!({"target":target}),
            )
            .await?;
        validate_snapshot(&file, &target)?;
        Ok(file)
    }
    async fn save_file(&self, request: SaveFile) -> Result<SaveOutcome, ClientError> {
        let result: SaveOutcome = self
            .json(
                "/api/projects/editor/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        match &result {
            SaveOutcome::Saved { file } => {
                validate_snapshot(file, &request.target)?;
                if file.content != request.content {
                    return Err(ClientError::InvalidResponse);
                }
            }
            SaveOutcome::Conflict { current_revision } if !current_revision.valid() => {
                return Err(ClientError::InvalidResponse)
            }
            _ => {}
        }
        Ok(result)
    }
}
fn validate_snapshot(file: &FileSnapshot, target: &FileTarget) -> Result<(), ClientError> {
    if &file.target != target || !file.revision.valid() || file.content.len() > MAX_FILE_BYTES {
        Err(ClientError::InvalidResponse)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::projects::editor::FileRevision;
    #[test]
    fn mismatched_target_or_invalid_revision_is_never_accepted() {
        let target = FileTarget {
            project_directory_id: "grant".into(),
            path: "a".into(),
        };
        let mut file = FileSnapshot {
            target: target.clone(),
            content: "".into(),
            revision: FileRevision("ab".repeat(32)),
        };
        assert_eq!(validate_snapshot(&file, &target), Ok(()));
        file.target.project_directory_id = "other".into();
        assert_eq!(
            validate_snapshot(&file, &target),
            Err(ClientError::InvalidResponse)
        );
        file.target = target.clone();
        file.revision.0 = "unknown".into();
        assert_eq!(
            validate_snapshot(&file, &target),
            Err(ClientError::InvalidResponse)
        );
    }
}
