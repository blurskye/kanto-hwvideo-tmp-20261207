//! Layout probes of the original child futures only, never effect proof.
//! No child preparation/admission/provider/cleanup future below is polled. The
//! existing child_execution_tests owns the real cancellation journey.
use super::*;
use crate::accepted_fixture;
use crate::storage::db::test_support::{self, Fixture};
use std::mem::size_of_val;

fn layout<F: Future + ?Sized>(label: &str, future: &F) {
    // For a dyn Future this measures the actual heap object's dynamic layout,
    // NOT the size of its Pin<Box<_>> handle. It still says nothing about poll.
    let bytes = size_of_val(future);
    eprintln!("layout-only {label}: {bytes} bytes (not child/effect/poll-stack proof)");
    assert!(
        bytes <= 64 * 1024,
        "{label} suspended layout is {bytes} bytes"
    );
}

#[tokio::test]
async fn original_child_delegation_and_settlement_keep_leaf_layout_out_of_enclosing_scopes() {
    let fixture = Fixture::sqlite().await;
    test_support::seed_user(&fixture.database, "owner").await;
    let (resources, caller) = accepted_fixture::resources(&fixture).await;
    accepted_fixture::connect_file_account(&resources, &caller).await;
    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    let intent = serde_json::from_value(serde_json::json!({
        "chat_id":1,"prompt":"layout only","access_scope":"workspace_write",
        "preferred_provider_id":"custom","preferred_model_id":"fixture","preferred_account_id":"fixture",
    })).unwrap();
    let request = accepted_fixture::queue(&resources, &caller, intent, "allocation-parent").await;
    let context = accepted_fixture::context(&resources, &caller);

    // These real borrowed constructors expose the whole original type layout.
    // The child/agent labels are NOT accepted children or enabled profiles;
    // never poll them or count this probe as a positive/refusal child workflow.
    let delegated = delegate(
        &context,
        "allocation-parent",
        1,
        0,
        Delegate::Subagent("worker"),
        "layout only",
        false,
        false,
        None,
    );
    layout(
        "original delegation heap object",
        delegated.as_ref().get_ref(),
    );
    let registration = claim_child(&context, "allocation-child").unwrap().unwrap();
    let settled = run_worker(
        &context,
        registration,
        "allocation-child",
        "allocation-parent",
        1,
        &request,
    );
    layout(
        "original whole-child settlement heap object",
        settled.as_ref().get_ref(),
    );
    let executing = Box::pin(execute(
        &context,
        "allocation-child",
        "allocation-parent",
        1,
        &request,
    ));
    layout(
        "original child execution leaf",
        executing.as_ref().get_ref(),
    );
    let scoped = coordinator::run_in_project_scope(
        &context,
        &request,
        Box::pin(coordinator::run(
            &context,
            request.clone(),
            "allocation-child",
            1,
        )),
    );
    layout(
        "original project/run-owner scope heap object",
        scoped.as_ref().get_ref(),
    );

    drop(scoped);
    drop(executing);
    drop(settled);
    drop(delegated);
    assert!(
        service::load_execution(&fixture.database, "allocation-child")
            .await
            .unwrap()
            .is_none(),
        "a layout constructor never admits/executes a child"
    );
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    let retained = service::load_execution(&fixture.database, "allocation-parent")
        .await
        .unwrap()
        .unwrap()
        .1;
    assert!(
        retained == request,
        "layout probes never replace accepted snapshots"
    );
}
