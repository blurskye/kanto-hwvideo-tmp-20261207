//! Guarded local plumbing. Git state is never derived from frontend fixtures/buffers.
//! Uses the existing project lease, owned command scope and cancellation settlement.
use crate::{
    identity::Principal,
    projects::{Directory, Projects},
    resources::RuntimeResources,
};
use anyhow::{bail, ensure, Context, Result};
use kanto_contracts::{projects::git::*, tools::project::RunCommand};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::File,
    future::Future,
    io::Read,
    os::{fd::AsRawFd, unix::fs::PermissionsExt},
    path::PathBuf,
};

mod context;
mod history;
#[cfg(test)]
use history::parse_commit;

mod operations;

mod checkout;
mod commands;
mod files;
mod mutation;
mod preview;
mod queries;
mod validation;

pub use super::repository::NotARepository;
use super::repository::Repository;
pub use history::HistoryError;
pub use mutation::apply;
pub use preview::preview;
pub use queries::query;

use commands::quote;
use files::hash;
#[cfg(test)]
use files::parse_tree;
#[cfg(test)]
use preview::preview_binding;
use preview::require_preview;
#[cfg(test)]
use queries::parse_index;
#[cfg(test)]
use queries::parse_worktrees;
use validation::{branch_ref, valid_oid, valid_path, valid_ref, worktree_path};

/// A recorded bot worktree must still point reciprocally to the authorized project's safe Git metadata.
pub(crate) async fn verify_bot_review_worktree(
    projects: &Projects,
    principal: &Principal,
    project: (&std::path::Path, &Directory),
    copy: (&std::path::Path, &Directory),
) -> Result<()> {
    let root = project.1.listing_directory(".")?;
    let checkout = copy.1.listing_directory(".")?;
    let repository = Repository::open(projects, principal, project.0, &root).await?;
    let linked = Repository::open(projects, principal, copy.0, &checkout).await?;
    ensure!(
        linked.layout
            == kanto_contracts::projects::git::context::GitRepositoryLayout::LinkedWorktree
            && super::repository::same_file(&linked.common.file, &repository.common.file)?,
        "The recorded copy no longer belongs to the project repository.",
    );
    Ok(())
}

const FILE_LIMIT: usize = 128 * 1024;
const TREE_LIMIT: usize = 256;
const EVIDENCE_LIMIT: usize = 192 * 1024;

struct Workbench<'a, A> {
    resources: &'a RuntimeResources,
    principal: &'a Principal,
    scope: GitScope,
    directory: Directory,
    lease: File,
    root: PathBuf,
    repository: std::sync::Arc<Repository>,
    git_version: String,
    // Every command within an admitted standalone preview/effect keeps its old
    // config/layout policy; new read eligibility cannot relax a writer mid-flight.
    standalone_write: bool,
    authority: std::sync::Arc<A>,
    git_gate: Option<crate::hooks::native::NativeEffectPermit>,
    policy_revision: Option<i64>,
}

#[cfg(test)]
mod tests;
