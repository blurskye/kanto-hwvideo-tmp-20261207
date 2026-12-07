//! Protected named-secret custody and exact, current-authority consumer gates.
//! Does not replace provider account refresh/token custody or execute consumers.
use crate::{
    credentials::{scrub::Scrubber, CredentialCustody},
    identity::Principal,
    storage::db::{queries::credentials::named as queries, Database, Transaction},
};
use kanto_contracts::secrets::*;

mod spaces;
mod ssh_keys;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Invalid,
    Forbidden,
    Conflict,
    SpaceNameTaken,
    Unavailable,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Secret definition or reference is invalid.",
            Self::Forbidden => "This secret or consumer is not authorized.",
            Self::SpaceNameTaken => "That name is taken.",
            Self::Conflict => "The secret changed. Check your edits before saving.",
            Self::Unavailable => {
                "Couldn't confirm the secret was saved. Reload before trying again."
            }
        })
    }
}
impl std::error::Error for Failure {}
pub(crate) fn query_failure(error: anyhow::Error) -> Failure {
    match error.downcast_ref::<queries::Denied>() {
        Some(queries::Denied::Authority) => Failure::Forbidden,
        Some(queries::Denied::Conflict) => Failure::Conflict,
        None => Failure::Unavailable,
    }
}
/// A bot or project lists at most this many saved secret names.
pub const MAX_LISTED_SECRETS: usize = 32;

#[derive(Clone)]
pub struct NamedSecrets {
    database: Database,
    custody: CredentialCustody,
}
impl NamedSecrets {
    pub fn new(database: Database, custody: CredentialCustody) -> Self {
        Self { database, custody }
    }

