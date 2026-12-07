//! Settings memory operations scoped to the installation, independently of chats.
use super::*;
use crate::credentials::scrub::Scrubber;
use crate::identity::caller::AuthenticatedCaller;
use kanto_contracts::memory::{MemoryFact, MemoryFactPage, MAX_QUERY_BYTES};

pub(super) type VersionedFact = (MemoryFact, u64);

impl<'a> MemoryService<'a> {
    pub(super) async fn for_settings_caller(
        caller: &'a AuthenticatedCaller,
    ) -> anyhow::Result<Self> {
        caller.verify().await?;
        let r = caller.resources();
        Self::for_principal(
            &r.store.database,
            &r.data_dir,
            &r.credential_store,
            caller.principal(),
            None,
        )
        .await
    }

    /// Rank visible active records using the configured local embedding space.
    pub async fn search_knowledge_by_meaning(
        caller: &'a AuthenticatedCaller,
        scope: Option<&str>,
        query: &str,
        after: Option<&str>,
    ) -> anyhow::Result<MemoryFactPage> {
        anyhow::ensure!(
            after.is_none_or(|id| !id.is_empty() && id.len() <= 200),
            "Invalid memory search cursor."
        );
        let service = Self::for_settings_caller(caller).await?;
        let ranked = service.ranked_knowledge(caller, scope, query).await?;
        let start = match after {
            Some(id) => ranked
                .iter()
                .position(|(fact, _)| fact.id == id)
                .map(|n| n + 1)
                .ok_or_else(|| anyhow::anyhow!("Memory search changed; start again."))?,
            None => 0,
        };
        let page = queries::knowledge_page(ranked.into_iter().skip(start).collect());
        caller.verify().await?;
        Ok(page)
    }

