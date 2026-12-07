//! How agents remember: the two memory layers, the memory agent's model, how it
//! searches, and what it knows.

use crate::api::{
    EmbeddingModelRow, EmbeddingSetupView, MemoryAgentAnswerView, MemoryAgentMatchRow, MemoryFact,
    MemorySearchView, MemorySettingsView,
};
use crate::machines::{self, describe};
use kanto_client::connection::ClientError;
use kanto_client::context_memory::original::{reference, MemoryOperationsConnection};
use kanto_contracts::memory::{
    operations::{
        DeleteMemory, MemoryOperationIntent, MemoryOperationOutcome, MemoryOperationRefusal,
        SaveMemorySettings, SubmitMemoryOperation,
    },
    EmbeddingDownloadProgress, EmbeddingInitialization, MemoryAgentAnswer, MemoryIndexState,
    MemoryLayers, MemoryScope, MemorySettings, ReembedMemory, StoredMemory,
    DEFAULT_MEMORY_MODEL_LABEL,
};

pub(crate) async fn settings(machine_id: String) -> Result<MemorySettingsView, String> {
    let connection = machines::connection(&machine_id)?;
    let snapshot = connection
        .context_memory_settings()
        .await
        .map_err(describe)?;
    Ok(view(snapshot.revision, &snapshot.settings))
}

fn view(revision: i64, settings: &MemorySettings) -> MemorySettingsView {
    MemorySettingsView {
        revision,
        file: settings.layers.file,
        agent: settings.layers.agent,
        agent_model: settings.agent_model.clone().map(Into::into),
        default_model: DEFAULT_MEMORY_MODEL_LABEL.into(),
        embedding: settings.embedding_descriptor.clone(),
    }
}

fn operation_id() -> Result<String, String> {
    Ok(format!(
        "phone-memory-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(describe)?
            .as_nanos()
    ))
}

/// How many things the memory agent knows about the owner and their bots.
pub(crate) async fn knowledge_count(machine_id: String) -> Result<i64, String> {
    let count = machines::connection(&machine_id)?
        .memory_knowledge_count()
        .await
        .map_err(describe)?;
    Ok(i64::try_from(count).unwrap_or(i64::MAX))
}

pub(crate) async fn save_settings(
    machine_id: String,
    request: MemorySettingsView,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    let mut value = connection
        .context_memory_settings()
        .await
        .map_err(describe)?;
    if value.revision != request.revision {
        return Err("memory_settings_conflict".into());
    }
    value.settings.layers = MemoryLayers {
        file: request.file,
        agent: request.agent,
    };
    value.settings.agent_model = request.agent_model.map(Into::into);
    if request.embedding != value.settings.embedding_descriptor {
        // A provider's model carries the consent to send it what it knows.
        value.settings.provider_embedding = match &request.embedding {
            None => None,
            Some(id) => {
                connection
                    .list_embedding_descriptors()
                    .await
                    .map_err(describe)?
                    .into_iter()
                    .find(|descriptor| &descriptor.id == id)
                    .ok_or_else(|| "Choose an embedding model.".to_owned())?
                    .provider
            }
        };
        value.settings.embedding_descriptor = request.embedding;
    }
    let intent = MemoryOperationIntent::Settings(SaveMemorySettings {
        operation_id: operation_id()?,
        value,
    });
    let reference = reference(
        machines::runtime_id(&machine_id, &connection).await?,
        &intent,
    )
    .map_err(describe)?;
    let status = connection
        .submit_memory_operation(SubmitMemoryOperation { reference, intent })
        .await
        .map_err(|error| match error {
            ClientError::Unauthorized | ClientError::Forbidden => describe(error),
            // This endpoint also uses Conflict for failures with an unknown outcome.
            _ => "memory_save_unconfirmed".into(),
        })?;
    match status.outcome {
        MemoryOperationOutcome::ConfirmedSettings(_) => Ok(()),
        MemoryOperationOutcome::Refused(MemoryOperationRefusal::VersionConflict) => {
            Err("memory_settings_conflict".into())
        }
        MemoryOperationOutcome::Refused(_) => Err(
            "Memory settings were not saved. Reopen settings to review the saved version.".into(),
        ),
        _ => Err("memory_save_unconfirmed".into()),
    }
}