    /// Every secret of the principal in any project, for the attention feed.
    pub async fn list_every(
        &self,
        principal: &Principal,
        now: i64,
    ) -> Result<Vec<SecretView>, Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), None, true)
            .await
            .map_err(query_failure)?;
        let records = queries::list_all(&mut tx, principal.user_id(), now)
            .await
            .map_err(query_failure)?;
        tx.commit().await.map_err(query_failure)?;
        Ok(records.into_iter().map(|record| record.view).collect())
    }
    pub async fn list(
        &self,
        principal: &Principal,
        project: Option<&str>,
        after: Option<&str>,
        now: i64,
    ) -> Result<SecretList, Failure> {
        self.list_scope(principal, project, None, None, after, now)
            .await
    }

    pub async fn list_bot(
        &self,
        principal: &Principal,
        bot: &str,
        after: Option<&str>,
        now: i64,
    ) -> Result<SecretList, Failure> {
        validate_id(bot)?;
        self.list_scope(principal, None, Some(bot), None, after, now)
            .await
    }

    /// List the secrets of a single user-created namespace.
    pub async fn list_space_secrets(
        &self,
        principal: &Principal,
        space: &str,
        after: Option<&str>,
        now: i64,
    ) -> Result<SecretList, Failure> {
        validate_id(space)?;
        self.list_scope(principal, None, None, Some(space), after, now)
            .await
    }

    async fn list_scope(
        &self,
        principal: &Principal,
        project: Option<&str>,
        bot: Option<&str>,
        space: Option<&str>,
        after: Option<&str>,
        now: i64,
    ) -> Result<SecretList, Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), project, true)
            .await
            .map_err(query_failure)?;
        authorize_secret_owner(&mut tx, principal.user_id(), bot).await?;
        if let Some(space) = space {
            queries::spaces::require(&mut tx, principal.user_id(), space)
                .await
                .map_err(query_failure)?;
        }
        let (records, next_after) = queries::list(
            &mut tx,
            principal.user_id(),
            project,
            bot,
            space,
            after.unwrap_or(""),
            now,
        )
        .await
        .map_err(query_failure)?;
        tx.commit().await.map_err(query_failure)?;
        let items = records.into_iter().map(|record| record.view).collect();
        Ok(SecretList { items, next_after })
    }
    /// Read current metadata even if the secret moved to another owned project.
    pub async fn load(
        &self,
        principal: &Principal,
        id: &str,
        now: i64,
    ) -> Result<Option<SecretView>, Failure> {
        validate_id(id)?;
        let _guard = self.custody.operations().lock().await;
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), None, true)
            .await
            .map_err(query_failure)?;
        let record = queries::record(&mut tx, principal.user_id(), id, now)
            .await
            .map_err(query_failure)?;
        let Some(record) = record.filter(|record| !record.deleted) else {
            return Ok(None);
        };
        queries::authorize(
            &mut tx,
            principal.user_id(),
            record.view.definition.owner.project_id(),
            true,
        )
        .await
        .map_err(query_failure)?;
        tx.commit().await.map_err(query_failure)?;
        Ok(self.with_custody_state(vec![record]).await?.pop())
    }
    /// A configured secret whose value is gone from custody reads as unavailable.
    async fn with_custody_state(
        &self,
        records: Vec<queries::Record>,
    ) -> Result<Vec<SecretView>, Failure> {
        let custody = self.custody.clone();
        let keys: BTreeSet<_> = tokio::task::spawn_blocking(move || custody.credential_keys())
            .await
            .map_err(|_| Failure::Unavailable)?
            .map_err(|_| Failure::Unavailable)?
            .into_iter()
            .collect();
        let mut items = Vec::with_capacity(records.len());
        for mut record in records {
            if record.view.state == SecretState::Configured {
                let present =
                    keys.contains(record.value_key.as_deref().ok_or(Failure::Unavailable)?);
                if !present {
                    record.view.state = SecretState::Unavailable;
                }
            }
            items.push(record.view);
        }
        Ok(items)
    }
    pub async fn save(
        &self,
        principal: &Principal,
        request: SaveSecretRequest,
        now: i64,
    ) -> Result<SecretView, Failure> {
        self.save_inner(principal, request, now, false)
            .await?
            .ok_or(Failure::Conflict)
    }

    async fn save_inner(
        &self,
        principal: &Principal,
        mut request: SaveSecretRequest,
        now: i64,
        skip_existing_machine_name: bool,
    ) -> Result<Option<SecretView>, Failure> {
        validate_id(&request.id)?;
        validate_definition(&request.definition, now)?;
        if request.expected_revision.is_some_and(|v| v <= 0) {
            return Err(Failure::Invalid);
        }
        let plaintext = request
            .replacement
            .as_ref()
            .map(SecretInput::expose_for_write)
            .filter(|s| !s.is_empty());
        if plaintext.is_some_and(|s| s.len() > 64 * 1024 || s.contains('\0')) {
            return Err(Failure::Invalid);
        }
        let _guard = self.custody.operations().lock().await;
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        queries::authorize(
            &mut tx,
            principal.user_id(),
            request.definition.owner.project_id(),
            true,
        )
        .await
        .map_err(query_failure)?;
        authorize_secret_owner(
            &mut tx,
            principal.user_id(),
            request.definition.owner.bot_id(),
        )
        .await?;
        if skip_existing_machine_name
            && queries::personal_name_exists(&mut tx, principal.user_id(), &request.definition.name)
                .await
                .map_err(query_failure)?
        {
            return Ok(None);
        }
        if let SecretOwner::Space { id } = &request.definition.owner {
            queries::spaces::require(&mut tx, principal.user_id(), id)
                .await
                .map_err(query_failure)?;
        }
        let existing = queries::record(&mut tx, principal.user_id(), &request.id, now)
            .await
            .map_err(query_failure)?;
        match (&existing, request.expected_revision) {
            (None, None) => {}
            (Some(record), Some(rev))
                if record.view.reference.revision == rev && !record.deleted =>
            {
                queries::authorize(
                    &mut tx,
                    principal.user_id(),
                    record.view.definition.owner.project_id(),
                    true,
                )
                .await
                .map_err(query_failure)?;
            }
            _ => return Err(Failure::Conflict),
        }
        if let Some(record) = &existing {
            if record.view.definition.owner.bot_id().is_some()
                && record.view.definition.owner != request.definition.owner
            {
                return Err(Failure::Invalid);
            }
            if request.definition.owner != SecretOwner::You
                && queries::has_project_grants(&mut tx, &request.id)
                    .await
                    .map_err(query_failure)?
            {
                return Err(Failure::Conflict);
            }
        }
        if matches!(request.definition.owner, SecretOwner::Space { .. })
            && request
                .definition
                .consumers
                .iter()
                .any(|consumer| *consumer != SecretConsumer::shell())
        {
            return Err(Failure::Invalid);
        }
        if request.definition.owner.bot_id().is_some() {
            validate_bot_mcp_grants(&mut tx, principal.user_id(), &request.definition).await?;
        }
        if request.definition.metadata.is_none() {
            request.definition.metadata = existing
                .as_ref()
                .and_then(|record| record.view.definition.metadata.clone());
        }
        if request.expected_revision == Some(i64::MAX) {
            return Err(Failure::Conflict);
        }
        let previous_key = existing
            .as_ref()
            .filter(|record| !record.revoked)
            .and_then(|record| record.value_key.as_deref());
        let key = if let Some(plaintext) = plaintext {
            let key = format!("named.{}", uuid::Uuid::new_v4().simple());
            queries::insert_value(&mut tx, &key, plaintext)
                .await
                .map_err(query_failure)?;
            key
        } else {
            previous_key.ok_or(Failure::Invalid)?.to_owned()
        };
        let action = if existing.is_none() {
            SecretAuditAction::Created
        } else if plaintext.is_some() {
            SecretAuditAction::Replaced
        } else {
            SecretAuditAction::MetadataChanged
        };
        let view = queries::save(
            &mut tx,
            principal.user_id(),
            &request.id,
            request.expected_revision,
            &request.definition,
            &key,
            action,
            now,
        )
        .await
        .map_err(query_failure)?;
        if let Some(previous) = previous_key.filter(|previous| *previous != key.as_str()) {
            queries::remove_unused_value(&mut tx, previous)
                .await
                .map_err(query_failure)?;
        }
        tx.commit().await.map_err(query_failure)?;
        Ok(Some(view))
    }
    pub async fn set_project_grant(
        caller: &crate::identity::caller::AuthenticatedCaller,
        request: SetProjectSecretGrant,
    ) -> Result<SetProjectSecretGrant, Failure> {
        validate_reference(&request.reference)?;
        if request.project.project_id <= 0
            || request.project.directory_id.is_empty()
            || request.project.directory_id.len() > 128
        {
            return Err(Failure::Invalid);
        }
        let r = caller.resources();
        let _guard = r.credentials.operations().lock().await;
        let mut tx = r
            .store
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|_| Failure::Forbidden)?;
        let principal = caller.principal().user_id();
        queries::authorize(&mut tx, principal, None, true)
            .await
            .map_err(query_failure)?;
        if !crate::storage::db::queries::projects::visible_workspace_in(
            &mut tx,
            principal,
            Some(&request.project.directory_id),
            None,
        )
        .await
        .map_err(query_failure)?
        .is_some_and(|(directory, _, _)| directory.record_id == Some(request.project.project_id))
        {
            return Err(Failure::Forbidden);
        }
        let now =
            i64::try_from(crate::storage::unix_timestamp().map_err(|_| Failure::Unavailable)?)
                .map_err(|_| Failure::Unavailable)?;
        let record = queries::record(&mut tx, principal, &request.reference.id, now)
            .await
            .map_err(query_failure)?
            .ok_or(Failure::Forbidden)?;
        if record.deleted
            || record.view.definition.owner != SecretOwner::You
            || (request.granted && record.view.state != SecretState::Configured)
        {
            return Err(Failure::Forbidden);
        }
        if record.view.reference != request.reference {
            return Err(Failure::Conflict);
        }
        if queries::set_project_grant(&mut tx, principal, &request)
            .await
            .map_err(query_failure)?
        {
            let action = if request.granted {
                SecretAuditAction::ProjectGranted
            } else {
                SecretAuditAction::ProjectGrantRemoved
            };
            queries::audit(&mut tx, principal, &request.reference, action, None, now)
                .await
                .map_err(query_failure)?;
        }
        tx.commit().await.map_err(query_failure)?;
        Ok(request)
    }

    /// Store a new imported MCP secret as part of the server settings transaction.
    pub(crate) async fn import_value(
        tx: &mut Transaction<'_>,
        principal: &str,
        base: &str,
        consumer: SecretConsumer,
        input: SecretInput,
        now: i64,
    ) -> Result<SecretRef, Failure> {
        let value = input.expose_for_write();
        if value.is_empty() || value.len() > 64 * 1024 || value.contains('\0') {
            return Err(Failure::Invalid);
        }
        let mut name = base.to_owned();
        let mut suffix = 2u32;
        while queries::personal_name_exists(tx, principal, &name)
            .await
            .map_err(query_failure)?
        {
            name = format!("{base}_{suffix}");
            suffix = suffix.checked_add(1).ok_or(Failure::Conflict)?;
        }
        let definition = SecretDefinition {
            owner: kanto_contracts::secrets::SecretOwner::You,
            metadata: None,
            name,
            consumers: vec![consumer],
            expires_at: None,
        };
        validate_definition(&definition, now)?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let key = format!("named.{id}");
        queries::insert_value(tx, &key, value)
            .await
            .map_err(query_failure)?;
        let view = queries::save(
            tx,
            principal,
            &id,
            None,
            &definition,
            &key,
            SecretAuditAction::Created,
            now,
        )
        .await
        .map_err(query_failure)?;
        Ok(view.reference)
    }

    pub async fn revoke(
        &self,
        principal: &Principal,
        reference: &SecretRef,
        now: i64,
    ) -> Result<SecretView, Failure> {
        self.retire(principal, reference, false, now).await
    }
    pub async fn delete(
        &self,
        principal: &Principal,
        reference: &SecretRef,
        now: i64,
    ) -> Result<SecretView, Failure> {
        self.retire(principal, reference, true, now).await
    }
    async fn retire(
        &self,
        principal: &Principal,
        reference: &SecretRef,
        delete: bool,
        now: i64,
    ) -> Result<SecretView, Failure> {
        validate_reference(reference)?;
        let _guard = self.custody.operations().lock().await;
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), None, true)
            .await
            .map_err(query_failure)?;
        let record = queries::record(&mut tx, principal.user_id(), &reference.id, now)
            .await
            .map_err(query_failure)?
            .ok_or(Failure::Forbidden)?;
        queries::authorize(
            &mut tx,
            principal.user_id(),
            record.view.definition.owner.project_id(),
            true,
        )
        .await
        .map_err(query_failure)?;
        let view = queries::retire(&mut tx, principal.user_id(), reference, delete, now)
            .await
            .map_err(query_failure)?;
        if let Some(key) = record.value_key.as_deref() {
            queries::remove_unused_value(&mut tx, key)
                .await
                .map_err(query_failure)?;
        }
        tx.commit().await.map_err(query_failure)?;
        Ok(view)
    }
    pub async fn audit(
        &self,
        principal: &Principal,
        id: &str,
        before: Option<i64>,
    ) -> Result<SecretAuditPage, Failure> {
        validate_id(id)?;
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), None, true)
            .await
            .map_err(query_failure)?;
        // Tombstones remain owner-only and retain their safe audit.
        let record = queries::record(&mut tx, principal.user_id(), id, 0)
            .await
            .map_err(query_failure)?
            .ok_or(Failure::Forbidden)?;
        queries::authorize(
            &mut tx,
            principal.user_id(),
            record.view.definition.owner.project_id(),
            true,
        )
        .await
        .map_err(query_failure)?;
        queries::audit_page(&mut tx, principal.user_id(), id, before.unwrap_or(i64::MAX))
            .await
            .map_err(query_failure)
    }
    /// Backend-only consumer boundary. The execution owner establishes the
    /// current principal/project/consumer from admitted work, not wire grants,
    /// and checks cancellation/effect permissions immediately before calling.
    pub async fn resolve_for_consumer(
        &self,
        principal: &str,
        project: Option<&str>,
        reference: &SecretRef,
        consumer: &SecretConsumer,
        now: i64,
    ) -> Result<ResolvedSecret, Failure> {
        validate_reference(reference)?;
        validate_consumer(consumer)?;
        if now < 0 {
            return Err(Failure::Invalid);
        }
        let _guard = self.custody.operations().lock().await;
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        queries::authorize(&mut tx, principal, project, false)
            .await
            .map_err(query_failure)?;
        let value = self
            .resolve_in_transaction(&mut tx, principal, project, None, reference, consumer, now)
            .await?;
        tx.commit().await.map_err(query_failure)?;
        Ok(value)
    }
    /// MCP's metadata-only final dispatch check. Does not acquire credential
    /// custody: the caller may already hold its rotation lock.
    pub async fn authorize_environment(
        &self,
        principal: &str,
        project: Option<&str>,
        kind: SecretConsumerKind,
        id: &str,
        bindings: &[(String, SecretRef)],
        now: i64,
    ) -> Result<(), Failure> {
        self.authorize_environment_for(principal, project, None, kind, id, bindings, now)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn authorize_environment_for(
        &self,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        kind: SecretConsumerKind,
        id: &str,
        bindings: &[(String, SecretRef)],
        now: i64,
    ) -> Result<(), Failure> {
        if bindings.len() > 32
            || !matches!(
                kind,
                SecretConsumerKind::ToolEnvironment
                    | SecretConsumerKind::HookEnvironment
                    | SecretConsumerKind::McpEnvironment
            )
        {
            return Err(Failure::Invalid);
        }
        let mut seen = BTreeSet::new();
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal, project, false)
            .await
            .map_err(query_failure)?;
        authorize_bot(&mut tx, principal, bot).await?;
        for (slot, reference) in bindings {
            let consumer = SecretConsumer {
                kind,
                id: id.into(),
                slot: slot.clone(),
            };
            validate_consumer(&consumer)?;
            validate_reference(reference)?;
            if !seen.insert(slot) || now < 0 {
                return Err(Failure::Invalid);
            }
            self.current_record(&mut tx, principal, project, bot, reference, &consumer, now)
                .await?;
        }
        Ok(())
    }
    async fn current_record(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        reference: &SecretRef,
        consumer: &SecretConsumer,
        now: i64,
    ) -> Result<queries::Record, Failure> {
        // Callers may have queued behind credential or database work. Entry time
        // cannot authorize disclosure after a secret's expiration.
        let now = now.max(
            i64::try_from(crate::storage::unix_timestamp().map_err(|_| Failure::Unavailable)?)
                .map_err(|_| Failure::Unavailable)?,
        );
        let record = queries::record(tx, principal, &reference.id, now)
            .await
            .map_err(query_failure)?
            .ok_or(Failure::Forbidden)?;
        if record.view.reference != *reference {
            return Err(Failure::Conflict);
        }
        if record.revoked
            || record.deleted
            || record.view.state == SecretState::Expired
            || record.value_key.is_none()
            || record.view.definition.metadata == Some(SecretMetadata::Ssh)
            || !record.view.definition.consumers.contains(consumer)
        {
            return Err(Failure::Forbidden);
        }
        if let Some(bot) = bot {
            if consumer.kind != SecretConsumerKind::McpEnvironment
                || !bot_records(tx, principal, bot, now)
                    .await
                    .map_err(query_failure)?
                    .iter()
                    .any(|candidate| &candidate.view.reference == reference)
            {
                return Err(Failure::Forbidden);
            }
        } else {
            let owner = &record.view.definition.owner;
            if matches!(owner, SecretOwner::Bot { .. } | SecretOwner::Space { .. })
                || owner.project_id().is_some_and(|id| Some(id) != project)
            {
                return Err(Failure::Forbidden);
            }
        }
        queries::authorize(
            tx,
            principal,
            record.view.definition.owner.project_id(),
            false,
        )
        .await
        .map_err(query_failure)?;
        Ok(record)
    }
    async fn resolve_in_transaction(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        reference: &SecretRef,
        consumer: &SecretConsumer,
        now: i64,
    ) -> Result<ResolvedSecret, Failure> {
        let record = self
            .current_record(tx, principal, project, bot, reference, consumer, now)
            .await?;
        let value = queries::value(tx, record.value_key.as_deref().ok_or(Failure::Unavailable)?)
            .await
            .map_err(query_failure)?
            .ok_or(Failure::Unavailable)?;
        // This is a resolution audit, never a claim that a tool/send succeeded.
        queries::audit(
            tx,
            principal,
            reference,
            SecretAuditAction::Resolved,
            Some(consumer),
            now,
        )
        .await
        .map_err(query_failure)?;
        Ok(ResolvedSecret(
            self.database
                .pinned_secrets
                .pin(&record.view.definition.name, value),
        ))
    }
    pub async fn resolve_environment(
        &self,
        principal: &str,
        project: Option<&str>,
        kind: SecretConsumerKind,
        id: &str,
        bindings: &[(String, SecretRef)],
        now: i64,
    ) -> Result<SecretEnvironment, Failure> {
        self.resolve_environment_for(principal, project, None, kind, id, bindings, now)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn resolve_environment_for(
        &self,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        kind: SecretConsumerKind,
        id: &str,
        bindings: &[(String, SecretRef)],
        now: i64,
    ) -> Result<SecretEnvironment, Failure> {
        if !matches!(
            kind,
            SecretConsumerKind::ToolEnvironment
                | SecretConsumerKind::HookEnvironment
                | SecretConsumerKind::McpEnvironment
        ) || bindings.len() > 32
        {
            return Err(Failure::Invalid);
        }
        let mut names = BTreeSet::new();
        for (name, reference) in bindings {
            if !valid_environment_slot(name) || !names.insert(name) {
                return Err(Failure::Invalid);
            }
            validate_reference(reference)?;
            validate_consumer(&SecretConsumer {
                kind,
                id: id.into(),
                slot: name.clone(),
            })?;
        }
        let _guard = self.custody.operations().lock().await;
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        queries::authorize(&mut tx, principal, project, false)
            .await
            .map_err(query_failure)?;
        authorize_bot(&mut tx, principal, bot).await?;
        let mut values = Vec::new();
        for (name, reference) in bindings {
            let consumer = SecretConsumer {
                kind,
                id: id.into(),
                slot: name.clone(),
            };
            values.push((
                name.clone(),
                self.resolve_in_transaction(
                    &mut tx, principal, project, bot, reference, &consumer, now,
                )
                .await?,
            ));
        }
        tx.commit().await.map_err(query_failure)?;
        Ok(SecretEnvironment(values))
    }
    /// Overlay only slots already declared for this local server. A settings
    /// probe or a non-bot run never calls this path.
    pub(crate) async fn bot_mcp_bindings(
        &self,
        principal: &str,
        bot: &str,
        server: &str,
        base: &[(String, SecretRef)],
        now: i64,
    ) -> anyhow::Result<Vec<(String, SecretRef)>> {
        let mut tx = self.database.transaction().await?;
        authorize_bot(&mut tx, principal, Some(bot)).await?;
        let records = queries::bot_mcp_records(&mut tx, principal, bot, server, now).await?;
        anyhow::ensure!(records.len() <= 32, "Too many bot MCP secret grants.");
        let mut overrides = BTreeMap::new();
        for record in records {
            for grant in &record.view.definition.consumers {
                if grant.kind != SecretConsumerKind::McpEnvironment
                    || grant.id != server
                    || !base.iter().any(|(slot, _)| slot == &grant.slot)
                {
                    continue;
                }
                anyhow::ensure!(
                    overrides
                        .insert(
                            grant.slot.as_str().to_owned(),
                            record.view.reference.clone()
                        )
                        .is_none(),
                    "Multiple bot secrets are granted to the same MCP slot."
                );
            }
        }
        Ok(base
            .iter()
            .map(|(slot, reference)| {
                (
                    slot.clone(),
                    overrides.remove(slot).unwrap_or_else(|| reference.clone()),
                )
            })
            .collect())
    }

    /// Resolves explicitly granted shell secrets. The run's optional name list
    /// further restricts the grant. Each use is audited.
    pub async fn command_environment(
        &self,
        principal: &str,
        project: Option<&str>,
        names: &[String],
        allowed: Option<&[String]>,
    ) -> anyhow::Result<SecretEnvironment> {
        self.command_environment_for_bot(principal, project, None, names, allowed)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn command_environment_for(
        &self,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        names: &[String],
        allowed: Option<&[String]>,
    ) -> anyhow::Result<SecretEnvironment> {
        self.command_environment_for_bot(principal, project, bot, names, allowed)
            .await
    }

    pub(crate) async fn command_environment_for_bot(
        &self,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        names: &[String],
        allowed: Option<&[String]>,
    ) -> anyhow::Result<SecretEnvironment> {
        let _guard = self.custody.operations().lock().await;
        let mut tx = self.database.write_transaction().await?;
        // Read after both waits: neither an expired value nor a removed grant
        // can authorize a use just because it was valid before asking.
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        let available = Box::pin(ShellSecrets::load(
            &mut tx, principal, project, bot, allowed, now,
        ))
        .await?;
        let consumer = SecretConsumer::shell();
        let mut values = Vec::with_capacity(names.len());
        for name in names {
            let record = available.select(name)?;
            let key = record.value_key.as_deref().ok_or(Failure::Unavailable)?;
            let value = queries::value(&mut tx, key).await?.ok_or_else(|| {
                anyhow::anyhow!("The saved secret {name} can't be read. Save it again in Secrets.")
            })?;
            let use_slot = SecretConsumer {
                slot: name.clone(),
                ..consumer.clone()
            };
            queries::audit(
                &mut tx,
                principal,
                &record.view.reference,
                SecretAuditAction::Resolved,
                Some(&use_slot),
                now,
            )
            .await?;
            values.push((
                name.clone(),
                ResolvedSecret(self.database.pinned_secrets.pin(name, value)),
            ));
        }
        tx.commit().await?;
        Ok(SecretEnvironment(values))
    }

    /// Safe discovery for BotContext. This includes SSH and integration
    /// credentials, rather than only names eligible for command environment slots.
    pub(crate) async fn bot_secret_names(
        &self,
        principal: &str,
        bot: &str,
    ) -> anyhow::Result<Vec<String>> {
        let mut tx = self.database.transaction().await?;
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        let names: BTreeSet<_> = bot_records(&mut tx, principal, bot, now)
            .await?
            .into_iter()
            .filter(|record| record.view.state == SecretState::Configured)
            .map(|record| record.view.definition.name)
            .collect();
        tx.commit().await?;
        Ok(names.into_iter().collect())
    }

    /// Names a run can use right now, for `secret_list`. Names only, never values.
    pub async fn usable_names(
        &self,
        principal: &str,
        project: Option<&str>,
        allowed: Option<&[String]>,
        now: i64,
    ) -> anyhow::Result<Vec<String>> {
        self.usable_names_for(principal, project, None, allowed, now)
            .await
    }

    pub(crate) async fn usable_names_for(
        &self,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        allowed: Option<&[String]>,
        now: i64,
    ) -> anyhow::Result<Vec<String>> {
        let mut tx = self.database.transaction().await?;
        let now = now.max(i64::try_from(crate::storage::unix_timestamp()?)?);
        let available = Box::pin(ShellSecrets::load(
            &mut tx, principal, project, bot, allowed, now,
        ))
        .await?;
        tx.commit().await?;
        Ok(available.names())
    }
}

/// Only current grants matter. Run snapshots can advertise names, never grant custody.
async fn bot_records(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
    now: i64,
) -> anyhow::Result<Vec<queries::Record>> {
    let bot = crate::storage::db::queries::bots::by_id_in(tx, principal, bot)
        .await?
        .ok_or(Failure::Forbidden)?;
    let rows = bot
        .projects
        .rows
        .iter()
        .map(|row| row.project_id.as_str())
        .collect::<Vec<_>>();
    let ids = bot
        .secrets
        .iter()
        .map(|grant| grant.id.as_str())
        .collect::<Vec<_>>();
    queries::bot_usable_records(
        tx,
        principal,
        &bot.id,
        &rows,
        bot.projects.any_project,
        &ids,
        now,
    )
    .await
}

#[cfg(unix)]
impl NamedSecrets {
    /// Keep custody and authority valid throughout the signing operation;
    /// neither the raw key nor the resolved-key list escapes this boundary.
    pub(crate) async fn with_ssh_keys<T>(
        &self,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        run: &str,
        use_keys: impl FnOnce(Vec<(&str, &str)>) -> T,
    ) -> anyhow::Result<T> {
        use crate::storage::db::queries::runs::{lifecycle, original_authority};

        let _guard = self.custody.operations().lock().await;
        let mut tx = self.database.write_transaction().await?;
        original_authority::require_current_local_in(&mut tx, run).await?;
        anyhow::ensure!(lifecycle::running_in(&mut tx, run).await?, "Run stopped.");
        queries::authorize(&mut tx, principal, project, false).await?;
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        let records = match bot {
            Some(bot) => bot_records(&mut tx, principal, bot, now).await?,
            None => {
                queries::shell_records(&mut tx, principal, None, None, &[], None, false, now)
                    .await?
            }
        };
        let mut keys = Vec::new();
        for record in records {
            if record.view.state != SecretState::Configured
                || record.view.definition.metadata != Some(SecretMetadata::Ssh)
            {
                continue;
            }
            if let Some(key) = record.value_key.as_deref() {
                if let Some(value) = queries::value(&mut tx, key).await? {
                    keys.push((record.view.definition.name, zeroize::Zeroizing::new(value)));
                }
            }
        }
        let result = use_keys(
            keys.iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect(),
        );
        tx.commit().await?;
        Ok(result)
    }
}

struct ShellSecrets<'a> {
    records: BTreeMap<String, Vec<queries::Record>>,
    project_spaces: Vec<String>,
    allowed: Option<&'a [String]>,
}