    pub(super) async fn ranked_knowledge(
        &self,
        caller: &AuthenticatedCaller,
        scope: Option<&str>,
        query: &str,
    ) -> anyhow::Result<Vec<VersionedFact>> {
        self.ranked_knowledge_with(caller, scope, query, |owner, root, descriptor, query| {
            owner
                .local_embedding
                .embed(root, descriptor, vec![query])?
                .into_iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("The embedding model returned no query vector."))
        })
        .await
    }

    async fn ranked_knowledge_with(
        &self,
        caller: &AuthenticatedCaller,
        scope: Option<&str>,
        query: &str,
        embed: impl FnOnce(
                &crate::resources::RuntimeLifecycle,
                &Path,
                &str,
                String,
            ) -> anyhow::Result<Vec<f32>>
            + Send
            + 'static,
    ) -> anyhow::Result<Vec<VersionedFact>> {
        let query = query.trim();
        anyhow::ensure!(
            !query.is_empty()
                && query.len() <= MAX_QUERY_BYTES
                && scope.is_none_or(queries::valid_knowledge_scope),
            "Invalid memory search scope or query."
        );
        self.ensure_records_mode().await?;
        let observed = self.settings_snapshot().await?;
        anyhow::ensure!(
            observed.settings.provider_embedding.is_none(),
            "Settings search requires a local embedding model."
        );
        let descriptor = observed
            .settings
            .embedding_descriptor
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Choose a local embedding model in Memory settings."))?;
        let dimensions = embedding::dimensions(descriptor)
            .ok_or_else(|| anyhow::anyhow!("Choose a supported embedding model."))?;
        let principal = caller.principal().user_id();
        let mut tx = self.database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let eligible = queries::knowledge_versions_in(&mut tx, principal, scope).await?;
        let scrub = Scrubber::load_in(&mut tx).await?;
        tx.commit().await?;
        if eligible.is_empty() {
            return Ok(Vec::new());
        }

        anyhow::ensure!(
            !caller.resources().handles.lifecycle.is_stopping(),
            "Memory is stopping."
        );
        let lifecycle = &caller.resources().handles.lifecycle;
        let root = self.data_dir.clone();
        let credential_store = self.credential_store.clone();
        let owner = lifecycle.clone();
        let descriptor = descriptor.to_owned();
        let query = scrub.redact_output(query);
        let hits = lifecycle
            .spawn_blocking_effect(None, move || {
                let vector = embed(&owner, &root, &descriptor, query)?;
                vector_store::search(
                    &credential_store,
                    &root,
                    &descriptor,
                    dimensions,
                    vector,
                    vector_store::MAX_SEARCH_HITS,
                    Some(&eligible),
                )
            })
            .ok_or_else(|| anyhow::anyhow!("Memory is stopping."))?
            .await??;

        let mut tx = self.database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        anyhow::ensure!(
            queries::captured_settings(&mut tx).await? == observed,
            "Embedding settings changed; search again."
        );
        let scrub = scrub.combined(&Scrubber::load_in(&mut tx).await?);
        let mut ranked = Vec::new();
        for hit in hits {
            if let Some((mut fact, version)) =
                queries::knowledge_fact_in(&mut tx, principal, scope, &hit.memory_id).await?
            {
                if version == hit.memory_version
                    && !scrub.contains(&fact.id)
                    && !scrub.contains(&fact.scope)
                {
                    fact.text = scrub.redact_output(&fact.text);
                    for part in &mut fact.path {
                        *part = scrub.redact_output(part);
                    }
                    ranked.push((fact, version));
                }
            }
        }
        tx.commit().await?;
        Ok(ranked)
    }

    /// Forget the current version of an owned record in the named scope.
    pub async fn forget_knowledge(
        caller: &'a AuthenticatedCaller,
        scope: &str,
        id: &str,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(
            queries::valid_knowledge_scope(scope)
                && !id.is_empty()
                && id.len() <= 200
                && !id.chars().any(char::is_control),
            "Invalid memory scope or ID."
        );
        let service = Self::for_settings_caller(caller).await?;
        let principal = caller.principal().user_id();
        let mut tx = service.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let Some((_, version)) =
            queries::knowledge_fact_in(&mut tx, principal, Some(scope), id).await?
        else {
            return Ok(false);
        };
        let mut memory = memory_queries::load_memory_in(&mut tx, id, Some(version))
            .await?
            .ok_or_else(|| anyhow::anyhow!("Memory no longer exists."))?;
        memory.version = version
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Memory version range exhausted."))?;
        memory.content.clear();
        memory.lifecycle = MemoryLifecycle::Deleted;
        memory.provenance = "user".into();
        memory.desired_embedding_space = queries::captured_settings(&mut tx)
            .await?
            .settings
            .embedding_descriptor;
        let mutation = format!("settings-forget:{}", uuid::Uuid::new_v4());
        let saved =
            memory_queries::persist_memory_in(&mut tx, &memory, &mutation, &mutation).await?;
        memory_queries::provider_embeddings::record_source_in(&mut tx, principal, &saved).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Read the exact bounded text of a scope's memory file without writing it.
    pub async fn read_memory_file(
        caller: &'a AuthenticatedCaller,
        scope: &str,
    ) -> anyhow::Result<String> {
        let service = Self::for_settings_caller(caller).await?;
        let path = service.authorized_file(caller, scope).await?;
        let before = Scrubber::load(service.database).await?;
        let lifecycle = &caller.resources().handles.lifecycle;
        let root = service.data_dir.clone();
        let content = lifecycle
            .spawn_blocking_effect(None, move || file::read_settings(&root, &path))
            .ok_or_else(|| anyhow::anyhow!("Memory is stopping."))?
            .await??;
        service.authorized_file(caller, scope).await?;
        let scrub = before.combined(&Scrubber::load(service.database).await?);
        caller.verify().await?;
        Ok(scrub.redact_output(&content))
    }

    async fn authorized_file(
        &self,
        caller: &AuthenticatedCaller,
        scope: &str,
    ) -> anyhow::Result<PathBuf> {
        anyhow::ensure!(
            queries::valid_knowledge_scope(scope),
            "Invalid memory scope."
        );
        let principal = caller.principal().user_id();
        let mut tx = self.database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let path = if scope == "you" {
            file::path(&self.data_dir, principal)?
        } else if let Some(id) = scope.strip_prefix("bot:") {
            anyhow::ensure!(
                crate::storage::db::queries::bots::by_id_in(&mut tx, principal, id)
                    .await?
                    .is_some(),
                "Memory scope isn't available."
            );
            file::bot_path(&self.data_dir, id)?
        } else {
            let id = scope
                .strip_prefix("project:")
                .ok_or_else(|| anyhow::anyhow!("Invalid memory scope."))?
                .parse()?;
            anyhow::ensure!(
                queries::owns_memory_project_in(&mut tx, principal, id).await?,
                "Memory scope isn't available."
            );
            file::project_path(&self.data_dir, id)
        };
        tx.commit().await?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::test_support;
    use kanto_contracts::memory::{LOCAL_MINILM_DIMENSIONS, LOCAL_MINILM_ID};

    #[tokio::test]
    async fn meaning_search_ranks_only_current_owned_facts_without_a_chat() {
        let fixture = test_support::Fixture::canonical().await;
        crate::storage::db::migrations::canonical::migrate(&fixture.database)
            .await
            .unwrap();
        let caller = test_support::owner_caller(&fixture.database, &fixture.root).await;
        let service = MemoryService::for_settings_caller(&caller).await.unwrap();
        let mut settings = service.settings_snapshot().await.unwrap();
        settings.settings.layers = MemoryLayers::LEARNER;
        settings.settings.embedding_descriptor = Some(LOCAL_MINILM_ID.into());
        service.save_settings_snapshot(settings).await.unwrap();

        test_support::execute(
            &fixture.database,
            r#"insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,kind,content,lifecycle,provenance_json,sources_json)
                values('far',1,'user',0,'owner','T','fact','Obsolete near','active','"fixture"','[]'),
                      ('far',2,'user',0,'owner','T','fact','Current far','active','"fixture"','[]'),
                      ('near',1,'user',0,'owner','T','fact','Current near','active','"fixture"','[]'),
                      ('foreign',1,'user',0,'other','T','fact','Foreign','active','"fixture"','[]')"#,
        ).await.unwrap();

        fn vector(x: f32, y: f32) -> Vec<f32> {
            let mut v = vec![0.0; LOCAL_MINILM_DIMENSIONS];
            v[0] = x;
            v[1] = y;
            v
        }

        for (id, version, x, y) in [
            ("far", 1, 1.0, 0.0),
            ("far", 2, 0.0, 1.0),
            ("near", 1, 0.8, 0.6),
            ("foreign", 1, 1.0, 0.0),
        ] {
            vector_store::upsert(
                service.credential_store,
                &service.data_dir,
                LOCAL_MINILM_ID,
                LOCAL_MINILM_DIMENSIONS,
                id,
                version,
                vector(x, y),
            )
            .unwrap();
        }
        let ranked = service
            .ranked_knowledge_with(
                &caller,
                Some("you"),
                "some query unrelated by keyword",
                |_, _, _, sent| {
                    assert_eq!(sent, "some query unrelated by keyword");
                    Ok(vector(1.0, 0.0))
                },
            )
            .await
            .unwrap();
        let found = ranked
            .iter()
            .map(|(fact, version)| (fact.text.as_str(), *version))
            .collect::<Vec<_>>();
        assert_eq!(found, [("Current near", 1), ("Current far", 2)]);
        assert!(caller
            .resources()
            .shutdown_owned_work(std::time::Duration::from_secs(3))
            .await
            .clean());
    }
}
