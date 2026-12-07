//! One machine-owned communication integration. Durable Bot.id is distinct from
//! Agent profiles. Transport listeners are daemon-owned, never view-owned.
pub mod adapters;
pub mod daemon;
mod inbound;
mod network;
mod outbound;
mod pairing;
#[cfg(test)]
pub use network::CapturedConnectorHttp;
pub use network::{ConnectorRequest, ConnectorTransport, SettingsConnectorHttp};
pub(crate) use outbound::capture_notification_in;
#[cfg(all(test, target_os = "linux"))]
mod bot_tests;
#[cfg(test)]
mod delegation_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::UnavailableAdmission;

pub use crate::identity::connector_delegation::{
    ConnectorRestrictions, ConnectorTool, ExactInference, GrantSession,
};
pub use crate::storage::db::queries::connectors::ConnectorRefused;
use crate::{
    credentials::CredentialCustody,
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{
        queries::{connectors as db, credentials::values},
        Database,
    },
};
pub(crate) use inbound::{digest as event_digest, verified_input};
use kanto_contracts::connectors::*;
use serde::{Deserialize, Serialize};
use std::{future::Future, pin::Pin, sync::Arc};

#[derive(Debug)]
pub struct ConnectorRevisionConflict;

impl std::fmt::Display for ConnectorRevisionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connector changed; your draft is retained.")
    }
}
impl std::error::Error for ConnectorRevisionConflict {}

pub type AdmissionFuture<'a, T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>>;
/// Actual hook owner validates its captured current notification permission,
/// accepted budget/deadline, activation epoch and stop before physical claim.
/// Missing callback means notifications are unavailable, never unguarded sends.
pub type NotificationEffectGate = Arc<dyn Fn(String) -> AdmissionFuture<'static, ()> + Send + Sync>;
/// Hook owner checks the exact invocation again INSIDE the final connector
/// writer after lock wait, without opening another transaction or reserving
/// again. This closes grant/activation A-B-A races before the durable claim.
pub type NotificationClaimGate = Arc<
    dyn for<'a, 'db> Fn(
            &'a mut crate::storage::db::Transaction<'db>,
            &'a str,
        ) -> AdmissionFuture<'a, ()>
        + Send
        + Sync,