impl<'a> ShellSecrets<'a> {
    async fn load(
        tx: &mut Transaction<'_>,
        principal: &str,
        project: Option<&str>,
        bot: Option<&str>,
        allowed: Option<&'a [String]>,
        now: i64,
    ) -> anyhow::Result<Self> {
        queries::authorize(tx, principal, project, false).await?;
        let (records, project_spaces) = if let Some(id) = bot {
            (bot_records(tx, principal, id, now).await?, Vec::new())
        } else {
            let spaces = queries::spaces::project_grants(tx, principal, project).await?;
            let space_ids = spaces.iter().map(String::as_str).collect::<Vec<_>>();
            let records = queries::shell_records(
                tx,
                principal,
                project,
                None,
                &space_ids,
                allowed,
                project.is_some() && allowed.is_some(),
                now,
            )
            .await?;
            (records, spaces)
        };
        let mut by_name = BTreeMap::<String, Vec<_>>::new();
        for record in records {
            by_name
                .entry(record.view.definition.name.clone())
                .or_default()
                .push(record);
        }
        Ok(Self {
            records: by_name,
            project_spaces,
            allowed,
        })
    }

    fn rank(&self, record: &queries::Record) -> (u8, usize) {
        match &record.view.definition.owner {
            SecretOwner::Bot { .. } => (0, 0),
            SecretOwner::Project { .. } => (1, 0),
            SecretOwner::Space { id } => {
                let index = self.project_spaces.iter().position(|space| space == id);
                (2, index.unwrap_or(usize::MAX))
            }
            SecretOwner::You => (3, 0),
        }
    }

