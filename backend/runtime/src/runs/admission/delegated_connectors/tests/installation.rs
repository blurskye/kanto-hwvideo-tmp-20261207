//! Same-instance constructor/context custody probes.
use super::*;
struct Root(std::path::PathBuf);
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
async fn resources() -> (Root, RuntimeResources) {
    let root = Root(
        std::env::temp_dir().join(format!("kanto-delegated-install-{}", uuid::Uuid::new_v4())),
    );
    std::fs::create_dir(&root.0).unwrap();
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root.0)
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store, &root.0).unwrap();
    (root, resources)
}
fn not_dispatching() -> StartAccepted {
    Arc::new(|_| {
        Box::pin(async { anyhow::bail!("Constructor-only fixture cannot dispatch accepted work.") })
    })
}
#[tokio::test]
async fn connector_installation_rejects_different_database_handles_or_custody_without_starting_work(
) {
    let (_root, first) = resources().await;
    let (_other_root, second) = resources().await;
    let installed = first.run_context();
    assert!(DelegatedConnectorAdmission::from_context(
        first.clone(),
        &installed,
        not_dispatching()
    )
    .is_ok());
    assert!(DelegatedConnectorAdmission::from_context(
        second.clone(),
        &installed,
        not_dispatching()
    )
    .is_err());
    let mixed = RunContext::new(
        &first.store.database,
        &first.data_dir,
        &first.credential_store,
        &second.credentials,
        first.handles.clone(),
    );
    assert!(
        DelegatedConnectorAdmission::from_context(first.clone(), &mixed, not_dispatching())
            .is_err()
    );
    let mixed = RunContext::new(
        &first.store.database,
        &first.data_dir,
        &first.credential_store,
        &first.credentials,
        second.handles.clone(),
    );
    assert!(
        DelegatedConnectorAdmission::from_context(first.clone(), &mixed, not_dispatching())
            .is_err()
    );
}
#[tokio::test]
async fn accepted_execution_context_retains_installed_hooks_same_resources_and_exact_guarded_handle(
) {
    let (root, resources) = resources().await;
    // Constructor-only backend custody fixture; not a counterfeit persisted run
    // and never passed to provider/native dispatch or advertised as admission.
    let events = vec![kanto_contracts::hooks::HookEventKind::Failed];
    let installation = crate::hooks::HookInstallation {
        events: events.clone(),
        ..Default::default()
    };
    std::fs::create_dir(root.0.join("private")).unwrap();
    let project = root
        .0
        .with_file_name(format!("kanto-exact-project-{}", uuid::Uuid::new_v4()));
    let project_root = Root(project.clone());
    std::fs::create_dir(&project).unwrap();
    let path = project.to_str().unwrap();
    let (dev, ino) = crate::projects::Directory::identity(path).unwrap();
    let protection = crate::projects::files::protection::ProtectedFiles::capture(&[
        resources.data_dir.clone(),
        resources
            .credential_store
            .path()
            .parent()
            .unwrap()
            .to_owned(),
        resources.credentials.path().parent().unwrap().to_owned(),
    ])
    .unwrap();
    let directory = Arc::new(
        crate::projects::Directory::open(path, &dev, &ino)
            .unwrap()
            .with_protection(protection.clone())
            .unwrap(),
    );
    let accepted = AcceptedConnectorRun {
        run: "constructor-only".into(),
        resources: resources.clone(),
        hooks: Some((resources.clone(), installation)),
        project: Some(("exact-directory".into(), directory.clone(), protection)),
    };
    let context = accepted.context();
    assert!(context.database.same_instance(&resources.store.database));
    assert!(Arc::ptr_eq(
        &context.handles.lifecycle,
        &resources.handles.lifecycle
    ));
    assert!(Arc::ptr_eq(
        context.credentials.operations(),
        resources.credentials.operations()
    ));
    context.admission_hook_installation().unwrap();
    let (_, retained_installation) = context.hook_dependencies().unwrap();
    assert_eq!(retained_installation.events, events);
    let (id, retained) = accepted.guarded_project().unwrap();
    assert_eq!(id, "exact-directory");
    assert!(Arc::ptr_eq(&retained, &directory));
    drop(project_root);
}

