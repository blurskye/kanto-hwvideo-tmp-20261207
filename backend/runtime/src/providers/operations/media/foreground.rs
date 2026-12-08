//! Foreground media: one operation the user asked for directly in an open app. It
//! uses the account and model saved for its kind, and the same admission,
//! reservation and settlement as a run's media tool call. It starts no run or task.
//! Its chat, if it has one, is checked in the acceptance writer, and it never falls back
//! to another account or model. Its proof is the original caller: captured at acceptance,
//! then checked at every send, poll and import.
use super::{dispatch, Failure, MediaEffects};
use crate::{
    configuration::media_settings,
    identity::caller::AuthenticatedCaller,
    providers::{inference::attempt::AttemptControl, pools},
    resources::{OwnedWork, RuntimeLifecycle, RuntimeResources},
    storage::db::{queries::media_settings as queries, Database},
};
use kanto_contracts::{
    media_settings::{MediaIntent, MediaOperationView, MediaState},
    providers::pools::ModelSelection,
};
use std::{sync::Arc, time::Duration};

const CANCEL_POLL: Duration = Duration::from_millis(75);

/// Runs the operation as a task the runtime owns, so a dropped request cannot strand a
/// send mid-flight. The caller only waits for the settled view. A task that ends
/// without one leaves its record open for recovery, reported here as unknown.
pub async fn start_owned(
    resources: &RuntimeResources,
    caller: AuthenticatedCaller,
    intent: MediaIntent,
) -> Result<MediaOperationView, Failure> {
    let owned = resources.clone();
    let task = resources
        .handles
        .lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            start(&owned, &caller, intent).await
        });
    let Some(task) = task else {
        return Err(Failure::Unavailable);
    };
    task.await.unwrap_or(Err(Failure::Unknown))
}

/// Runs one foreground operation to a settled state and returns its view. The intent
/// is journaled with the caller's proof before any capacity is taken, so a cancel
/// finds it from then on.
pub async fn start(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    intent: MediaIntent,
) -> Result<MediaOperationView, Failure> {
    // Run and foreground ids are kept apart, so a media id never names a run.
    if !intent.operation_id.starts_with("media-") {
        return Err(Failure::Invalid);
    }
    let database = &resources.store.database;
    let principal = caller.principal();
    // The caller must have been admitted by this installed runtime, not merely by a
    // matching user id.
    caller
        .require_resources(database, principal.user_id(), &resources.credentials)
        .map_err(|_| Failure::Forbidden)?;
    let saved = media_settings::load(database, principal).await?;
    // The request names its own selection or none, and then the saved one is used.
    // A pool alias picks its account at send time, which foreground media does not do.
    let selection = intent
        .selection
        .clone()
        .or_else(|| saved.settings.selections.get(intent.body.kind()).clone())
        .ok_or(Failure::Invalid)?;
    let (provider_id, account_id) = match &selection {
        ModelSelection::Direct {
            provider_id,
            account_id,
            ..
        } => (provider_id.clone(), account_id.clone()),
        ModelSelection::PoolAlias { .. } => return Err(Failure::PoolAlias),
    };
    let media = MediaEffects::new(
        database.clone(),
        resources.credentials.clone(),
        resources.handles.blobs.clone(),
        resources.data_dir.clone(),
    );
    let admitted = media
        .admit_foreground(caller, intent, selection.clone())
        .await?;
    let mut view = admitted.view.clone();
    let operation_id = view.operation_id.clone();
    // The pool scope names the folder and chat that admission resolved.
    let scope = pools::MediaOwner {
        operation_id: operation_id.clone(),
        project_id: view.project_id.clone(),
        chat_id: view.chat_id,
    };
    let transport = match crate::providers::inference::network::capture(
        database,
        &resources.credentials,
        &resources.handles.provider_operations,
        principal.user_id(),
        &provider_id,
        Some(&account_id),
    )
    .await
    {
        Ok(transport) => transport,
        Err(_) => {
            return refuse(
                &media,
                principal,
                &mut view,
                "Provider egress could not be captured. Nothing was sent.",
            )
            .await
        }
    };
    let reservation = match dispatch::Reservation::take(
        database,
        principal,
        pools::Owner::Media(scope),
        &operation_id,
        &selection,
        view.kind,
    )
    .await
    {
        Ok(reservation) => Arc::new(reservation),
        Err(error) => return refuse(&media, principal, &mut view, error.to_string()).await,
    };
    let control = AttemptControl::new();
    let guard = Arc::new(dispatch::ReservedDispatch::new(None, reservation.clone()));
    let sent = tokio::select! {
        result = media.execute(
            principal,
            admitted,
            &transport,
            control.clone(),
            guard,
            Some(reservation.as_ref()),
        ) => result,
        result = cancel_when_requested(
            database,
            principal.user_id(),
            &operation_id,
            &resources.handles.lifecycle,
            &control,
        ) => result,
    };
    let executed = match sent {
        // A job the provider acknowledged is followed to its end. Its send is counted
        // now, so the account slot is released while the job runs.
        Ok(acknowledged) if acknowledged.state == MediaState::Dispatching => {
            tokio::select! {
                result = media.follow_remote_job(
                    principal,
                    acknowledged,
                    &transport,
                    control.clone(),
                    &resources.handles.lifecycle,
                ) => result,
                result = cancel_when_requested(
                    database,
                    principal.user_id(),
                    &operation_id,
                    &resources.handles.lifecycle,
                    &control,
                ) => result,
            }
        }
        other => {
            reservation
                .settle(
                    other.as_ref().ok().map(|view| view.state),
                    other.as_ref().ok().and_then(|view| view.usage.total_tokens),
                )
                .await;
            other
        }
    };
    match executed {
        Ok(settled) => Ok(settled),
        Err(_) => media.close_open(principal, &operation_id).await,
    }
}

/// Cancellation is durable, and every send checks it in the database before it starts.
/// This poll only stops the attempt's waits early, as a run's does. A send already made
/// keeps its own outcome, so this never resolves the attempt; the caller's execution does.
async fn cancel_when_requested(
    database: &Database,
    principal: &str,
    operation_id: &str,
    lifecycle: &RuntimeLifecycle,
    control: &AttemptControl,
) -> Result<MediaOperationView, Failure> {
    loop {
        // An unreadable state counts as cancelled, so nothing new is sent in doubt.
        if queries::cancel_requested(database, principal, operation_id)
            .await
            .ok()
            .flatten()
            .unwrap_or(true)
        {
            break;
        }
        tokio::select! {
            () = tokio::time::sleep(CANCEL_POLL) => {}
            () = lifecycle.wait_for_stop() => break,
        }
    }
    control.cancel();
    std::future::pending().await
}

/// Settles an accepted operation that was never sent. A request cancelled before it
/// was sent is settled as cancelled; anything else fails with the reason the user sees.
async fn refuse(
    media: &MediaEffects,
    principal: &crate::identity::Principal,
    view: &mut MediaOperationView,
    reason: impl Into<String>,
) -> Result<MediaOperationView, Failure> {
    let cancelled = matches!(
        queries::cancel_requested(&media.database, principal.user_id(), &view.operation_id).await,
        Ok(Some(true))
    );
    if cancelled {
        media
            .settle(principal, view, MediaState::CancelledBeforeDispatch, None)
            .await?;
    } else {
        view.explanation = Some(reason.into());
        media
            .settle(principal, view, MediaState::FailedBeforeDispatch, None)
            .await?;
    }
    Ok(view.clone())
}
