//! Versioned reusable definitions. Actual execution uses the existing task/run
//! owners; saving a recipe grants no tools, files, accounts or background work.
mod execution;
mod runs;
pub(crate) mod tools;
mod validation;
mod workers;
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    resources::RuntimeLifecycle,
    storage::db::{
        queries::{runs::original_authority, workflows as queries},
        Database,
    },
};
pub(crate) use execution::{check_dispatch, run};

static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
use kanto_contracts::workflows::*;
pub(crate) use runs::{
    cleanup, launch_from_tool, prepare_child, prepare_scheduled, require_capture_in, settle_owned,
    validate_pin, Capture, StoredCapture,
};
pub use runs::{inspect, list_runs, set_paused, start, stop};
pub use validation::validate;
pub(crate) use validation::validate_fields;

pub const PAGE_SIZE: usize = 32;
pub const MAX_DEFINITION_BYTES: usize = 256 * 1024;

#[derive(Debug)]
pub enum Failure {
    Invalid(&'static str),
    InvalidTask(String),
    Forbidden,
    NotFound,
    Conflict,
    Unavailable,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid(message) => message,
            Self::InvalidTask(message) => message,
            Self::Forbidden => "Workflow is unavailable to this user.",
            Self::NotFound => "Workflow not found.",
            Self::Conflict => "The workflow changed. Reload its saved version before editing.",
            Self::Unavailable => "Workflow storage is unavailable. Try again when connected.",
        })
    }
}
impl std::error::Error for Failure {}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

async fn authorize(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &Principal,
) -> Result<(), Failure> {
    if !principal.is_admin() {
        return Err(Failure::Forbidden);
    }
    queries::authorize(tx, principal.user_id())
        .await
        .map_err(|_| Failure::Forbidden)
}

pub async fn save(
    caller: &AuthenticatedCaller,
    request: SaveWorkflow,
) -> Result<WorkflowView, Failure> {
    save_definition(
        &caller.resources().store.database,
        SaveCaller::Api(caller),
        request,
    )
    .await
}

enum SaveCaller<'a> {
    Api(&'a AuthenticatedCaller),
    Run {
        principal: &'a Principal,
        lifecycle: &'a RuntimeLifecycle,
        run: &'a str,
    },
}

async fn save_definition(
    database: &Database,
    caller: SaveCaller<'_>,
    request: SaveWorkflow,
) -> Result<WorkflowView, Failure> {
    if !valid_id(&request.id)
        || request.expected_revision < 0
        || request.expected_revision == i64::MAX
    {
        return Err(Failure::Invalid(
            "Use a valid workflow identity and saved revision.",
        ));
    }
    validate(&request.definition)?;
    let mut tx = database
        .write_transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    let principal = match caller {
        SaveCaller::Api(caller) => {
            caller
                .verify_in_transaction(&mut tx)
                .await
                .map_err(|_| Failure::Forbidden)?;
            caller.principal()
        }
        SaveCaller::Run {
            principal,
            lifecycle,
            run,
        } => {
            authorize(&mut tx, principal).await?;
            original_authority::require_current_run_in(&mut tx, run)
                .await
                .map_err(|_| Failure::Forbidden)?;
            if lifecycle.is_stopping() {
                return Err(Failure::Forbidden);
            }
            principal
        }
    };
    let next = Reference {
        id: request.id.clone(),
        revision: request.expected_revision + 1,
    };
    let saved = WorkflowView {
        reference: next,
        definition: request.definition,
        retired: false,
    };
    if !queries::publish(
        &mut tx,
        principal.user_id(),
        request.expected_revision,
        &saved,
    )
    .await
    .map_err(|_| Failure::Unavailable)?
    {
        // A retry after a lost reply may already be the current saved version.
        let current = queries::current(&mut tx, principal.user_id(), &saved.reference.id)
            .await
            .map_err(|_| Failure::Unavailable)?;
        if current.as_ref() != Some(&saved) {
            return Err(Failure::Conflict);
        }
    }
    tx.commit().await.map_err(|_| Failure::Unavailable)?;
    Ok(saved)
}