    fn select(&self, name: &str) -> anyhow::Result<&queries::Record> {
        let Some(records) = self.records.get(name) else {
            if self
                .allowed
                .is_some_and(|allowed| !allowed.iter().any(|saved| saved == name))
            {
                anyhow::bail!(
                    "This chat can't use the secret {name}. Add it in the project or bot settings."
                );
            }
            anyhow::bail!("There's no saved secret named {name}. Add it in Secrets.");
        };
        let first = records
            .iter()
            .min_by_key(|record| self.rank(record))
            .expect("record groups are nonempty");
        let rank = self.rank(first);
        let shell = SecretConsumer::shell();
        let mut usable = records
            .iter()
            .filter(|record| self.rank(record) == rank && shell_eligible(record, &shell));
        let selected = usable.next().ok_or_else(|| {
            anyhow::anyhow!("The saved secret {name} can't be used right now. Check it in Secrets.")
        })?;
        anyhow::ensure!(
            usable.next().is_none(),
            "More than one saved secret is named {name}. Rename one in Secrets."
        );
        Ok(selected)
    }

    fn names(&self) -> Vec<String> {
        self.records
            .keys()
            .filter(|name| self.select(name).is_ok())
            .cloned()
            .collect()
    }
}

// Only management can address a draft owner. All effect lookups still require a
// saved bot of this principal, and records always stay scoped to this principal.
async fn authorize_secret_owner(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: Option<&str>,
) -> Result<(), Failure> {
    use crate::storage::db::queries::bots;
    if let Some(id) = bot {
        if crate::bots::valid_new_id(id) && !bots::exists_in(tx, id).await.map_err(query_failure)? {
            return Ok(());
        }
    }
    authorize_bot(tx, principal, bot).await
}

