//! Captured binding delivery for replies, explicit tests and hook notifications.
//! Durable claim precedes send; ambiguous send/restart never authorizes replay.
use super::inbound::digest;
use super::*;
use crate::identity::caller::AuthenticatedCaller;

/// Resolve a notification destination inside the run's admission transaction.
pub(crate) async fn capture_notification_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &Principal,
    bot_id: &str,
    destination: ExternalDestination,
    run: Option<&str>,
) -> anyhow::Result<BindingCapture> {
    db::authority(tx, principal.user_id(), Some(bot_id)).await?;
    let binding = db::binding(tx, principal.user_id(), bot_id).await?;
    let id = binding
        .connection_id
        .ok_or_else(|| anyhow::anyhow!("This bot has no active external connection."))?;
    let record = db::get(tx, principal.user_id(), &id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
    db::capture_current(
        tx,
        principal.user_id(),
        &id,
        record.definition.revision,
        binding.revision,
    )
    .await?;
    validate_destination(record.definition.draft.service, &destination)?;
    anyhow::ensure!(
        permits(
            &record.definition.draft.access,
            &destination,
            ConnectorAction::SendText
        ),
        "Destination/send action is not permitted."
    );
    Ok(BindingCapture {
        principal_id: principal.user_id().into(),
        bot_id: bot_id.into(),
        connection_id: id,
        connection_revision: record.definition.revision,
        binding_revision: binding.revision,
        service: record.definition.draft.service,
        destination,
        work_run_id: run.map(str::to_owned),
    })
}

const MAX_PARALLEL_DELIVERIES: usize = 4;

#[derive(Clone, Serialize, Deserialize)]
struct OutboundIntent {
    capture: BindingCapture,
    text: String,
    #[serde(default)]
    hook_invocation_id: Option<String>,
    transport_epochs: (i64, i64),
}

fn decode_intent(
    row: &db::DeliveryRecord,
) -> anyhow::Result<(adapters::DeliveryId<'_>, OutboundIntent)> {
    let id = adapters::DeliveryId::parse(&row.id)?;
    // Includes worst-case JSON expansion for platform text plus captured IDs.
    let payload = row
        .payload
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Saved delivery is not text."))?;
    anyhow::ensure!(
        payload.len() <= 64 * 1024,
        "Saved delivery exceeds its bound."
    );
    let intent: OutboundIntent = serde_json::from_str(payload)?;
    let capture = &intent.capture;
    anyhow::ensure!(
        capture.principal_id == row.principal_id
            && capture.connection_id == row.connection_id
            && capture.connection_revision == row.connection_revision
            && capture.binding_revision == row.binding_revision
            && capture.bot_id == row.bot_id
            && !intent.text.trim().is_empty()
            && intent.text.chars().count() <= capture.service.message_limit(),
        "Saved delivery is invalid."
    );
    validate_destination(capture.service, &capture.destination)?;
    Ok((id, intent))
}

impl ConnectorRuntime {
    /// Terminal composition calls after winning durable settlement. Restart
    /// owner also uses this same capture/outbox path, never provider inference.
    pub async fn enqueue_committed_reply(&self, run: &str) -> anyhow::Result<Option<DeliveryView>> {
        use crate::storage::db::queries::runs::connector_admission as replies;
        let mut tx = self.database.write_transaction().await?;
        let text = replies::capture_reply(&mut tx, run).await?;
        tx.commit().await?;
        let Some(text) = text else {
            return Ok(None);
        };
        let capture =
            crate::runs::admission::delegated_connectors::reply_binding(&self.database, run)
                .await?;
        let operation = format!("reply_{}", digest(run.as_bytes()));
        let too_long = text.chars().count() > capture.service.message_limit();
        let text = if too_long {
            "The answer is too long for this service. Open this Bot's chat in Kanto to read the full answer."
        } else {
            &text
        };
        let view = self.enqueue_reply(&operation, &capture, text).await?;
        let mut tx = self.database.write_transaction().await?;
        replies::record_reply_delivery(&mut tx, run, &view.id).await?;
        if too_long {
            db::audit(&mut tx, &capture.connection_id, "reply_too_long", now()?,
                "Canonical answer exceeded the service message limit. A short notice was queued; the full answer remains in Kanto.", Some(run)).await?;
        }
        tx.commit().await?;
        Ok(Some(view))
    }
    pub(crate) async fn enqueue_completed_replies(&self) -> anyhow::Result<()> {
        use crate::storage::db::queries::runs::connector_admission as replies;
        for run in replies::completed_replies(&self.database).await? {
            if self.lifecycle.is_stopping()
                || self
                    .owner_stopping
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            if let Err(error) = self.enqueue_committed_reply(&run).await {
                if error.downcast_ref::<db::DeliveryQueueFull>().is_some() {
                    // No send was attempted. Retry this same reply when capacity returns.
                    continue;
                }
                // Never loop indefinitely or post a shortened/private/error
                // reconstruction. Durable support failure is visible activity.
                let mut tx = self.database.write_transaction().await?;
                if let Some(bound) = replies::bound(&mut tx, &run).await? {
                    db::audit(&mut tx, &bound.authority.connection_id, "reply_unconfirmed", now()?, "Canonical reply admission/output was not confirmed. Existing delivery receipts remain authoritative; no new operation or automatic replay is issued.", Some(&run)).await?;
                }
                replies::block_reply(&mut tx, &run).await?;
                tx.commit().await?;
            }
        }
        Ok(())
    }
    pub(super) async fn authorize_delegated_claim(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
        capture: &BindingCapture,
    ) -> anyhow::Result<()> {
        if let Some(run) = &capture.work_run_id {
            if let Some(bound) =
                crate::storage::db::queries::runs::connector_admission::bound(tx, run).await?
            {
                let a = &bound.authority;
                anyhow::ensure!(
                    !bound.stopped
                        && a.owner_id == capture.principal_id
                        && a.bot_id == capture.bot_id
                        && a.connection_id == capture.connection_id
                        && a.connection_revision == capture.connection_revision
                        && a.binding_revision == capture.binding_revision
                        && a.restrictions.destination == capture.destination,
                    "Original delegated reply authority changed before claim."
                );
                crate::policy::connector_delegation::require_current(tx, a).await?;
                anyhow::ensure!(
                    crate::storage::db::queries::runs::connector_admission::thread_current(
                        tx,
                        a,
                        bound.chat_id
                    )
                    .await?,
                    "Original delegated reply thread changed before claim."
                );
            }
        }
        Ok(())
    }
    pub(super) async fn authorize_captured_work(
        &self,
        capture: &BindingCapture,
    ) -> anyhow::Result<()> {
        if let Some(run) = &capture.work_run_id {
            let loaded = crate::runs::service::load_recovered_execution(&self.database, run)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Original work run is unavailable."))?;
            anyhow::ensure!(
                loaded.denial.is_none()
                    && loaded.execution.1.execution_principal.as_deref()
                        == Some(capture.principal_id.as_str())
                    && loaded.execution.1.bot_id.as_deref() == Some(capture.bot_id.as_str()),
                "Original work authority was revoked or belongs to a different bot."
            );
            if let Some(authority) = &loaded.execution.1.connector_delegation {
                // Replies may be sent after Completed, but never to another
                // grant/thread or after sender/session/resource revocation.
                let mut tx = self.database.transaction().await?;
                crate::policy::connector_delegation::require_current(&mut tx, authority).await?;
                anyhow::ensure!(
                    authority.connection_id == capture.connection_id
                        && authority.connection_revision == capture.connection_revision
                        && authority.binding_revision == capture.binding_revision
                        && authority.restrictions.destination == capture.destination,
                    "Original delegated work cannot notify a different connector thread."
                );
                tx.commit().await?;
            }
            anyhow::ensure!(
                !matches!(
                    loaded.execution.0,
                    kanto_contracts::runs::RunLifecycleState::Cancelling
                        | kanto_contracts::runs::RunLifecycleState::Cancelled
                        | kanto_contracts::runs::RunLifecycleState::Interrupted
                ),
                "Original work was cancelled/interrupted before external delivery."
            );
        }
        Ok(())
    }
    pub async fn inspect_delivery(
        &self,
        principal: &Principal,
        request: ConnectorDeliveryRequest,
    ) -> anyhow::Result<Option<DeliveryView>> {
        validate_id(&request.operation_id)?;
        let id = format!(
            "send_{}",
            digest(&serde_json::to_vec(&(
                principal.user_id(),
                &request.operation_id
            ))?)
        );
        self.delivery_by_id(principal, &id).await
    }

    pub(crate) async fn delivery_by_id(
        &self,
        principal: &Principal,
        id: &str,
    ) -> anyhow::Result<Option<DeliveryView>> {
        db::delivery(&self.database, principal.user_id(), id).await
    }

    pub async fn test_message(
        &self,
        caller: &AuthenticatedCaller,
        request: TestConnectorMessage,
    ) -> anyhow::Result<DeliveryView> {
        self.require_caller(caller)?;
        let principal = caller.principal();
        let mut tx = self.database.transaction().await?;
        let record = db::get(&mut tx, principal.user_id(), &request.connection.id)
            .await?
            .filter(|record| {
                record.definition.revision == request.connection.expected_revision
                    && record.status != ConnectorStatus::Retired
            })
            .ok_or(ConnectorRevisionConflict)?;
        tx.commit().await?;
        let capture = BindingCapture {
            principal_id: principal.user_id().into(),
            bot_id: record.definition.draft.bot_id,
            connection_id: request.connection.id,
            connection_revision: request.connection.expected_revision,
            binding_revision: request.expected_binding_revision,
            service: record.definition.draft.service,
            destination: request.destination,
            work_run_id: None,
        };
        self.enqueue_guarded(
            &request.operation_id,
            &capture,
            &request.text,
            None,
            Some(caller),
        )
        .await
        .map_err(|failure| {
            if failure.is::<db::BindingChanged>() {
                ConnectorRevisionConflict.into()
            } else if failure.is::<db::DeliveryQueueFull>() {
                ConnectorRefused(failure.to_string()).into()
            } else {
                failure
            }
        })
    }
    /// Same exact binding path for an accepted reply and a minimal hook status.
    /// The caller must also enforce current accepted-work cancellation/budgets;
    /// this integration enforces current connector/principal/Bot/platform grants.
    pub async fn enqueue_notification(
        &self,
        operation_id: &str,
        capture: &BindingCapture,
        text: &str,
    ) -> anyhow::Result<DeliveryView> {
        anyhow::ensure!(
            capture.work_run_id.is_some(),
            "Original work must be bound before a hook notification."
        );
        let gate = self.notification_gate.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "Current hook notification authority is not installed; no message accepted."
            )
        })?;
        gate(operation_id.into()).await?;
        self.enqueue_guarded(operation_id, capture, text, Some(operation_id), None)
            .await
    }
    pub async fn enqueue_reply(
        &self,
        operation_id: &str,
        capture: &BindingCapture,
        text: &str,
    ) -> anyhow::Result<DeliveryView> {
        anyhow::ensure!(capture.work_run_id.is_some(),"Original normal work run must be bound before a reply/hook effect; external input does not grant authority.");
        self.enqueue_intent(operation_id, capture, text).await
    }
    pub(super) async fn enqueue_intent(
        &self,
        operation_id: &str,
        capture: &BindingCapture,
        text: &str,
    ) -> anyhow::Result<DeliveryView> {
        self.enqueue_guarded(operation_id, capture, text, None, None)
            .await
    }
    async fn enqueue_guarded(
        &self,
        operation_id: &str,
        capture: &BindingCapture,
        text: &str,
        hook_invocation_id: Option<&str>,
        caller: Option<&AuthenticatedCaller>,
    ) -> anyhow::Result<DeliveryView> {
        validate_id(operation_id).map_err(|error| ConnectorRefused(error.to_string()))?;
        anyhow::ensure!(
            !self.lifecycle.is_stopping(),
            ConnectorRefused("Runtime is stopping; no new external delivery was accepted.".into())
        );
        self.authorize_captured_work(capture).await?;
        validate_destination(capture.service, &capture.destination)
            .map_err(|error| ConnectorRefused(error.to_string()))?;
        anyhow::ensure!(
            capture.service.accepts_message(text),
            ConnectorRefused(
                "Message exceeds the service text limit; no automatic splitting or posts occur."
                    .into()
            )
        );
        let id = format!(
            "send_{}",
            digest(&serde_json::to_vec(&(&capture.principal_id, operation_id))?)
        );
        let mut tx = self.database.write_transaction().await?;
        if let Some(caller) = caller {
            caller.verify_in_transaction(&mut tx).await?;
        }
        self.authorize_delegated_claim(&mut tx, capture).await?;
        if let Some(invocation) = hook_invocation_id {
            let gate = self.notification_claim_gate.as_ref().ok_or_else(|| {
                anyhow::anyhow!(
                    "Connector final writer-bound hook notification gate is not installed."
                )
            })?;
            gate(&mut tx, invocation).await?;
        }
        let record = db::capture_current(
            &mut tx,
            &capture.principal_id,
            &capture.connection_id,
            capture.connection_revision,
            capture.binding_revision,
        )
        .await?;
        anyhow::ensure!(
            record.definition.draft.bot_id == capture.bot_id
                && record.definition.draft.service == capture.service,
            ConnectorRefused("Original bot/service binding is unavailable.".into())
        );
        anyhow::ensure!(
            record
                .definition
                .draft
                .access
                .permits_message(&capture.destination),
            ConnectorRefused("Destination/send/thread action is not permitted.".into())
        );
        let epochs = db::transport::epochs(&mut tx, &capture.principal_id, &capture.bot_id).await?;
        let payload = serde_json::to_string(&OutboundIntent {
            capture: capture.clone(),
            text: text.into(),
            hook_invocation_id: hook_invocation_id.map(str::to_owned),
            transport_epochs: epochs,
        })?;
        let hash = digest(payload.as_bytes());
        if let Some(caller) = caller {
            caller.verify_in_transaction(&mut tx).await?;
        }
        let result = db::enqueue(
            &mut tx,
            &id,
            &capture.principal_id,
            &capture.connection_id,
            capture.connection_revision,
            capture.binding_revision,
            &capture.bot_id,
            &payload,
            &hash,
            now()?,
        )
        .await?;
        tx.commit().await?;
        self.wake.notify_one();
        Ok(result)
    }
    pub(crate) async fn deliver_pending(&self) -> anyhow::Result<()> {
        use futures_util::{stream::FuturesUnordered, StreamExt};
        use std::time::Duration;
        use tokio::time::{self, Instant};

        let _worker = self.delivery_worker.lock().await;
        let mut busy = Vec::new();
        let mut running = FuturesUnordered::new();
        let mut error = None;
        let mut prune_at = Instant::now();
        loop {
            if error.is_none() && !self.delivery_stopping() {
                if Instant::now() >= prune_at {
                    if let Err(err) =
                        db::clear_unreconcilable_delivery_payloads(&self.database).await
                    {
                        error = Some(err);
                    }
                    prune_at = Instant::now() + Duration::from_secs(1);
                }
                // Only the head of an idle connection is eligible. Refill on
                // every completion without waiting for any other connection.
                while error.is_none()
                    && running.len() < MAX_PARALLEL_DELIVERIES
                    && !self.delivery_stopping()
                {
                    let row = match db::next_pending_delivery(&self.database, &busy).await {
                        Ok(Some(row)) => row,
                        Ok(None) => break,
                        Err(err) => {
                            error = Some(err);
                            break;
                        }
                    };
                    busy.push(row.connection_id.clone());
                    running.push(async move {
                        let connection = row.connection_id.clone();
                        (connection, self.deliver_one(row).await)
                    });
                }
            }
            if running.is_empty() {
                return error.map_or(Ok(()), Err);
            }
            // With a free slot, look for newly queued replies even if none of
            // the current requests finish. On failure or stop, drain claims.
            let refresh = error.is_none()
                && !self.delivery_stopping()
                && running.len() < MAX_PARALLEL_DELIVERIES;
            let completed = tokio::select! {
                completed = running.next() => completed,
                _ = time::sleep(Duration::from_millis(500)), if refresh => continue,
            };
            if let Some((connection, result)) = completed {
                busy.retain(|id| id != &connection);
                if let Err(err) = result {
                    error.get_or_insert(err);
                }
            }
        }
    }

    fn delivery_stopping(&self) -> bool {
        self.lifecycle.is_stopping()
            || self
                .owner_stopping
                .load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn deliver_one(&self, row: db::DeliveryRecord) -> anyhow::Result<()> {
        if self.delivery_stopping() {
            return Ok(());
        }
        let (id, intent) = match decode_intent(&row) {
            Ok(intent) => intent,
            Err(_) => {
                self.settle_delivery(
                    &row.id,
                    DeliveryState::Blocked,
                    None,
                    "Saved message data is invalid; no message sent.",
                )
                .await?;
                return Ok(());
            }
        };
        let capture = &intent.capture;
        if self.authorize_captured_work(capture).await.is_err() {
            self.settle_delivery(
                &row.id,
                DeliveryState::Blocked,
                None,
                "Original work was cancelled or its current grants were revoked; no message sent.",
            )
            .await?;
            return Ok(());
        }
        let mut tx = self.database.write_transaction().await?;
        let epochs =
            db::transport::current_epochs(&mut tx, &capture.principal_id, &capture.bot_id).await?;
        if epochs != Some(intent.transport_epochs) {
            db::settle_delivery(
                &mut tx,
                &row.id,
                DeliveryState::Blocked,
                None,
                "Original owner/Bot transport authority changed; no dispatch or replay.",
                now()?,
            )
            .await?;
            tx.commit().await?;
            return Ok(());
        }
        let record = db::capture_current(
            &mut tx,
            &row.principal_id,
            &capture.connection_id,
            capture.connection_revision,
            capture.binding_revision,
        )
        .await;
        let record = match record {
            Ok(record)
                if record.definition.draft.service == capture.service
                    && permits(
                        &record.definition.draft.access,
                        &capture.destination,
                        ConnectorAction::SendText,
                    )
                    && (capture.destination.thread_id.is_none()
                        || record
                            .definition
                            .draft
                            .access
                            .actions
                            .contains(&ConnectorAction::ReplyInThread)) =>
            {
                record
            }
            _ => {
                db::settle_delivery(
                    &mut tx,
                    &row.id,
                    DeliveryState::Blocked,
                    None,
                    "Original binding or permission was revoked before send.",
                    now()?,
                )
                .await?;
                tx.commit().await?;
                return Ok(());
            }
        };
        tx.commit().await?;
        let credentials = match self.resolve(&record).await {
            Ok(credentials) => credentials,
            Err(_) => {
                self.settle_delivery(
                    &row.id,
                    DeliveryState::Blocked,
                    None,
                    "Original credential was revoked before send.",
                )
                .await?;
                return Ok(());
            }
        };
        // Metadata checks do not send/read history. Actual platform grants
        // are an upper bound on saved checkboxes and are checked each time.
        let captured = async {
            let guard = network::CurrentConnector::capture(
                self,
                &record,
                Some(capture.binding_revision),
                None,
                Some((
                    capture.clone(),
                    intent.hook_invocation_id.clone(),
                    intent.transport_epochs,
                )),
            )
            .await?;
            self.http
                .capture(&record.principal_id, &record.definition.id, guard)
                .await
        }
        .await;
        let http = match captured {
            Ok(http) => http,
            Err(_) => {
                self.settle_delivery(
                    &row.id,
                    DeliveryState::Blocked,
                    None,
                    "Captured connector egress policy is unavailable; no message sent.",
                )
                .await?;
                return Ok(());
            }
        };
        let metadata = match adapters::credential_check(&http, capture.service, &credentials).await
        {
            Ok(metadata) => metadata,
            Err(error) => {
                self.failed_delivery_check(&row.id, &capture.connection_id, &error, false)
                    .await?;
                return Ok(());
            }
        };
        if Some(&metadata.identity) != record.identity.as_ref() {
            self.settle_delivery(
                &row.id,
                DeliveryState::Blocked,
                None,
                "Platform identity could not be reverified; no message sent.",
            )
            .await?;
            return Ok(());
        }
        if let Err(error) = adapters::permit_send(
            &http,
            capture.service,
            &credentials,
            &metadata,
            &capture.destination,
        )
        .await
        {
            self.failed_delivery_check(&row.id, &capture.connection_id, &error, true)
                .await?;
            return Ok(());
        }
        if self.authorize_captured_work(capture).await.is_err() {
            self.settle_delivery(
                &row.id,
                DeliveryState::Blocked,
                None,
                "Original work stopped while checking platform grants; no message sent.",
            )
            .await?;
            return Ok(());
        }
        if let Some(invocation) = &intent.hook_invocation_id {
            let allowed = match &self.notification_gate {
                Some(gate) => gate(invocation.clone()).await.is_ok(),
                None => false,
            };
            if !allowed {
                self.settle_delivery(&row.id,DeliveryState::Blocked,None,"Original current hook permission/budget/activation was revoked or unavailable; no notification sent.").await?;
                return Ok(());
            }
        }
        if self.delivery_stopping() {
            return Ok(());
        }
        let mut tx = self.database.write_transaction().await?;
        if db::transport::current_epochs(&mut tx, &capture.principal_id, &capture.bot_id).await?
            != Some(intent.transport_epochs)
            || db::capture_current(
                &mut tx,
                &row.principal_id,
                &capture.connection_id,
                capture.connection_revision,
                capture.binding_revision,
            )
            .await
            .is_err()
        {
            db::settle_delivery(
                &mut tx,
                &row.id,
                DeliveryState::Blocked,
                None,
                "Original binding was revoked while checking platform grants.",
                now()?,
            )
            .await?;
            tx.commit().await?;
            return Ok(());
        }
        let delegated = self.authorize_delegated_claim(&mut tx, capture).await;
        let hook = if let Some(invocation) = &intent.hook_invocation_id {
            match &self.notification_claim_gate {
                Some(gate) => gate(&mut tx, invocation).await,
                None => Err(anyhow::anyhow!(
                    "Writer-bound hook claim authority is unavailable."
                )),
            }
        } else {
            Ok(())
        };
        if delegated.is_err() || hook.is_err() {
            db::settle_delivery(&mut tx, &row.id, DeliveryState::Blocked, None, "Original sender/hook authority changed while waiting for the final physical claim; no send started.", now()?).await?;
            tx.commit().await?;
            return Ok(());
        }
        let claimed = db::claim_delivery(&mut tx, &row.id, now()?).await?;
        tx.commit().await?;
        if !claimed {
            return Ok(());
        }
        // Nothing after the durable claim looks up a replacement connection.
        // A swap can block queued sends but cannot move this accepted effect.
        let outcome = adapters::send(
            &http,
            capture.service,
            &credentials,
            &capture.destination,
            &intent.text,
            id,
        )
        .await;
        match outcome {
            adapters::SendOutcome::Sent(id) => {
                self.settle_delivery(
                    &row.id,
                    DeliveryState::Sent,
                    Some(&id),
                    "Platform confirmed the external message.",
                )
                .await?;
            }
            adapters::SendOutcome::RateLimited(delay) => {
                let mut tx = self.database.write_transaction().await?;
                db::retry_rate_limited_delivery(&mut tx, &row.id, delay, now()?).await?;
                tx.commit().await?;
            }
            adapters::SendOutcome::Rejected => {
                self.settle_delivery(
                    &row.id,
                    DeliveryState::Rejected,
                    None,
                    "Platform rejected the message; no automatic retry.",
                )
                .await?;
            }
            adapters::SendOutcome::Blocked => {
                self.settle_delivery(
                    &row.id,
                    DeliveryState::Blocked,
                    None,
                    "Connection or permission changed before the message was sent.",
                )
                .await?;
            }
            adapters::SendOutcome::Unknown => {
                self.settle_delivery(
                    &row.id,
                    DeliveryState::Unknown,
                    None,
                    "The message might have been sent and will not be retried.",
                )
                .await?;
            }
        }
        Ok(())
    }
    /// Reconcile a claimed/unknown send using an authenticated live echo, never
    /// by reading unrelated history or posting again. Telegram has no bot-send
    /// echo/idempotent query, so its unknown outcome remains explicitly unknown.
    pub(crate) async fn observe_delivery(
        &self,
        record: &db::ConnectionRecord,
        binding: i64,
        destination: &ExternalDestination,
        wire_id: &str,
        external_id: &str,
        text: &str,
    ) -> anyhow::Result<()> {
        let service = record.definition.draft.service;
        if service == ConnectorService::Telegram {
            return Ok(());
        }
        let mut matching = Vec::new();
        for row in db::uncertain_deliveries(
            &self.database,
            &record.definition.id,
            record.definition.revision,
            binding,
        )
        .await?
        {
            let (id, intent) = match decode_intent(&row) {
                Ok(intent) => intent,
                Err(_) => {
                    let cleanup = async {
                        let mut tx = self.database.write_transaction().await?;
                        db::discard_invalid_unknown(&mut tx, &row, now()?).await?;
                        tx.commit().await
                    }
                    .await;
                    if cleanup.is_err() {
                        tracing::warn!(connection_id = %row.connection_id, "Could not clear invalid delivery receipt");
                    }
                    continue;
                }
            };
            if intent.capture.service != service
                || intent.capture.principal_id != record.principal_id
                || intent.capture.destination != *destination
                || intent.text != text
            {
                continue;
            }
            let matches = match service {
                ConnectorService::Discord => adapters::discord::nonce(id) == wire_id,
                ConnectorService::Slack => adapters::slack::client_message_id(id) == wire_id,
                ConnectorService::Telegram => false,
            };
            if matches {
                matching.push(row.id);
            }
        }
        // A nonce collision is not proof of which effect happened.
        if matching.len() == 1 {
            let mut tx = self.database.write_transaction().await?;
            db::confirm_observed_delivery(&mut tx, &matching[0], external_id, now()?).await?;
            tx.commit().await?;
        }
        Ok(())
    }
    async fn failed_delivery_check(
        &self,
        delivery: &str,
        connection: &str,
        error: &anyhow::Error,
        permission_check: bool,
    ) -> anyhow::Result<()> {
        use adapters::CheckError;
        let rejected = matches!(
            error.downcast_ref::<CheckError>(),
            Some(CheckError::Rejected | CheckError::CredentialRejected)
        ) || (permission_check && error.downcast_ref::<CheckError>().is_none());
        let defer_connection = !permission_check
            || !rejected
            || matches!(
                error.downcast_ref::<CheckError>(),
                Some(CheckError::CredentialRejected)
            );
        let delay = match error.downcast_ref::<CheckError>() {
            Some(CheckError::RetryAfter(delay)) => *delay,
            _ => 30,
        };
        let reason = if rejected {
            "Platform rejected credentials or destination permissions. Check credentials, membership and scopes, then reconnect; no message sent."
        } else {
            "Platform metadata is unavailable or rate limited; queued for a delayed retry. No message sent."
        };
        let mut tx = self.database.write_transaction().await?;
        if rejected {
            db::settle_delivery(
                &mut tx,
                delivery,
                DeliveryState::Blocked,
                None,
                reason,
                now()?,
            )
            .await?;
        }
        if defer_connection {
            db::defer_delivery_checks(&mut tx, connection, delay, reason, now()?).await?;
        }
        tx.commit().await
    }

    async fn settle_delivery(
        &self,
        id: &str,
        state: DeliveryState,
        external: Option<&str>,
        reason: &'static str,
    ) -> anyhow::Result<()> {
        let mut tx = self.database.write_transaction().await?;
        db::settle_delivery(&mut tx, id, state, external, reason, now()?).await?;
        tx.commit().await
    }
}
