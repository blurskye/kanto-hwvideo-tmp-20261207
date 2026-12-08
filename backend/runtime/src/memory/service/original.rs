//! Original Settings/human memory operations use the installed sealed caller,
//! SAME writer and journal. No provider, download, credential or replay effect.
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    storage::db::{
        queries::{
            memory::{self as records, original_operations as journal},
            settings_context_memory as settings,
        },
        Transaction,
    },
};
use kanto_contracts::memory::{
    operations::*, parse_record_fields, MemoryLifecycle, MemoryScope, MemorySource, StoredMemory,
};

#[derive(Debug)]
pub enum InvalidReference {
    Shape,
    Machine,
}

impl std::fmt::Display for InvalidReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Shape => "Invalid memory operation reference.",
            Self::Machine => "This request is for a different machine.",
        })
    }
}

impl std::error::Error for InvalidReference {}

#[derive(Debug)]
pub struct ReferenceConflict;
impl std::fmt::Display for ReferenceConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This memory change conflicts with an earlier one. Reload and try again.")
    }
}
impl std::error::Error for ReferenceConflict {}

pub(crate) fn fingerprint(intent: &MemoryOperationIntent) -> anyhow::Result<String> {
    super::hash_request(intent)
}
pub fn reference(
    runtime: String,
    intent: &MemoryOperationIntent,
) -> anyhow::Result<MemoryOperationReference> {
    let r = MemoryOperationReference {
        runtime_id: runtime,
        operation_id: intent.operation_id().into(),
        fingerprint: fingerprint(intent)?,
    };
    anyhow::ensure!(r.valid(), "Original memory reference is invalid.");
    Ok(r)
}
fn require(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    runtime: &str,
    reference: &MemoryOperationReference,
) -> anyhow::Result<()> {
    anyhow::ensure!(reference.valid(), InvalidReference::Shape);
    anyhow::ensure!(
        caller.runtime_matches(resources) && runtime == reference.runtime_id,
        InvalidReference::Machine
    );
    caller.require_original_context(&resources.run_context(), caller.principal())?;
    Ok(())
}
fn unknown(submitted: &SubmitMemoryOperation) -> MemoryOperationStatus {
    MemoryOperationStatus {
        reference: submitted.reference.clone(),
        expected_revision: Some(submitted.intent.expected_revision()),
        outcome: MemoryOperationOutcome::Unknown,
    }
}

pub async fn submit(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    runtime: &str,
    submitted: SubmitMemoryOperation,
) -> anyhow::Result<MemoryOperationStatus> {
    require(resources, caller, runtime, &submitted.reference)?;
    anyhow::ensure!(
        submitted.intent.operation_id() == submitted.reference.operation_id
            && fingerprint(&submitted.intent)? == submitted.reference.fingerprint,
        ReferenceConflict
    );
    let bytes = serde_json::to_string(&submitted.intent)?;
    anyhow::ensure!(
        bytes.len() <= 65536,
        "Original memory intent exceeds bounds."
    );
    let _admission = caller
        .admit_for(
            &resources.store.database,
            caller.principal().user_id(),
            &resources.credentials,
        )
        .await?;
    let principal = caller.principal().user_id();
    // Capture original scope before writer contention; A-B-A cannot be rebound.
    let (scope, remembered_policy) = {
        let mut read = resources.store.database.transaction().await?;
        caller.verify_in_transaction(&mut read).await?;
        let scope = journal::scope_epoch(&mut read, principal, submitted.intent.chat_id()).await?;
        let policy = if matches!(submitted.intent, MemoryOperationIntent::Remember(_)) {
            Some(settings::captured_settings(&mut read).await?)
        } else {
            None
        };
        read.rollback().await?;
        (scope, policy)
    };
    let mut tx = resources.store.database.write_transaction().await?;
    let capture = caller.capture_original_in(&mut tx).await?;
    if let Some(old) = journal::find(&mut tx, principal, &submitted.reference).await? {
        // An existing operation is observation only; never replay its effects.
        if old.intent != bytes {
            return Err(ReferenceConflict.into());
        }
        caller.verify_in_transaction(&mut tx).await?;
        tx.rollback().await?;
        caller.verify().await?;
        return Ok(old.status);
    }
    anyhow::ensure!(
        !journal::mutation_exists_in(&mut tx, submitted.intent.operation_id()).await?,
        ReferenceConflict
    );
    let current_scope =
        journal::scope_epoch(&mut tx, principal, submitted.intent.chat_id()).await?;
    journal::record_intent(&mut tx, &capture, &submitted, scope, &bytes).await?;
    let outcome = if current_scope != scope {
        MemoryOperationOutcome::Refused(MemoryOperationRefusal::ScopeChanged)
    } else {
        apply(
            &mut tx,
            principal,
            &submitted.intent,
            &submitted.reference.fingerprint,
            remembered_policy.as_ref(),
        )
        .await?
    };
    let status = MemoryOperationStatus {
        reference: submitted.reference.clone(),
        expected_revision: Some(submitted.intent.expected_revision()),
        outcome,
    };
    anyhow::ensure!(
        status.matches(&submitted),
        "Original memory result does not match intent."
    );
    if status.definitive() {
        journal::settle(&mut tx, principal, &status).await?;
    }
    caller.verify_in_transaction(&mut tx).await?;
    // All canonical local writes, intent and receipt share one commit. A lost
    // commit/ACK proof stays Unknown; only an independent ID read resolves it.
    if tx.commit().await.is_err() {
        return Ok(unknown(&submitted));
    }
    if caller.verify().await.is_err() {
        return Ok(unknown(&submitted));
    }
    Ok(status)
}