/// A captured historical version remains inspectable after edits or retirement.
pub async fn load(
    database: &Database,
    principal: &Principal,
    reference: Reference,
) -> Result<WorkflowView, Failure> {
    find_version(database, principal, reference)
        .await?
        .ok_or(Failure::NotFound)
}

async fn find_version(
    database: &Database,
    principal: &Principal,
    reference: Reference,
) -> Result<Option<WorkflowView>, Failure> {
    if !valid_id(&reference.id) || reference.revision < 1 {
        return Err(Failure::Invalid("Choose a saved workflow version."));
    }
    let mut tx = database
        .transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    authorize(&mut tx, principal).await?;
    let view = queries::load(&mut tx, principal.user_id(), &reference)
        .await
        .map_err(|_| Failure::Unavailable)?;
    tx.commit().await.map_err(|_| Failure::Unavailable)?;
    Ok(view)
}

pub async fn list(
    database: &Database,
    principal: &Principal,
    after: Option<String>,
) -> Result<WorkflowPage, Failure> {
    if after.as_ref().is_some_and(|id| !valid_id(id)) {
        return Err(Failure::Invalid("Invalid workflow cursor."));
    }
    let mut tx = database
        .transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    authorize(&mut tx, principal).await?;
    let mut rows = queries::list(
        &mut tx,
        principal.user_id(),
        after.as_deref(),
        PAGE_SIZE + 1,
    )
    .await
    .map_err(|_| Failure::Unavailable)?;
    tx.commit().await.map_err(|_| Failure::Unavailable)?;
    // Leave room below the client's 4 MiB response bound for the page envelope.
    // Definitions are bounded individually, but escaping can make a full page large.
    let mut encoded_bytes = 0;
    let mut count = 0;
    for row in rows.iter().take(PAGE_SIZE) {
        let bytes = serde_json::to_vec(row)
            .map_err(|_| Failure::Unavailable)?
            .len();
        if encoded_bytes + bytes > 3 * 1024 * 1024 {
            break;
        }
        encoded_bytes += bytes;
        count += 1;
    }
    let more = rows.len() > count;
    rows.truncate(count);
    let next_after = more.then(|| rows.last().expect("nonempty page").reference.id.clone());
    Ok(WorkflowPage {
        workflows: rows,
        next_after,
    })
}

pub async fn retire(
    caller: &AuthenticatedCaller,
    reference: Reference,
) -> Result<WorkflowView, Failure> {
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    if !valid_id(&reference.id) || reference.revision < 1 {
        return Err(Failure::Invalid(
            "Choose the current saved workflow version.",
        ));
    }
    let mut tx = database
        .write_transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| Failure::Forbidden)?;
    let mut view = queries::current(&mut tx, principal.user_id(), &reference.id)
        .await
        .map_err(|_| Failure::Unavailable)?
        .ok_or(Failure::Forbidden)?;
    if view.reference != reference {
        return Err(Failure::Conflict);
    }
    if !queries::retire(&mut tx, principal.user_id(), &reference)
        .await
        .map_err(|_| Failure::Unavailable)?
    {
        return Err(Failure::Conflict);
    }
    view.retired = true;
    tx.commit().await.map_err(|_| Failure::Unavailable)?;
    Ok(view)
}

#[cfg(test)]
mod execution_tests;
#[cfg(test)]
mod tests;

/// A launched worker's outcome could not be confirmed; the script must not retry it.
#[derive(Debug)]
pub(crate) struct UnsettledWorker;
impl std::fmt::Display for UnsettledWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Couldn't confirm the workflow worker's result. Check its run before retrying.")
    }
}
impl std::error::Error for UnsettledWorker {}

/// The child transaction saw a pause; wait for resume before trying again.
#[derive(Debug)]
pub(crate) struct DispatchPaused;

impl std::fmt::Display for DispatchPaused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Workflow dispatch is paused.")
    }
}
impl std::error::Error for DispatchPaused {}
