//! Authorized bounded direct-child listing. Physical reads remain descriptor-
//! relative and disclosure rechecks live ingress, role, grant and directory identity.
use super::{effect::LiveAuthority, Directory, Projects};
use crate::{identity::Principal, resources::RuntimeResources};
use anyhow::{ensure, Result};
use kanto_contracts::projects::file_tree::*;
use rustix::fs::{self, FileType};
use sha2::{Digest, Sha256};
use std::{ffi::CStr, fs::File, os::unix::fs::MetadataExt, sync::Arc};

pub async fn list(
    resources: &RuntimeResources,
    principal: &Principal,
    request: ListDirectory,
    continuation: LiveAuthority,
) -> Result<DirectoryListing> {
    if !request.valid() {
        return Err(super::selection::InvalidProjectInput(
            "Choose a bounded relative project directory.".into(),
        )
        .into());
    }
    continuation().await?;
    let frozen = Arc::new(authorized_directory(resources, principal, &request.target).await?);
    let reader = Arc::clone(&frozen);
    let captured = request.clone();
    let listing = tokio::task::spawn_blocking(move || scan(&reader, captured)).await??;
    // Never disclose a result merely because the principal/grant was valid before
    // the blocking read. Reopen the exact current grant; replacement is not access.
    continuation().await?;
    let current = authorized_directory(resources, principal, &request.target).await?;
    ensure!(
        frozen.same_directory(&current)?,
        "Project grant changed during listing."
    );
    let target = request.target.clone();
    let disclosure = ListDirectory {
        cursor: None,
        ..request
    };
    let now = tokio::task::spawn_blocking(move || scan(&current, disclosure)).await??;
    continuation().await?;
    // The verification scan awaited too: a grant revoked during that wait must
    // not disclose the captured page. This is a read snapshot, not a transaction
    // against arbitrary concurrent host filesystem writers.
    let final_grant = authorized_directory(resources, principal, &target).await?;
    ensure!(
        frozen.same_directory(&final_grant)?,
        "Project grant changed before disclosure."
    );
    // Session/device can be revoked while the final grant queries awaited.
    continuation().await?;
    Ok(match (listing, now) {
        (DirectoryListing::Page(page), DirectoryListing::Page(current))
            if page.revision == current.revision =>
        {
            DirectoryListing::Page(page)
        }
        _ => DirectoryListing::StaleCursor,
    })
}
async fn authorized_directory(
    resources: &RuntimeResources,
    principal: &Principal,
    target: &DirectoryTarget,
) -> Result<Directory> {
    Projects::new(resources.store.database.clone())
        .open_authorized(principal, &target.project_directory_id)
        .await
}
fn revision(dir: &File) -> Result<DirectoryRevision> {
    let m = dir.metadata()?;
    // Parent changes (add/remove/rename/entry replacement) change mtime/ctime.
    // File-content revisions are deliberately a separate editor operation.
    let facts = format!(
        "{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    );
    Ok(DirectoryRevision(
        data_encoding::HEXLOWER.encode(&Sha256::digest(facts.as_bytes())),
    ))
}
#[derive(Debug, PartialEq, Eq)]
enum Omission {
    NonUtf8,
    UnsafeName,
}
fn entry_name<'a>(
    raw: &'a CStr,
    target: &DirectoryTarget,
) -> std::result::Result<&'a str, Omission> {
    let name = raw.to_str().map_err(|_| Omission::NonUtf8)?;
    if !valid_name(name) || target.child(name).is_none() {
        return Err(Omission::UnsafeName);
    }
    Ok(name)
}
pub(super) fn scan(directory: &Directory, request: ListDirectory) -> Result<DirectoryListing> {
    let dir = directory.listing_directory(&request.target.path)?;
    let observed = revision(&dir)?;
    let mut entries = Vec::new();
    let mut facts = Vec::new();
    let mut seen = 0;
    let mut skipped_non_utf8 = 0;
    let mut skipped_unsafe_names = 0;
    let mut scan_truncated = false;
    for entry in fs::Dir::read_from(&dir)? {
        let entry = entry?;
        let raw = entry.file_name();
        if raw.to_bytes() == b"." || raw.to_bytes() == b".." {
            continue;
        }
        if seen == MAX_SCAN_ENTRIES {
            scan_truncated = true;
            break;
        }
        seen += 1;
        use std::os::unix::ffi::OsStrExt;
        directory.guard_entry(&dir, std::ffi::OsStr::from_bytes(raw.to_bytes()))?;
        // Always stat without following, not just when d_type is unknown. A
        // concurrently removed/replaced entry invalidates the scan, not empty data.
        let kind = match fs::statat(&dir, raw, fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => EntryKind::Directory,
                FileType::RegularFile => EntryKind::File,
                FileType::Symlink => EntryKind::Symlink,
                _ => EntryKind::Other,
            },
            Err(rustix::io::Errno::NOENT) => return Ok(DirectoryListing::StaleCursor),
            Err(error) => return Err(error.into()),
        };
        facts.push((raw.to_bytes().to_vec(), kind));
        match entry_name(raw, &request.target) {
            Ok(name) => entries.push(DirectoryEntry {
                name: name.into(),
                kind,
            }),
            Err(Omission::NonUtf8) => skipped_non_utf8 += 1,
            Err(Omission::UnsafeName) => skipped_unsafe_names += 1,
        }
    }
    if revision(&dir)? != observed {
        return Ok(DirectoryListing::StaleCursor);
    }
    // Timestamps alone can have coarse resolution or collide within a clock
    // tick. Hash the exact bounded set too, including omitted raw names/kinds.
    facts.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    hash.update(observed.0.as_bytes());
    hash.update([u8::from(scan_truncated)]);
    for (name, kind) in facts {
        hash.update((name.len() as u32).to_be_bytes());
        hash.update(name);
        hash.update([match kind {
            EntryKind::Directory => 0,
            EntryKind::File => 1,
            EntryKind::Symlink => 2,
            EntryKind::Other => 3,
        }]);
    }
    let observed = DirectoryRevision(data_encoding::HEXLOWER.encode(&hash.finalize()));
    if request
        .cursor
        .as_ref()
        .is_some_and(|c| c.revision != observed)
    {
        return Ok(DirectoryListing::StaleCursor);
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(cursor) = &request.cursor {
        entries.retain(|entry| entry.name > cursor.after);
    }
    let more = entries.len() > usize::from(request.limit);
    entries.truncate(usize::from(request.limit));
    let next_cursor = if more {
        entries.last().map(|entry| DirectoryCursor {
            target: request.target.clone(),
            revision: observed.clone(),
            after: entry.name.clone(),
        })
    } else {
        None
    };
    Ok(DirectoryListing::Page(DirectoryPage {
        target: request.target,
        revision: observed,
        entries,
        next_cursor,
        scan_truncated,
        skipped_non_utf8,
        skipped_unsafe_names,
    }))
}

#[cfg(test)]
mod tests;
