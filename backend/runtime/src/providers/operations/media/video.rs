//! Record provider job names, then poll and save results while access still holds.
use super::{now, Failure, MediaEffects, OutputFile, RefreshLocks};
use crate::{
    configuration::network::{CapturedHttpClient, HttpDispatchEffect, HttpDispatchGuard},
    identity::Principal,
    providers::{
        adapter::{MediaCall, ProviderAdapter},
        data::AdapterClient,
        inference::attempt::AttemptControl,
    },
    resources::RuntimeLifecycle,
    storage::db::{
        queries::{media_remote_jobs as remote_queries, media_settings as settings_queries},
        Database,
    },
};
use kanto_contracts::{
    media_settings::{MediaOperationView, MediaState, MediaUsage},
    providers::{metadata::Model, pools::ModelSelection},
};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::time::Instant;

/// The provider's name for an acknowledged job. The adapter checks it against the model
/// before any request uses it. `usage` is what the acknowledgement itself reported, if
/// anything; it is journaled with the operation when the job is acknowledged.
pub struct VideoJob {
    pub(crate) name: String,
    pub(crate) usage: MediaUsage,
}

/// What one poll of a job found. `Unknown` is a state the adapter does not recognise: the
/// job may already have finished, so the outcome stays unknown and nothing is polled again.
pub enum VideoPoll {
    Running,
    Done(VideoFile),
    Failed(String),
    Unknown(&'static str),
}

/// A finished job's download location, already checked to be the provider's own origin.
/// It may carry access, so it is never logged, shown or persisted.
pub struct VideoFile {
    pub(crate) uri: String,
}

const POLL_INTERVAL: Duration = Duration::from_secs(5);
const RETRY_INTERVAL: Duration = Duration::from_secs(30);
const FOLLOW_DEADLINE: Duration = Duration::from_secs(30 * 60);
/// How often a waiting job re-reads its operation for a cancel or a stop.
const STOP_CHECK: Duration = Duration::from_secs(1);

const CANCELLED: &str = "You cancelled this video. The provider may still finish it and bill for it; Kanto stopped checking.";
const DEADLINE: &str = "Kanto stopped checking this video after 30 minutes. The provider may still finish it and bill for it.";
const ACCESS_CHANGED: &str =
    "Your access to this video changed before its result was saved. It was not downloaded.";
const JOB_GONE: &str =
    "The provider no longer reports this video job. It may have finished; Kanto stopped checking.";
const RUN_ENDED: &str = "The run that asked for this video was cancelled or ended before its result was saved. The provider may still finish it and bill for it; Kanto stopped checking.";

impl MediaEffects {
    /// Saves the job and usage even if access changed after the provider accepted it.
    pub(crate) async fn acknowledge_remote(
        &self,
        principal: &Principal,
        view: &mut MediaOperationView,
        job: VideoJob,
        reservation: Option<&super::dispatch::Reservation>,
    ) -> Result<(), Failure> {
        let at = now()?;
        let expected = view.revision;
        let mut next = view.clone();
        next.revision = expected.checked_add(1).ok_or(Failure::Conflict)?;
        // Provider-reported usage is kept with the operation from acknowledgement on, so a
        // restart and the saved result keep it. Nothing is estimated when none is reported.
        next.usage = job.usage.clone();
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let held = remote_queries::proof_current(&mut tx, principal.user_id(), &next.operation_id)
            .await
            .map_err(|_| Failure::Unavailable)?;
        if !held {
            next.state = MediaState::OutcomeUnknown;
            next.explanation = Some(
                "The provider accepted this video, but your access changed before Kanto could follow it. It was not downloaded."
                    .into(),
            );
        }
        if !settings_queries::transition(&mut tx, principal.user_id(), &next, expected, None, at)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            return Err(Failure::Conflict);
        }
        if !remote_queries::bind_remote_operation(
            &mut tx,
            principal.user_id(),
            &next.operation_id,
            &job.name,
        )
        .await
        .map_err(|_| Failure::Unavailable)?
        {
            return Err(Failure::Conflict);
        }
        // The send is counted in this same writer, so the job name and its count commit
        // together. A crash before the commit leaves neither, and nothing is re-sent.
        if let Some(reservation) = reservation {
            if !reservation
                .count_acknowledged_in(&mut tx)
                .await
                .map_err(|_| Failure::Unavailable)?
            {
                tracing::warn!(
                    "A video job was acknowledged, but its account reservation was not open to count."
                );
            }
        }
        tx.commit().await.map_err(|_| Failure::Unavailable)?;
        if let Some(reservation) = reservation {
            reservation.mark_counted();
        }
        *view = next;
        Ok(())
    }

