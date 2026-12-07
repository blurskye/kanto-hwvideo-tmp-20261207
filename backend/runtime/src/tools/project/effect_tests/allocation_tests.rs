//! Layout-only probes of the original borrowed dispatch/scopes.
//! size_of_val measures suspended layout, NOT poll-stack depth, authority, a
//! passing hook, physical mutation, cancellation or settlement. The existing
//! begun/waiting/hook tests remain the behavioral proof obligations.
use super::*;
use std::{future::Future, mem::size_of_val};

const SUSPENDED_LAYOUT_LIMIT: usize = 64 * 1024;

fn layout<F: Future>(label: &str, future: &F) {
    layout_bytes(label, size_of_val(future));
}
fn layout_bytes(label: &str, bytes: usize) {
    // Only type-boundary labels and byte counts; no request/content/credentials.
    eprintln!("layout-only {label}: {bytes} bytes (not effect/poll-stack proof)");
    assert!(
        bytes <= SUSPENDED_LAYOUT_LIMIT,
        "{label} suspended layout is {bytes} bytes"
    );
}

#[tokio::test]
async fn original_file_dispatch_task_and_borrowed_leaves_have_bounded_suspended_layout() {
    let fixture = TestProject::new().await;
    for direct in [false, true] {
        let call = ToolCall {
            id: "test-file_patch".into(),
            name: "file_patch".into(),
            arguments: json!({"patch":"*** Begin Patch\n*** Update File: file\n@@\n-original 日本\n+changed\n*** End Patch"}),
        };
        let owner =
            crate::runs::coordinator::try_acquire_run_owner(&fixture.fixture.root, "effect-run")
                .unwrap()
                .unwrap();
        // This is the SAME body used by the original physical-begin tests,
        // not a smaller refusal future. Never poll it in this layout test.
        let future = fixture.dispatch_future(direct, call.clone(), Some(owner));
        layout("original spawned file-dispatch body", &future);
        drop(future);
        assert!(crate::runs::coordinator::try_acquire_run_owner(
            &fixture.fixture.root,
            "effect-run"
        )
        .unwrap()
        .is_some());

        let native = Box::pin(super::super::execute_current(
            &fixture.fixture.database,
            &fixture.fixture.root,
            &fixture.handles,
            &fixture.credentials,
            &fixture.request,
            fixture.request.chat_id,
            &fixture.run,
            &call,
        ));
        layout("original project dispatch leaf", native.as_ref().get_ref());
        let file = Box::pin(super::super::file_effect(
            &fixture.fixture.database,
            &fixture.fixture.root,
            &fixture.handles,
            &fixture.request,
            fixture.request.chat_id,
            &fixture.run,
            &call,
        ));
        layout("original file-effect leaf", file.as_ref().get_ref());
        let hooks = Box::pin(super::super::gates::before_files(
            &fixture.fixture.database,
            &fixture.handles,
            &fixture.request,
            &fixture.run,
            &call,
            vec!["file".into()],
        ));
        layout("original before-files hook leaf", hooks.as_ref().get_ref());
        let orchestrator = Box::pin(crate::tools::orchestrator::execute_in_store(
            &fixture.fixture.database,
            &fixture.fixture.root,
            &fixture.credential_store,
            &fixture.credentials,
            &fixture.handles,
            &fixture.request,
            fixture.request.chat_id,
            &fixture.run,
            0,
            &call,
            &[],
            crate::tools::web_fetch::public_only,
        ));
        layout(
            "original orchestrator entry",
            orchestrator.as_ref().get_ref(),
        );
        layout_bytes(
            "original orchestrator inner dispatch",
            crate::tools::orchestrator::current_dispatch_layout(
                &fixture.fixture.database,
                &fixture.fixture.root,
                &fixture.credential_store,
                &fixture.credentials,
                &fixture.handles,
                &fixture.request,
                fixture.request.chat_id,
                &fixture.run,
                0,
                &call,
            ),
        );
        #[cfg(target_os = "linux")]
        {
            let command = Box::pin(super::super::run_command(
                &fixture.fixture.database,
                &fixture.fixture.root,
                &fixture.handles,
                &fixture.credentials,
                &fixture.request,
                fixture.request.chat_id,
                &fixture.run,
                &call,
            ));
            // Values are not evaluated; this is the dormant command arm's
            // concrete layout, NOT a valid command or a process test.
            layout("original command-effect leaf", command.as_ref().get_ref());
        }
    }
    assert_eq!(fixture.bytes().as_bytes(), "original 日本\r\n".as_bytes());
    assert_eq!(
        fixture.handles.lifecycle.outstanding(),
        0,
        "constructing/dropping a layout probe starts no owner/effect"
    );
}

