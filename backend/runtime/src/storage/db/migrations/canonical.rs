//! Migrate each domain after the tables it depends on. Existing version records
//! remain in place; each owner creates its current schema and upgrades older tables.

use crate::storage::db::{queries, Database};

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    crate::identity::IdentityService::new(database.clone())
        .migrate()
        .await?;
    crate::machines::MachineService::new(
        database.clone(),
        crate::identity::IdentityService::new(database.clone()),
    )
    .migrate()
    .await?;
    super::device_profiles::migrate(database).await?;
    crate::providers::data::AdapterData::migrate(database).await?;
    queries::providers::create_provider_tables(database).await?;
    // Repair the reset trigger's referenced tables before run migrations rename tables.
    super::provider_usage::migrate(database).await?;
    super::provider_usage::migrate_codex_credits(database).await?;
    queries::conversations::migrate_chat_core(database).await?;
    super::chat_seen::migrate(database).await?;
    queries::conversations::migrate_chat_goals(database).await?;
    crate::conversations::order::migrate(database).await?;
    crate::projects::Projects::new(database.clone())
        .migrate()
        .await?;
    queries::projects::migrate(database).await?;
    super::projects::migrate(database).await?;
    queries::configuration::migrate_app_preferences(database).await?;
    queries::registry::migrate_app_metadata(database).await?;
    queries::registry::migrate_agent_tools(database).await?;
    super::runs::migrate_agent_runs(database).await?;
    queries::attachments::migrate_attachments(database).await?;
    queries::attachments::migrate_attachment_scopes(database).await?;
    queries::todos::migrate_chat_todos(database).await?;
    queries::configuration::migrate_composer_stick_to_bottom(database).await?;
    queries::configuration::migrate_subagent_preferences(database).await?;
    queries::conversations::migrate_provider_message_payloads(database).await?;
    queries::skills::migrate_preferences(database).await?;
    queries::conversations::migrate_tool_presentations(database).await?;
    super::bots::migrate(database).await?;
    queries::conversations::migrate_message_attachments(database).await?;
    queries::conversations::migrate_reminder_prompt_names(database).await?;
    super::context_replay::migrate(database).await?;
    super::tasks::migrate(database).await?;
    super::tasks::migrate_chat_steering(database).await?;
    super::tasks::migrate_shared_chat(database).await?;
    queries::memory::migrate_memory(database).await?;
    super::chat_settings::migrate(database).await?;
    super::git_operations::migrate(database).await?;
    super::composer_drafts::migrate(database).await?;
    super::runs::backfill_composer_turn_links(database).await?;
    super::named_secrets::migrate(database).await?;
    super::model_serving::migrate(database).await?;
    super::provider_pools::migrate(database).await?;
    super::retired_model_controls::migrate(database).await?;
    crate::configuration::service::migrate(database).await?;
    queries::configuration::upgrade_run_model_rules(database).await?;
    let mut tx = database.write_transaction().await?;
    queries::bots::upgrade_efforts_in(&mut tx).await?;
    tx.commit().await?;
    super::bots::upgrade_copy_only_and_secret_ids(database).await?;
    super::connectors::migrate(database).await?;
    super::message_run_attribution::migrate(database).await?;
    super::hooks::migrate(database).await?;
    super::schedules::migrate(database).await?;
    super::access_levels::migrate(database).await?;
    super::data_maintenance::migrate(database).await?;
    super::data_maintenance::migrate_import_plan(database).await?;
    super::media::migrate(database).await?;
    super::installed_tool_settings::migrate(database).await?;
    super::installed_tool_settings::upgrade_policy_internet(database).await?;
    super::provider_http_identity::migrate(database).await?;
    super::device_notifications::migrate(database).await?;
    super::device_notifications::upgrade_bot_ask_kind(database).await?;
    super::device_notifications::upgrade_run_link(database).await?;
    super::installation_updates::migrate(database).await?;
    super::provider_operations::migrate(database).await?;
    super::configuration_operations::migrate(database).await?;
    super::workflows::migrate(database).await?;
    super::browser::migrate(database).await?;
    super::conversation_calls::migrate(database).await?;
    super::transcript_tools::migrate(database).await?;
    super::installed_tool_settings::upgrade_rule_choices(database).await?;
    super::installed_tool_settings::upgrade_extension_tool_keys(database).await?;
    super::installed_tool_settings::upgrade_tool_approvals(database).await?;
    super::tool_names::migrate(database).await?;
    super::secret_lists::migrate(database).await?;
    super::attention::migrate(database).await?;
    super::setup::migrate(database).await?;
    super::remembered_access::migrate(database).await?;
    super::company_providers::migrate(database).await?;
    super::credential_vault::migrate(database).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn canonical_order_is_idempotent_on_a_fresh_database() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate(&database).await.unwrap();
        let mut saved = queries::configuration::load_configuration(&database)
            .await
            .unwrap();
        let count = saved.agents.len();
        saved
            .agents
            .retain(|agent| agent.id != kanto_contracts::configuration::REVIEWER_AGENT_ID);
        assert_eq!(saved.agents.len() + 1, count);
        let without_reviewer = crate::configuration::service::save_unchecked(&database, saved)
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        let saved = queries::configuration::load_configuration(&database)
            .await
            .unwrap();
        assert_eq!(saved.revision, without_reviewer.revision + 1);
        assert_eq!(saved.agents.len(), count);
        assert!(saved
            .agents
            .iter()
            .any(|agent| { agent.id == kanto_contracts::configuration::REVIEWER_AGENT_ID }));
        migrate(&database).await.unwrap();
        let legacy_table: bool = sqlx::query_scalar(
            "select exists(select 1 from sqlite_schema where type='table' and name='workflows')",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert!(!legacy_table);
        assert_eq!(
            queries::configuration::load_configuration(&database)
                .await
                .unwrap(),
            saved
        );
    }
}