/// Independently authenticated read, not effect admission or a mutating retry.
pub async fn status(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    runtime: &str,
    reference: MemoryOperationReference,
) -> anyhow::Result<MemoryOperationStatus> {
    require(resources, caller, runtime, &reference)?;
    caller.verify().await?;
    let mut tx = resources.store.database.transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let result = journal::find(&mut tx, caller.principal().user_id(), &reference)
        .await?
        .map(|original| original.status)
        .unwrap_or(MemoryOperationStatus {
            reference,
            expected_revision: None,
            outcome: MemoryOperationOutcome::NotObserved,
        });
    caller.verify_in_transaction(&mut tx).await?;
    tx.rollback().await?;
    caller.verify().await?;
    Ok(result)
}

fn valid(intent: &MemoryOperationIntent) -> bool {
    let version = |v| v > 0 && v < i64::MAX as u64;
    let id = |v: &str| !v.is_empty() && v.len() <= 200 && !v.chars().any(char::is_control);
    if intent.chat_id().is_some_and(|chat| {
        chat < 0 || (chat == 0 && !matches!(intent, MemoryOperationIntent::Delete(_)))
    }) {
        return false;
    }
    match intent {
        MemoryOperationIntent::Settings(v) => v.value.revision >= 0 && v.value.revision < i64::MAX,
        MemoryOperationIntent::Correct(v) => {
            id(&v.id)
                && version(v.expected_version)
                && canonical_fields(&v.title, &v.content, &v.folder, v.when.as_deref())
        }
        MemoryOperationIntent::Delete(v) => v.confirmed && id(&v.id) && version(v.expected_version),
        MemoryOperationIntent::Remember(v) => {
            v.call_id.is_none()
                && canonical_fields(&v.title, &v.content, &v.folder, v.when.as_deref())
        }
    }
}
/// Journal intents carry already-normalized fields; the writer stores them as sent.
fn canonical_fields(title: &str, content: &str, folder: &str, when: Option<&str>) -> bool {
    parse_record_fields(title, content, folder, when)
        .is_ok_and(|parsed| parsed.folder == folder && parsed.when == when)
}
async fn apply(
    tx: &mut Transaction<'_>,
    principal: &str,
    intent: &MemoryOperationIntent,
    hash: &str,
    remembered_policy: Option<&kanto_contracts::memory::MemorySettingsSnapshot>,
) -> anyhow::Result<MemoryOperationOutcome> {
    use MemoryOperationOutcome as O;
    use MemoryOperationRefusal as R;
    if !valid(intent) {
        return Ok(O::Refused(R::InvalidIntent));
    }
    let current = settings::captured_settings(tx).await?;
    records::provider_embeddings::require_settings_owner(tx, principal, &current).await?;
    if let MemoryOperationIntent::Settings(v) = intent {
        let current = settings::captured_settings(tx).await?;
        if current.revision != v.value.revision {
            return Ok(O::Refused(R::VersionConflict));
        }
        if let Err(error) =
            records::provider_embeddings::select_in(tx, principal, &v.operation_id, &v.value).await
        {
            if error.is::<records::provider_embeddings::SelectionUnavailable>() {
                return Ok(O::Refused(R::InvalidIntent));
            }
            return Err(error);
        }
        let saved = settings::save_settings_in(tx, &v.value).await?;
        crate::storage::db::queries::memory::provider_embeddings::queue_in(tx, principal, &saved)
            .await?;
        return Ok(O::ConfirmedSettings(saved));
    }
    let chat = intent
        .chat_id()
        .ok_or_else(|| anyhow::anyhow!("Original memory chat is missing."))?;
    let memory = match intent {
        MemoryOperationIntent::Remember(v) => {
            let original_policy = remembered_policy
                .ok_or_else(|| anyhow::anyhow!("Original memory capture policy is missing."))?;
            if settings::captured_settings(tx).await? != *original_policy {
                return Ok(O::Refused(R::VersionConflict));
            }
            let policy = original_policy.settings.clone();
            let bot = settings::chat_bot_in(tx, principal, chat).await?;
            if !policy.layers.agent && bot.is_none() {
                return Ok(O::Refused(R::Disabled));
            }
            let scope = v.scope.unwrap_or(if bot.is_some() {
                MemoryScope::Bot
            } else {
                MemoryScope::User
            });
            let scope_id = match scope {
                MemoryScope::Session => chat,
                MemoryScope::Project => match journal::project(tx, chat).await? {
                    Some(p) => p,
                    None => return Ok(O::Refused(R::ScopeChanged)),
                },
                MemoryScope::User | MemoryScope::Bot => 0,
            };
            StoredMemory {
                id: super::id_from_mutation("mem", &v.mutation_id),
                version: 1,
                scope,
                scope_id,
                owner_id: match scope {
                    MemoryScope::User => principal.into(),
                    MemoryScope::Bot => match bot {
                        Some(bot) => bot,
                        None => return Ok(O::Refused(R::ScopeChanged)),
                    },
                    MemoryScope::Session | MemoryScope::Project => String::new(),
                },
                title: v.title.clone(),
                folder: v.folder.clone(),
                kind: v.kind,
                when: v.when.clone(),
                content: v.content.clone(),
                pinned: v.pinned,
                lifecycle: MemoryLifecycle::Active,
                provenance: v.provenance.clone().unwrap_or_else(|| "user".into()),
                sources: vec![MemorySource {
                    source_type: "user".into(),
                    chat_id: chat,
                    call_id: None,
                    note: "Explicit durable memory write".into(),
                }],
                desired_embedding_space: policy.embedding_descriptor,
                updated_at: String::new(),
            }
        }
        _ => {
            if !settings::captured_settings(tx).await?.settings.layers.agent
                && settings::chat_bot_in(tx, principal, chat).await?.is_none()
            {
                return Ok(O::Refused(R::Disabled));
            }
            let (id, version) = match intent {
                MemoryOperationIntent::Correct(v) => (&v.id, v.expected_version),
                MemoryOperationIntent::Delete(v) => (&v.id, v.expected_version),
                _ => unreachable!("settings/remember handled"),
            };
            let Some(mut memory) = records::load_memory_in(tx, id, None).await? else {
                return Ok(O::Refused(R::VersionConflict));
            };
            if chat == 0 && (memory.scope != MemoryScope::User || memory.owner_id != principal) {
                return Ok(O::Refused(R::VersionConflict));
            }
            journal::require_memory_scope(tx, principal, chat, &memory).await?;
            if memory.version != version
                || (matches!(intent, MemoryOperationIntent::Correct(_))
                    && memory.lifecycle == MemoryLifecycle::Deleted)
            {
                return Ok(O::Refused(R::VersionConflict));
            }
            memory.version += 1;
            // Indexed in the selection current now, not the one the old version used.
            memory.desired_embedding_space = settings::captured_settings(tx)
                .await?
                .settings
                .embedding_descriptor;
            match intent {
                MemoryOperationIntent::Correct(v) => {
                    let pin_only = memory.pinned != v.pinned
                        && v.provenance.is_none()
                        && memory.title == v.title
                        && memory.folder == v.folder
                        && memory.kind == v.kind
                        && memory.when == v.when
                        && memory.content == v.content;
                    memory.title = v.title.clone();
                    memory.folder = v.folder.clone();
                    memory.kind = v.kind;
                    memory.when = v.when.clone();
                    memory.content = v.content.clone();
                    memory.pinned = v.pinned;
                    if !pin_only {
                        memory.lifecycle = MemoryLifecycle::Active;
                        memory.provenance = v.provenance.clone().unwrap_or_else(|| "user".into());
                        memory.sources = vec![MemorySource {
                            source_type: "user".into(),
                            chat_id: chat,
                            call_id: None,
                            note: "Explicit durable memory correction".into(),
                        }];
                    }
                }
                MemoryOperationIntent::Delete(_) => {
                    memory.content.clear();
                    memory.lifecycle = MemoryLifecycle::Deleted;
                    memory.provenance = "user".into();
                }
                _ => unreachable!("settings/remember handled"),
            }
            memory
        }
    };
    journal::require_memory_scope(tx, principal, chat, &memory).await?;
    let saved = records::persist_memory_in(tx, &memory, intent.operation_id(), hash).await?;
    records::provider_embeddings::record_source_in(tx, principal, &saved).await?;
    Ok(O::ConfirmedMemory(saved))
}

#[cfg(test)]
mod tests;
