//! Verified Settings scope. A chat ID is a resource selection, never a grant.
use super::*;
use crate::{identity::Principal, storage::db::queries::settings_context_memory as queries};
use kanto_contracts::memory::{MemoryIndexState, MemoryPage, MemorySettingsSnapshot};

impl<'a> MemoryService<'a> {
    pub async fn for_principal(
        database: &'a Database,
        data_dir: &Path,
        credential_store: &'a CredentialStore,
        principal: &'a Principal,
        chat: Option<i64>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            principal.is_admin(),
            "Memory Settings requires an enabled administrator."
        );
        let mut service = Self {
            database,
            data_dir: data_dir.into(),
            credential_store,
            principal,
            chat,
            captured_policy: None,
            accepted_run: None,
            model_turn: None,
            session_only: false,
            bot_id: None,
            bot_memory: None,
            memory_worker: false,
            provider_credentials: None,
        };
        service.ensure_scope(chat).await?;
        if let Some(chat) = chat.filter(|chat| *chat > 0) {
            service.bot_id = queries::single_chat_bot(database, principal.user_id(), chat).await?;
            if let Some(id) = service.bot_id.as_deref() {
                service.bot_memory =
                    crate::storage::db::queries::bots::by_id(database, principal.user_id(), id)
                        .await?
                        .map(|bot| bot.memory);
            }
        }
        Ok(service)
    }
    pub(super) async fn ensure_scope(&self, chat: Option<i64>) -> anyhow::Result<()> {
        anyhow::ensure!(
            chat.is_none() || chat == self.chat,
            "Captured memory scope changed."
        );
        let mut tx = self.database.transaction().await?;
        queries::authorize(&mut tx, self.principal.user_id(), chat.or(self.chat)).await?;
        if let Some(expected) = &self.captured_policy {
            queries::require_captured_settings(&mut tx, expected).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    fn settings_principal(&self) -> anyhow::Result<&Principal> {
        Ok(self.principal)
    }
    pub async fn settings_snapshot(&self) -> anyhow::Result<MemorySettingsSnapshot> {
        queries::settings(self.database, self.settings_principal()?.user_id()).await
    }
    pub async fn save_settings_snapshot(
        &self,
        value: MemorySettingsSnapshot,
    ) -> anyhow::Result<MemorySettingsSnapshot> {
        let s = &value.settings;
        anyhow::ensure!(
            s.embedding_descriptor
                .as_deref()
                .is_none_or(|v| embedding::dimensions(v).is_some()),
            "Embedding descriptor is not registered."
        );
        // Selection stores intent/queues only. It never downloads a model,
        // probes a provider or enables memory implicitly.
        queries::save_settings(self.database, self.settings_principal()?.user_id(), &value).await
    }
    /// Count active facts in the principal's and their bots' knowledge trees.
    pub async fn knowledge_count(&self) -> anyhow::Result<u64> {
        queries::knowledge_count(self.database, self.settings_principal()?.user_id()).await
    }
    /// Search scoped agent facts from Settings, without a chat or project lease.
    pub async fn search_knowledge(
        &self,
        scope: Option<&str>,
        query: &str,
        after: Option<&str>,
    ) -> anyhow::Result<kanto_contracts::memory::MemoryFactPage> {
        anyhow::ensure!(
            self.chat.is_none(),
            "Use machine settings for knowledge search."
        );
        self.ensure_records_mode().await?;
        queries::search_knowledge(self.database, self.principal.user_id(), scope, query, after)
            .await
    }

    pub async fn inspect(
        &self,
        query: &str,
        after: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<MemoryPage> {
        self.ensure_records_mode().await?;
        queries::inspect(
            self.database,
            self.settings_principal()?.user_id(),
            self.chat
                .ok_or_else(|| anyhow::anyhow!("Choose a chat for scoped memory inspection."))?,
            query,
            after,
            limit,
        )
        .await
    }
    /// Settings search can use a prepared local index without sending the user's
    /// query externally. Provider indexes currently need an accepted run.
    pub async fn search_by_meaning(
        &self,
        query: &str,
        lifecycle: &std::sync::Arc<crate::resources::RuntimeLifecycle>,
    ) -> anyhow::Result<kanto_contracts::memory::MemoryMeaningMatches> {
        use kanto_contracts::memory::MemoryMeaningMatches;
        anyhow::ensure!(
            !query.trim().is_empty() && query.len() <= kanto_contracts::memory::MAX_QUERY_BYTES,
            "Choose a nonempty bounded search query."
        );
        self.ensure_records_mode().await?;
        const LIMIT: usize = 25;
        let chat = self
            .chat
            .ok_or_else(|| anyhow::anyhow!("Choose a chat for scoped search."))?;
        let observed = self.settings_snapshot().await?;
        let local = async {
            let descriptor = observed.settings.embedding_descriptor.as_deref()?;
            if observed.settings.provider_embedding.is_some() {
                return None;
            }
            let dimensions = embedding::dimensions(descriptor)?;
            let owner = lifecycle.clone();
            let root = self.data_dir.clone();
            let id = descriptor.to_owned();
            let query = query.to_owned();
            let vector = lifecycle
                .spawn_blocking_effect(None, move || {
                    owner.local_embedding.embed(&root, &id, vec![query])
                })?
                .await
                .ok()?
                .ok()?
                .into_iter()
                .next()?;
            self.ranked_memories(chat, descriptor, dimensions, vector, None, LIMIT, lifecycle)
                .await
                .ok()
        }
        .await;
        self.ensure_scope(Some(chat)).await?;
        if let Some(records) = local.filter(|_| !lifecycle.is_stopping()) {
            anyhow::ensure!(
                self.settings_snapshot().await? == observed,
                "Embedding settings changed."
            );
            return Ok(MemoryMeaningMatches {
                records,
                by_meaning: true,
            });
        }
        let page = self.inspect(query, None, LIMIT).await?;
        Ok(MemoryMeaningMatches {
            records: page.records,
            by_meaning: false,
        })
    }

    /// The chat's index status, or every owned memory's without a chat.
    pub async fn index_state(&self) -> anyhow::Result<MemoryIndexState> {
        self.ensure_records_mode().await?;
        queries::index_state(
            self.database,
            self.settings_principal()?.user_id(),
            self.chat,
        )
        .await
    }
    /// Bounded exported page of EXACT authorized records; caller saves/copies it
    /// explicitly and continues with the last ID while `more` is true.
    pub async fn export_page(&self, after: Option<&str>) -> anyhow::Result<MemoryPage> {
        self.inspect("", after, 100).await
    }
}
