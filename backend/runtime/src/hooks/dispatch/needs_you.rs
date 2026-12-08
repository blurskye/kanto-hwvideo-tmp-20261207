//! Runs the user's Needs you hooks for one new thing that needs them, once.
//! The thing belongs to no run, so each one gets its own capture, named by the
//! person and the thing; asking again for the same thing runs nothing twice.

use super::*;
use sha2::{Digest, Sha256};

/// Runs every enabled Needs you hook that applies to this thing. Returns what ran.
/// A hook never blocks anything, and nothing here is retried: a command that did not
/// confirm stays unknown, as with any other hook.
pub async fn needs_you(
    resources: &RuntimeResources,
    principal: &Principal,
    payload: NeedsYouPayload,
) -> Result<Vec<HookInvocationView>> {
    ensure!(
        principal.is_admin(),
        "Hooks require current administrator authority."
    );
    let Some(installation) = resources.hook_installation.clone() else {
        return Ok(vec![]);
    };
    let digest = data_encoding::HEXLOWER.encode(&Sha256::digest(
        format!("{}\0{}", principal.user_id(), payload.event_id).as_bytes(),
    ));
    let capture_id = format!("needs-you:{}", &digest[..32]);
    let mut tx = resources.store.database.write_transaction().await?;
    let capture = match q::load_capture(&mut tx, principal.user_id(), &capture_id).await? {
        Some(existing) => existing,
        None => {
            let hooks = q::applicable_needs_you(
                &mut tx,
                principal.user_id(),
                payload.project.as_deref(),
                payload.bot.as_deref(),
            )
            .await?;
            if hooks.is_empty() {
                tx.rollback().await?;
                return Ok(vec![]);
            }
            let record = q::CaptureRecord {
                id: capture_id.clone(),
                principal_id: principal.user_id().into(),
                run_id: None,
                is_test: false,
                directory_id: payload.project.clone(),
                bot_id: payload.bot.clone(),
                connectors: vec![],
                hooks,
            };
            q::insert_capture(&mut tx, &record).await?;
            record
        }
    };
    let tool_policy_revision =
        crate::policy::settings::ToolPolicies::capture(&mut tx, principal.user_id(), None)
            .await?
            .revision;
    tx.commit().await?;
    let database = resources.store.database.clone();
    let owner = principal.user_id().to_owned();
    let live: LiveAuthority = Arc::new(move || {
        let (database, owner) = (database.clone(), owner.clone());
        Box::pin(async move {
            ensure!(
                q::authorized(&database, &owner).await?,
                "Hook principal was revoked."
            );
            Ok(())
        })
    });
    let context = HookContext {
        background_job: false,
        checkout: None,
        #[cfg(unix)]
        project_copy: None,
        #[cfg(unix)]
        run_sandbox: None,
        resources: resources.clone(),
        principal: principal.clone(),
        file_directory_id: None,
        capture: Arc::new(capture),
        tool_policy_revision,
        live,
        reserve: Arc::new(|seconds| {
            Box::pin(async move {
                ensure!(seconds <= 300, "Hook time budget exceeded.");
                Ok(())
            })
        }),
        connectors: vec![],
        expected_event: Some(HookEventKind::NeedsYou),
    };
    let event = HookEvent {
        id: format!("needs-you-{}", &digest[..32]),
        kind: HookEventKind::NeedsYou,
        tool_kind: None,
        command: None,
        file: None,
        file_target: None,
        intent_fingerprint: None,
        file_targets_observable: false,
        file_absent: false,
        original_outcome: None,
        needs_you: Some(payload),
    };
    Ok(dispatch(&context, event, &installation).await?.invocations)
}