pub(crate) async fn embedding_models(machine_id: String) -> Result<Vec<EmbeddingModelRow>, String> {
    let descriptors = machines::connection(&machine_id)?
        .list_embedding_descriptors()
        .await
        .map_err(describe)?;
    Ok(descriptors
        .into_iter()
        .map(|descriptor| EmbeddingModelRow {
            local: descriptor.provider.is_none(),
            id: descriptor.id,
            label: descriptor.label,
            source: descriptor.source,
            ready: descriptor.ready,
        })
        .collect())
}

fn setup_view(setup: EmbeddingInitialization) -> EmbeddingSetupView {
    EmbeddingSetupView {
        download_percent: setup.download.as_ref().and_then(download_percent),
        operation_id: setup.operation_id,
        model_id: setup.descriptor_id,
        state: setup.state.as_str().into(),
    }
}

/// Each file counts the same; none until the current file's size is known.
fn download_percent(progress: &EmbeddingDownloadProgress) -> Option<u32> {
    let total = progress.bytes_total.filter(|total| *total > 0)?;
    let files = f64::from(progress.files_total.max(1));
    let current = progress.bytes_received.min(total) as f64 / total as f64;
    let done = (f64::from(progress.files_completed.min(progress.files_total)) + current) / files;
    Some((done * 100.0).floor().clamp(0.0, 100.0) as u32)
}

/// The share embedded while some notes still wait, held under 100 until
/// none do.
fn share(index: &MemoryIndexState) -> Option<u32> {
    let left = index.pending + index.leased;
    if left == 0 {
        return None;
    }
    let total = left + index.committed;
    Some(((index.committed * 100) / total).min(99) as u32)
}

pub(crate) async fn reembed(
    machine_id: String,
    revision: i64,
    chat_id: i64,
) -> Result<i64, String> {
    let done = machines::connection(&machine_id)?
        .reembed_context_memory(ReembedMemory {
            operation_id: operation_id()?,
            revision,
            chat_id: Some(chat_id),
        })
        .await
        .map_err(describe)?;
    Ok(i64::try_from(done.queued).unwrap_or(i64::MAX))
}