async fn authorize_bot(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: Option<&str>,
) -> Result<(), Failure> {
    if let Some(bot) = bot {
        if !crate::storage::db::queries::bots::owned_in(tx, principal, bot)
            .await
            .map_err(query_failure)?
        {
            return Err(Failure::Forbidden);
        }
    }
    Ok(())
}

async fn validate_bot_mcp_grants(
    tx: &mut Transaction<'_>,
    principal: &str,
    definition: &SecretDefinition,
) -> Result<(), Failure> {
    use kanto_contracts::mcp_settings::McpTransport;
    let shell = SecretConsumer::shell();
    for consumer in &definition.consumers {
        if *consumer == shell {
            continue;
        }
        if consumer.kind != SecretConsumerKind::McpEnvironment {
            return Err(Failure::Invalid);
        }
        let server = crate::storage::db::queries::mcp_settings::load(tx, principal, &consumer.id)
            .await
            .map_err(query_failure)?
            .ok_or(Failure::Forbidden)?;
        match &server.definition.transport {
            McpTransport::Stdio { environment, .. }
                if environment
                    .iter()
                    .any(|binding| binding.name == consumer.slot) => {}
            _ => return Err(Failure::Forbidden),
        }
    }
    Ok(())
}

fn shell_eligible(record: &queries::Record, consumer: &SecretConsumer) -> bool {
    record.view.state == SecretState::Configured
        && record.view.definition.metadata != Some(SecretMetadata::Ssh)
        && valid_command_environment_slot(&record.view.definition.name)
        && record.view.definition.consumers.contains(consumer)
}