    /// Follow a job until it finishes, is stopped, or reaches its deadline.
    pub(crate) async fn follow_remote_job(
        &self,
        principal: &Principal,
        mut view: MediaOperationView,
        transport: &CapturedHttpClient,
        control: Arc<AttemptControl>,
        lifecycle: &RuntimeLifecycle,
    ) -> Result<MediaOperationView, Failure> {
        let deadline = Instant::now() + FOLLOW_DEADLINE;
        let mut poll_after = Instant::now();
        loop {
            let Some(job) =
                read_job(&self.database, principal.user_id(), &view.operation_id).await?
            else {
                return self.inspect(principal, &view.operation_id).await;
            };
            let at = Instant::now();
            if control.is_cancelled() || job.cancel_requested {
                return self.stop_following(principal, view, CANCELLED).await;
            }
            // Run cancellation also stops jobs that no longer have a live attempt.
            if job.source_run.is_some() && job.source_run_open != Some(true) {
                return self.stop_following(principal, view, RUN_ENDED).await;
            }
            if at >= deadline {
                return self.stop_following(principal, view, DEADLINE).await;
            }
            if at < poll_after {
                tokio::select! {
                    () = tokio::time::sleep_until((at + STOP_CHECK).min(deadline)) => {}
                    () = lifecycle.wait_for_stop() => return Ok(view),
                }
                continue;
            }
            // Polls and downloads are read-only. Stop waiting on them promptly;
            // the acknowledged generation POST is never dropped or retried here.
            let polled = tokio::select! {
                biased;
                () = control.cancelled() => return self.stop_following(principal, view, CANCELLED).await,
                () = tokio::time::sleep_until(deadline) => return self.stop_following(principal, view, DEADLINE).await,
                result = self.poll_remote(principal, &view, &job, transport, &control) => result,
            };
            match polled {
                Ok(VideoPoll::Running) => {
                    poll_after = at + POLL_INTERVAL;
                }
                Ok(VideoPoll::Failed(reason)) => {
                    view.explanation = Some(reason);
                    self.settle(principal, &mut view, MediaState::Failed, None)
                        .await?;
                    return Ok(view);
                }
                // An unrecognised state is not evidence of a result or of a refund, so the
                // outcome stays unknown and the job is not polled again.
                Ok(VideoPoll::Unknown(reason)) => {
                    return self.stop_following(principal, view, reason).await;
                }
                Ok(VideoPoll::Done(file)) => {
                    let downloaded = tokio::select! {
                        biased;
                        () = control.cancelled() => return self.stop_following(principal, view, CANCELLED).await,
                        () = tokio::time::sleep_until(deadline) => return self.stop_following(principal, view, DEADLINE).await,
                        result = self.download_remote(principal, &view, transport, &control, &file) => result,
                    };
                    let output = match downloaded {
                        Ok(output) => output,
                        Err(Failure::Forbidden) => {
                            return self.stop_following(principal, view, ACCESS_CHANGED).await
                        }
                        Err(_) => {
                            // The job finished but its bytes did not arrive. Polling and
                            // downloading again is safe; nothing was saved yet.
                            poll_after = at + RETRY_INTERVAL;
                            continue;
                        }
                    };
                    return match self
                        .import(
                            principal,
                            &job.project,
                            job.chat,
                            job.source_run.as_deref(),
                            &mut view,
                            output,
                        )
                        .await
                    {
                        Ok(()) => Ok(view),
                        Err(Failure::Forbidden) => {
                            self.stop_following(principal, view, ACCESS_CHANGED).await
                        }
                        Err(error) => Err(error),
                    };
                }
                Err(Failure::Forbidden) => {
                    return self.stop_following(principal, view, ACCESS_CHANGED).await
                }
                Err(Failure::Invalid) => {
                    return self.stop_following(principal, view, JOB_GONE).await
                }
                Err(_) => {
                    poll_after = at + RETRY_INTERVAL;
                }
            }
        }
    }

    /// Ends following without a new send. The operation keeps its outcome as unknown,
    /// because the provider may still finish the job.
    async fn stop_following(
        &self,
        principal: &Principal,
        mut view: MediaOperationView,
        reason: &str,
    ) -> Result<MediaOperationView, Failure> {
        view.explanation = Some(reason.into());
        self.settle(principal, &mut view, MediaState::OutcomeUnknown, None)
            .await?;
        Ok(view)
    }

    async fn poll_remote(
        &self,
        principal: &Principal,
        view: &MediaOperationView,
        job: &remote_queries::RemoteJob,
        transport: &CapturedHttpClient,
        control: &Arc<AttemptControl>,
    ) -> Result<VideoPoll, Failure> {
        let (adapter, client, model, credential) = self
            .remote_request(principal, view, transport, control)
            .await?;
        let locks = RefreshLocks::default();
        let call = MediaCall {
            client: &client,
            model: &model,
            credential: &credential,
            locks: &locks,
        };
        let acknowledged = VideoJob {
            name: job.remote.clone(),
            usage: MediaUsage::default(),
        };
        adapter.poll_video(call, &acknowledged).await
    }

