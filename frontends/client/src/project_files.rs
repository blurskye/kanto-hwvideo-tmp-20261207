//! Typed listing uses the selected ServiceConnection transport, never frontend fs.
use crate::{
    connection::ClientError,
    service::{ServiceConnection, Transport},
};
use kanto_contracts::projects::file_tree::*;
use std::future::Future;

pub trait ProjectFilesConnection {
    fn list_directory(
        &self,
        request: ListDirectory,
    ) -> impl Future<Output = Result<DirectoryListing, ClientError>>;
}
impl<T: Transport> ProjectFilesConnection for ServiceConnection<T> {
    async fn list_directory(
        &self,
        request: ListDirectory,
    ) -> Result<DirectoryListing, ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let result = self
            .json(
                "/api/projects/files/list",
                serde_json::json!({"request":request}),
            )
            .await?;
        validate_listing(&result, &request)?;
        Ok(result)
    }
}
fn validate_listing(
    listing: &DirectoryListing,
    request: &ListDirectory,
) -> Result<(), ClientError> {
    let DirectoryListing::Page(page) = listing else {
        return Ok(());
    };
    if page.target != request.target
        || !page.revision.valid()
        || page.entries.len() > usize::from(request.limit)
        || u64::from(page.skipped_non_utf8) + u64::from(page.skipped_unsafe_names)
            > MAX_SCAN_ENTRIES as u64
        || page.entries.iter().any(|e| {
            page.target.child(&e.name).is_none()
                || request.cursor.as_ref().is_some_and(|c| e.name <= c.after)
        })
        || page.entries.windows(2).any(|e| e[0].name >= e[1].name)
        || request
            .cursor
            .as_ref()
            .is_some_and(|c| c.revision != page.revision)
        || page.next_cursor.as_ref().is_some_and(|c| {
            c.target != page.target
                || c.revision != page.revision
                || page.entries.len() != usize::from(request.limit)
                || page.entries.last().is_none_or(|e| e.name != c.after)
        })
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