>;
/// One retained no-redirect transport per session/operation. Adapters never
/// receive a raw client; every HTTP dispatch/socket connect/frame consumes the
/// same current binding/stop guard AFTER network-policy waits.
pub trait ConnectorHttp: Send + Sync {
    fn capture<'a>(
        &'a self,
        owner: &'a str,
        connection: &'a str,
        guard: Arc<dyn crate::configuration::network::HttpDispatchGuard>,
    ) -> AdmissionFuture<'a, ConnectorTransport>;
}
/// Daemon composition implements this ONLY by entering ordinary runtime
/// admission. It must use idempotency by event_id, scoped Bot/project/tool/secret
/// grants and accepted budgets, and keep separate external conversations. It
/// must not manufacture an administrator Principal from an external sender.
pub trait ConnectorAdmission: Send + Sync {
    fn support(&self) -> Result<(), &'static str>;
    fn admit<'a>(&'a self, event_id: &'a str) -> AdmissionFuture<'a, AdmissionOutcome>;
    /// A previous admission claim may have committed normal work before a lost
    /// ACK. Reconcile the SAME ID; never submit a fresh operation/assistant turn.
    fn reconcile<'a>(&'a self, event_id: &'a str) -> AdmissionFuture<'a, Option<AdmissionOutcome>>;
    /// Discovery of an ORIGINAL accepted run, not a new event admission. Only
    /// the installed owner can reacquire its protected custody or settle cleanup.
    fn recover_accepted<'a>(&'a self, _run: &'a str) -> AdmissionFuture<'a, ()> {
        Box::pin(async { anyhow::bail!("Accepted connector recovery owner is not installed.") })
    }
}
#[derive(Clone)]
pub struct AdmissionOutcome {
    pub work_id: String,
    pub chat_id: i64,
}
pub use kanto_contracts::connectors::{SenderGrantPage, SenderGrantView};
/// Backend-only frozen routing provenance. Fields cannot be supplied by a
/// frontend. Revisions/grants are rechecked before every new external effect.
#[derive(Clone, Serialize, Deserialize)]
pub struct BindingCapture {
    pub(crate) principal_id: String,
    pub(crate) bot_id: String,
    pub(crate) connection_id: String,
    pub(crate) connection_revision: i64,
    pub(crate) binding_revision: i64,
    pub(crate) service: ConnectorService,
    pub(crate) destination: ExternalDestination,
    pub(crate) work_run_id: Option<String>,
}
impl BindingCapture {
    pub fn bot_id(&self) -> &str {
        &self.bot_id
    }
    pub fn connection_id(&self) -> &str {
        &self.connection_id
    }
    pub fn destination(&self) -> &ExternalDestination {
        &self.destination
    }
}
#[derive(Clone)]
pub struct ConnectorRuntime {
    pub(crate) database: Database,
    pub(crate) credentials: CredentialCustody,
    pub(crate) http: Arc<dyn ConnectorHttp>,
    pub(crate) admission: Arc<dyn ConnectorAdmission>,
    pub(crate) notification_gate: Option<NotificationEffectGate>,
    pub(crate) notification_claim_gate: Option<NotificationClaimGate>,
    pub(crate) wake: Arc<tokio::sync::Notify>,
    pairs: Arc<std::sync::Mutex<pairing::Pairs>>,
    pub(crate) inbound_after: Arc<tokio::sync::Mutex<String>>,
    pub(crate) delivery_worker: Arc<tokio::sync::Mutex<()>>,
    pub(crate) lifecycle: Arc<crate::resources::RuntimeLifecycle>,
    pub(crate) running: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) owner_stopping: Arc<std::sync::atomic::AtomicBool>,
}
impl ConnectorRuntime {
    /// Supplied once by daemon assembly. The HTTP client is TLS-verifying and
    /// must use the captured connector egress policy, not a UI/global client.
    pub fn new(
        database: Database,
        credentials: CredentialCustody,
        lifecycle: Arc<crate::resources::RuntimeLifecycle>,
        http: Arc<dyn ConnectorHttp>,
        admission: Arc<dyn ConnectorAdmission>,
    ) -> Self {
        Self {
            database,
            credentials,
            http,
            admission,
            notification_gate: None,
            notification_claim_gate: None,
            lifecycle,
            wake: Arc::new(tokio::sync::Notify::new()),
            pairs: Arc::new(std::sync::Mutex::new(pairing::Pairs::default())),
            inbound_after: Arc::new(tokio::sync::Mutex::new(String::new())),
            delivery_worker: Arc::new(tokio::sync::Mutex::new(())),
            running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            owner_stopping: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
    /// One bounded page within the EXISTING connector daemon effects task.
    /// The installed admission owns protection/cleanup; no re-admission occurs.
    pub(crate) async fn recover_accepted_work(&self, after: &str) -> anyhow::Result<String> {
        let page = crate::storage::db::queries::runs::connector_admission::recovery_page(
            &self.database,
            after,
        )
        .await?;
        // An unconfirmed run keeps its custody for reconciliation. It must not stop the
        // other connections, so the page cursor still advances past it.
        for run in &page {
            if self.admission.recover_accepted(run).await.is_err() {
                tracing::warn!(%run, "Accepted connector custody/recovery was not confirmed; no readmission was attempted");
            }
        }
        Ok(page.last().cloned().unwrap_or_default())
    }
    pub fn with_notification_gate(mut self, gate: NotificationEffectGate) -> Self {
        self.notification_gate = Some(gate);
        self
    }
    pub fn with_notification_claim_gate(mut self, gate: NotificationClaimGate) -> Self {
        self.notification_claim_gate = Some(gate);
        self
    }
    /// Establish session proof from the existing authenticated ingress token.
    /// Caller must not accept a GrantSession/hash from JSON or ordinary views.
    pub async fn grant_session(
        &self,
        principal: &Principal,
        token: &str,
    ) -> anyhow::Result<GrantSession> {
        GrantSession::verify(&self.database, principal, token).await
    }
    pub async fn grant_device(
        &self,
        principal: &Principal,
        device: crate::machines::DeviceAuthority,
    ) -> anyhow::Result<GrantSession> {
        GrantSession::from_device(&self.database, principal, device).await
    }
    pub async fn sender_grants(
        &self,
        principal: &Principal,
        session: &GrantSession,
        connection: &str,
        after: Option<&str>,
        limit: u16,
    ) -> anyhow::Result<SenderGrantPage> {
        crate::policy::connector_delegation::page(
            &self.database,
            principal,
            session,
            connection,
            after,
            limit,
        )
        .await
    }
    pub async fn save_sender_grant(
        &self,
        principal: &Principal,
        session: &GrantSession,
        connection: ConnectorRevision,
        expected: Option<i64>,
        restrictions: ConnectorRestrictions,
        confirmed: bool,
    ) -> anyhow::Result<(String, i64)> {
        crate::policy::connector_delegation::save(
            &self.database,
            principal,
            session,
            connection,
            expected,
            restrictions,
            confirmed,
        )
        .await
    }
    pub async fn revoke_sender_grant(
        &self,
        principal: &Principal,
        session: &GrantSession,
        id: &str,
        expected: i64,
    ) -> anyhow::Result<()> {
        crate::policy::connector_delegation::revoke(
            &self.database,
            principal,
            session,
            id,
            expected,
        )
        .await
    }
    pub async fn list(&self, principal: &Principal) -> anyhow::Result<Vec<ConnectorView>> {
        let mut tx = self.database.transaction().await?;
        db::authority(&mut tx, principal.user_id(), None).await?;
        let records = db::list(&mut tx, principal.user_id()).await?;
        let bindings = db::list_bindings(&mut tx, principal.user_id()).await?;
        tx.commit().await?;
        Ok(records
            .into_iter()
            .map(|record| {
                let bot = &record.definition.draft.bot_id;
                let binding = bindings
                    .get(bot)
                    .cloned()
                    .unwrap_or_else(|| BotConnectorBinding {
                        bot_id: bot.clone(),
                        revision: 0,
                        connection_id: None,
                    });
                self.view(record, binding)
            })
            .collect())
    }
    fn view(&self, record: db::ConnectionRecord, binding: BotConnectorBinding) -> ConnectorView {
        let mut explanation = record.explanation;
        if let Err(reason) = self.admission.support() {
            explanation.push(' ');
            explanation.push_str(reason);
        }
        ConnectorView {
            definition: record.definition,
            status: record.status,
            binding,
            credential_configured: !record.credentials.bot.is_empty(),
            platform_identity: record.identity,
            last_activity_at: record.last_activity_at,
            explanation,
        }
    }

    fn require_caller(&self, caller: &AuthenticatedCaller) -> anyhow::Result<()> {
        caller.require_resources(
            &self.database,
            caller.principal().user_id(),
            &self.credentials,
        )
    }

    pub async fn save(
        &self,
        caller: &AuthenticatedCaller,
        request: SaveConnector,
    ) -> anyhow::Result<ConnectorView> {
        self.require_caller(caller)?;
        let principal = caller.principal();
        validate_draft(&request.draft)?;
        validate_id(&request.operation_id)?;
        let intent_hash = inbound::digest(&serde_json::to_vec(&request)?);
        anyhow::ensure!(
            request.id.is_some() == request.expected_revision.is_some(),
            "Updates require the matching connector revision."
        );
        anyhow::ensure!(
            request
                .expected_revision
                .is_none_or(|r| r > 0 && r < i64::MAX - 1),
            "Invalid connector revision."
        );
        let id = request
            .id
            .unwrap_or_else(|| format!("connector_{}", uuid::Uuid::new_v4().simple()));
        validate_id(&id)?;
        // Credential custody lock -> SQLite writer is the single lock order.
        // Values use immutable unique keys so a losing CAS cannot replace an
        // accepted credential. No network operation occurs under either lock.
        let _custody = self.credentials.operations().lock().await;
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        if let Some(accepted) = db::mutation(
            &mut tx,
            principal.user_id(),
            &request.operation_id,
            &intent_hash,
        )
        .await?
        {
            db::authority(&mut tx, principal.user_id(), Some(&request.draft.bot_id)).await?;
            tx.commit().await?;
            drop(_custody);
            self.wake.notify_one();
            if self
                .credentials
                .sweep_unreferenced(&self.database)
                .await
                .is_err()
            {
                tracing::warn!("Could not remove unused connector credentials.");
            }
            return Ok(accepted);
        }
        db::authority(&mut tx, principal.user_id(), Some(&request.draft.bot_id)).await?;
        let old = db::get(&mut tx, principal.user_id(), &id).await?;
        if let Some(expected) = request.expected_revision {
            if !old.as_ref().is_some_and(|record| {
                record.definition.revision == expected
                    && record.definition.draft.service == request.draft.service
                    && record.status != ConnectorStatus::Retired
            }) {
                return Err(ConnectorRevisionConflict.into());
            }
        }
        let replacement = request.replacement.filter(|w| !w.bot_token.is_empty());
        if replacement.is_none() && request.expected_revision.is_some() {
            if let Some(record) = old.as_ref().filter(|record| {
                record.status != ConnectorStatus::Retired
                    && record.definition.draft == request.draft
            }) {
                let binding = db::binding(
                    &mut tx,
                    principal.user_id(),
                    &record.definition.draft.bot_id,
                )
                .await?;
                let view = self.view(record.clone(), binding);
                db::record_mutation(
                    &mut tx,
                    principal.user_id(),
                    &request.operation_id,
                    &intent_hash,
                    &view,
                )
                .await?;
                tx.commit().await?;
                return Ok(view);
            }
        }
        let refs = if let Some(write) = &replacement {
            validate_credentials(request.draft.service, write)?;
            let generation = uuid::Uuid::new_v4().simple().to_string();
            db::CredentialRefs {
                bot: format!("connector.{id}.{generation}.bot"),
                app: write
                    .app_token
                    .as_ref()
                    .map(|_| format!("connector.{id}.{generation}.app")),
            }
        } else {
            old.as_ref().map(|r| r.credentials.clone()).ok_or_else(|| {
                anyhow::anyhow!("Enter the bot credentials to create a connector.")
            })?
        };
        if let Some(write) = replacement {
            let mut secrets = vec![(refs.bot.clone(), write.bot_token)];
            if let (Some(key), Some(value)) = (&refs.app, write.app_token) {
                secrets.push((key.clone(), value));
            }
            values::insert_credentials(&mut tx, &secrets).await?;
        }
        db::save(
            &mut tx,
            principal.user_id(),
            &id,
            request.expected_revision,
            &request.draft,
            &refs,
            now()?,
        )
        .await?;
        let record = db::get(&mut tx, principal.user_id(), &id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Saved connector is unavailable."))?;
        let binding = db::binding(
            &mut tx,
            principal.user_id(),
            &record.definition.draft.bot_id,
        )
        .await?;
        let view = self.view(record, binding);
        db::record_mutation(
            &mut tx,
            principal.user_id(),
            &request.operation_id,
            &intent_hash,
            &view,
        )
        .await?;
        if let Some(old) = old.filter(|old| old.credentials.bot != refs.bot) {
            let mut keys = vec![old.credentials.bot];
            keys.extend(old.credentials.app);
            values::remove_credentials(&mut tx, &keys).await?;
        }
        tx.commit().await?;
        self.wake.notify_one();
        Ok(view)
    }
    pub async fn switch(
        &self,
        caller: &AuthenticatedCaller,
        request: SwitchConnector,
    ) -> anyhow::Result<BotConnectorBinding> {
        self.require_caller(caller)?;
        let principal = caller.principal();
        validate_id(&request.bot_id)?;
        anyhow::ensure!(
            request.expected_binding_revision >= 0
                && request.expected_binding_revision < i64::MAX - 1,
            "Invalid binding revision."
        );
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let binding = db::switch(&mut tx, principal.user_id(), &request, now()?).await?;
        tx.commit().await?;
        self.wake.notify_one();
        Ok(binding)
    }
    pub async fn lifecycle(
        &self,
        caller: &AuthenticatedCaller,
        request: ConnectorLifecycle,
    ) -> anyhow::Result<()> {
        self.require_caller(caller)?;
        let principal = caller.principal();
        validate_id(&request.id)?;
        if request.action == LifecycleAction::Reconnect {
            self.check(
                caller,
                ConnectorRevision {
                    id: request.id.clone(),
                    expected_revision: request.expected_revision,
                },
            )
            .await?;
            let mut tx = self.database.transaction().await?;
            let record = db::get(&mut tx, principal.user_id(), &request.id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
            let binding = db::binding(
                &mut tx,
                principal.user_id(),
                &record.definition.draft.bot_id,
            )
            .await?;
            anyhow::ensure!(
                binding
                    .connection_id
                    .as_ref()
                    .is_none_or(|id| id == &request.id),
                "Another connector is bound; use explicit Switch to replace it."
            );
            tx.commit().await?;
            return self
                .switch(
                    caller,
                    SwitchConnector {
                        bot_id: record.definition.draft.bot_id,
                        expected_binding_revision: binding.revision,
                        expected_connection_id: binding.connection_id,
                        connection_id: Some(request.id),
                        expected_connection_revision: Some(request.expected_revision),
                    },
                )
                .await
                .map(|_| ());
        }
        let _custody = self.credentials.operations().lock().await;
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let old = db::get(&mut tx, principal.user_id(), &request.id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
        db::lifecycle(&mut tx, principal.user_id(), &request, now()?).await?;
        if request.action == LifecycleAction::Remove {
            let mut keys = vec![old.credentials.bot];
            keys.extend(old.credentials.app);
            values::remove_credentials(&mut tx, &keys).await?;
        }
        tx.commit().await?;
        self.wake.notify_one();
        Ok(())
    }
    pub async fn check(
        &self,
        caller: &AuthenticatedCaller,
        request: ConnectorRevision,
    ) -> anyhow::Result<CredentialCheck> {
        self.require_caller(caller)?;
        let principal = caller.principal();
        let admit_by = tokio::time::Instant::now() + CONNECTOR_CHECK_ADMISSION;
        validate_id(&request.id)?;
        let _admission = self.lifecycle.try_admit().ok_or_else(|| {
            anyhow::anyhow!("Runtime is stopping; credential metadata check was not started.")
        })?;
        let (check, tx) = tokio::time::timeout_at(admit_by, async {
            let mut tx = self.database.transaction().await?;
            let record = db::get(&mut tx, principal.user_id(), &request.id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
            db::authority(
                &mut tx,
                principal.user_id(),
                Some(&record.definition.draft.bot_id),
            )
            .await?;
            anyhow::ensure!(
                record.definition.revision == request.expected_revision
                    && record.status != ConnectorStatus::Retired,
                "Connector revision conflict."
            );
            tx.commit().await?;
            let guard = network::CurrentConnector::capture(self, &record, None, None, None).await?;
            let credentials = self.resolve(&record).await?;
            let http = self
                .http
                .capture(&record.principal_id, &record.definition.id, guard)
                .await?;
            let metadata =
                adapters::credential_check(&http, record.definition.draft.service, &credentials)
                    .await?;
            let check = CredentialCheck {
                connection_id: request.id.clone(),
                revision: request.expected_revision,
                identity: metadata.identity,
                checked_at: now()?,
                scopes: metadata.scopes,
                explanation: metadata.explanation,
            };
            let mut tx = self.database.write_transaction().await?;
            caller.verify_in_transaction(&mut tx).await?;
            db::authority(
                &mut tx,
                principal.user_id(),
                Some(&record.definition.draft.bot_id),
            )
            .await?;
            db::checked(
                &mut tx,
                principal.user_id(),
                &request.id,
                request.expected_revision,
                &check,
            )
            .await?;
            Ok::<_, anyhow::Error>((check, tx))
        })
        .await??;
        anyhow::ensure!(
            tokio::time::Instant::now() < admit_by,
            "Timed out waiting to save the credential check."
        );
        tx.commit().await?;
        Ok(check)
    }
    pub async fn activity(
        &self,
        principal: &Principal,
        request: ConnectorActivityRequest,
    ) -> anyhow::Result<ConnectorActivityPage> {
        validate_id(&request.id)?;
        anyhow::ensure!(
            request.after >= 0 && (1..=100).contains(&request.limit),
            "Invalid activity page."
        );
        db::activity(&self.database, principal.user_id(), &request).await
    }
    pub(crate) async fn resolve(
        &self,
        record: &db::ConnectionRecord,
    ) -> anyhow::Result<adapters::Credentials> {
        let _custody = self.credentials.operations().lock().await;
        let bot = values::credential(&self.database, &record.credentials.bot)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Bot credential was revoked; replace it."))?;
        let app = if let Some(key) = &record.credentials.app {
            Some(
                values::credential(&self.database, key)
                    .await?
                    .ok_or_else(|| {
                        anyhow::anyhow!("Slack app credential was revoked; replace it.")
                    })?,
            )
        } else {
            None
        };
        Ok(adapters::Credentials { bot, app })
    }
}
pub(crate) fn now() -> anyhow::Result<i64> {
    Ok(crate::storage::unix_timestamp()? as i64)
}
pub(crate) fn validate_id(id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
        "Invalid connector resource ID."
    );
    Ok(())
}
pub(crate) fn validate_destination(
    service: ConnectorService,
    dest: &ExternalDestination,
) -> anyhow::Result<()> {
    let valid = |id: &str| {
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    };
    anyhow::ensure!(
        valid(&dest.source_id)
            && valid(&dest.conversation_id)
            && dest.thread_id.as_deref().is_none_or(valid),
        "Use exact bounded platform resource IDs."
    );
    if service == ConnectorService::Telegram {
        anyhow::ensure!(
            dest.source_id == dest.conversation_id
                && dest.conversation_id.parse::<i64>().is_ok()
                && dest
                    .thread_id
                    .as_deref()
                    .is_none_or(|s| s.parse::<i64>().is_ok_and(|v| v > 0)),
            "Telegram destinations use chat IDs and optional positive forum topic IDs."
        );
    }
    if service == ConnectorService::Discord {
        anyhow::ensure!(
            dest.conversation_id.parse::<u64>().is_ok()
                && dest
                    .thread_id
                    .as_deref()
                    .is_none_or(|s| s.parse::<u64>().is_ok()),
            "Discord destinations use channel/thread snowflakes."
        );
    }
    Ok(())
}
fn validate_draft(draft: &ConnectorDraft) -> anyhow::Result<()> {
    validate_id(&draft.bot_id)?;
    anyhow::ensure!(
        !draft.label.trim().is_empty() && draft.label.len() <= 128,
        "Choose a connection label of at most 128 bytes."
    );
    anyhow::ensure!(
        draft.access.destinations.len() <= 64
            && draft.access.sender_ids.len() <= 256
            && draft.access.actions.len() <= 4,
        "Connector access list exceeds its limit."
    );
    for dest in &draft.access.destinations {
        validate_destination(draft.service, dest)?;
    }
    for sender in &draft.access.sender_ids {
        anyhow::ensure!(
            !sender.is_empty()
                && sender.len() <= 128
                && sender.bytes().all(|c| c.is_ascii_alphanumeric()),
            "Use exact sender IDs, not names or wildcards."
        );
    }
    anyhow::ensure!(draft.service.supports_response_mode(draft.access.response_mode),
        "Discord unrestricted content requires privileged MESSAGE_CONTENT support; this adapter supports mentions/DMs only.");
    anyhow::ensure!(!draft.access.actions.contains(&ConnectorAction::Attachments), "Attachment custody/import is not integrated; text connectors cannot grant attachment actions.");
    Ok(())
}
fn validate_credentials(
    service: ConnectorService,
    write: &ConnectorCredentialWrite,
) -> anyhow::Result<()> {
    let token = |s: &str| {
        !s.is_empty()
            && s.len() <= 4096
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-:".contains(&c))
    };
    anyhow::ensure!(
        token(&write.bot_token),
        "Enter a valid protected bot credential."
    );
    match service {
        ConnectorService::Slack => anyhow::ensure!(
            write.bot_token.starts_with("xoxb-")
                && write
                    .app_token
                    .as_deref()
                    .is_some_and(|s| token(s) && s.starts_with("xapp-")),
            "Slack requires a bot token and a Socket Mode app token."
        ),
        ConnectorService::Telegram => {
            anyhow::ensure!(
                write.app_token.is_none()
                    && write
                        .bot_token
                        .split_once(':')
                        .is_some_and(|(bot, secret)| bot.parse::<u64>().is_ok()
                            && !secret.is_empty()
                            && secret
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))),
                "Telegram requires the protected numeric-bot-ID:token credential."
            );
        }
        ConnectorService::Discord => anyhow::ensure!(
            write.app_token.is_none() && !write.bot_token.contains(':'),
            "Enter a Discord bot token, not a URL or Slack app token."
        ),
    }
    Ok(())
}
pub(crate) fn permits(
    access: &ConnectorAccess,
    destination: &ExternalDestination,
    action: ConnectorAction,
) -> bool {
    access.actions.contains(&action)
        && access
            .destinations
            .iter()
            .any(|allowed| allowed == destination)
}