    async fn download_remote(
        &self,
        principal: &Principal,
        view: &MediaOperationView,
        transport: &CapturedHttpClient,
        control: &Arc<AttemptControl>,
        file: &VideoFile,
    ) -> Result<OutputFile, Failure> {
        let (adapter, client, model, credential) = self
            .remote_request(principal, view, transport, control)
            .await?;
        let locks = RefreshLocks::default();
        let call = MediaCall {
            client: &client,
            model: &model,
            credential: &credential,
            locks: &locks,
        };
        adapter.download_video(call, file).await
    }

    /// The adapter and its client over the captured egress, the admitted model,
    /// and the account's current credential. Polls and downloads take no refresh
    /// lock: Gemini API-key authentication never rotates a token.
    async fn remote_request(
        &self,
        principal: &Principal,
        view: &MediaOperationView,
        transport: &CapturedHttpClient,
        control: &Arc<AttemptControl>,
    ) -> Result<(&'static dyn ProviderAdapter, AdapterClient, Model, String), Failure> {
        self.authorize_account(principal, &view.provider_id, &view.account_id)
            .await?;
        let (_, observation) = crate::providers::accounts::scoped::account_observation(
            &self.database,
            principal.user_id(),
            &view.provider_id,
            &view.account_id,
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        let ModelSelection::Direct { protocol, .. } = &view.selection else {
            return Err(Failure::Invalid);
        };
        let model = observation
            .models
            .iter()
            .find(|m| m.id == view.model_id && m.protocol == *protocol)
            .ok_or(Failure::Conflict)?
            .clone();
        let credential = crate::credentials::service::credential(
            &self.database,
            self.custody.store(),
            &view.account_id,
        )
        .await
        .map_err(|_| Failure::Unavailable)?
        .ok_or(Failure::Forbidden)?;
        let adapter = crate::providers::adapters::account_adapter(
            &self.database,
            &view.provider_id,
            Some(&view.account_id),
        )
        .await
        .map_err(|_| Failure::Unsupported)?;
        let guard = Arc::new(RemoteSend {
            database: self.database.clone(),
            principal: principal.user_id().to_owned(),
            operation: view.operation_id.clone(),
            control: control.clone(),
        });
        guard.check().await.map_err(|_| Failure::Forbidden)?;
        let client =
            AdapterClient::from_captured(transport.clone(), self.database.clone(), adapter)
                .with_dispatch_guard(guard)
                .with_token_received(crate::credentials::service::rotation_callback(
                    &self.database,
                    self.custody.store(),
                    Some(view.account_id.as_str()),
                ));
        Ok((adapter, client, model, credential))
    }
}

/// The guard of one poll or download. Each request re-reads, in its own writer, that the
/// operation is not cancelled, that its original proof holds and that its project is still
/// granted, so a stop takes effect at the boundary of the next request. A foreground proof
/// does not carry the project grant, so the grant is read here for both the initial and the
/// final check.
pub(crate) struct RemoteSend {
    pub(crate) database: Database,
    pub(crate) principal: String,
    pub(crate) operation: String,
    pub(crate) control: Arc<AttemptControl>,
}
impl RemoteSend {
    async fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.control.is_cancelled(), "The video was cancelled.");
        let mut tx = self.database.write_transaction().await?;
        let job = remote_queries::remote_job(&mut tx, &self.principal, &self.operation).await?;
        let Some(job) = job.filter(|job| !job.cancel_requested) else {
            anyhow::bail!("The video was cancelled.");
        };
        anyhow::ensure!(
            remote_queries::proof_current(&mut tx, &self.principal, &self.operation).await?,
            "The video's original access changed."
        );
        anyhow::ensure!(
            settings_queries::authorize(&mut tx, &self.principal, Some(job.project.as_str()))
                .await
                .is_ok(),
            "The video's project access changed."
        );
        tx.commit().await?;
        // Shutdown can cancel while the proof writer is queued. Refuse after
        // the last await, before this guard hands the request to transport.
        self.control.ensure_active()
    }
}
impl HttpDispatchGuard for RemoteSend {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.check())
    }
    fn authorize_effect(
        &self,
        _effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.check())
    }
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.check())
    }
}

async fn read_job(
    database: &Database,
    principal: &str,
    operation: &str,
) -> Result<Option<remote_queries::RemoteJob>, Failure> {
    let mut tx = database
        .transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    let job = remote_queries::remote_job(&mut tx, principal, operation)
        .await
        .map_err(|_| Failure::Unavailable)?;
    tx.rollback().await.map_err(|_| Failure::Unavailable)?;
    Ok(job)
}