#[tokio::test]
async fn accepted_protected_arc_survives_real_scope_blocking_lease_and_hook_capture_without_reopen()
{
    // Actual durable delegated admission/current grants plus descriptor custody.
    // Fake provider fixtures are never dispatched; this is not an engine or
    // successful provider/terminal receipt and performs no external operation.
    let (root, resources) = resources().await;
    let database = resources.store.database.clone();
    crate::storage::db::test_support::seed_user(&database, "owner").await;
    let now = crate::integrations::communication::now().unwrap();
    let identity = resources.store.identity();
    let session = identity.issue_session("owner", now).await.unwrap();
    let principal = identity
        .authenticate(&session.token, now)
        .await
        .unwrap()
        .unwrap();
    let proof = crate::identity::connector_delegation::GrantSession::verify(
        &database,
        &principal,
        &session.token,
    )
    .await
    .unwrap();
    let project = Root(
        std::env::temp_dir().join(format!("kanto-protected-project-{}", uuid::Uuid::new_v4())),
    );
    std::fs::create_dir(&project.0).unwrap();
    let text = "保持\r\n e\u{301} 👩‍💻\n\n";
    std::fs::write(project.0.join("allowed.txt"), text).unwrap();
    std::fs::write(root.0.join("private.txt"), "private fixture custody").unwrap();
    let selected = crate::projects::selection::select(
        &database,
        &principal,
        kanto_contracts::projects::ProjectTarget::Directory(project.0.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    assert!(
        selected.record.is_some(),
        "delegation requires the real authorized project, not registration alone"
    );
    let registered = selected.directory.unwrap();
    let bot = kanto_contracts::bots::Bot {
        memory: kanto_contracts::memory::MemoryLayers::BOTH,
        secrets: Vec::new(),

        id: "bot".into(),
        name: "custody fixture".into(),
        icon: String::new(),
        avatar_seed: String::new(),
        instructions: "Exact frozen fixture instructions".into(),
        agent_id: "agent".into(),
        model_selection: None,
        provider: "fixture".into(),
        model: "model".into(),
        thinking_variant: String::new(),
        engine: Default::default(),
        ask_first: vec![kanto_contracts::bots::BotScope::Commands],
        tag: None,
        browser: false,
        projects: kanto_contracts::bots::BotProjects {
            any_project: true,
            ..Default::default()
        },
        revision: 1,
        created_at: now,
    };
    bots::insert(&database, principal.user_id(), &bot)
        .await
        .unwrap();
    let account = crate::providers::accounts::ProviderAccount {
        region: String::new(),
        method: String::new(),
        id: "account".into(),
        provider_id: "fixture".into(),
        label: "non-dispatched fixture".into(),
        enabled: true,
        credential_present: true,
    };
    crate::storage::db::queries::providers::reserve_account(
        &database,
        principal.user_id(),
        &account,
        now,
    )
    .await
    .unwrap();
    crate::storage::db::queries::providers::upsert_account(
        &database,
        &account,
        Some("fixture-protected-not-a-real-credential"),
        now,
    )
    .await
    .unwrap();
    // Reserving ownership alone deliberately leaves valid=false. This isolated,
    // non-dispatching metadata fixture explicitly publishes its observation
    // through the normal revision CAS before asking for a delegation grant.
    crate::storage::db::queries::providers::publish_account_observation(
        &database,
        principal.user_id(),
        &account.id,
        r#"{"fixture":"non-dispatched custody metadata"}"#,
        0,
        false,
    )
    .await
    .unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    let draft = kanto_contracts::connectors::ConnectorDraft {
        service: kanto_contracts::connectors::ConnectorService::Telegram,
        label: "no live transport".into(),
        bot_id: bot.id.clone(),
        access: kanto_contracts::connectors::ConnectorAccess {
            destinations: vec![fixture::destination()],
            sender_ids: vec!["42".into()],
            actions: vec![
                kanto_contracts::connectors::ConnectorAction::ReceiveText,
                kanto_contracts::connectors::ConnectorAction::SendText,
            ],
            response_mode: kanto_contracts::connectors::ResponseMode::MentionOrDirect,
        },
    };
    connectors::save(
        &mut tx,
        principal.user_id(),
        "connection",
        None,
        &draft,
        &connectors::CredentialRefs {
            bot: "no-live-credential".into(),
            app: None,
        },
        now,
    )
    .await
    .unwrap();
    connectors::checked(
        &mut tx,
        principal.user_id(),
        "connection",
        1,
        &kanto_contracts::connectors::CredentialCheck {
            connection_id: "connection".into(),
            revision: 1,
            identity: "fixture metadata only".into(),
            checked_at: now,
            scopes: vec![],
            explanation:
                "Disposable query fixture; not a credential/provider verification receipt.".into(),
        },
    )
    .await
    .unwrap();
    connectors::switch(
        &mut tx,
        principal.user_id(),
        &kanto_contracts::connectors::SwitchConnector {
            bot_id: bot.id.clone(),
            expected_binding_revision: 0,
            expected_connection_id: None,
            connection_id: Some("connection".into()),
            expected_connection_revision: Some(1),
        },
        now,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut restrictions = fixture::restrictions();
    restrictions.project_directory_id = Some(registered.id.clone());
    let (grant, revision) = crate::policy::connector_delegation::save(
        &database,
        &principal,
        &proof,
        kanto_contracts::connectors::ConnectorRevision {
            id: "connection".into(),
            expected_revision: 1,
        },
        None,
        restrictions,
        true,
    )
    .await
    .unwrap();
    let event = fixture::event(&database, "physical-custody").await;
    let (authority, mut request) = captured(&database, &event).await;
    request.project_directory_id = Some(registered.id.clone());
    let outcome = persist(&database, authority, request).await.unwrap();
    let original = resources.run_context();
    let protected = crate::projects::files::protection::ProtectedFiles::capture_with_bot_projects(
        &[
            resources.data_dir.clone(),
            resources
                .credential_store
                .path()
                .parent()
                .unwrap()
                .to_owned(),
            resources.credentials.path().parent().unwrap().to_owned(),
        ],
        &resources.data_dir,
    )
    .unwrap();
    let admission =
        DelegatedConnectorAdmission::from_context(resources.clone(), &original, not_dispatching())
            .unwrap()
            .with_file_protection(protected);
    let accepted = Arc::new(
        admission
            .accepted_execution(&outcome.work_id)
            .await
            .unwrap(),
    );
    let (_, request, _, _, _) = crate::runs::service::load_execution(&database, accepted.run_id())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(
        request.bot_id, request.agent_id,
        "durable Bot.id remains distinct from worker profile"
    );
    let (_, directory) = accepted.guarded_project().unwrap();
    let copy_path = crate::bots::grants::copy_path(&resources.data_dir, &bot.id, &registered.id);
    let owner = coordinator::try_acquire_run_owner(&root.0, accepted.run_id())
        .unwrap()
        .unwrap();
    let context = accepted
        .context()
        .with_accepted_connector(accepted.clone())
        .with_run_owner(Some(owner.clone()));
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let entered_scope = entered.clone();
    assert!(
        coordinator::run_in_project_scope(&original, &request, async move {
            entered_scope.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .await
        .is_err()
    );
    assert!(
        !entered.load(std::sync::atomic::Ordering::SeqCst),
        "outer ordinary context cannot replace protected custody"
    );
    let physical = directory.clone();
    let expected = text.to_owned();
    coordinator::run_in_project_scope(&context, &request, async {
        crate::projects::lease::with_project(|scope| {
            assert!(std::ptr::eq(scope, physical.as_ref()));
            assert_eq!(scope.read("allowed.txt")?.as_bytes(), expected.as_bytes());
            Ok(())
        })?;
        let captured = physical.clone();
        let lease = crate::projects::lease::file_operation(move |scope| {
            assert!(
                std::ptr::eq(scope, captured.as_ref()),
                "blocking acquisition retains exact protected wrapper"
            );
            scope.mutation_lease()
        })
        .await?;
        drop(lease);
        assert!(crate::runs::lifecycle::mark_running(&database, accepted.run_id()).await?);
        let (hook_resources, installation) = context.hook_dependencies().unwrap();
        let source = crate::projects::Projects::new(database.clone())
            .open_frozen("owner", &registered.id)
            .await?;
        assert!(
            !physical.same_directory(&source)?,
            "the source is never delegated"
        );
        let unguarded = Arc::new(
            crate::bots::grants::current_project(&database, "owner", &bot.id, &registered.id)
                .await?
                .directory,
        );
        assert!(physical.same_directory(&unguarded)?);
        assert!(
            crate::hooks::native::load_with_project(
                &hook_resources,
                &request,
                accepted.run_id(),
                &installation,
                Some((registered.id.clone(), unguarded))
            )
            .await
            .is_err(),
            "same inode is not the accepted protected wrapper"
        );
        let _hooks = crate::hooks::native::load_with_project(
            &hook_resources,
            &request,
            accepted.run_id(),
            &installation,
            accepted.guarded_project(),
        )
        .await?
        .retain_owner(Some(owner.clone()));
        // Late alias creation must fail in the actual held descriptor, not in
        // a saved prompt/name filter. No private bytes may reach its reader.
        std::fs::hard_link(root.0.join("private.txt"), copy_path.join("late-alias"))?;
        assert!(crate::projects::lease::with_project(|scope| scope.read("late-alias")).is_err());
        let mut tx = database.write_transaction().await?;
        connectors::delegation::revoke(&mut tx, "owner", &grant, revision).await?;
        tx.commit().await?;
        assert!(crate::policy::connector_delegation::require_bound(
            &database,
            &request,
            accepted.run_id()
        )
        .await
        .is_err());
        Ok::<(), anyhow::Error>(())
    })
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(project.0.join("allowed.txt")).unwrap(),
        text.as_bytes()
    );
    assert_eq!(
        resources.handles.lifecycle.outstanding(),
        0,
        "no alternate task/engine or external inference was started"
    );
}
