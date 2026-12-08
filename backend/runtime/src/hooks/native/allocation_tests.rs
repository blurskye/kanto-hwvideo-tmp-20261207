//! Native borrowed-leaf layout probes. No hook action is polled.
//! The original file/hook/cancellation tests, not these sizes, must prove effects.
use super::*;
use crate::accepted_fixture;
use crate::storage::db::test_support::{self, Fixture};
use std::mem::size_of_val;

fn report<F: Future + ?Sized>(label: &str, future: &F) -> usize {
    let bytes = size_of_val(future);
    eprintln!("layout-only {label}: {bytes} bytes (not hook/effect/poll-stack proof)");
    bytes
}
fn bounded<F: Future + ?Sized>(label: &str, future: &F) {
    let bytes = report(label, future);
    assert!(
        bytes <= 64 * 1024,
        "{label} suspended layout is {bytes} bytes"
    );
}

#[tokio::test]
async fn original_native_hook_frames_exclude_the_installed_dispatch_leaf_layout() {
    let fixture = Fixture::sqlite().await;
    test_support::seed_user(&fixture.database, "owner").await;
    let (resources, caller) = accepted_fixture::resources(&fixture).await;
    accepted_fixture::connect_file_account(&resources, &caller).await;
    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    let intent = serde_json::from_value(serde_json::json!({
        "chat_id":1,"prompt":"layout only","access_scope":"workspace_write",
        "preferred_provider_id":"custom","preferred_model_id":"fixture","preferred_account_id":"fixture",
    })).unwrap();
    let request = accepted_fixture::queue(&resources, &caller, intent, "allocation-hooks").await;
    assert!(
        crate::runs::lifecycle::mark_running(&fixture.database, "allocation-hooks")
            .await
            .unwrap()
    );
    let installation = HookInstallation {
        events: NATIVE_EVENTS.to_vec(),
        ..Default::default()
    };
    let owner = crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "allocation-hooks")
        .unwrap()
        .unwrap();
    let hooks = Box::pin(load(
        &resources,
        &request,
        "allocation-hooks",
        &installation,
    ))
    .await
    .unwrap()
    .retain_owner(Some(owner));
    let context = Box::pin(hooks.context(HookEventKind::BeforeTool))
        .await
        .unwrap();
    let event = hooks.lifecycle_event(HookEventKind::BeforeTool, None);

    // Actual input values do not decide an async function's concrete layout.
    // An empty accepted hook set is not required-hook acceptance evidence.
    let observed = Box::pin(hooks.observe(event.clone()));
    bounded("original native observe leaf", observed.as_ref().get_ref());
    let gated = Box::pin(hooks.gate(event.clone()));
    bounded("original native gate leaf", gated.as_ref().get_ref());
    let captured = Box::pin(hooks.context(HookEventKind::BeforeTool));
    bounded("original native context leaf", captured.as_ref().get_ref());
    let dispatched = Box::pin(dispatch::dispatch(&context, event, &installation));
    // Diagnostic only. If the installed dispatcher's invocation/action poll frames overflow,
    // they may need a reviewed original leaf boundary in hooks/dispatch. Never suppress that
    // failure.
    report(
        "original installed hook dispatcher heap object",
        dispatched.as_ref().get_ref(),
    );

    drop(dispatched);
    drop(captured);
    drop(gated);
    drop(observed);
    drop(context);
    drop(hooks);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(
        crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "allocation-hooks")
            .unwrap()
            .is_some()
    );
}