pub struct ResolvedSecret(Arc<str>);
impl ResolvedSecret {
    pub fn expose(&self) -> &str {
        &self.0
    }
    /// Defensive exact-value redaction. It does not prove confinement or prevent
    /// a hostile consumer from encoding/exfiltrating a credential.
    pub fn redact_output(&self, output: &str) -> String {
        Scrubber::for_consumer([("", self.expose())]).redact_output(output)
    }
}
impl std::fmt::Debug for ResolvedSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ResolvedSecret([REDACTED])")
    }
}
/// Backend-only, per-consumer allowlist. Never serialize, log or pass to models.
pub struct SecretEnvironment(Vec<(String, ResolvedSecret)>);
impl SecretEnvironment {
    /// Safe slot names only, for the execution owner's additional restrictions.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(name, _)| name.as_str())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// The execution owner must NEVER Debug/log the populated Command or its
    /// environment. Existing process supervision/cancellation remains authoritative.
    pub fn apply_to(&self, command: &mut tokio::process::Command) {
        for (name, value) in &self.0 {
            command.env(name, value.expose());
        }
    }
    pub fn values(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.expose()))
    }
    pub fn redact_output(&self, output: &str) -> String {
        self.scrubber().redact_output(output)
    }

    pub(crate) fn scrubber(&self) -> Scrubber {
        Scrubber::for_consumer(self.values())
    }

    #[cfg(test)]
    pub(crate) fn redact_json(
        &self,
        value: &mut serde_json::Value,
    ) -> Result<(), crate::credentials::scrub::RedactionCollision> {
        let scrubber = self.scrubber();
        crate::credentials::scrub::redact_json_strings(value, &|text| scrubber.redact_output(text))
    }

    #[cfg(test)]
    pub(crate) fn for_tests(values: &[(&str, &str)]) -> Self {
        Self(
            values
                .iter()
                .map(|(name, value)| ((*name).to_owned(), ResolvedSecret((*value).into())))
                .collect(),
        )
    }
}

