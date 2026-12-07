//! The provider capacity one media operation holds, shared by run tool calls and
//! foreground requests. The slot is taken before the first send and settles from
//! the real outcome. The owner decides which authority must still hold before a
//! send; the reservation itself is the same for every owner.
use crate::{
    configuration::network::{HttpDispatchEffect, HttpDispatchGuard},
    identity::Principal,
    projects::effect::LiveAuthority,
    providers::pools,
    storage::db::{Database, Transaction},
};
use kanto_contracts::{
    media_settings::{MediaKind, MediaState},
    providers::pools::{CapabilityRequirements, ModelSelection},
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

/// The account slot a media operation holds while it runs: the reservation chat takes
/// from the shared provider capacity. Media then cannot run on an account that is
/// busy, out of quota or cooling down, or beyond its concurrent limit.
pub(crate) struct Reservation {
    database: Database,
    owner: pools::Owner,
    accepted: pools::AcceptedSelection,
    reserved: pools::ReservedOperation,
    /// Set when the first send is authorized. From then on the operation may have
    /// reached the provider, so the slot is no longer free to give back.
    dispatching: tokio::sync::Mutex<bool>,
    /// Set once the provider acknowledged the send. The slot is then counted and
    /// released, so polling a long-running job never holds it.
    counted: AtomicBool,
}
impl Reservation {
    /// Fails at once when the account cannot take the operation. Unlike chat, a media
    /// operation does not wait for capacity held by another operation.
    pub(crate) async fn take(
        database: &Database,
        principal: &Principal,
        owner: pools::Owner,
        operation_id: &str,
        selection: &ModelSelection,
        kind: MediaKind,
    ) -> anyhow::Result<Self> {
        let ModelSelection::Direct {
            provider_id,
            account_id,
            ..
        } = selection
        else {
            anyhow::bail!("Only models on a connected account can be used by generate_media.");
        };
        let accepted = pools::accept_selection(
            database,
            principal.user_id(),
            selection.clone(),
            pools::EngineRouting::ExactOnly,
        )
        .await?;
        pools::synchronize_usage_quota(
            database,
            principal.user_id(),
            provider_id,
            account_id,
            crate::providers::usage_reporting::now(),
        )
        .await?;
        let required = CapabilityRequirements {
            operation: kind.operation(),
            input_tokens: 0,
            output_tokens: 0,
            input_modalities: vec![],
            output_modalities: vec![],
            tools: false,
            forced_tool_choice: false,
            reasoning: None,
        };
        let reserved = pools::reserve_owned(
            database,
            &accepted,
            &owner,
            operation_id,
            &required,
            &pools::Continuity::Portable { preferred: None },
            crate::providers::usage_reporting::now(),
        )
        .await
        .map_err(refused)?;
        Ok(Self {
            database: database.clone(),
            owner,
            accepted,
            reserved,
            dispatching: tokio::sync::Mutex::new(false),
            counted: AtomicBool::new(false),
        })
    }

    /// Called before every send. Each send runs the owner's live checks against the
    /// database, so a cancel or a revoked grant stops it even when no poll has seen
    /// it yet. The first send also moves the reservation to dispatching, once.
    async fn authorize_send(&self) -> anyhow::Result<()> {
        let mut dispatching = self.dispatching.lock().await;
        if *dispatching {
            return pools::check_owned_dispatch(
                &self.database,
                &self.accepted,
                &self.reserved,
                &self.owner,
            )
            .await;
        }
        pools::begin_owned_dispatch(&self.database, &self.accepted, &self.reserved, &self.owner)
            .await?;
        *dispatching = true;
        Ok(())
    }

    /// Counts an acknowledged long-running job inside the writer that records its job
    /// name, so the count and the name commit together. The job's later polls hold no
    /// capacity. Returns false when the reservation was not open to count; the name is
    /// still recorded in that case, because the provider accepted the job.
    pub(crate) async fn count_acknowledged_in(
        &self,
        tx: &mut Transaction<'_>,
    ) -> anyhow::Result<bool> {
        pools::settle_operation_in(
            tx,
            &self.accepted,
            &self.reserved,
            pools::AttemptOutcome::Completed {
                reported_tokens: None,
            },
            crate::providers::usage_reporting::now(),
        )
        .await
    }

    /// Called once the writer that counted the send has committed. Settling this
    /// reservation afterwards is then a no-op.
    pub(crate) fn mark_counted(&self) {
        self.counted.store(true, Ordering::SeqCst);
    }

    /// The owner's live checks, read-only. Nothing is reserved, counted or marked.
    pub(crate) async fn check_live(&self) -> anyhow::Result<()> {
        pools::check_owned_dispatch(&self.database, &self.accepted, &self.reserved, &self.owner)
            .await
    }

    pub(crate) async fn dispatch_started(&self) -> bool {
        *self.dispatching.lock().await
    }

    /// The realtime actor has sole custody of this send and its first writer.
    pub(crate) async fn begin_send_in(&self, tx: &mut Transaction<'_>) -> anyhow::Result<()> {
        pools::begin_owned_dispatch_in(tx, &self.accepted, &self.reserved, &self.owner).await
    }

    pub(crate) async fn mark_dispatching(&self) {
        *self.dispatching.lock().await = true;
    }

    /// Settle from how the operation ended, `None` when it did not report. A slot
    /// that never began dispatching was not sent and gives its slot back. After that,
    /// a result or a refusal from the provider does too, because nothing is left
    /// running. An unconfirmed send stays unknown and keeps the slot, as for chat.
    pub(crate) async fn settle(&self, ended: Option<MediaState>, reported_tokens: Option<u64>) {
        if self.counted.load(Ordering::SeqCst) {
            return;
        }
        let outcome = match (*self.dispatching.lock().await, ended) {
            (false, _) => pools::AttemptOutcome::NotSent,
            (true, Some(MediaState::Completed | MediaState::Failed)) => {
                pools::AttemptOutcome::Completed { reported_tokens }
            }
            (true, _) => pools::AttemptOutcome::Unknown,
        };
        self.record(outcome).await;
    }

    async fn record(&self, outcome: pools::AttemptOutcome) {
        let settled = pools::settle_operation(
            &self.database,
            &self.accepted,
            &self.reserved,
            outcome,
            crate::providers::usage_reporting::now(),
        )
        .await;
        if !matches!(settled, Ok(true)) {
            tracing::warn!(
                ?settled,
                "A media operation's account reservation was not settled"
            );
        }
    }
}

/// A refused reservation, in words the user can act on.
fn refused(error: anyhow::Error) -> anyhow::Error {
    let Some(pools::Failure::NoRoutes(routes)) = error.downcast_ref::<pools::Failure>() else {
        return error;
    };
    let reasons = routes
        .iter()
        .flat_map(|route| &route.reasons)
        .map(|reason| reason.label())
        .collect::<Vec<_>>()
        .join(", ");
    anyhow::anyhow!("The account for this model cannot be used now ({reasons}). Nothing was sent.")
}

/// The send guard of one reserved operation. Each send checks the owner's own
/// authority first, if it has one, then the owner's live state in the reservation
/// writer. A run passes its live effect authority. A foreground operation passes none:
/// its captured proof, record, project and chat are checked by the reservation writer.
pub(crate) struct ReservedDispatch {
    authority: Option<LiveAuthority>,
    reservation: Arc<Reservation>,
}
impl ReservedDispatch {
    pub(crate) fn new(authority: Option<LiveAuthority>, reservation: Arc<Reservation>) -> Self {
        Self {
            authority,
            reservation,
        }
    }

    async fn send(&self) -> anyhow::Result<()> {
        self.check_authority().await?;
        self.reservation.authorize_send().await?;
        self.check_authority().await
    }
    /// The read-only proof after the final transport wait: the original owner, its proof
    /// and the cancel state are checked again. It reserves, counts and marks nothing.
    async fn after_transport(&self) -> anyhow::Result<()> {
        self.check_authority().await?;
        self.reservation.check_live().await?;
        self.check_authority().await
    }
    async fn check_authority(&self) -> anyhow::Result<()> {
        match &self.authority {
            Some(authority) => authority().await,
            None => Ok(()),
        }
    }
}
impl HttpDispatchGuard for ReservedDispatch {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.send())
    }
    fn authorize_effect(
        &self,
        effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            if effect == HttpDispatchEffect::Current {
                self.after_transport().await
            } else {
                self.send().await
            }
        })
    }
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.after_transport())
    }
}