#[tokio::test]
async fn task_local_scope_layout_does_not_embed_the_original_borrowed_project_future() {
    let fixture = TestProject::new().await;
    let call = ToolCall {
        id: "test-file_patch".into(),
        name: "file_patch".into(),
        arguments: json!({"patch":"*** Begin Patch\n*** Update File: file\n@@\n-original 日本\n+changed\n*** End Patch"}),
    };
    let project = (fixture.id.clone(), fixture.directory.clone());
    let installation = hook_tests::installed();
    let hooks = lease::scope(
        Some(project.clone()),
        Box::pin(crate::hooks::native::load_with_project(
            &fixture.resources,
            &fixture.request,
            &fixture.run,
            &installation,
            Some(project),
        )),
    )
    .await
    .unwrap();
    let authority = crate::tools::dispatch::late_effect_authority(
        &fixture.fixture.database,
        &fixture.handles,
        &fixture.request,
        &fixture.run,
        fixture.request.chat_id,
        &call,
    );

    let raw = super::super::execute_current(
        &fixture.fixture.database,
        &fixture.fixture.root,
        &fixture.handles,
        &fixture.credentials,
        &fixture.request,
        fixture.request.chat_id,
        &fixture.run,
        &call,
    );
    let boxed = Box::pin(super::super::execute_current(
        &fixture.fixture.database,
        &fixture.fixture.root,
        &fixture.handles,
        &fixture.credentials,
        &fixture.request,
        fixture.request.chat_id,
        &fixture.run,
        &call,
    ));
    let scoped_raw = crate::tools::dispatch::scope_effect(authority.clone(), raw);
    let scoped_boxed = crate::tools::dispatch::scope_effect(authority, boxed);
    assert_eq!(
        size_of_val(&scoped_raw),
        size_of_val(&scoped_boxed),
        "tool scope stores a pointer, not its generic input layout"
    );
    layout("original tool-authority scope", &scoped_raw);

    let raw = super::super::execute_current(
        &fixture.fixture.database,
        &fixture.fixture.root,
        &fixture.handles,
        &fixture.credentials,
        &fixture.request,
        fixture.request.chat_id,
        &fixture.run,
        &call,
    );
    let boxed = Box::pin(super::super::execute_current(
        &fixture.fixture.database,
        &fixture.fixture.root,
        &fixture.handles,
        &fixture.credentials,
        &fixture.request,
        fixture.request.chat_id,
        &fixture.run,
        &call,
    ));
    let scoped_raw = crate::hooks::native::scope(Some(hooks.clone()), raw);
    let scoped_boxed = crate::hooks::native::scope(Some(hooks), boxed);
    assert_eq!(
        size_of_val(&scoped_raw),
        size_of_val(&scoped_boxed),
        "native scope stores the SAME input on the heap before wrapping"
    );
    layout("original native-hook scope", &scoped_raw);

    // No pre-tool permit exists until a real gate runs; None is measured only
    // as the original scope's type layout, never used to bypass a required gate.
    let raw = super::super::execute_current(
        &fixture.fixture.database,
        &fixture.fixture.root,
        &fixture.handles,
        &fixture.credentials,
        &fixture.request,
        fixture.request.chat_id,
        &fixture.run,
        &call,
    );
    let boxed = Box::pin(super::super::execute_current(
        &fixture.fixture.database,
        &fixture.fixture.root,
        &fixture.handles,
        &fixture.credentials,
        &fixture.request,
        fixture.request.chat_id,
        &fixture.run,
        &call,
    ));
    let scoped_raw = crate::hooks::native::scope_effect(None, raw);
    let scoped_boxed = crate::hooks::native::scope_effect(None, boxed);
    assert_eq!(
        size_of_val(&scoped_raw),
        size_of_val(&scoped_boxed),
        "native permit scope must not embed its borrowed input future"
    );
    layout("original native-permit scope", &scoped_raw);
    assert_eq!(fixture.bytes(), "original 日本\r\n");
    assert_eq!(fixture.handles.lifecycle.outstanding(), 0);
}