impl std::fmt::Debug for SecretEnvironment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretEnvironment([REDACTED])")
    }
}
/// Trims and checks a bot or project list of saved secret names, dropping repeats.
/// Each name is also the environment variable a command receives.
pub fn normalize_secret_names(names: &[String]) -> anyhow::Result<Vec<String>> {
    anyhow::ensure!(
        names.len() <= MAX_LISTED_SECRETS,
        "Choose at most {} saved secrets.",
        MAX_LISTED_SECRETS
    );
    let mut normalized: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let name = name.trim();
        anyhow::ensure!(
            valid_environment_slot(name),
            "\"{}\" isn't a valid secret name. Use capital letters, numbers and underscores, like GITHUB_TOKEN.",
            name
        );
        if !normalized.iter().any(|known| known == name) {
            normalized.push(name.to_owned());
        }
    }
    Ok(normalized)
}
pub fn validate_reference(reference: &SecretRef) -> Result<(), Failure> {
    validate_id(&reference.id)?;
    if reference.revision <= 0 {
        Err(Failure::Invalid)
    } else {
        Ok(())
    }
}
fn validate_id(id: &str) -> Result<(), Failure> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Err(Failure::Invalid)
    } else {
        Ok(())
    }
}
// Maximum Unix timestamp, in seconds, supported by the phone's DateTime.
const MAX_EXPIRY: i64 = 8_640_000_000_000;

