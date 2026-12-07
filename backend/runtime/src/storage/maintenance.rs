//! Canonical data maintenance. SQLite cache effects and portable imports are
//! atomic; files are measured, never deleted or hot-copied by Settings.
use crate::configuration::service::import_profiles;
use crate::identity::Principal;
use crate::storage::db::{queries::data_maintenance as q, Database, Transaction};
use kanto_contracts::data_maintenance::*;
use std::path::PathBuf;

pub mod backup;
pub(crate) mod import_plan;
mod measurements;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Forbidden,
    Conflict,
    Expired,
    Invalid,
    Bounds,
    Busy,
    ActiveWork,
    Cancelled,
    Verification,
    AgentLimit,
    ConfigurationSize,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Forbidden=>"Maintenance requires current permission on this machine and scope.",
            Self::Conflict=>"The saved preview or configuration changed. Preview again; retained edits were not applied.",
            Self::Expired=>"This preview expired. Preview again before applying.",
            Self::Invalid=>"Maintenance input is invalid or unsupported.",
            Self::Bounds=>"This selection exceeds the bounded transfer limit. Choose a smaller scope.",
            Self::Busy=>"There are too many retained previews; wait for expiry or cancel an unused preview.",
            Self::ActiveWork=>"Active work is preserved. Cleanup is unavailable until work has settled.",
            Self::Cancelled=>"This maintenance preview was cancelled; no effect was applied.",
            Self::Verification=>"Verification failed. No import was committed.",
            Self::AgentLimit=>"This machine can keep at most 128 agent profiles.",
            Self::ConfigurationSize=>"These agents would make the settings exceed 1 MiB.",
        })
    }
}
impl std::error::Error for Failure {}
/// Verified transport continuation, distinct from public JSON and principal
/// grants. Runtime rechecks it under the writer boundary immediately before
/// accepted intent/effects. HTTP and paired Iroh use the existing auth owner.
pub trait MaintenanceAuthority: Send + Sync {
    fn revalidate(&self) -> impl std::future::Future<Output = anyhow::Result<()>> + Send;
}
#[derive(Clone)]
pub struct MaintenanceRoots {
    pub local_files: PathBuf,
    pub data_dir: PathBuf,
}
#[derive(Clone)]
pub struct Maintenance {
    database: Database,
    roots: MaintenanceRoots,
}

