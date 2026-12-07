//! Registered real save requests, with captured runtime and exact live proof.
use super::*;
use kanto_runtime::projects::{
    effect::{Probe, Stage},
    Directory,
};
use std::{sync::Arc, time::Duration};

struct Release(Arc<Probe>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}
async fn reached(probe: &Probe) {
    tokio::time::timeout(Duration::from_secs(5), probe.reached())
        .await
        .expect("registered save reached the actual wait");
}
fn bytes(root: &Root) -> String {
    std::fs::read_to_string(root.0.join("project/file")).unwrap()
}

#[tokio::test]
async fn registered_valid_editor_save_is_refused_after_runtime_gate_closes() {
    let (root, _store, app, resources, token, target) = fixture().await;
    let file = opened(&app, &token, &target).await;
    resources.handles.lifecycle.request_stop();
    let save = SaveFile {
        target,
        expected_revision: file.revision,
        content: "must not publish".into(),
    };
    let response = app
        .oneshot(request(
            "/api/projects/editor/save",
            Some(&token),
            json!({"request": save}),
        ))
        .await
        .unwrap();
    assert!(!response.status().is_success());
    assert_eq!(bytes(&root), "original 日本\r\n");
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(resources.shutdown_owned_work(Duration::ZERO).await.clean());
}