fn validate_definition(definition: &SecretDefinition, now: i64) -> Result<(), Failure> {
    if now < 0
        || definition.name.trim().is_empty()
        || definition.name.len() > 256
        || definition.name.chars().any(char::is_control)
        || !definition.has_valid_shell_name()
        || definition.consumers.len() > 32
        || definition
            .expires_at
            .is_some_and(|t| t <= now || t > MAX_EXPIRY)
    {
        return Err(Failure::Invalid);
    }
    match &definition.owner {
        SecretOwner::Space { id } | SecretOwner::Project { id } | SecretOwner::Bot { id } => {
            validate_id(id)?
        }
        SecretOwner::You => {}
    }
    if definition
        .metadata
        .as_ref()
        .is_some_and(|kind| !kind.is_valid())
    {
        return Err(Failure::Invalid);
    }
    let mut seen = BTreeSet::new();
    for consumer in &definition.consumers {
        validate_consumer(consumer)?;
        if !seen.insert(consumer) {
            return Err(Failure::Invalid);
        }
    }
    Ok(())
}
fn validate_consumer(consumer: &SecretConsumer) -> Result<(), Failure> {
    match consumer.kind {
        SecretConsumerKind::McpEnvironment => {
            if !crate::policy::settings::safe_id(&consumer.id) {
                return Err(Failure::Invalid);
            }
        }
        SecretConsumerKind::ProxyPassword => {
            if !crate::configuration::network::valid_network_id(&consumer.id) {
                return Err(Failure::Invalid);
            }
        }
        _ => validate_id(&consumer.id)?,
    }
    if matches!(
        consumer.kind,
        SecretConsumerKind::ToolEnvironment
            | SecretConsumerKind::HookEnvironment
            | SecretConsumerKind::McpEnvironment
    ) {
        if !valid_environment_slot(&consumer.slot) {
            return Err(Failure::Invalid);
        }
    } else if consumer.slot.is_empty()
        || consumer.slot.len() > 64
        || !consumer
            .slot
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || (consumer.kind == SecretConsumerKind::ProxyPassword && consumer.slot != "password")
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