pub(crate) async fn embedded_share(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<u32>, String> {
    let index = machines::connection(&machine_id)?
        .context_memory_index(Some(chat_id))
        .await
        .map_err(describe)?;
    Ok(share(&index))
}

pub(crate) async fn start_embedding(
    machine_id: String,
    revision: i64,
    model_id: String,
) -> Result<EmbeddingSetupView, String> {
    let setup = machines::connection(&machine_id)?
        .initialize_context_embedding(operation_id()?, revision, model_id)
        .await
        .map_err(describe)?;
    Ok(setup_view(setup))
}

pub(crate) async fn embedding_setup(
    machine_id: String,
    operation_id: String,
) -> Result<EmbeddingSetupView, String> {
    let setup = machines::connection(&machine_id)?
        .inspect_context_embedding(operation_id)
        .await
        .map_err(describe)?;
    Ok(setup_view(setup))
}

fn fact(record: StoredMemory) -> MemoryFact {
    MemoryFact {
        scope: match record.scope {
            MemoryScope::User => "you".into(),
            MemoryScope::Bot => format!("bot:{}", record.owner_id),
            MemoryScope::Project => "project".into(),
            MemoryScope::Session => "chat".into(),
        },
        text: if record.content.trim().is_empty() {
            record.title
        } else {
            record.content
        },
        id: record.id,
        version: i64::try_from(record.version).unwrap_or(i64::MAX),
        folder: record.folder,
        updated_at: record.updated_at,
    }
}

pub(crate) async fn search(
    machine_id: String,
    chat_id: i64,
    query: String,
    meaning: bool,
) -> Result<MemorySearchView, String> {
    let connection = machines::connection(&machine_id)?;
    let (records, by_meaning) = if meaning {
        let matches = connection
            .search_context_memories_by_meaning(chat_id, query)
            .await
            .map_err(describe)?;
        (matches.records, matches.by_meaning)
    } else {
        let page = connection
            .inspect_context_memories(chat_id, query, None)
            .await
            .map_err(describe)?;
        (page.records, false)
    };
    Ok(MemorySearchView {
        facts: records.into_iter().map(fact).collect(),
        by_meaning,
    })
}

pub(crate) async fn ask(
    machine_id: String,
    chat_id: i64,
    question: String,
) -> Result<MemoryAgentAnswerView, String> {
    let answer = machines::connection(&machine_id)?
        .ask_memory_agent(chat_id, question)
        .await
        .map_err(describe)?;
    Ok(answer_view(answer))
}

fn answer_view(answer: MemoryAgentAnswer) -> MemoryAgentAnswerView {
    MemoryAgentAnswerView {
        answer: answer.answer,
        matches: answer
            .matches
            .into_iter()
            .map(|cited| MemoryAgentMatchRow {
                id: cited.id,
                version: i64::try_from(cited.version).unwrap_or(i64::MAX),
                text: cited.text,
            })
            .collect(),
    }
}

async fn delete(
    connection: &impl MemoryOperationsConnection,
    runtime_id: String,
    chat_id: i64,
    id: String,
    version: u64,
) -> Result<(), String> {
    let intent = MemoryOperationIntent::Delete(DeleteMemory {
        chat_id,
        id,
        expected_version: version,
        mutation_id: operation_id()?,
        confirmed: true,
    });
    let reference = reference(runtime_id, &intent).map_err(describe)?;
    let status = connection
        .submit_memory_operation(SubmitMemoryOperation { reference, intent })
        .await
        .map_err(describe)?;
    match status.outcome {
        MemoryOperationOutcome::ConfirmedMemory(_) => Ok(()),
        MemoryOperationOutcome::Refused(MemoryOperationRefusal::VersionConflict) => {
            Err("memory_changed".into())
        }
        _ => Err("Couldn't forget it.".into()),
    }
}

pub(crate) async fn forget(
    machine_id: String,
    chat_id: i64,
    id: String,
    version: i64,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    let runtime_id = machines::runtime_id(&machine_id, &connection).await?;
    let version = u64::try_from(version).map_err(describe)?;
    delete(&connection, runtime_id, chat_id, id, version).await
}

/// Pages through everything first, then forgets it, so no page shifts under
/// the walk.
pub(crate) async fn forget_all(machine_id: String, chat_id: i64) -> Result<i64, String> {
    let connection = machines::connection(&machine_id)?;
    let runtime_id = machines::runtime_id(&machine_id, &connection).await?;
    let mut records = Vec::new();
    let mut after = None;
    loop {
        let page = connection
            .export_context_memory(chat_id, after)
            .await
            .map_err(describe)?;
        after = page.records.last().map(|record| record.id.clone());
        records.extend(
            page.records
                .into_iter()
                .map(|record| (record.id, record.version)),
        );
        if !page.more || after.is_none() {
            break;
        }
    }
    let mut forgotten = 0;
    for (id, version) in records {
        delete(&connection, runtime_id.clone(), chat_id, id, version).await?;
        forgotten += 1;
    }
    Ok(forgotten)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::memory::MemoryAgentMatch;

    #[test]
    fn a_download_reads_as_a_share_once_its_size_is_known() {
        let progress = |files_completed, bytes_received, bytes_total| EmbeddingDownloadProgress {
            files_completed,
            files_total: 2,
            bytes_received,
            bytes_total,
        };
        assert_eq!(download_percent(&progress(0, 10, None)), None);
        assert_eq!(download_percent(&progress(1, 50, Some(100))), Some(75));
        assert_eq!(download_percent(&progress(3, 500, Some(100))), Some(100));
    }

    #[test]
    fn a_rebuild_share_stays_under_whole_until_nothing_waits() {
        let index = |pending, committed| MemoryIndexState {
            unknown: 0,
            pending,
            leased: 0,
            failed: 0,
            committed,
        };
        assert_eq!(share(&index(0, 8)), None);
        assert_eq!(share(&index(3, 1)), Some(25));
        assert_eq!(share(&index(1, 999)), Some(99));
    }

    #[test]
    fn an_answer_keeps_each_cited_note_and_its_version() {
        let view = answer_view(MemoryAgentAnswer {
            answer: "On Tuesdays.".into(),
            matches: vec![MemoryAgentMatch {
                id: "record-a".into(),
                version: 2,
                text: "It rains on Tuesdays.".into(),
            }],
        });
        assert_eq!(view.answer, "On Tuesdays.");
        assert_eq!(
            view.matches,
            [MemoryAgentMatchRow {
                id: "record-a".into(),
                version: 2,
                text: "It rains on Tuesdays.".into(),
            }]
        );
    }
}
