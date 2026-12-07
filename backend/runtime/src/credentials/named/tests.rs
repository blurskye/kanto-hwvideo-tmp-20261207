use super::*;
use crate::storage::db::{migrations::named_secrets, queries::identity};
struct Fixture {
    root: std::path::PathBuf,
    secrets: NamedSecrets,
    principal: Principal,
}
impl Fixture {
    async fn new() -> Self {
        let root = std::env::temp_dir().join(format!("kanto-named-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let url = crate::storage::installed::local_sqlite_url(&root).unwrap();
        let db = Database::connect(&url).await.unwrap();
        identity::migrate(&db).await.unwrap();
        crate::storage::db::queries::projects::migrate_workspaces(&db)
            .await
            .unwrap();
        crate::storage::db::queries::conversations::migrate_chat_core(&db)
            .await
            .unwrap();
        crate::storage::db::queries::projects::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::migrations::projects::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::migrations::secret_lists::migrate(&db)
            .await
            .unwrap();
        named_secrets::migrate(&db).await.unwrap();
        db.initialize_vault(false).await.unwrap();
        crate::storage::db::queries::providers::create_provider_tables(&db)
            .await
            .unwrap();
        identity::create_initial_admin(&db, "owner", "owner", "hash", 1)
            .await
            .unwrap();
        let custody = CredentialCustody::open(&root, Default::default()).unwrap();
        Self {
            root,
            secrets: NamedSecrets::new(db, custody),
            principal: Principal::verified("owner".into(), "admin".into()),
        }
    }
    fn request(&self, expected: Option<i64>, value: Option<&str>) -> SaveSecretRequest {
        SaveSecretRequest {
            id: "named-id".into(),
            expected_revision: expected,
            definition: SecretDefinition {
                owner: kanto_contracts::secrets::SecretOwner::You,
                metadata: None,
                name: "Service credential".into(),
                expires_at: None,
                consumers: vec![consumer()],
            },
            replacement: value.map(|v| SecretInput::new(v.into())),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn consumer() -> SecretConsumer {
    SecretConsumer {
        kind: SecretConsumerKind::HookEnvironment,
        id: "hook-id".into(),
        slot: "SERVICE_TOKEN".into(),
    }
}

#[tokio::test]
async fn ssh_import_keeps_values_off_the_wire_and_skips_duplicate_machine_names() {
    let fixture = Fixture::new().await;
    let ssh = fixture.root.join("test-ssh");
    std::fs::create_dir(&ssh).unwrap();
    let path = ssh.join("fixture-key");
    let value = "-----BEGIN PRIVATE KEY-----\nSSH_IMPORT_FIXTURE_BODY\n-----END PRIVATE KEY-----\n";
    std::fs::write(&path, value).unwrap();
    let name = "TEST_SSH_KEY";
    let selections = || {
        vec![SshKeySelection {
            path: path.canonicalize().unwrap().display().to_string(),
            name: name.into(),
        }]
    };
    assert!(!serde_json::to_string(&selections())
        .unwrap()
        .contains("SSH_IMPORT_FIXTURE_BODY"));
    let result = fixture
        .secrets
        .import_from(&fixture.principal, ssh.clone(), selections(), 1)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({"imported":[name],"skipped":[]})
    );
    let result = fixture
        .secrets
        .import_from(&fixture.principal, ssh, selections(), 2)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({"imported":[],"skipped":[name]})
    );
    let page = fixture
        .secrets
        .list(&fixture.principal, None, None, 2)
        .await
        .unwrap();
    assert!(!serde_json::to_string(&page)
        .unwrap()
        .contains("SSH_IMPORT_FIXTURE_BODY"));
    let mut tx = fixture.secrets.database.transaction().await.unwrap();
    let records = queries::list_all(&mut tx, fixture.principal.user_id(), 2)
        .await
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].view.definition.metadata,
        Some(SecretMetadata::Ssh)
    );
    assert_eq!(
        queries::value(&mut tx, records[0].value_key.as_deref().unwrap())
            .await
            .unwrap()
            .as_deref(),
        Some(value)
    );
}

#[tokio::test]
async fn reached_project_secrets_and_namespaces_are_live_but_machine_secrets_need_ids() {
    use crate::storage::db::queries::projects;
    use kanto_contracts::bots::{BotProjects, NewBot, ProjectGrant, SecretGrant, UpdateBot};

    let f = Fixture::new().await;
    let db = &f.secrets.database;
    crate::storage::db::migrations::canonical::migrate(db)
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    // Set up an owned, registered project in the same way as project admission.
    let project =
        projects::create_owned_project(&mut tx, "Space project", "/tmp/space-directory", "owner")
            .await
            .unwrap();
    projects::upsert_workspace_in(
        &mut tx,
        "space-directory",
        "owner",
        "Here",
        "/tmp/space-directory",
        "1",
        "2",
    )
    .await
    .unwrap();
    projects::bind_directory(&mut tx, "owner", project, "space-directory")
        .await
        .unwrap();
    let space = queries::spaces::save(&mut tx, "owner", None, "Team".into(), "team")
        .await
        .unwrap();
    queries::spaces::set_project_grants(&mut tx, "owner", project, std::slice::from_ref(&space.id))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let bot = crate::bots::create(
        db,
        &f.principal,
        &NewBot {
            name: "Helper".into(),
            projects: BotProjects::chosen(vec![ProjectGrant::new("space-directory".into())]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let name = "SERVICE_TOKEN";
    let names = [name.to_owned()];
    // The grant predates all of these secrets; no bot or project resave is needed.
    for (id, owner, value) in [
        ("personal", SecretOwner::You, "personal-value"),
        (
            "in-space",
            SecretOwner::Space {
                id: space.id.clone(),
            },
            "team-value",
        ),
        (
            "local-project",
            SecretOwner::Project {
                id: "space-directory".into(),
            },
            "project-value",
        ),
        (
            "local-bot",
            SecretOwner::Bot { id: bot.id.clone() },
            "bot-value",
        ),
    ] {
        let mut request = f.request(None, Some(value));
        request.id = id.into();
        request.definition.name = name.into();
        request.definition.owner = owner;
        request.definition.consumers = vec![SecretConsumer::shell()];
        f.secrets.save(&f.principal, request, 1).await.unwrap();
    }
    let mut linked = f.request(None, Some("linked-value"));
    linked.id = "linked".into();
    linked.definition.name = "LINKED_TOKEN".into();
    linked.definition.consumers = vec![SecretConsumer::shell()];
    f.secrets.save(&f.principal, linked, 1).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    queries::set_project_grant(
        &mut tx,
        "owner",
        &SetProjectSecretGrant {
            reference: SecretRef {
                id: "linked".into(),
                revision: 1,
            },
            project: kanto_contracts::projects::SavedProjectIdentity {
                project_id: project,
                directory_id: "space-directory".into(),
            },
            granted: true,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let linked = f
        .secrets
        .command_environment_for(
            "owner",
            None,
            Some(&bot.id),
            &["LINKED_TOKEN".to_owned()],
            None,
        )
        .await
        .unwrap();
    assert_eq!(linked.values().next().unwrap().1, "linked-value");

    let directory = Some("space-directory");
    let value = |environment: SecretEnvironment| environment.values().next().unwrap().1.to_owned();
    assert_eq!(
        value(
            f.secrets
                .command_environment_for("owner", directory, Some(&bot.id), &names, Some(&[]))
                .await
                .unwrap()
        ),
        "bot-value"
    );
    assert_eq!(
        value(
            f.secrets
                .command_environment("owner", directory, &names, Some(&[]))
                .await
                .unwrap()
        ),
        "project-value"
    );
    for id in ["local-bot", "local-project"] {
        f.secrets
            .revoke(
                &f.principal,
                &SecretRef {
                    id: id.into(),
                    revision: 1,
                },
                2,
            )
            .await
            .unwrap();
    }
    assert_eq!(
        value(
            f.secrets
                .command_environment("owner", directory, &names, Some(&[]))
                .await
                .unwrap()
        ),
        "team-value"
    );
    assert_eq!(
        value(
            f.secrets
                .command_environment("owner", None, &names, Some(&names))
                .await
                .unwrap()
        ),
        "personal-value"
    );
    assert_eq!(
        f.secrets
            .usable_names_for("owner", directory, Some(&bot.id), Some(&[]), 2)
            .await
            .unwrap(),
        ["LINKED_TOKEN", name]
    );
    assert_eq!(
        value(
            f.secrets
                .command_environment_for("owner", None, Some(&bot.id), &names, None)
                .await
                .unwrap()
        ),
        "team-value",
        "reachable project namespaces are automatic, even outside a project chat"
    );

    let mut update = f.request(Some(1), Some("rotated-team-value"));
    update.id = "in-space".into();
    update.definition.name = name.into();
    update.definition.owner = SecretOwner::Space {
        id: space.id.clone(),
    };
    update.definition.consumers = vec![SecretConsumer::shell()];
    f.secrets.save(&f.principal, update, 3).await.unwrap();
    assert_eq!(
        value(
            f.secrets
                .command_environment_for("owner", None, Some(&bot.id), &names, None)
                .await
                .unwrap()
        ),
        "rotated-team-value"
    );

    let mut tx = db.write_transaction().await.unwrap();
    queries::spaces::delete(&mut tx, "owner", &space.id, 4)
        .await
        .unwrap();
    assert!(queries::spaces::project_grants(&mut tx, "owner", directory)
        .await
        .unwrap()
        .is_empty());
    assert!(queries::spaces::list(&mut tx, "owner")
        .await
        .unwrap()
        .is_empty());
    let row = queries::record(&mut tx, "owner", "in-space", 4)
        .await
        .unwrap()
        .unwrap();
    assert!(row.deleted && row.value_key.is_none());
    tx.commit().await.unwrap();
    assert!(
        f.secrets
            .command_environment_for("owner", None, Some(&bot.id), &names, None)
            .await
            .is_err(),
        "the ungranted machine secret stays hidden after namespace removal"
    );
    crate::bots::update(
        db,
        &f.principal,
        &UpdateBot {
            id: bot.id.clone(),
            expected_revision: bot.revision,
            draft: NewBot {
                name: bot.name,
                projects: bot.projects,
                secrets: vec![SecretGrant {
                    id: "personal".into(),
                }],
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(
        value(
            f.secrets
                .command_environment_for("owner", None, Some(&bot.id), &names, None)
                .await
                .unwrap()
        ),
        "personal-value"
    );
    let captured = projects::secret_names(db, project, "owner", "space-directory")
        .await
        .unwrap();
    assert_eq!(captured, ["LINKED_TOKEN"]);
    assert_eq!(
        f.secrets
            .usable_names("owner", directory, Some(&captured), 4)
            .await
            .unwrap(),
        ["LINKED_TOKEN"]
    );
    assert!(f
        .secrets
        .usable_names("owner", directory, Some(&[]), 4)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn bot_owns_a_separate_shell_secret_and_deleting_bot_removes_only_its_value() {
    let f = Fixture::new().await;
    let db = &f.secrets.database;
    crate::storage::db::migrations::canonical::migrate(db)
        .await
        .unwrap();
    crate::storage::db::test_support::execute(
        db,
        "insert into bots(id,principal_id,name,icon,agent_id,created_at)
         values('scout','owner','Scout','','default',1),('other','owner','Other','','default',1)",
    )
    .await
    .unwrap();

    let mut personal = f.request(None, Some("personal fixture"));
    personal.definition.name = "SERVICE_TOKEN".into();
    personal.definition.consumers = vec![SecretConsumer::shell()];
    f.secrets.save(&f.principal, personal, 1).await.unwrap();

    let mut own = f.request(None, Some("bot fixture"));
    own.id = "bot-token".into();
    own.definition.name = "SERVICE_TOKEN".into();
    own.definition.owner = kanto_contracts::secrets::SecretOwner::Bot { id: "scout".into() };
    own.definition.consumers = vec![SecretConsumer::shell()];
    f.secrets.save(&f.principal, own, 2).await.unwrap();

    let names = ["SERVICE_TOKEN".to_owned()];
    assert!(
        f.secrets
            .command_environment_for("owner", None, Some("other"), &names, Some(&names))
            .await
            .is_err(),
        "a frozen name is not a machine grant"
    );
    for (bot, value) in [(None, "personal fixture"), (Some("scout"), "bot fixture")] {
        let env = f
            .secrets
            .command_environment_for("owner", None, bot, &names, Some(&names))
            .await
            .unwrap();
        assert_eq!(env.values().next().unwrap().1, value);
    }
    assert_eq!(
        f.secrets
            .list(&f.principal, None, None, 2)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        f.secrets
            .list_bot(&f.principal, "scout", None, 2)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        crate::storage::db::queries::bots::belongings(db, "owner", "scout")
            .await
            .unwrap()
            .unwrap()
            .secrets,
        1
    );
    assert!(
        crate::storage::db::queries::bots::delete(db, "owner", "scout", Default::default())
            .await
            .unwrap()
    );
    assert!(f
        .secrets
        .load(&f.principal, "bot-token", 3)
        .await
        .unwrap()
        .is_none());
    assert!(f
        .secrets
        .load(&f.principal, "named-id", 3)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn secret_kind_survives_legacy_updates_without_exposing_values() {
    let f = Fixture::new().await;
    let mut request = f.request(None, Some("private password"));
    let metadata = SecretMetadata::Account {
        username: "release user".into(),
        note: "Sign in to the release dashboard.".into(),
    };
    request.definition.metadata = Some(metadata.clone());
    let saved = f.secrets.save(&f.principal, request, 1).await.unwrap();
    let mut legacy = f.request(Some(saved.reference.revision), None);
    legacy.definition.name = "Renamed credential".into();
    f.secrets.save(&f.principal, legacy, 2).await.unwrap();
    let latest = f
        .secrets
        .load(&f.principal, &saved.reference.id, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.definition.metadata, Some(metadata));
    assert!(!serde_json::to_string(&latest)
        .unwrap()
        .contains("private password"));
}

#[tokio::test]
async fn committed_resolution_audits_coalesce_to_one_secret_change() {
    let f = Fixture::new().await;
    let mut request = f.request(None, Some("protected value"));
    let mut second = consumer();
    second.slot = "SECOND_TOKEN".into();
    request.definition.consumers.push(second);
    let view = f.secrets.save(&f.principal, request, 1).await.unwrap();
    let mut events = f.secrets.database.signals().subscribe();
    f.secrets
        .resolve_environment(
            "owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "hook-id",
            &[
                ("SERVICE_TOKEN".into(), view.reference.clone()),
                ("SECOND_TOKEN".into(), view.reference),
            ],
            2,
        )
        .await
        .unwrap();
    let event = events.try_recv().unwrap();
    assert_eq!(event.principal, "owner");
    assert_eq!(
        event.event,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Secrets,
        }
    );
    assert!(events.try_recv().is_err());
    assert_eq!(
        f.secrets
            .audit(&f.principal, "named-id", None)
            .await
            .unwrap()
            .entries
            .len(),
        3
    );
}

#[tokio::test]
async fn rolled_back_resolution_audit_publishes_nothing() {
    let f = Fixture::new().await;
    let view = f
        .secrets
        .save(&f.principal, f.request(None, Some("protected value")), 1)
        .await
        .unwrap();
    let mut events = f.secrets.database.signals().subscribe();
    assert!(f
        .secrets
        .resolve_environment(
            "owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "hook-id",
            &[
                ("SERVICE_TOKEN".into(), view.reference.clone()),
                ("OTHER_TOKEN".into(), view.reference)
            ],
            2,
        )
        .await
        .is_err());
    assert_eq!(
        f.secrets
            .audit(&f.principal, "named-id", None)
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn captured_binding_metadata_rechecks_without_custody_lock_or_resolution_audit() {
    let f = Fixture::new().await;
    let first = f
        .secrets
        .save(
            &f.principal,
            f.request(None, Some("captured fixture secret")),
            1,
        )
        .await
        .unwrap();
    let before = f
        .secrets
        .audit(&f.principal, "named-id", None)
        .await
        .unwrap()
        .entries
        .len();
    let held = f.secrets.custody.operations().lock().await;
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        f.secrets.authorize_environment(
            "owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "hook-id",
            &[("SERVICE_TOKEN".into(), first.reference.clone())],
            2,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    drop(held);
    assert_eq!(
        f.secrets
            .audit(&f.principal, "named-id", None)
            .await
            .unwrap()
            .entries
            .len(),
        before,
        "metadata check is not a second plaintext resolution/use audit"
    );
    f.secrets
        .revoke(&f.principal, &first.reference, 3)
        .await
        .unwrap();
    let restored = f
        .secrets
        .save(
            &f.principal,
            f.request(Some(2), Some("replacement fixture")),
            4,
        )
        .await
        .unwrap();
    assert_eq!(
        f.secrets
            .authorize_environment(
                "owner",
                None,
                SecretConsumerKind::HookEnvironment,
                "hook-id",
                &[("SERVICE_TOKEN".into(), first.reference.clone())],
                5
            )
            .await,
        Err(Failure::Conflict)
    );
    assert!(f
        .secrets
        .authorize_environment(
            "owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "hook-id",
            &[("SERVICE_TOKEN".into(), restored.reference.clone())],
            5
        )
        .await
        .is_ok());
    assert!(f
        .secrets
        .authorize_environment(
            "owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "other",
            &[("SERVICE_TOKEN".into(), restored.reference)],
            5
        )
        .await
        .is_err());
}

#[tokio::test]
async fn exact_consumer_owner_and_revoked_references_deny_resolution() {
    let f = Fixture::new().await;
    let first = f
        .secrets
        .save(&f.principal, f.request(None, Some("value")), 1)
        .await
        .unwrap();
    let mut wrong = consumer();
    wrong.id = "different-hook".into();
    assert_eq!(
        f.secrets
            .resolve_for_consumer("owner", None, &first.reference, &wrong, 2)
            .await
            .unwrap_err(),
        Failure::Forbidden
    );
    let other = Principal::verified("unknown".into(), "admin".into());
    assert_eq!(
        f.secrets.list(&other, None, None, 2).await.unwrap_err(),
        Failure::Forbidden
    );
    assert_eq!(
        f.secrets
            .revoke(&other, &first.reference, 2)
            .await
            .unwrap_err(),
        Failure::Forbidden
    );
    let revoked = f
        .secrets
        .revoke(&f.principal, &first.reference, 2)
        .await
        .unwrap();
    assert_eq!(revoked.state, SecretState::Revoked);
    assert_eq!(
        f.secrets
            .resolve_for_consumer("owner", None, &revoked.reference, &consumer(), 3)
            .await
            .unwrap_err(),
        Failure::Forbidden
    );
    assert_eq!(
        f.secrets
            .save(&f.principal, f.request(Some(2), None), 4)
            .await
            .unwrap_err(),
        Failure::Invalid
    );
    let restored = f
        .secrets
        .save(&f.principal, f.request(Some(2), Some("fresh")), 4)
        .await
        .unwrap();
    f.secrets
        .delete(&f.principal, &restored.reference, 5)
        .await
        .unwrap();
    assert!(f
        .secrets
        .list(&f.principal, None, None, 6)
        .await
        .unwrap()
        .items
        .is_empty());
    assert!(!f
        .secrets
        .audit(&f.principal, "named-id", None)
        .await
        .unwrap()
        .entries
        .is_empty());
    assert!(f
        .secrets
        .save(&f.principal, f.request(None, Some("id-reuse")), 6)
        .await
        .is_err());
}
#[tokio::test]
async fn project_ownership_and_enabled_identity_are_current_not_captured() {
    let f = Fixture::new().await;
    let mut tx = f.secrets.database.write_transaction().await.unwrap();
    crate::storage::db::queries::projects::upsert_workspace_in(
        &mut tx,
        "directory",
        "owner",
        "Project",
        "/disposable",
        "1",
        "1",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut request = f.request(None, Some("value"));
    request.definition.owner = kanto_contracts::secrets::SecretOwner::Project {
        id: "directory".into(),
    };
    let view = f.secrets.save(&f.principal, request, 1).await.unwrap();
    assert_eq!(
        f.secrets
            .resolve_for_consumer("owner", None, &view.reference, &consumer(), 2)
            .await
            .unwrap_err(),
        Failure::Forbidden
    );
    assert!(f
        .secrets
        .resolve_for_consumer("owner", Some("directory"), &view.reference, &consumer(), 2)
        .await
        .is_ok());
    crate::storage::db::queries::settings_fixtures::transfer_project(
        &f.secrets.database,
        "directory",
        "other",
    )
    .await;
    assert_eq!(
        f.secrets
            .resolve_for_consumer("owner", Some("directory"), &view.reference, &consumer(), 3)
            .await
            .unwrap_err(),
        Failure::Forbidden
    );
    crate::storage::db::queries::settings_fixtures::disable_principal(&f.secrets.database, "owner")
        .await;
    assert_eq!(
        f.secrets
            .list(&f.principal, None, None, 4)
            .await
            .unwrap_err(),
        Failure::Forbidden
    );
}
#[tokio::test]
async fn environment_injects_only_exact_bound_slots_and_rejects_loader_control() {
    let f = Fixture::new().await;
    let view = f
        .secrets
        .save(&f.principal, f.request(None, Some("private")), 1)
        .await
        .unwrap();
    let env = f
        .secrets
        .resolve_environment(
            "owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "hook-id",
            &[("SERVICE_TOKEN".into(), view.reference.clone())],
            2,
        )
        .await
        .unwrap();
    assert_eq!(format!("{env:?}"), "SecretEnvironment([REDACTED])");
    assert_eq!(env.redact_output("value=private"), "value=[REDACTED]");
    let mut command = tokio::process::Command::new("not-executed");
    env.apply_to(&mut command);
    let configured: Vec<_> = command.as_std().get_envs().collect();
    assert_eq!(configured.len(), 1);
    assert_eq!(configured[0].0, "SERVICE_TOKEN");
    for name in [
        "PATH",
        "LD_PRELOAD",
        "BASH_ENV",
        "GIT_SSH_COMMAND",
        "NODE_OPTIONS",
        "TOKEN=BAD",
    ] {
        assert!(!valid_environment_slot(name));
    }
    assert!(f
        .secrets
        .resolve_environment(
            "owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "other-id",
            &[("SERVICE_TOKEN".into(), view.reference)],
            2
        )
        .await
        .is_err());
}
#[tokio::test]
async fn queued_resolution_checks_expiration_after_the_custody_wait() {
    let f = Fixture::new().await;
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    let mut request = f.request(None, Some("must-not-escape"));
    request.definition.expires_at = Some(now + 2);
    let view = f.secrets.save(&f.principal, request, now).await.unwrap();
    let held = f.secrets.custody.operations().lock().await;
    let consumer = consumer();
    let resolution = f
        .secrets
        .resolve_for_consumer("owner", None, &view.reference, &consumer, now);
    tokio::pin!(resolution);
    tokio::select! {
        result = &mut resolution => panic!("resolution did not wait: {result:?}"),
        _ = tokio::time::sleep(std::time::Duration::from_secs(3)) => {}
    }
    drop(held);
    assert_eq!(resolution.await.unwrap_err(), Failure::Forbidden);
}

#[tokio::test]
async fn expiry_denies_resolution_and_failed_batch_leaves_no_partial_resolution_audit() {
    let f = Fixture::new().await;
    let mut request = f.request(None, Some("exact\r\nvalue"));
    request.definition.expires_at = Some(10);
    let view = f.secrets.save(&f.principal, request, 1).await.unwrap();
    assert!(f
        .secrets
        .resolve_environment(
            "owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "hook-id",
            &[
                ("SERVICE_TOKEN".into(), view.reference.clone()),
                ("OTHER_TOKEN".into(), view.reference.clone())
            ],
            2
        )
        .await
        .is_err());
    let audit = f
        .secrets
        .audit(&f.principal, "named-id", None)
        .await
        .unwrap();
    assert!(!audit
        .entries
        .iter()
        .any(|e| e.action == SecretAuditAction::Resolved));
    assert_eq!(
        f.secrets
            .resolve_for_consumer("owner", None, &view.reference, &consumer(), 10)
            .await
            .unwrap_err(),
        Failure::Forbidden
    );
    assert_eq!(
        f.secrets
            .list(&f.principal, None, None, 10)
            .await
            .unwrap()
            .items[0]
            .state,
        SecretState::Expired
    );
}
#[tokio::test]
async fn missing_custody_value_is_unavailable_not_fake_configured() {
    let f = Fixture::new().await;
    f.secrets
        .save(&f.principal, f.request(None, Some("value")), 1)
        .await
        .unwrap();
    let mut tx = f.secrets.database.transaction().await.unwrap();
    let record = queries::record(&mut tx, "owner", "named-id", 2)
        .await
        .unwrap()
        .unwrap();
    let key = record.value_key.unwrap();
    tx.rollback().await.unwrap();
    f.secrets.custody.delete_credential(&key).unwrap();
    let edited = f
        .secrets
        .save(&f.principal, f.request(Some(1), None), 3)
        .await
        .unwrap();
    assert_eq!(edited.state, SecretState::Unavailable);
    assert_eq!(
        f.secrets
            .list(&f.principal, None, None, 2)
            .await
            .unwrap()
            .items[0]
            .state,
        SecretState::Unavailable
    );
}
#[tokio::test]
async fn listing_a_full_page_of_large_values_preserves_availability() {
    let f = Fixture::new().await;
    let value = "x".repeat(64 * 1024);
    for n in 0..100 {
        let mut request = f.request(None, Some(&value));
        request.id = format!("secret-{n:03}");
        f.secrets.save(&f.principal, request, 1).await.unwrap();
    }
    let mut tx = f.secrets.database.transaction().await.unwrap();
    let missing = queries::record(&mut tx, "owner", "secret-050", 2)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    f.secrets
        .custody
        .delete_credential(missing.value_key.as_deref().unwrap())
        .unwrap();
    let page = f.secrets.list(&f.principal, None, None, 2).await.unwrap();
    assert_eq!(page.items.len(), 100);
    assert_eq!(
        page.items
            .iter()
            .filter(|r| r.state == SecretState::Configured)
            .count(),
        99
    );
    assert_eq!(page.items[50].state, SecretState::Unavailable);
}

#[tokio::test]
async fn mcp_consumer_ids_follow_the_server_id_contract() {
    let f = Fixture::new().await;
    for (n, id) in ["work.docs", "work:docs"].into_iter().enumerate() {
        let mut request = f.request(None, Some("bearer"));
        request.id = format!("secret-{n}");
        let consumer = SecretConsumer {
            kind: SecretConsumerKind::McpEnvironment,
            id: id.into(),
            slot: "BEARER_TOKEN".into(),
        };
        request.definition.consumers = vec![consumer.clone()];
        let view = f.secrets.save(&f.principal, request, 1).await.unwrap();
        assert_eq!(
            f.secrets
                .resolve_for_consumer("owner", None, &view.reference, &consumer, 2)
                .await
                .unwrap()
                .expose(),
            "bearer"
        );
        let other = SecretConsumer {
            id: "other.docs".into(),
            ..consumer
        };
        assert_eq!(
            f.secrets
                .resolve_for_consumer("owner", None, &view.reference, &other, 2)
                .await
                .unwrap_err(),
            Failure::Forbidden
        );
    }
}

#[tokio::test]
async fn concurrent_metadata_cas_accepts_one_revision_only() {
    let f = Fixture::new().await;
    f.secrets
        .save(&f.principal, f.request(None, Some("old")), 1)
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        f.secrets
            .save(&f.principal, f.request(Some(1), Some("a")), 2),
        f.secrets
            .save(&f.principal, f.request(Some(1), Some("b")), 2)
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    let view = f
        .secrets
        .list(&f.principal, None, None, 3)
        .await
        .unwrap()
        .items
        .remove(0);
    assert_eq!(view.reference.revision, 2);
}

#[test]
fn redaction_masks_original_overlapping_ranges_in_any_binding_order() {
    for values in [
        vec!["abc", r#"{"token":"abc","password":"private"}"#],
        vec!["sk-", "sk-live-private-value"],
        vec!["abcde", "defgh"],
        vec!["aba"],
    ] {
        let output = match values[0] {
            "abc" => values[1],
            "sk-" => values[1],
            "abcde" => "abcdefgh",
            _ => "ababa",
        };
        for reversed in [false, true] {
            let mut values = values.clone();
            if reversed {
                values.reverse();
            }
            let environment = SecretEnvironment(
                values
                    .into_iter()
                    .enumerate()
                    .map(|(i, value)| (format!("TOKEN_{i}"), ResolvedSecret(value.into())))
                    .collect(),
            );
            assert_eq!(environment.redact_output(output), "[REDACTED]");
        }
    }
}

#[test]
fn json_redaction_masks_decoded_keys_and_values_with_quotes_and_newlines() {
    let secret = "private\"\nvalue";
    let environment = SecretEnvironment(vec![("TOKEN".into(), ResolvedSecret(secret.into()))]);
    let mut value = serde_json::json!({"properties":{secret:{"description":secret}}});
    environment.redact_json(&mut value).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"properties":{"[REDACTED]":{"description":"[REDACTED]"}}})
    );
    assert!(!environment
        .redact_output(&serde_json::to_string(secret).unwrap())
        .contains("private"));
}

mod hook_bindings {
    use super::super::*;
    use crate::storage::db::queries::credentials::named;
    use kanto_contracts::hooks::HookSecretBinding;

    async fn eligible(
        secrets: &NamedSecrets,
        principal: &str,
        project: &str,
        hook: &str,
        bindings: &[HookSecretBinding],
        now: i64,
    ) -> anyhow::Result<()> {
        let bindings: Vec<_> = bindings
            .iter()
            .map(|b| {
                (
                    b.environment_name.clone(),
                    SecretRef {
                        id: b.secret_id.clone(),
                        revision: b.expected_revision,
                    },
                )
            })
            .collect();
        secrets
            .authorize_environment(
                principal,
                Some(project),
                SecretConsumerKind::HookEnvironment,
                hook,
                &bindings,
                now,
            )
            .await?;
        Ok(())
    }
    use kanto_contracts::secrets::{SecretAuditAction, SecretDefinition};
    #[tokio::test]
    async fn exact_hook_environment_binding_checks_current_metadata_revision_expiry_and_revoke_without_reading_values(
    ) {
        let database = crate::storage::db::queries::hooks::tests::fixture().await;
        crate::storage::db::migrations::named_secrets::migrate(&database)
            .await
            .unwrap();
        let root =
            std::env::temp_dir().join(format!("kanto-hook-secrets-{}", uuid::Uuid::new_v4()));
        let custody = CredentialCustody::open(&root, Default::default()).unwrap();
        let secrets = NamedSecrets::new(database.clone(), custody);
        // Expiry is checked against the wall clock, so it must lie in the future.
        let expires = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap() + 3600;
        let definition = SecretDefinition {
            owner: kanto_contracts::secrets::SecretOwner::Project {
                id: "directory".into(),
            },
            metadata: None,
            name: "fixture-reference".into(),
            consumers: vec![SecretConsumer {
                kind: SecretConsumerKind::HookEnvironment,
                id: "hook".into(),
                slot: "POLICY_TOKEN".into(),
            }],
            expires_at: Some(expires),
        };
        let mut tx = database.write_transaction().await.unwrap();
        let view = named::save(
            &mut tx,
            "owner",
            "secret",
            None,
            &definition,
            "protected-value-key",
            SecretAuditAction::Created,
            1,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let binding = HookSecretBinding {
            secret_id: "secret".into(),
            expected_revision: view.reference.revision,
            environment_name: "POLICY_TOKEN".into(),
        };
        assert!(eligible(
            &secrets,
            "owner",
            "directory",
            "hook",
            &[binding.clone()],
            2
        )
        .await
        .is_ok());
        assert!(eligible(
            &secrets,
            "owner",
            "directory",
            "different-hook",
            &[binding.clone()],
            2
        )
        .await
        .is_err());
        assert!(eligible(
            &secrets,
            "owner",
            "directory",
            "hook",
            &[binding.clone()],
            expires
        )
        .await
        .is_err());
        let mut stale = binding.clone();
        stale.expected_revision += 1;
        assert!(
            eligible(&secrets, "owner", "directory", "hook", &[stale], 2)
                .await
                .is_err()
        );
        let mut tx = database.write_transaction().await.unwrap();
        named::retire(&mut tx, "owner", &view.reference, false, 3)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(
            eligible(&secrets, "owner", "directory", "hook", &[binding], 4)
                .await
                .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

async fn save_named(f: &Fixture, id: &str, name: &str, value: &str, project: Option<&str>) {
    f.secrets
        .save(
            &f.principal,
            SaveSecretRequest {
                id: id.into(),
                expected_revision: None,
                definition: SecretDefinition {
                    owner: project.map_or(kanto_contracts::secrets::SecretOwner::You, |id| {
                        kanto_contracts::secrets::SecretOwner::Project { id: id.to_owned() }
                    }),
                    metadata: None,
                    name: name.into(),
                    expires_at: None,
                    consumers: vec![SecretConsumer::shell()],
                },
                replacement: Some(SecretInput::new(value.into())),
            },
            10,
        )
        .await
        .unwrap();
}

fn resolved_count(page: &SecretAuditPage) -> usize {
    page.entries
        .iter()
        .filter(|entry| entry.action == SecretAuditAction::Resolved)
        .count()
}

#[tokio::test]
async fn unconfined_bot_still_needs_a_machine_secret_grant() {
    use kanto_contracts::bots::{NewBot, SecretGrant};

    let f = Fixture::new().await;
    let db = &f.secrets.database;
    crate::storage::db::migrations::canonical::migrate(db)
        .await
        .unwrap();
    let name = "MACHINE_TOKEN".to_owned();
    save_named(&f, "machine", &name, "test-machine-value", None).await;
    let names = [name];
    let denied = crate::bots::create(
        db,
        &f.principal,
        &NewBot {
            name: "Denied".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let granted = crate::bots::create(
        db,
        &f.principal,
        &NewBot {
            name: "Granted".into(),
            secrets: vec![SecretGrant {
                id: "machine".into(),
            }],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(f
        .secrets
        .command_environment_for("owner", None, Some(&denied.id), &names, None)
        .await
        .is_err());
    assert!(
        f.secrets
            .command_environment_for("owner", None, Some(&denied.id), &names, Some(&names))
            .await
            .is_err(),
        "a frozen name is not a live grant"
    );
    let selected = f
        .secrets
        .command_environment_for("owner", None, Some(&granted.id), &names, None)
        .await
        .unwrap();
    assert_eq!(selected.names().collect::<Vec<_>>(), ["MACHINE_TOKEN"]);
}

#[tokio::test]
async fn shell_secrets_inject_only_listed_names_and_audit_each_use() {
    let f = Fixture::new().await;
    f.secrets
        .save(
            &f.principal,
            SaveSecretRequest {
                id: "github-id".into(),
                expected_revision: None,
                definition: SecretDefinition {
                    owner: kanto_contracts::secrets::SecretOwner::You,
                    metadata: None,
                    name: "GITHUB_TOKEN".into(),
                    expires_at: None,
                    consumers: vec![SecretConsumer::shell()],
                },
                replacement: Some(SecretInput::new("fixture-value".into())),
            },
            10,
        )
        .await
        .unwrap();
    save_named(&f, "npm-id", "NPM_TOKEN", "npm_example_token_value", None).await;
    let allowed = vec!["GITHUB_TOKEN".to_owned()];
    let env = f
        .secrets
        .command_environment(
            "owner",
            None,
            &["GITHUB_TOKEN".to_owned()],
            Some(allowed.as_slice()),
        )
        .await
        .unwrap();
    assert_eq!(env.names().collect::<Vec<_>>(), ["GITHUB_TOKEN"]);
    let refused = f
        .secrets
        .command_environment(
            "owner",
            None,
            &["NPM_TOKEN".to_owned()],
            Some(allowed.as_slice()),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(
        refused.to_string(),
        "This chat can't use the secret NPM_TOKEN. Add it in the project or bot settings."
    );
    let page = f
        .secrets
        .audit(&f.principal, "github-id", None)
        .await
        .unwrap();
    assert_eq!(resolved_count(&page), 1);
}

#[tokio::test]
async fn unrestricted_shell_runs_still_need_the_shell_grant() {
    let f = Fixture::new().await;
    let mut request = f.request(None, Some("npm_example_token_value"));
    request.definition.name = "NPM_TOKEN".into();
    let view = f.secrets.save(&f.principal, request, 1).await.unwrap();
    let names = ["NPM_TOKEN".to_owned()];
    assert!(f
        .secrets
        .command_environment("owner", None, &names, None)
        .await
        .is_err());
    assert!(f
        .secrets
        .usable_names("owner", None, None, 1)
        .await
        .unwrap()
        .is_empty());
    let audit = f
        .secrets
        .audit(&f.principal, "named-id", None)
        .await
        .unwrap();
    assert_eq!(resolved_count(&audit), 0);

    let mut request = f.request(Some(view.reference.revision), None);
    request.definition = view.definition;
    request.definition.consumers.push(SecretConsumer::shell());
    f.secrets.save(&f.principal, request, 2).await.unwrap();
    let env = f
        .secrets
        .command_environment("owner", None, &["NPM_TOKEN".to_owned()], None)
        .await
        .unwrap();
    assert_eq!(env.names().collect::<Vec<_>>(), ["NPM_TOKEN"]);
}

#[tokio::test]
async fn project_scoped_secrets_are_usable_only_in_their_project() {
    let f = Fixture::new().await;
    let mut tx = f.secrets.database.write_transaction().await.unwrap();
    crate::storage::db::queries::projects::upsert_workspace_in(
        &mut tx,
        "dir-a",
        "owner",
        "A",
        "/tmp/kanto-dir-a",
        "1",
        "2",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    save_named(
        &f,
        "deploy-id",
        "DEPLOY_KEY",
        "deploy_example_value",
        Some("dir-a"),
    )
    .await;
    assert!(f
        .secrets
        .command_environment("owner", Some("dir-a"), &["DEPLOY_KEY".to_owned()], None)
        .await
        .is_ok());
    let outside = f
        .secrets
        .command_environment("owner", None, &["DEPLOY_KEY".to_owned()], None)
        .await
        .err()
        .unwrap();
    assert_eq!(
        outside.to_string(),
        "There's no saved secret named DEPLOY_KEY. Add it in Secrets."
    );
    let names = ["DEPLOY_KEY".to_owned()];
    save_named(&f, "global-id", "DEPLOY_KEY", "global_example_value", None).await;
    assert_eq!(
        f.secrets
            .usable_names("owner", Some("dir-a"), None, 20)
            .await
            .unwrap(),
        names
    );
    let env = f
        .secrets
        .command_environment("owner", Some("dir-a"), &names, None)
        .await
        .unwrap();
    assert_eq!(env.values().next().unwrap().1, "deploy_example_value");
    // Duplicates within the same namespace are still refused.
    save_named(
        &f,
        "duplicate",
        "DEPLOY_KEY",
        "duplicate-value",
        Some("dir-a"),
    )
    .await;
    assert!(f
        .secrets
        .usable_names("owner", Some("dir-a"), None, 20)
        .await
        .unwrap()
        .is_empty());
    assert!(f
        .secrets
        .command_environment("owner", Some("dir-a"), &names, None)
        .await
        .is_err());
    f.secrets
        .revoke(
            &f.principal,
            &SecretRef {
                id: "duplicate".into(),
                revision: 1,
            },
            20,
        )
        .await
        .unwrap();
    assert_eq!(
        f.secrets
            .usable_names("owner", Some("dir-a"), None, 20)
            .await
            .unwrap(),
        names
    );
    assert!(f
        .secrets
        .command_environment("owner", Some("dir-a"), &names, None)
        .await
        .is_ok());
}

#[tokio::test]
async fn redaction_and_listing_read_values_without_writing_audit_rows() {
    let f = Fixture::new().await;
    save_named(
        &f,
        "github-id",
        "GITHUB_TOKEN",
        "ghp_example_token_value",
        None,
    )
    .await;
    save_named(&f, "pin-id", "PIN_CODE", "1234", None).await;
    let values = Scrubber::load(&f.secrets.database).await.unwrap();
    assert_eq!(
        values.redact_named_output("token ghp_example_token_value and pin 1234"),
        "token [secret GITHUB_TOKEN] and pin [secret PIN_CODE]"
    );
    let allowed = vec!["GITHUB_TOKEN".to_owned()];
    let names = f
        .secrets
        .usable_names("owner", None, Some(allowed.as_slice()), 20)
        .await
        .unwrap();
    assert_eq!(names, ["GITHUB_TOKEN"]);
    let page = f
        .secrets
        .audit(&f.principal, "github-id", None)
        .await
        .unwrap();
    assert_eq!(resolved_count(&page), 0);
}

#[test]
fn secret_name_lists_trim_repeats_and_reject_non_variable_names() {
    let names = normalize_secret_names(&[
        "GITHUB_TOKEN".to_owned(),
        " GITHUB_TOKEN ".to_owned(),
        "NPM_TOKEN".to_owned(),
    ])
    .unwrap();
    assert_eq!(names, ["GITHUB_TOKEN", "NPM_TOKEN"]);
    for bad in ["github-token", "PATH", "1TOKEN", "LD_PRELOAD"] {
        assert!(
            normalize_secret_names(&[bad.to_owned()]).is_err(),
            "{bad} must be refused"
        );
    }
}

#[test]
fn tool_results_redact_text_file_diffs_and_the_stored_row() {
    use crate::tools::invocation::redact_result;
    use kanto_contracts::tools::project::{FileChange, FileChangeKind, ProjectToolDetails};
    use kanto_contracts::tools::ProjectToolResult;
    let values = SecretEnvironment::for_tests(&[
        ("GITHUB_TOKEN", "ghp_example_token_value"),
        ("FIELD_NAME", "project_details"),
        ("VARIANT_TAG", "file_edits"),
        ("PIN_CODE", "1234"),
    ]);
    let result = ProjectToolResult {
        ok: true,
        output: "file_edits: ghp_example_token_value pin 1234".into(),
        sources: None,
        project_details: Some(ProjectToolDetails::FileEdits {
            files: vec![FileChange {
                path: "notes.txt".into(),
                kind: FileChangeKind::Created,
                before: String::new(),
                after: "token=ghp_example_token_value".into(),
            }],
            omitted_files: 0,
        }),
    };
    let redacted = redact_result(&values.scrubber(), result);
    assert!(redacted.ok);
    assert!(matches!(
        redacted.project_details.as_ref(),
        Some(ProjectToolDetails::FileEdits { .. })
    ));
    assert_eq!(
        redacted.output,
        "[secret VARIANT_TAG]: [secret GITHUB_TOKEN] pin [secret PIN_CODE]"
    );
    let stored = serde_json::to_string(&redacted).unwrap();
    assert!(!stored.contains("ghp_example_token_value"));
    assert!(!stored.contains("1234"));
    assert!(stored.contains("token=[secret GITHUB_TOKEN]"));
}

#[tokio::test]
async fn a_secret_that_expires_while_queued_is_refused_at_resolution() {
    let f = Fixture::new().await;
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    f.secrets
        .save(
            &f.principal,
            SaveSecretRequest {
                id: "short-id".into(),
                expected_revision: None,
                definition: SecretDefinition {
                    owner: kanto_contracts::secrets::SecretOwner::You,
                    metadata: None,
                    name: "SHORT_TOKEN".into(),
                    expires_at: Some(now + 2),
                    consumers: vec![SecretConsumer::shell()],
                },
                replacement: Some(SecretInput::new("short_example_value".into())),
            },
            now,
        )
        .await
        .unwrap();
    let held = f.secrets.custody.operations().lock().await;
    let names = ["SHORT_TOKEN".to_owned()];
    let resolution = f.secrets.command_environment("owner", None, &names, None);
    tokio::pin!(resolution);
    assert!(futures_util::poll!(&mut resolution).is_pending());
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    drop(held);
    let refused = resolution.await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "The saved secret SHORT_TOKEN can't be used right now. Check it in Secrets."
    );
}

#[tokio::test]
async fn draft_secret_is_hidden_until_its_bot_is_saved_or_the_secret_is_deleted() {
    use kanto_contracts::bots::NewBot;
    let f = Fixture::new().await;
    let db = &f.secrets.database;
    crate::storage::db::migrations::canonical::migrate(db)
        .await
        .unwrap();
    let draft_id = format!("bot_{}", uuid::Uuid::new_v4().simple());
    let name = "DRAFT_TOKEN".to_string();
    let mut request = f.request(None, Some("draft secret value"));
    request.definition.owner = kanto_contracts::secrets::SecretOwner::Bot {
        id: draft_id.clone(),
    };
    request.definition.name = name.clone();
    request.definition.consumers = vec![SecretConsumer::shell()];
    let saved = f.secrets.save(&f.principal, request, 1).await.unwrap();
    assert_eq!(
        f.secrets
            .list_bot(&f.principal, &draft_id, None, 1)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    let names = [name];
    assert!(f
        .secrets
        .command_environment_for("owner", None, Some(&draft_id), &names, Some(&names))
        .await
        .is_err());
    assert!(f
        .secrets
        .command_environment_for("owner", None, None, &names, Some(&names))
        .await
        .is_err());

    let bot = crate::bots::create(
        db,
        &f.principal,
        &NewBot {
            id: Some(draft_id.clone()),
            name: "Draft".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(bot.id, draft_id);
    assert!(bot.agent_id.is_empty());
    assert_eq!(
        f.secrets
            .command_environment_for("owner", None, Some(&bot.id), &names, Some(&names))
            .await
            .unwrap()
            .values()
            .next()
            .unwrap()
            .1,
        "draft secret value"
    );

    let dropped_id = format!("bot_{}", uuid::Uuid::new_v4().simple());
    let mut discarded = f.request(None, Some("discarded value"));
    discarded.id = "discarded-secret".into();
    discarded.definition = saved.definition;
    discarded.definition.owner = kanto_contracts::secrets::SecretOwner::Bot {
        id: dropped_id.clone(),
    };
    let discarded = f.secrets.save(&f.principal, discarded, 2).await.unwrap();
    f.secrets
        .delete(&f.principal, &discarded.reference, 3)
        .await
        .unwrap();
    assert!(f
        .secrets
        .list_bot(&f.principal, &dropped_id, None, 3)
        .await
        .unwrap()
        .items
        .is_empty());
}