#[derive(Clone, Copy, Debug)]
enum Revoke {
    Session,
    Device,
    Principal,
    Grant,
    FrozenRoot,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_registered_editor_save_rechecks_exact_session_device_role_grant_and_root_after_all_waits(
) {
    for stage in [Stage::CapacityWait, Stage::LeaseWait] {
        for revoke in [
            Revoke::Session,
            Revoke::Device,
            Revoke::Principal,
            Revoke::Grant,
            Revoke::FrozenRoot,
        ] {
            let (root, store, app, resources, token, target) = fixture().await;
            let file = opened(&app, &token, &target).await;
            let now = crate::auth::http::now().unwrap();
            let pairing_caller =
                kanto_runtime::identity::caller::test_support::caller(&resources, "owner")
                    .await
                    .unwrap();
            let proof = if matches!(revoke, Revoke::Device) {
                let endpoint = "a".repeat(64);
                store
                    .machines()
                    .create_pairing_invitation(
                        &pairing_caller,
                        "invite_AAAAAAAAAAAAAAAAAAAA",
                        &kanto_runtime::machines::secret_hash(&[1; 32]),
                        now + 60,
                        now,
                    )
                    .await
                    .unwrap();
                store
                    .machines()
                    .pair_device(
                        "invite_AAAAAAAAAAAAAAAAAAAA",
                        &[1; 32],
                        &endpoint,
                        "dev_AAAAAAAAAAAAAAAAAAAA",
                        "Phone",
                        &[3; 32],
                        now,
                    )
                    .await
                    .unwrap();
                Some(
                    store
                        .machines()
                        .authenticate_device_authority(
                            &endpoint,
                            "dev_AAAAAAAAAAAAAAAAAAAA",
                            &[3; 32],
                            now,
                        )
                        .await
                        .unwrap(),
                )
            } else {
                None
            };
            let project = Projects::new(store.database.clone())
                .open_frozen("owner", &target.project_directory_id)
                .await
                .unwrap();
            let capacity = if stage == Stage::CapacityWait {
                Some(
                    resources
                        .handles
                        .lifecycle
                        .hold_file_effect_capacity()
                        .await,
                )
            } else {
                None
            };
            let lease = if stage == Stage::LeaseWait {
                Some(project.mutation_lease().unwrap())
            } else {
                None
            };
            let probe = Probe::new(stage);
            let release = Release(Arc::clone(&probe));
            resources
                .handles
                .lifecycle
                .install_file_effect_probe(Arc::clone(&probe));
            let save = SaveFile {
                target,
                expected_revision: file.revision,
                content: "must not publish".into(),
            };
            let mut call = request(
                "/api/projects/editor/save",
                if proof.is_some() { None } else { Some(&token) },
                json!({"request": save}),
            );
            if let Some(proof) = proof {
                call.extensions_mut()
                    .insert(crate::auth::http::VerifiedDevice::from_device(proof));
            }
            let job = tokio::spawn(async move { app.oneshot(call).await.unwrap() });
            reached(&probe).await;
            match revoke {
                Revoke::Session => {
                    store.identity().revoke_session(&token).await.unwrap();
                    // A different valid session for this same principal cannot
                    // repair the revoked exact session captured by the save.
                    store.identity().issue_session("owner", now).await.unwrap();
                }
                Revoke::Device => {
                    assert!(store
                        .machines()
                        .revoke_device(&pairing_caller, "dev_AAAAAAAAAAAAAAAAAAAA")
                        .await
                        .unwrap());
                }
                Revoke::Principal => {
                    sqlx::query("update users set enabled=false where id='owner'")
                        .execute(store.database.sqlite_pool().unwrap())
                        .await
                        .unwrap();
                }
                Revoke::Grant => {
                    sqlx::query("delete from workspaces where principal_id='owner'")
                        .execute(store.database.sqlite_pool().unwrap())
                        .await
                        .unwrap();
                }
                Revoke::FrozenRoot => {
                    std::fs::rename(root.0.join("project"), root.0.join("original-project"))
                        .unwrap();
                    std::fs::create_dir(root.0.join("project")).unwrap();
                    std::fs::write(root.0.join("project/file"), "different inode").unwrap();
                }
            }
            drop(capacity);
            drop(lease);
            drop(release);
            let response = tokio::time::timeout(Duration::from_secs(5), job)
                .await
                .unwrap()
                .unwrap();
            assert!(!response.status().is_success(), "{stage:?}/{revoke:?}");
            if matches!(revoke, Revoke::FrozenRoot) {
                assert_eq!(
                    std::fs::read_to_string(root.0.join("original-project/file")).unwrap(),
                    "original 日本\r\n"
                );
                assert_eq!(
                    bytes(&root),
                    "different inode",
                    "never retarget the captured Directory"
                );
            } else {
                assert_eq!(bytes(&root), "original 日本\r\n");
            }
            assert_eq!(resources.handles.lifecycle.outstanding(), 0);
            assert!(resources.shutdown_owned_work(Duration::ZERO).await.clean());
        }
    }
}

async fn abandon_begun_save(
    app: Router,
    resources: &RuntimeResources,
    token: &str,
    save: SaveFile,
) -> Release {
    let probe = Probe::new(Stage::Begun);
    let release = Release(Arc::clone(&probe));
    resources
        .handles
        .lifecycle
        .install_file_effect_probe(Arc::clone(&probe));
    let call = request(
        "/api/projects/editor/save",
        Some(token),
        json!({"request": save}),
    );
    let job = tokio::spawn(async move { app.oneshot(call).await.unwrap() });
    reached(&probe).await;
    job.abort();
    assert!(job.await.unwrap_err().is_cancelled());
    release
}

#[cfg(target_os = "linux")]
async fn abandoned_save_notifies_the_running_language_server() {
    use kanto_contracts::{lsp::LspServerConfig, projects::language::*};
    use kanto_runtime::projects::language::LiveLanguageCaller;

    let (root, store, app, resources, token, mut target) = fixture().await;
    target.path = "save.rs".into();
    std::fs::write(root.0.join("project/save.rs"), "fn before() {}\n").unwrap();
    let file = opened(&app, &token, &target).await;
    let security = crate::auth::http::HttpState::new(
        &store,
        resources.data_dir.clone(),
        "https://editor.test",
    )
    .unwrap();
    let language = crate::host::LanguageRuntime::new(&resources, &security).unwrap();
    let owner = resources.handles.language.get().unwrap();
    let caller = LiveLanguageCaller::authenticate(
        security.runtime_id.clone(),
        store.database.clone(),
        token.clone(),
    )
    .await
    .unwrap();

    let python = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|path| path.is_absolute())
        .map(|path| path.join("python3"))
        .find(|path| path.is_file())
        .expect("disposable language server requires Python")
        .canonicalize()
        .unwrap();
    let script = root.0.join("fake-server.py");
    std::fs::write(
        &script,
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../runtime/src/projects/language/fake_server.py"
        )),
    )
    .unwrap();
    let registration_caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        token.clone(),
    )
    .await
    .unwrap();
    kanto_runtime::integrations::lsp::register_server(
        &registration_caller,
        LspServerConfig {
            id: "fixture".into(),
            language_id: "rust".into(),
            command: python.to_str().unwrap().into(),
            args: vec![
                script.to_str().unwrap().into(),
                "--save".into(),
                "--include-text".into(),
            ],
            env: Default::default(),
            file_extensions: vec!["rs".into()],
        },
    )
    .await
    .unwrap();
    let document = owner
        .open(
            &caller,
            OpenDocument {
                scope: LanguageScope {
                    runtime_id: security.runtime_id,
                    project_directory_id: target.project_directory_id.clone(),
                    client_epoch: "editor-fixture".into(),
                    chat_id: None,
                },
                path: target.path.clone(),
                language: "rust".into(),
                revision: 1,
                content: file.content,
            },
        )
        .await
        .unwrap()
        .document;
    let reply = owner
        .lsp(
            &caller,
            LanguageRequest {
                document,
                server_id: "fixture".into(),
                request_id: "fixture-hover".into(),
                operation: LanguageOperation::Hover { offset: 4 },
            },
        )
        .await
        .unwrap();
    assert!(matches!(reply.result, LanguageResult::Hover { .. }));
    let content = "fn saved() {}\n";
    let save = SaveFile {
        target,
        expected_revision: file.revision,
        content: content.into(),
    };
    let release = abandon_begun_save(app, &resources, &token, save).await;
    drop(release);
    let notice = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(bytes) = std::fs::read(root.0.join("project/saved.json")) {
                if let Ok(notice) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    break notice;
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    language.shutdown(Duration::from_secs(5)).await.unwrap();
    let notice = notice.expect("abandoning the waiter must not lose didSave");
    assert_eq!(notice["text"].as_str(), Some(content));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registered_save_physical_owner_outlives_aborted_http_waiter_and_shutdown_reports_unjoined()
{
    #[cfg(target_os = "linux")]
    abandoned_save_notifies_the_running_language_server().await;

    let (root, _store, app, resources, token, target) = fixture().await;
    let file = opened(&app, &token, &target).await;
    let save = SaveFile {
        target,
        expected_revision: file.revision,
        content: "physically settled".into(),
    };
    let release = abandon_begun_save(app, &resources, &token, save).await;
    assert_eq!(resources.handles.lifecycle.outstanding(), 1);
    let report = resources.shutdown_owned_work(Duration::ZERO).await;
    assert!(
        !report.clean(),
        "the physical closure is still held: {report:?}"
    );
    assert_eq!(report.unjoined, 1);
    assert_eq!(report.effects_aborted, 1);
    assert!(!report.admission_quiesced);
    assert_eq!(bytes(&root), "original 日本\r\n");
    drop(release);
    let observed = resources.shutdown_owned_work(Duration::from_secs(5)).await;
    assert_eq!(observed.unjoined, 0);
    assert!(observed.admission_quiesced);
    assert_eq!(
        bytes(&root),
        "physically settled",
        "begun writes settle instead of vanishing with the waiter"
    );
    let (dev, ino) = Directory::identity(root.0.join("project").to_str().unwrap()).unwrap();
    let directory = Directory::open(root.0.join("project").to_str().unwrap(), &dev, &ino).unwrap();
    assert!(
        directory.mutation_lease().is_ok(),
        "physical completion releases the directory lease"
    );
}
