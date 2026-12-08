use crate::storage::db::{migrations::bookkeeping, queries::configuration, Transaction};
use kanto_contracts::{
    configuration::{Configuration, MAX_CONFIGURATION_BYTES},
    prompts::{LibraryPrompt, PromptKind},
};

const VERSION: i64 = 71115909;
const NAME: &str = "prompt_library_and_stacks";

pub(crate) async fn upgrade_in(tx: &mut Transaction<'_>) -> anyhow::Result<bool> {
    if bookkeeping::applied_in(tx, VERSION, NAME).await? {
        return Ok(false);
    }
    let (revision, payload) = configuration::load_in(tx).await?;
    let mut document: serde_json::Value = serde_json::from_str(&payload)?;
    let previous = document["preferences"]
        .as_object_mut()
        .and_then(|prefs| prefs.remove("custom_instructions"))
        .map(|value| serde_json::from_value::<String>(value))
        .transpose()?;

    // The normalized table was authoritative only before a configuration document
    // existed. Bootstrap copies its text inside the same writer as insertion.
    let needs_seed = document.pointer("/preferences/prompts").is_none();
    let had_previous = previous.is_some();
    let mut value: Configuration = serde_json::from_value(document)?;
    if let Some(previous) = previous.filter(|text| !text.is_empty()) {
        value.set_primary_agent_prompt_text(previous);
    }
    if needs_seed || had_previous {
        seed(
            &mut value,
            i64::try_from(crate::storage::unix_timestamp()?)?,
        );
        value.revision = revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Configuration revision exhausted"))?;
        let payload = serde_json::to_string(&value)?;
        anyhow::ensure!(
            payload.len() <= MAX_CONFIGURATION_BYTES,
            "Existing configuration exceeds bounds; no data was removed."
        );
        anyhow::ensure!(configuration::save_in(tx, value.revision, &payload, revision).await? == 1);
    }
    bookkeeping::drop_column(
        tx,
        "app_preferences",
        "custom_instructions",
        "alter table app_preferences drop column custom_instructions",
    )
    .await?;
    bookkeeping::record_in(tx, VERSION, NAME).await?;
    Ok(true)
}

pub(crate) fn seed(value: &mut Configuration, created_at: i64) {
    let id = "kanto-compaction";
    if value.preferences.prompts.library_prompt(id).is_none() {
        value.preferences.prompts.library.push(LibraryPrompt {
            id: id.into(),
            name: "Kanto compaction prompt".into(),
            kind: PromptKind::System,
            body: "Summarize the chat so far so another agent can pick up the work.\nKeep the goal, the decisions made and why, the files and commands touched, exact errors, and what is left to do.\nDrop small talk and steps that led nowhere.".into(),
            created_at,
            everyone: Vec::new(),
        });
    }
}