pub fn preservation() -> Vec<String> {
    ["Draft text, conflict copies, mounted buffers and Undo are never cleaned.",
     "Saved items, all attachment blobs, live uploads and immutable references are preserved.",
     "Identity, credentials, pairing, model pins, disabled agents and disabled memory remain unchanged.",
     "Cleanup removes only old provider usage snapshots and stored provider response events you own. The database file may not get smaller."].into_iter().map(str::to_owned).collect()
}
impl Maintenance {
    pub fn new(database: Database, roots: MaintenanceRoots) -> Self {
        Self { database, roots }
    }
    async fn authorized(
        &self,
        principal: &Principal,
        admin: bool,
    ) -> anyhow::Result<Transaction<'_>> {
        let mut tx = self.database.write_transaction().await?;
        q::authorize(&mut tx, principal.user_id(), admin).await?;
        Ok(tx)
    }
    async fn authorized_read(
        &self,
        principal: &Principal,
        admin: bool,
    ) -> anyhow::Result<Transaction<'_>> {
        let mut tx = self.database.transaction().await?;
        q::authorize(&mut tx, principal.user_id(), admin).await?;
        Ok(tx)
    }
    pub async fn usage(&self, principal: &Principal) -> anyhow::Result<StorageUsageView> {
        let mut tx = self.authorized_read(principal, true).await?;
        let retention = q::retention(&mut tx).await?;
        let (attachment_count, attachment_stored_bytes, saved_count) =
            q::attachment_usage(&mut tx).await?;
        let saved = q::saved_content_bytes(&mut tx, principal.user_id()).await?;
        let saved_bytes = ByteMeasurement {
            bytes: saved,
            observed_at: now()?,
            complete: saved.is_some(),
            explanation: "File sizes before compression.".into(),
        };
        tx.rollback().await?;
        let sqlite =
            crate::storage::db::queries::credentials::sqlite_database_file(&self.database).await?;
        let local = self.roots.local_files.clone();
        let index = crate::memory::vector_store::index_root(&self.roots.data_dir);
        let observed_at = now()?;
        let ((sqlite, wal, shared_memory, local_files), memory_index_bytes) =
            tokio::task::spawn_blocking(move || {
                (
                    measurements::measure(sqlite, local, observed_at),
                    measurements::memory_index(&index, observed_at),
                )
            })
            .await?;
        // Recheck role after filesystem work before publication.
        self.authorized_read(principal, true)
            .await?
            .rollback()
            .await?;
        Ok(StorageUsageView {
            sqlite,
            wal,
            shared_memory,
            local_files,
            saved_bytes,
            memory_index_bytes,
            attachment_count,
            attachment_stored_bytes,
            saved_count,
            retention,
            preservation: preservation(),
        })
    }
    pub async fn retention(&self, principal: &Principal) -> anyhow::Result<RetentionPolicy> {
        let mut tx = self.authorized_read(principal, true).await?;
        let result = q::retention(&mut tx).await?;
        tx.rollback().await?;
        Ok(result)
    }
    pub async fn save_retention(
        &self,
        principal: &Principal,
        request: SaveRetentionRequest,
        authority: &impl MaintenanceAuthority,
    ) -> anyhow::Result<RetentionPolicy> {
        anyhow::ensure!(
            (1..=3650).contains(&request.usage_cache_days) && request.expected_revision > 0,
            Failure::Invalid
        );
        let mut tx = self.authorized(principal, true).await?;
        authority.revalidate().await?;
        q::save_retention(&mut tx, &request).await?;
        let result = q::retention(&mut tx).await?;
        q::audit(&mut tx, principal.user_id(), now()?, "retention", "saved").await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn preview_cleanup(
        &self,
        principal: &Principal,
        request: CleanupPreviewRequest,
        authority: &impl MaintenanceAuthority,
    ) -> anyhow::Result<CleanupPreview> {
        anyhow::ensure!(
            (1..=MAX_CLEANUP_ROWS).contains(&request.max_rows),
            Failure::Invalid
        );
        let mut tx = self.authorized(principal, false).await?;
        anyhow::ensure!(!q::active_work(&mut tx).await?, Failure::ActiveWork);
        let policy = q::retention(&mut tx).await?;
        anyhow::ensure!(
            policy.revision == request.expected_retention_revision,
            Failure::Conflict
        );
        let at = now()?;
        let cutoff = at - i64::from(policy.usage_cache_days) * 86400;
        let mut candidates =
            q::usage_candidates(&mut tx, principal.user_id(), cutoff, request.max_rows + 1).await?;
        let mut responses =
            q::response_candidates(&mut tx, principal.user_id(), cutoff, request.max_rows + 1)
                .await?;
        let more_available = candidates.len() + responses.len() > usize::from(request.max_rows);
        candidates.truncate(usize::from(request.max_rows));
        responses.truncate(usize::from(request.max_rows) - candidates.len());
        let snapshot = q::CleanupSnapshot {
            retention_revision: policy.revision,
            cutoff,
            candidates,
            responses,
        };
        let id = uuid::Uuid::new_v4().to_string();
        let expires_at = at + 300;
        let result = CleanupPreview {
            id: id.clone(),
            revision: 1,
            retention_revision: policy.revision,
            expires_at,
            candidate_rows: (snapshot.candidates.len() + snapshot.responses.len()) as u16,
            usage_snapshot_rows: snapshot.candidates.len() as u16,
            response_event_rows: snapshot.responses.len() as u16,
            candidate_bytes: snapshot
                .candidates
                .iter()
                .map(|c| c.bytes)
                .chain(snapshot.responses.iter().map(|c| c.bytes))
                .sum(),
            more_available,
            preservation: preservation(),
        };
        authority.revalidate().await?;
        q::put_preview(
            &mut tx,
            &id,
            principal.user_id(),
            "cleanup",
            expires_at,
            &serde_json::to_string(&snapshot)?,
            at,
        )
        .await?;
        q::audit(&mut tx, principal.user_id(), at, "cleanup", "previewed").await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn apply_cleanup(
        &self,
        principal: &Principal,
        request: ApplyCleanupRequest,
        authority: &impl MaintenanceAuthority,
    ) -> anyhow::Result<CleanupResult> {
        let mut tx = self.authorized(principal, false).await?;
        let record =
            q::preview(&mut tx, &request.preview_id, principal.user_id(), "cleanup").await?;
        if let Some(result) = settled_cleanup(&record, request.expected_revision, authority).await?
        {
            tx.rollback().await?;
            return Ok(result);
        }
        validate_preview(&record, request.expected_revision)?;
        let snapshot: q::CleanupSnapshot = serde_json::from_str(&record.payload)?;
        anyhow::ensure!(
            q::retention(&mut tx).await?.revision == snapshot.retention_revision,
            Failure::Conflict
        );
        anyhow::ensure!(!q::active_work(&mut tx).await?, Failure::ActiveWork);
        let fresh = q::usage_candidates(
            &mut tx,
            principal.user_id(),
            snapshot.cutoff,
            snapshot.candidates.len() as u16,
        )
        .await?;
        anyhow::ensure!(fresh == snapshot.candidates, Failure::Conflict);
        let responses = q::response_candidates(
            &mut tx,
            principal.user_id(),
            snapshot.cutoff,
            snapshot.responses.len() as u16,
        )
        .await?;
        anyhow::ensure!(responses == snapshot.responses, Failure::Conflict);
        authority.revalidate().await?;
        for c in &snapshot.responses {
            q::delete_response_candidate(&mut tx, principal.user_id(), c).await?;
        }
        for c in &snapshot.candidates {
            q::delete_usage_candidate(&mut tx, principal.user_id(), c).await?;
        }
        let result = CleanupResult {
            preview_id: request.preview_id.clone(),
            outcome: MaintenanceOutcome::Applied,
            deleted_rows: (snapshot.candidates.len() + snapshot.responses.len()) as u16,
            deleted_payload_bytes: snapshot
                .candidates
                .iter()
                .map(|c| c.bytes)
                .chain(snapshot.responses.iter().map(|c| c.bytes))
                .sum(),
        };
        q::settle_preview(
            &mut tx,
            &request.preview_id,
            principal.user_id(),
            request.expected_revision,
            "applied",
            &serde_json::to_string(&result)?,
        )
        .await?;
        q::audit(&mut tx, principal.user_id(), now()?, "cleanup", "applied").await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn cancel_cleanup(
        &self,
        principal: &Principal,
        request: ApplyCleanupRequest,
        authority: &impl MaintenanceAuthority,
    ) -> anyhow::Result<CleanupResult> {
        let mut tx = self.authorized(principal, false).await?;
        let record =
            q::preview(&mut tx, &request.preview_id, principal.user_id(), "cleanup").await?;
        if let Some(result) = settled_cleanup(&record, request.expected_revision, authority).await?
        {
            tx.rollback().await?;
            return Ok(result);
        }
        validate_preview(&record, request.expected_revision)?;
        authority.revalidate().await?;
        let result = CleanupResult {
            preview_id: request.preview_id.clone(),
            outcome: MaintenanceOutcome::Cancelled,
            deleted_rows: 0,
            deleted_payload_bytes: 0,
        };
        q::settle_preview(
            &mut tx,
            &request.preview_id,
            principal.user_id(),
            request.expected_revision,
            "cancelled",
            &serde_json::to_string(&result)?,
        )
        .await?;
        q::audit(&mut tx, principal.user_id(), now()?, "cleanup", "cancelled").await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn export(
        &self,
        principal: &Principal,
        request: ExportRequest,
        authority: &impl MaintenanceAuthority,
    ) -> anyhow::Result<PortableBackup> {
        let admin = matches!(&request.scope, BackupScope::AgentProfiles);
        let mut tx = self.authorized_read(principal, admin).await?;
        let data = match &request.scope {
            BackupScope::AgentProfiles => {
                PortableData::AgentProfiles(q::transfer::export_profiles(&mut tx).await?)
            }
            BackupScope::BotTranscripts { bot_id } => {
                let scrub = crate::credentials::scrub::Scrubber::load_in(&mut tx).await?;
                let mut chats =
                    q::transfer::export_transcripts(&mut tx, principal.user_id(), bot_id).await?;
                for chat in &mut chats {
                    chat.title = scrub.redact_output(&chat.title);
                    for message in &mut chat.messages {
                        message.text = scrub.redact_output(&message.text);
                    }
                }
                PortableData::Transcripts(chats)
            }
        };
        tx.rollback().await?;
        let result = backup::seal(data, now()?)?;
        let mut tx = self.authorized(principal, admin).await?;
        if let BackupScope::BotTranscripts { bot_id } = &request.scope {
            q::transfer::bot_binding(&mut tx, principal.user_id(), bot_id).await?;
        }
        authority.revalidate().await?;
        q::audit(&mut tx, principal.user_id(), now()?, "export", "verified").await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn preview_import(
        &self,
        principal: &Principal,
        request: ImportPreviewRequest,
        authority: &impl MaintenanceAuthority,
    ) -> anyhow::Result<ImportPreview> {
        backup::verify(&request.backup)?;
        let mut tx = self
            .authorized(
                principal,
                matches!(&request.backup.data, PortableData::AgentProfiles(_)),
            )
            .await?;
        let id = uuid::Uuid::new_v4().to_string();
        let at = now()?;
        let expires_at = at + 600;
        let (destination_binding, items, messages) = match &request.backup.data {
            PortableData::AgentProfiles(agents) => {
                anyhow::ensure!(request.destination_bot_id.is_none(), Failure::Invalid);
                (None, agents.len(), 0)
            }
            PortableData::Transcripts(chats) => {
                let bot = request
                    .destination_bot_id
                    .as_deref()
                    .ok_or(Failure::Invalid)?;
                let binding = q::transfer::bot_binding(&mut tx, principal.user_id(), bot).await?;
                (
                    Some(binding),
                    chats.len(),
                    chats.iter().map(|c| c.messages.len()).sum(),
                )
            }
        };
        let (plan, stored) =
            import_plan::Plan::allocate(&mut tx, principal.user_id(), &id, &request.backup.data)
                .await?;
        let mut blocked_reason = None;
        if let PortableData::AgentProfiles(agents) = &request.backup.data {
            let required: Vec<_> = agents
                .iter()
                .enumerate()
                .filter(|(position, _)| !plan.copies.contains_key(&(*position as u16)))
                .map(|(_, agent)| agent.clone())
                .collect();
            if !required.is_empty() {
                let result = crate::configuration::service::import_profiles::check_append(
                    plan.configuration_revision.ok_or(Failure::Invalid)?,
                    stored.ok_or(Failure::Invalid)?,
                    &required,
                );
                if let Err(error) = result {
                    if matches!(
                        error.downcast_ref::<Failure>(),
                        Some(Failure::AgentLimit | Failure::ConfigurationSize)
                    ) {
                        blocked_reason = Some(error.to_string());
                    } else {
                        return Err(error);
                    }
                }
            }
        }
        let collisions = plan.collisions(&id, 1, &request.backup.data);
        let snapshot = q::ImportSnapshot {
            request,
            plan,
            destination_binding,
        };
        let result = ImportPreview {
            id: id.clone(),
            revision: 1,
            expires_at,
            items: items as u16,
            messages: messages as u16,
            collisions,
            can_apply: blocked_reason.is_none(),
            blocked_reason,
            preservation: vec![
                "Imports allocate new chat IDs; existing chats/drafts/Saved/buffers are never overwritten.".into(),
                "Imported agents are unavailable for chat/delegation until explicitly enabled; defaults and pins are unchanged.".into(),
                "The destination is this runtime and the chosen existing Bot.id. No credentials, sessions, private replay or identity are restored.".into(),
            ],
        };
        authority.revalidate().await?;
        q::put_preview(
            &mut tx,
            &id,
            principal.user_id(),
            "import",
            expires_at,
            &serde_json::to_string(&snapshot)?,
            at,
        )
        .await?;
        q::audit(&mut tx, principal.user_id(), at, "import", "previewed").await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn apply_import(
        &self,
        principal: &Principal,
        request: ApplyImportRequest,
        authority: &impl MaintenanceAuthority,
    ) -> anyhow::Result<Option<ImportResult>> {
        self.apply_or_cancel_import(principal, request, authority, false)
            .await
    }

    /// Cancels the exact preview, or returns the result if the import already ran.
    pub async fn cancel_import(
        &self,
        principal: &Principal,
        request: ApplyImportRequest,
        authority: &impl MaintenanceAuthority,
    ) -> anyhow::Result<ImportResult> {
        anyhow::ensure!(!request.observe_only, Failure::Invalid);
        self.apply_or_cancel_import(principal, request, authority, true)
            .await?
            .ok_or_else(|| Failure::Invalid.into())
    }

    async fn apply_or_cancel_import(
        &self,
        principal: &Principal,
        request: ApplyImportRequest,
        authority: &impl MaintenanceAuthority,
        cancel: bool,
    ) -> anyhow::Result<Option<ImportResult>> {
        let mut tx = self.authorized(principal, false).await?;
        let record =
            q::preview(&mut tx, &request.preview_id, principal.user_id(), "import").await?;
        let decisions = request.normalized_decisions().ok_or(Failure::Invalid)?;
        authority.revalidate().await?;
        if let Some(result) = record.result.as_deref() {
            let result: ImportResult = serde_json::from_str(result)?;
            if !result.imported_agent_ids.is_empty()
                || result
                    .decisions
                    .iter()
                    .any(|d| d.key.kind == ImportItemKind::AgentProfile)
            {
                q::authorize(&mut tx, principal.user_id(), true).await?;
            }
            anyhow::ensure!(
                result.preview_id == request.preview_id
                    && result.expected_revision == request.expected_revision
                    && result.decisions == decisions,
                Failure::Conflict
            );
            tx.rollback().await?;
            return Ok(Some(result));
        }
        anyhow::ensure!(
            record.state == "preview" && record.revision == request.expected_revision,
            Failure::Conflict
        );
        if request.observe_only {
            tx.rollback().await?;
            return Ok(None);
        }
        if !cancel {
            anyhow::ensure!(record.expires_at > now()?, Failure::Expired);
        }
        let snapshot: q::ImportSnapshot = serde_json::from_str(&record.payload)?;
        let data = &snapshot.request.backup.data;
        backup::verify(&snapshot.request.backup)?;
        let collisions =
            snapshot
                .plan
                .collisions(&request.preview_id, request.expected_revision, data);
        anyhow::ensure!(
            collisions
                .iter()
                .map(|c| &c.key)
                .eq(decisions.iter().map(|d| &d.key)),
            Failure::Conflict
        );
        let mut result = ImportResult {
            preview_id: request.preview_id.clone(),
            expected_revision: request.expected_revision,
            decisions,
            outcome: MaintenanceOutcome::Applied,
            new_chat_ids: Vec::new(),
            imported_agent_ids: Vec::new(),
            verified: true,
        };
        if cancel {
            if matches!(data, PortableData::AgentProfiles(_)) {
                q::authorize(&mut tx, principal.user_id(), true).await?;
            }
            authority.revalidate().await?;
            // The writer lock orders this against a delayed Apply of the same preview.
            result.outcome = MaintenanceOutcome::Cancelled;
            q::settle_preview(
                &mut tx,
                &request.preview_id,
                principal.user_id(),
                request.expected_revision,
                "cancelled",
                &serde_json::to_string(&result)?,
            )
            .await?;
            q::audit(&mut tx, principal.user_id(), now()?, "import", "cancelled").await?;
            tx.commit().await?;
            return Ok(Some(result));
        }
        let stored = snapshot
            .plan
            .recheck(&mut tx, principal.user_id(), &request.preview_id, data)
            .await?;
        let choices = result
            .decisions
            .iter()
            .map(|d| (d.key.position, d.choice))
            .collect();
        let (resolved, replaced) = snapshot.plan.resolve(data, &choices)?;
        let domain = match resolved {
            PortableData::AgentProfiles(agents) => {
                q::authorize(&mut tx, principal.user_id(), true).await?;
                if !agents.is_empty() {
                    result.imported_agent_ids = import_profiles::append_disabled(
                        &mut tx,
                        snapshot
                            .plan
                            .configuration_revision
                            .ok_or(Failure::Invalid)?,
                        stored.ok_or(Failure::Invalid)?,
                        &agents,
                        &replaced,
                    )
                    .await?;
                }
                (!result.imported_agent_ids.is_empty())
                    .then_some(kanto_contracts::events::ChangeDomain::All)
            }
            PortableData::Transcripts(chats) => {
                let bot = snapshot
                    .request
                    .destination_bot_id
                    .as_deref()
                    .ok_or(Failure::Invalid)?;
                let binding = snapshot
                    .destination_binding
                    .as_deref()
                    .ok_or(Failure::Invalid)?;
                anyhow::ensure!(
                    q::transfer::bot_binding(&mut tx, principal.user_id(), bot).await? == binding,
                    Failure::Conflict
                );
                if !chats.is_empty() {
                    result.new_chat_ids =
                        q::transfer::import_transcripts(&mut tx, bot, &chats).await?;
                }
                (!result.new_chat_ids.is_empty())
                    .then_some(kanto_contracts::events::ChangeDomain::Sidebar)
            }
        };
        if let Some(domain) = domain {
            tx.publish(
                principal.user_id(),
                kanto_contracts::events::AppEvent::DataChanged { domain },
            );
        }
        authority.revalidate().await?;
        q::settle_preview(
            &mut tx,
            &request.preview_id,
            principal.user_id(),
            request.expected_revision,
            "applied",
            &serde_json::to_string(&result)?,
        )
        .await?;
        q::audit(&mut tx, principal.user_id(), now()?, "import", "verified").await?;
        tx.commit().await?;
        Ok(Some(result))
    }
    pub async fn diagnostics(
        &self,
        principal: &Principal,
        runtime_id: &str,
    ) -> anyhow::Result<DiagnosticsView> {
        let mut tx = self.authorized_read(principal, true).await?;
        let active = q::active_work(&mut tx).await?;
        let events = q::events(&mut tx, principal.user_id()).await?;
        tx.rollback().await?;
        Ok(DiagnosticsView { runtime_metadata: Some(RuntimeMetadata {
                runtime_id: runtime_id.into(),
                platform: std::env::consts::OS.into(),
            }), observed_at:now()?,runtime_version:env!("CARGO_PKG_VERSION").into(),events,
            checks:vec![DiagnosticCheck { name:"Canonical SQLite".into(),state:"available".into(),explanation:"Authenticated queries succeeded against the supplied runtime database; no external database was contacted.".into() },
                DiagnosticCheck { name:"Active work".into(),state:if active {"present"} else {"not observed"}.into(),explanation:"Active work recorded when diagnostics were refreshed.".into() },
                DiagnosticCheck { name:"Provider/connector reachability".into(),state:"not tested".into(),explanation:"No network or billable requests were made. Check the connection in Settings.".into() },
                DiagnosticCheck { name:"Raw daemon logs".into(),state:"unavailable".into(),explanation:"Daemon logs are not included. Only maintenance events are shown.".into() }],
            exclusions:vec!["No URLs, headers, credentials, sessions, prompt bodies, transcript text, private replay or filesystem paths.".into(),"Build identifier unavailable.".into()],
            protected_backup_support:"Sign-ins and pairing secrets aren't included in backups. Sign in and pair machines again after restoring.".into() })
    }
    pub async fn infrastructure_revision(
        &self,
        principal: &Principal,
    ) -> anyhow::Result<(i64, String)> {
        self.authorized(principal, true).await?.rollback().await?;
        q::gate(&self.database).await
    }

    /// One revision-checked local atomic setting update. A failed write rolls
    /// back the revision and may be retried after its filesystem error is fixed.
    pub async fn apply_infrastructure<F>(
        &self,
        principal: &Principal,
        expected: i64,
        authority: &impl MaintenanceAuthority,
        effect: F,
    ) -> anyhow::Result<()>
    where
        F: std::future::Future<Output = anyhow::Result<()>>,
    {
        let mut tx = self.authorized(principal, true).await?;
        authority.revalidate().await?;
        q::advance_infrastructure_revision(&mut tx, expected).await?;
        effect.await?;
        q::audit(
            &mut tx,
            principal.user_id(),
            now()?,
            "infrastructure",
            "saved",
        )
        .await?;
        tx.commit().await
    }
}
fn now() -> anyhow::Result<i64> {
    Ok(i64::try_from(crate::storage::unix_timestamp()?)?)
}
async fn settled_cleanup(
    record: &q::PreviewRecord,
    expected: i64,
    authority: &impl MaintenanceAuthority,
) -> anyhow::Result<Option<CleanupResult>> {
    let Some(result) = record.result.as_deref() else {
        return Ok(None);
    };
    authority.revalidate().await?;
    // Settlement increments the accepted preview revision once.
    anyhow::ensure!(
        expected > 0 && expected.checked_add(1) == Some(record.revision),
        Failure::Conflict
    );
    Ok(Some(serde_json::from_str(result)?))
}

fn validate_preview(record: &q::PreviewRecord, expected: i64) -> anyhow::Result<()> {
    anyhow::ensure!(
        record.state == "preview" && record.revision == expected,
        Failure::Conflict
    );
    anyhow::ensure!(record.expires_at > now()?, Failure::Expired);
    Ok(())
}
