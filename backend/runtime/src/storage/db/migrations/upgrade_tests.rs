use super::canonical::migrate;
use crate::storage::db::{queries, Database};

#[tokio::test]
async fn secret_namespaces_upgrade_keeps_original_owners_values_and_bot_revision() {
    use kanto_contracts::secrets::SecretOwner;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(
        r#"drop trigger connector_epoch_bot_update;
        drop table project_secret_spaces;
        drop table secret_spaces;
        delete from settings_semantic_migrations where name='named_secret_owners';
        insert into bots(id,principal_id,name,icon,agent_id,created_at,revision,thinking_variant)
            values('legacy-bot','owner','Old bot','','',1,7,'None');
        insert into workspaces(id,principal_id,label,path,device,inode)
            values('old-project','owner','Old project','/tmp/legacy','1','2');
        delete from settings_semantic_migrations where name in ('credential_vault_aes256gcm','credential_vault_vacuum');
        insert into credential_values values('legacy-key','test-credential-value');
        insert into named_secrets(id,principal_id,project_id,revision,definition,value_key,updated_at) values
            ('mine','owner',null,2,'{"name":"TOKEN","project_id":null,"consumers":[],"expires_at":null}','legacy-key',10),
            ('bot','owner',null,3,'{"name":"TOKEN","project_id":null,"bot_id":"legacy-bot","consumers":[],"expires_at":null}','legacy-key',10),
            ('project','owner','old-project',4,'{"name":"TOKEN","project_id":"old-project","consumers":[],"expires_at":null}','legacy-key',10);"#,
    ).execute(db.pool()).await.unwrap();

    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let saved = queries::bots::by_id(&db, "owner", "legacy-bot")
            .await
            .unwrap()
            .unwrap();
        assert!(saved.secrets.is_empty());
        assert_eq!(saved.revision, 7);
        let mut tx = db.transaction().await.unwrap();
        use queries::credentials::named;
        for (id, owner, revision) in [
            ("mine", SecretOwner::You, 2),
            (
                "bot",
                SecretOwner::Bot {
                    id: "legacy-bot".into(),
                },
                3,
            ),
            (
                "project",
                SecretOwner::Project {
                    id: "old-project".into(),
                },
                4,
            ),
        ] {
            let row = named::record(&mut tx, "owner", id, 11)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.view.definition.owner, owner);
            assert_eq!(row.view.reference.revision, revision);
            assert_eq!(row.value_key.as_deref(), Some("legacy-key"));
        }
        assert_eq!(
            named::value(&mut tx, "legacy-key")
                .await
                .unwrap()
                .as_deref(),
            Some("test-credential-value")
        );
        assert!(named::spaces::list(&mut tx, "owner")
            .await
            .unwrap()
            .is_empty());
        assert!(
            named::spaces::project_grants(&mut tx, "owner", Some("old-project"))
                .await
                .unwrap()
                .is_empty()
        );
        tx.commit().await.unwrap();
    }
}

#[tokio::test]
async fn project_origin_upgrade_keeps_legacy_projects_chats_and_message_times() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(
        "alter table projects drop column made_by;
         alter table messages drop column reminder_prompt_names;
         insert into projects(id,title,location) values(9,'Legacy','/tmp/legacy');
         insert into project_owners(project_id,principal_id) values(9,'owner');
         insert into chats(id,title,project_id) values(12,'Existing chat',9);
         insert into messages(chat_id,role,content,created_at)
         values(12,'prompt_reminder','Prompt reminder','2024-01-01 00:00:00');",
    )
    .execute(db.pool())
    .await
    .unwrap();

    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let projects = queries::projects::list_authorized(&db, "owner")
        .await
        .unwrap();
    let [project] = projects.as_slice() else {
        panic!("expected the existing project")
    };
    assert_eq!(project.id, 9);
    assert_eq!(project.title, "Legacy");
    assert_eq!(project.location.as_deref(), Some("/tmp/legacy"));
    assert_eq!(project.made_by, None);
    let rows = queries::conversations::transcript::page_rows(&db, 12, i64::MAX, i64::MAX, 5)
        .await
        .unwrap();
    let [row] = rows.as_slice() else {
        panic!("expected the existing reminder")
    };
    assert_eq!(row.3, "Prompt reminder");
    assert_eq!(row.9, None, "old reminder names are not fabricated");
    assert_eq!(row.15, Some(1_704_067_200));
}

#[tokio::test]
async fn embedding_download_upgrade_keeps_existing_initialization_results() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(
        "alter table memory_embedding_initializations drop column download_progress;
         drop table memory_local_rebuilds;
         insert into memory_embedding_initializations(operation_id,principal_id,descriptor_id,settings_revision,state)
         values('old-init','owner','local-minilm-v1',2,'completed');",
    ).execute(db.pool()).await.unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let init = queries::settings_context_memory::initialization(&db, "owner", "old-init")
        .await
        .unwrap();
    assert_eq!(
        init.state,
        kanto_contracts::memory::EmbeddingInitializationState::Completed
    );
    assert!(init.download.is_none());
}

#[tokio::test]
async fn local_rebuild_upgrade_keeps_receipts_and_allows_rebuilds_without_a_chat() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(
        "drop table memory_local_rebuilds;
         create table memory_local_rebuilds(
            operation_id text primary key, principal_id text not null, settings_revision integer not null,
            chat_id integer not null, queued integer not null check(queued>=0));
         insert into memory_local_rebuilds values('old-rebuild','owner',3,7,2);",
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let kept: (String, i64, Option<i64>, i64) = sqlx::query_as(
        "select principal_id,settings_revision,chat_id,queued from memory_local_rebuilds where operation_id='old-rebuild'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(kept, ("owner".into(), 3, Some(7), 2));
    sqlx::query("insert into memory_local_rebuilds values('all-owned','owner',3,null,5)")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(
        sqlx::query("insert into memory_local_rebuilds values('bad','owner',3,-1,0)")
            .execute(db.pool())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn dictation_folders_are_added_to_an_existing_database() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(
        "drop table dictation_folders;
         insert into workspaces(id,principal_id,label,path,device,inode)
            values('dictation','owner','Dictation','/tmp/dictation','1','3');",
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::query(
        "insert into dictation_folders(principal_id,workspace_id) values('owner','dictation')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    assert!(
        sqlx::query(
            "insert into dictation_folders(principal_id,workspace_id) values('owner','dictation')"
        )
        .execute(db.pool())
        .await
        .is_err(),
        "one dictation folder per person"
    );
}

#[tokio::test]
async fn unsent_messages_are_added_to_an_existing_database() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(
        "drop table unsent_messages;
         insert into chats(id,title) values(4,'Chat');
         insert into messages(id,chat_id,role,content) values(9,4,'user','Kept');",
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let insert = |message: i64, nonce: &'static str| {
        sqlx::query("insert into unsent_messages(message_id,chat_id,principal_id,runtime_id,nonce,provider_id,account_id,provider_label,intent_json,created_at) values($1,4,'owner','runtime',$2,'openai','a','OpenAI','{}',1)")
            .bind(message)
            .bind(nonce)
    };
    insert(9, "first").execute(db.pool()).await.unwrap();
    assert!(
        insert(9, "second").execute(db.pool()).await.is_err(),
        "one marker per message"
    );
    assert!(
        insert(10, "first").execute(db.pool()).await.is_err(),
        "one kept message per submission"
    );
}

#[tokio::test]
async fn project_secret_grants_upgrade_without_copying_existing_secrets() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(
        "drop table named_secret_project_grants;
         insert into credential_values(key,value) values('original-key','fixture-value');
         insert into named_secrets(id,principal_id,revision,definition,value_key,updated_at)
            values('old-secret','owner',7,'{}','original-key',12);
         insert into workspaces(id,principal_id,label,path,device,inode)
            values('old-project','owner','Project','/tmp/project','1','2');",
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    let before: i64 = sqlx::query_scalar("select count(*) from named_secret_project_grants")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(before, 0);
    sqlx::query("insert into named_secret_project_grants values('old-secret','old-project')")
        .execute(db.pool())
        .await
        .unwrap();
    migrate(&db).await.unwrap();
    let state: (i64, i64, String, i64) = sqlx::query_as(
        "select revision,updated_at,value_key,(select count(*) from named_secret_project_grants where secret_id=s.id) from named_secrets s where id='old-secret'",
    ).fetch_one(db.pool()).await.unwrap();
    assert_eq!(state, (7, 12, "original-key".into(), 1));
}

#[tokio::test]
async fn model_serving_upgrades_disabled_and_preserves_other_installation_data() {
    use kanto_contracts::model_serving::{CreateServingKey, ModelServingSettings};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql("drop table model_serving_keys; drop table model_serving_settings")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::model_serving::VERSION)
        .execute(db.pool())
        .await
        .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(queries::model_serving::settings(&mut tx)
        .await
        .unwrap()
        .is_none());
    let saved = ModelServingSettings {
        revision: 1,
        ..Default::default()
    };
    queries::model_serving::save(&mut tx, "owner", &saved)
        .await
        .unwrap();
    let request = CreateServingKey {
        label: "fixture".into(),
        expires_at: Some(5),
        models: vec![],
    };
    queries::model_serving::create_key(
        &mut tx,
        "owner",
        "fixture-id".into(),
        "digest",
        &request,
        1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    migrate(&db).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        queries::model_serving::settings(&mut tx).await.unwrap(),
        Some(("owner".into(), saved))
    );
    assert!(
        queries::model_serving::key_for_digest(&mut tx, "owner", "digest", 4)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        queries::model_serving::key_for_digest(&mut tx, "owner", "digest", 5)
            .await
            .unwrap()
            .is_none()
    );
    queries::model_serving::revoke(&mut tx, "owner", "fixture-id")
        .await
        .unwrap();
    assert!(
        queries::model_serving::key_for_digest(&mut tx, "owner", "digest", 4)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn browser_device_profile_upgrade_leaves_pairing_and_profiles_intact() {
    use kanto_contracts::device_profile::SaveBrowserDeviceProfile;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(
        "drop table browser_device_profiles;
         insert into iroh_devices(id,endpoint_id,user_id,device_name,auth_secret_hash,enabled,created_at,last_seen_at)
         values('old-device','endpoint','owner','Phone','pairing-hash',true,1,2);",
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();

    let key = "a1".repeat(16);
    let mut tx = db.write_transaction().await.unwrap();
    let saved = queries::device_profiles::save_in(
        &mut tx,
        "owner",
        SaveBrowserDeviceProfile {
            device_key: key.clone(),
            expected_revision: 0,
            name: "Browser".into(),
            picture: None,
        },
    )
    .await
    .unwrap()
    .unwrap();
    tx.commit().await.unwrap();
    migrate(&db).await.unwrap();

    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        queries::device_profiles::read_in(&mut tx, "owner", &key)
            .await
            .unwrap(),
        saved
    );
    drop(tx);
    let paired: (String, String, bool) = sqlx::query_as(
        "select device_name,auth_secret_hash,enabled from iroh_devices where id='old-device'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(paired, ("Phone".into(), "pairing-hash".into(), true));
}

#[tokio::test]
async fn routing_quota_upgrade_preserves_the_block_and_leaves_recovery_unknown() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(
        "create table provider_route_capacity (
            capacity_key text primary key, revision integer not null, max_concurrent integer not null,
            quota_blocked boolean, comparison_group text, remaining_ppm integer, next_reset_at integer,
            cooldown_until integer, observed_at integer not null, valid_until integer not null
        );
        insert into provider_route_capacity values('account:a',3,1,true,'ordinary',0,20,null,10,30);",
    )
    .execute(db.pool())
    .await
    .unwrap();

    for _ in 0..2 {
        super::provider_pools::migrate(&db).await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        let facts = queries::providers::pools::capacity_facts(&mut tx, "account:a")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(facts.revision, 3);
        assert_eq!(facts.quota_blocked, Some(true));
        assert_eq!(facts.next_reset_at, Some(20));
        assert_eq!(facts.recovery_at, None);
        assert_eq!(facts.quota_account, None);
        assert_eq!(facts.quota_revision, None);
    }
}

#[tokio::test]
async fn message_run_attribution_upgrade_keeps_only_proven_task_reports() {
    use crate::storage::db::test_support;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(
        "delete from canonical_schema_migrations where name='message_run_attribution';
         drop index messages_run_id_idx;
         alter table messages drop column run_id;
         insert into chats(id,title) values(1,'Ordinary'),(2,'Task'),(3,'Task with another run');
         insert into agent_runs(id,chat_id,request_json,status,lifecycle_status)
           values('ordinary',1,'{}','completed','completed'),
                 ('task',2,'{}','completed','completed'),
                 ('shared-task',3,'{}','completed','completed'),
                 ('other-run',3,'{}','completed','completed');
         insert into messages(id,chat_id,role,content)
           values(1,1,'assistant','Unattributed answer'),
                 (2,2,'assistant','Committed task answer'),
                 (3,2,'assistant','After task cutoff'),
                 (4,3,'assistant','Ambiguous task answer');",
    )
    .execute(db.pool())
    .await
    .unwrap();
    for (id, run) in [(2, "task"), (3, "shared-task")] {
        test_support::seed_task(&db, id, run).await;
        test_support::attach_task_execution(&db, id, run, run, id).await;
    }
    sqlx::raw_sql(
        "insert into task_results(task_id,run_id,chat_id,status,through_message_id,committed_at)
           values(2,'task',2,'completed',2,1),(3,'shared-task',3,'completed',4,1)",
    )
    .execute(db.pool())
    .await
    .unwrap();

    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let ownership: Vec<(i64, Option<String>)> =
            sqlx::query_as("select id,run_id from messages order by id")
                .fetch_all(db.pool())
                .await
                .unwrap();
        assert_eq!(
            ownership,
            [(1, None), (2, Some("task".into())), (3, None), (4, None)]
        );
    }
}

#[tokio::test]
async fn pairing_upgrade_preserves_existing_revocation() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(
        "alter table iroh_devices drop column last_revoked_at;
         insert into iroh_devices(id,endpoint_id,user_id,device_name,auth_secret_hash,enabled,created_at,last_seen_at,revoked_at)
         values('old-device','endpoint','owner','Phone','hash',false,1,2,3);",
    )
    .execute(db.pool())
    .await
    .unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let times: (i64, i64) = sqlx::query_as(
            "select revoked_at,last_revoked_at from iroh_devices where id='old-device'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(times, (3, 3));
    }
}

#[tokio::test]
async fn transcript_tool_upgrade_preserves_old_cards_and_protected_replay() {
    use kanto_contracts::runs::{AgentEvent, ToolOutcome};
    use kanto_contracts::tools::{
        project::{CommandOutcome, CommandStatus, ProjectToolDetails},
        ToolPresentation, ToolPresentationKind,
    };
    use serde_json::json;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_chat(&db, 1).await;
    queries::runs::fixture::insert_agent_run(&db, "old", 1, "{}")
        .await
        .unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::transcript_tools::VERSION)
        .execute(db.pool())
        .await
        .unwrap();

    let read = "Read file, lines 1-1. More content: read_file with the same path and offset=2.\n1: More content: read_file 雪\r\n";
    let migrated_read = "Read file, lines 1-1. More content: file_read with the same path and offset=2.\n1: More content: read_file 雪\r\n";
    let stdout = String::from_utf8_lossy(b"old \xff stdout");
    let old_outcome = CommandOutcome {
        scope: "kept".into(),
        status: CommandStatus::Cancelled,
        exit_code: None,
        signal: None,
        stdout_bytes: b"old \xff stdout".len() as u64,
        stderr_bytes: 3,
        output_lossy: true,
        output_truncated: false,
        cleanup_confirmed: true,
    };
    let migrated_outcome = CommandOutcome {
        stdout_bytes: stdout.len() as u64,
        ..old_outcome.clone()
    };
    let command = |outcome: &CommandOutcome, stderr: &str| {
        let header = serde_json::to_string(outcome).unwrap();
        format!("{header}\nPartial command output\nstdout:\n{stdout}\nstderr:\n{stderr}")
    };
    let old_command = command(&old_outcome, "err");
    let migrated_command = command(&migrated_outcome, "err");
    let ambiguous_outcome = CommandOutcome {
        stderr_bytes: 11,
        ..old_outcome.clone()
    };
    let ambiguous_command = command(&ambiguous_outcome, "stderr:\nerr");
    let handle = r#"{"run_id":"run-child","agent_id":"helper","status":"running","delivery":"The final report reaches you automatically."}"#;
    let cases = [
        (
            "run_command",
            "command_run",
            old_command.as_str(),
            migrated_command.as_str(),
            false,
            ToolPresentation {
                kind: ToolPresentationKind::Command,
                project_details: Some(ProjectToolDetails::Command(old_outcome)),
                ..ToolPresentation::default()
            },
        ),
        (
            "command_run",
            "command_run",
            ambiguous_command.as_str(),
            ambiguous_command.as_str(),
            false,
            ToolPresentation {
                kind: ToolPresentationKind::Command,
                project_details: Some(ProjectToolDetails::Command(ambiguous_outcome)),
                ..ToolPresentation::default()
            },
        ),
        (
            "read_file",
            "file_read",
            read,
            migrated_read,
            true,
            ToolPresentation {
                kind: ToolPresentationKind::Read,
                target: Some("note.txt".into()),
                ..ToolPresentation::default()
            },
        ),
        (
            "subagent_start",
            "subagent_start",
            handle,
            handle,
            true,
            ToolPresentation {
                kind: ToolPresentationKind::Delegate,
                arguments: json!({"agent_id":"helper","background":true}),
                ..ToolPresentation::default()
            },
        ),
    ];
    for (old, _, output, _, ok, presentation) in &cases {
        let raw = serde_json::to_string(presentation).unwrap();
        let protected = json!({"tool_name":old,"content":output}).to_string();
        sqlx::query("insert into messages(chat_id,role,content,tool_name,tool_success,provider_payload_json,tool_presentation_json) values(1,'tool',$1,$2,$3,$4,$5)")
            .bind(*output).bind(*old).bind(*ok).bind(protected).bind(&raw)
            .execute(db.pool()).await.unwrap();
        crate::runs::events::append_event(
            &db,
            "old",
            &AgentEvent::ToolResult {
                call_id: (*old).into(),
                name: (*old).into(),
                target: presentation.target.clone(),
                presentation_json: Some(raw),
                output: (*output).into(),
                ok: *ok,
                outcome: Some(if *ok {
                    ToolOutcome::Success
                } else {
                    ToolOutcome::Failure
                }),
                duration_ms: None,
            },
        )
        .await
        .unwrap();
    }

    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let saved: Vec<(String, String, bool, String, String)> = sqlx::query_as(
        "select tool_name,content,tool_success,provider_payload_json,tool_presentation_json
         from messages where role='tool' order by id",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    let events = crate::runs::events::events_after(&db, "old", 0)
        .await
        .unwrap();
    assert_eq!(saved.len(), cases.len());
    assert_eq!(events.len(), cases.len());
    for ((case, row), (_, event)) in cases.into_iter().zip(saved).zip(events) {
        let (old, name, output, expected, ok, mut presentation) = case;
        let (saved_name, text, success, protected, raw) = row;
        if old == "run_command" {
            presentation.project_details =
                Some(ProjectToolDetails::Command(migrated_outcome.clone()));
        } else if name == "subagent_start" {
            presentation.project_details = Some(ProjectToolDetails::StartedWorker {
                run_id: "run-child".into(),
            });
        }
        assert_eq!(saved_name, name);
        assert_eq!(text, expected);
        assert_eq!(success, ok);
        assert_eq!(
            protected,
            json!({"tool_name":old,"content":output}).to_string()
        );
        assert_eq!(
            serde_json::from_str::<ToolPresentation>(&raw).unwrap(),
            presentation
        );
        if let Some(ProjectToolDetails::Command(outcome)) = &presentation.project_details {
            assert!(outcome.output_lossy);
            if old == "run_command" {
                assert_eq!(
                    outcome.rendered_streams(&text),
                    Some(("Partial command output", stdout.as_ref(), "err"))
                );
            } else {
                assert!(outcome.rendered_streams(&text).is_none());
            }
        }
        let AgentEvent::ToolResult {
            name: event_name,
            output,
            presentation_json,
            ..
        } = event
        else {
            panic!("expected a saved tool result");
        };
        assert_eq!(event_name, name);
        assert_eq!(output, expected);
        assert_eq!(
            serde_json::from_str::<ToolPresentation>(&presentation_json.unwrap()).unwrap(),
            presentation
        );
    }
}

#[tokio::test]
async fn retry_session_upgrade_keeps_existing_protected_binding() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_chat(&db, 1).await;
    queries::runs::fixture::insert_agent_run(&db, "old", 1, "{}")
        .await
        .unwrap();
    sqlx::raw_sql("drop table retired_provider_sessions;
        delete from canonical_schema_migrations where version=71020070;
        alter table background_jobs add column output_path text not null default '';
        insert into background_jobs(id,chat_id,started_by_run_id,principal,command,cwd,notify,status,started_at,output_path,output_start)
            values('job-00000000000000000000000000000001',1,'old','owner','echo kept','.','exit','exited',1,'/old/root',19);
        insert into provider_sessions(chat_id,principal_id,provider_id,account_id,model_id,compatibility,session_id,run_id,state,last_message)
        values(1,'owner','claude','account','model','exact','kept','old','ready',9);")
        .execute(db.pool()).await.unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let retained: (String, String, i64) = sqlx::query_as(
            "select session_id,state,last_message from provider_sessions where chat_id=1",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(retained, ("kept".into(), "ready".into(), 9));
        let job = queries::background_jobs::get(&db, 1, "job-00000000000000000000000000000001")
            .await
            .unwrap();
        assert_eq!(job.job.command, "echo kept");
        assert_eq!(job.output_start, 19);
        let has_path: bool = sqlx::query_scalar(
            "select exists(select 1 from pragma_table_info('background_jobs') where name='output_path')",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert!(!has_path);
        assert!(queries::runs::provider_sessions::all_sessions(&db)
            .await
            .unwrap()
            .contains(&retained.0));
    }
}

#[tokio::test]
async fn browser_roster_upgrade_preserves_grant_and_ready_download_identity() {
    let fixture = crate::storage::db::test_support::Fixture::canonical().await;
    let database = &fixture.database;
    migrate(database).await.unwrap();
    sqlx::raw_sql(
        "drop table browser_profiles;
         drop table browser_profile_rosters;
         alter table browser_downloads drop column discard_pending;
         delete from canonical_schema_migrations where version=71020072;
         insert into browser_profile_grants(owner_id,profile,grant_level,updated_at)
             values('owner-a','agent','read_only',17);
         insert into browser_downloads(id,owner_id,profile,name,state,size,created_at,updated_at)
             values('dl_00000000000000000000000000000001','owner-b','default','report.txt','ready',4,18,19);",
    )
    .execute(database.pool())
    .await
    .unwrap();

    for _ in 0..2 {
        super::browser::migrate(database).await.unwrap();
        let grant: (String, String, String) =
            sqlx::query_as("select owner_id,profile,grant_level from browser_profile_grants")
                .fetch_one(database.pool())
                .await
                .unwrap();
        let download: (String, String, String, i64) = sqlx::query_as(
            "select owner_id,profile,state,discard_pending from browser_downloads where id='dl_00000000000000000000000000000001'",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(
            grant,
            ("owner-a".into(), "agent".into(), "read_only".into())
        );
        assert_eq!(
            download,
            ("owner-b".into(), "default".into(), "ready".into(), 0)
        );
    }

    #[cfg(target_os = "linux")]
    check_browser_upgrade_downloads(&fixture).await;
}

#[tokio::test]
async fn browser_adblock_upgrade_adds_settings_with_defaults_and_keeps_profiles() {
    use kanto_contracts::browser::{BrowserAdblock, BrowserAdblockChange, BrowserBlocking};
    let fixture = crate::storage::db::test_support::Fixture::canonical().await;
    let database = &fixture.database;
    migrate(database).await.unwrap();
    sqlx::raw_sql(
        "drop table browser_adblock;
         delete from canonical_schema_migrations where version=71205001;
         insert into browser_profile_grants(owner_id,profile,grant_level,updated_at)
             values('owner-a','agent','full',21);",
    )
    .execute(database.pool())
    .await
    .unwrap();
    for _ in 0..2 {
        super::browser::migrate(database).await.unwrap();
        let recorded: String = sqlx::query_scalar(
            "select name from canonical_schema_migrations where version=71205001",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(recorded, "browser_adblock");
        let grant: String = sqlx::query_scalar(
            "select grant_level from browser_profile_grants where owner_id='owner-a' and profile='agent'",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(grant, "full");
    }
    // An owner who never changed anything reads the defaults, and a save round-trips.
    let read = crate::storage::db::queries::browser::adblock;
    assert_eq!(
        read(database, "owner-a").await.unwrap(),
        BrowserAdblock::default()
    );
    let mut settings = BrowserAdblock::default();
    settings
        .apply(&BrowserAdblockChange::Level {
            level: BrowserBlocking::Strict,
        })
        .unwrap();
    settings
        .apply(&BrowserAdblockChange::Site {
            site: "example.com".into(),
            on: false,
        })
        .unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    let revision =
        crate::storage::db::queries::browser::save_adblock_in(&mut tx, "owner-a", &settings)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    let saved = read(database, "owner-a").await.unwrap();
    assert_eq!(
        (saved.revision, saved.level),
        (revision, BrowserBlocking::Strict)
    );
    assert_eq!(saved.sites.get("example.com"), Some(&false));
    assert_eq!(read(database, "owner-b").await.unwrap().revision, 0);
}

#[cfg(target_os = "linux")]
async fn check_browser_upgrade_downloads(fixture: &crate::storage::db::test_support::Fixture) {
    use crate::{
        browser::{profiles, service},
        identity::caller::AuthenticatedCaller,
        resources::RuntimeResources,
        storage::{db::test_support::seed_user, installed::DurableStore},
    };
    use kanto_contracts::browser::BrowserDownloadSaveRequest;
    use sha2::{Digest, Sha256};

    let database = &fixture.database;
    let owner = "owner-b";
    let root = &fixture.root;
    let legacy_id = "dl_00000000000000000000000000000001";
    let deleting_id = "dl_00000000000000000000000000000002";
    let hash = data_encoding::HEXLOWER.encode(&Sha256::digest(b"keep"));
    seed_user(database, owner).await;
    sqlx::raw_sql(
        "insert into workspaces(id,principal_id,label,path,device,inode)
             values('dir-b','owner-b','B','/disposable/b','dev','2');
         insert into browser_profiles(owner_id,id,name,state)
             values('owner-b','old-work','Work','deleting');
         insert into browser_downloads(id,owner_id,profile,name,state,size,created_at,updated_at)
             values('dl_00000000000000000000000000000002','owner-b','old-work','file.txt','ready',4,18,19);",
    )
    .execute(database.pool())
    .await
    .unwrap();
    sqlx::query("update browser_downloads set sha256=$1 where owner_id=$2")
        .bind(hash)
        .bind(owner)
        .execute(database.pool())
        .await
        .unwrap();
    for (profile, id) in [("default", legacy_id), ("old-work", deleting_id)] {
        let dirs = profiles::dirs(root, owner, profile);
        profiles::ensure_private(&dirs.downloads).unwrap();
        std::fs::write(dirs.downloads.join(id), b"keep").unwrap();
    }

    let deleting = profiles::dirs(root, owner, "old-work");
    profiles::ensure_private(&deleting.profile).unwrap();
    profiles::ensure_private(&deleting.home).unwrap();
    std::fs::write(deleting.profile.join("Cookies"), b"erase").unwrap();
    std::fs::write(deleting.home.join("site-data"), b"erase").unwrap();

    service::recover_profile_deletions(database, root)
        .await
        .unwrap();
    assert!(!deleting.profile.exists());
    assert!(!deleting.home.exists());
    assert_eq!(
        std::fs::read(deleting.downloads.join(deleting_id)).unwrap(),
        b"keep"
    );
    let url = format!("sqlite://{}", root.join("fixture.sqlite3").display());
    let store = DurableStore::connect_at(&url, root).await.unwrap();
    let resources = RuntimeResources::from_store(store, root).unwrap();
    let database = &resources.store.database;
    let issued = crate::storage::unix_timestamp().unwrap() as i64;
    let session = resources
        .store
        .identity()
        .issue_session(owner, issued)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token)
        .await
        .unwrap();

    queries::browser::initialize_profiles(database, owner)
        .await
        .unwrap();
    let mut tx = database.transaction().await.unwrap();
    let roster = queries::browser::profiles_in(&mut tx, owner).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(roster.profiles.len(), 1);
    let downloads = service::list_downloads(database, owner, &roster.default_profile)
        .await
        .unwrap();
    assert_eq!(downloads.len(), 2);
    for (profile, id) in [("default", legacy_id), ("old-work", deleting_id)] {
        let listed = downloads.iter().find(|download| download.id == id).unwrap();
        assert_eq!(listed.profile, profile);
        let attachment = service::save_download(
            database,
            root,
            &resources.handles,
            caller.principal(),
            &caller,
            &BrowserDownloadSaveRequest {
                profile: listed.profile.clone(),
                id: listed.id.clone(),
                project_directory_id: "dir-b".into(),
                chat_id: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(attachment.file.size, 4);
    }

    service::recover_profile_deletions(database, root)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar(
        "select state from browser_profiles where owner_id=$1 and id='old-work'",
    )
    .bind(owner)
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(state, "deleted");
    assert!(!profiles::dirs(root, owner, "old-work").downloads.exists());
}

#[tokio::test]
async fn project_visibility_upgrade_keeps_chat_and_file_references() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::raw_sql(
        "alter table projects drop column forgotten;
         alter table workspaces drop column forgotten;
         drop index attachment_scopes_saved;
         alter table attachment_scopes drop column created_at;
         insert into projects(id,title) values(5,'Kept project');
         insert into workspaces(id,principal_id,label,path,device,inode)
             values('directory','owner','Kept directory','/tmp/kept','1','2');
         insert into project_directories(principal_id,project_id,directory_id)
             values('owner',5,'directory');
         insert into chats(id,title,project_id) values(7,'Kept chat',5);
         insert into attachments(id,name,content_type,original_size,compressed_data,created_at)
             values('file','file.txt','text/plain',2,x'6869','2026-11-21 12:00:00');
         insert into attachment_scopes(id,principal_id,workspace_id,chat_id,sha256)
             values('file','owner','directory',7,'stored-hash');",
    )
    .execute(database.pool())
    .await
    .unwrap();

    for _ in 0..2 {
        migrate(&database).await.unwrap();
        let retained: (bool, bool, i64, String, Vec<u8>, String) = sqlx::query_as(
            "select p.forgotten,w.forgotten,c.project_id,s.workspace_id,a.compressed_data,s.created_at
             from projects p join chats c on c.project_id=p.id
             join project_directories d on d.project_id=p.id
             join workspaces w on w.id=d.directory_id
             join attachment_scopes s on s.chat_id=c.id and s.workspace_id=w.id
             join attachments a on a.id=s.id where c.id=7 and a.id='file'",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(
            retained,
            (
                false,
                false,
                5,
                "directory".into(),
                b"hi".to_vec(),
                "2026-11-21 12:00:00".into()
            )
        );
    }
}

#[tokio::test]
async fn chat_seen_upgrade_leaves_existing_history_seen() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::raw_sql(
        "drop table chat_seen;
         insert into chats(id,title) values(1,'Old chat');
         insert into messages(id,chat_id,role,content) values(1,1,'assistant','Old answer');",
    )
    .execute(database.pool())
    .await
    .unwrap();

    migrate(&database).await.unwrap();
    let chats = queries::conversations::sidebar::list_chats_for(&database, Some("owner"))
        .await
        .unwrap();
    assert_eq!(chats[0].last_message_id, Some(1));
    assert_eq!(chats[0].seen_through, None);
}

#[tokio::test]
async fn run_message_links_upgrade_without_guessing_historical_answers() {
    let fixture = crate::storage::db::test_support::Fixture::canonical().await;
    let database = &fixture.database;
    migrate(database).await.unwrap();
    sqlx::raw_sql(
        "drop index agent_runs_terminal_notice;
         alter table agent_runs drop column answer_message_id;
         alter table agent_runs rename column terminal_message_id to usage_limit_message_id;
         create unique index agent_runs_usage_limit_notice on agent_runs(usage_limit_message_id)
             where usage_limit_message_id is not null;
         delete from canonical_schema_migrations where version=71020100;",
    )
    .execute(database.pool())
    .await
    .unwrap();

    crate::storage::db::test_support::seed_chat(database, 1).await;
    queries::runs::fixture::insert_agent_run(database, "old", 1, "{}")
        .await
        .unwrap();
    sqlx::raw_sql(
        "insert into messages(id,chat_id,role,content) values(1,1,'error','Usage limit');
         update agent_runs set usage_limit_message_id=1 where id='old';",
    )
    .execute(database.pool())
    .await
    .unwrap();

    super::runs::migrate_agent_runs(database).await.unwrap();
    super::runs::migrate_agent_runs(database).await.unwrap();
    let (message, content): (i64, String) = sqlx::query_as(
        "select r.terminal_message_id,m.content from agent_runs r
             join messages m on m.id=r.terminal_message_id where r.id='old'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!((message, content.as_str()), (1, "Usage limit"));
    let answer: Option<i64> =
        sqlx::query_scalar("select answer_message_id from agent_runs where id='old'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(answer, None);
    assert!(!sqlx::query_scalar::<_, bool>(
        "select exists(select 1 from pragma_table_info('agent_runs') where name='usage_limit_message_id')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap());
    let indexes: Vec<(String, bool, bool)> = sqlx::query_as(
        "select name,\"unique\",partial from pragma_index_list('agent_runs')
             where name in ('agent_runs_usage_limit_notice','agent_runs_terminal_notice')",
    )
    .fetch_all(database.pool())
    .await
    .unwrap();
    assert_eq!(
        indexes,
        vec![("agent_runs_terminal_notice".into(), true, true)]
    );
    sqlx::query("delete from messages where id=1")
        .execute(database.pool())
        .await
        .unwrap();
    let link: Option<i64> =
        sqlx::query_scalar("select terminal_message_id from agent_runs where id='old'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(link, None);
}

#[tokio::test]
async fn usage_limit_resume_upgrade_defaults_to_off_and_survives_reopen() {
    use kanto_contracts::runs::ResumeTrigger;

    let fixture = crate::storage::db::test_support::Fixture::canonical().await;
    let database = &fixture.database;
    migrate(database).await.unwrap();
    sqlx::raw_sql(
        "drop index agent_runs_resume_at_reset;
        drop index agent_runs_terminal_notice;
        alter table agent_runs drop column terminal_message_id;
        alter table agent_runs drop column settled_through;
        alter table agent_runs drop column resumed_trigger;
        alter table agent_runs drop column resume_at_reset;
        alter table agent_runs drop column resumed_at;
        alter table agent_runs drop column resumed_account_label;
        delete from canonical_schema_migrations where version in (71017082,71017083,71020100);",
    )
    .execute(database.pool())
    .await
    .unwrap();
    for chat in [1, 2] {
        crate::storage::db::test_support::seed_chat(database, chat).await;
    }
    queries::runs::fixture::insert_agent_run(database, "old", 2, "{}")
        .await
        .unwrap();
    migrate(database).await.unwrap();
    let on: bool = sqlx::query_scalar("select resume_at_reset from agent_runs where id='old'")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert!(!on);
    let boundary: Option<i64> =
        sqlx::query_scalar("select settled_through from agent_runs where id='old'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(boundary, None);
    let mut tx = database.write_transaction().await.unwrap();
    queries::runs::resume::set_flag_in(&mut tx, "old", true)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for run in ["at-reset", "other-account", "recorded", "missing-account"] {
        queries::runs::fixture::insert_agent_run(database, run, 1, "{}")
            .await
            .unwrap();
    }
    sqlx::raw_sql(
        r#"alter table agent_runs drop column resumed_trigger;
           alter table agent_runs add column resumed_trigger text not null default 'unknown'
               check(resumed_trigger in ('unknown','at_reset','other_account'));
           update agent_runs set status='failed',lifecycle_status='failed',phase='terminal',
               resumed_at=123,resumed_account_label='Kept';
           update agent_runs set resumed_trigger='other_account' where id='recorded';
           update agent_runs set resumed_account_label=null where id='missing-account';
           insert into agent_run_events(run_id,sequence,event_json)
               select id,1,'{"type":"run_failed","message":"Usage limit","user_started":true,
                   "stop":{"type":"usage_limit","provider":"custom","account_id":"stopped",
                           "account_label":"Stopped","model":"model","resets_at":120}}'
               from agent_runs;
           insert into agent_runs(id,chat_id,request_json,status,previous_run_id) values
               ('reset-successor',1,'{"preferred_account_id":"stopped"}','queued','at-reset'),
               ('other-successor',1,'{"preferred_account_id":"alternate"}','queued','other-account'),
               ('missing-successor',1,'{"preferred_account_id":""}','queued','missing-account');"#,
    )
    .execute(database.pool())
    .await
    .unwrap();
    let file = fixture.root.join("fixture.sqlite3");
    let reopened = Database::connect(&format!("sqlite://{}", file.display()))
        .await
        .unwrap();
    migrate(&reopened).await.unwrap();
    migrate(&reopened).await.unwrap();
    for (run, trigger, label) in [
        ("at-reset", Some(ResumeTrigger::AtReset), Some("Kept")),
        (
            "other-account",
            Some(ResumeTrigger::OtherAccount),
            Some("Kept"),
        ),
        ("recorded", Some(ResumeTrigger::OtherAccount), Some("Kept")),
        ("old", None, Some("Kept")),
        ("missing-account", None, None),
    ] {
        let state = crate::runs::service::inspect(&reopened, run)
            .await
            .unwrap()
            .unwrap()
            .usage_limit
            .unwrap();
        let resumed = state.resumed.unwrap();
        assert_eq!(resumed.trigger, trigger, "{run}");
        assert_eq!(resumed.at, Some(123));
        assert_eq!(resumed.account_label.as_deref(), label);
        if trigger.is_none() {
            let wire = serde_json::to_value(resumed).unwrap();
            assert!(wire.get("trigger").is_none(), "{run}");
        }
    }
    let mut tx = reopened.write_transaction().await.unwrap();
    assert!(queries::runs::resume::target_in(&mut tx, "old")
        .await
        .unwrap()
        .is_none());
    tx.commit().await.unwrap();
    assert!(queries::runs::resume::due(&reopened, 123, 0)
        .await
        .unwrap()
        .is_empty());
    assert!(
        sqlx::query_scalar::<_, bool>("select resume_at_reset from agent_runs where id='old'")
            .fetch_one(reopened.pool())
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn sqlite_credential_values_upgrade_preserves_existing_provider_rows() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query("drop table credential_values")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("delete from settings_semantic_migrations where name='sqlite_credential_values'")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into provider_credentials(account_id,protected_blob,updated_at) values('retained','bootstrap://provider.retained',1)").execute(database.pool()).await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query("insert into credential_values(key,value) values('named.test','saved-value'),('named.orphan','remove-me')")
        .execute(database.pool())
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&database, "owner").await;
    sqlx::query("insert into named_secrets(id,principal_id,revision,definition,value_key,updated_at) values('secret','owner',1,'{}','named.test',1)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("create table named_secret_value_intents(value_key text primary key, secret_id text not null, principal_id text not null, created_at integer not null)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into named_secret_value_intents values('named.test','secret','owner',1),('named.orphan','interrupted','owner',2)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("delete from settings_semantic_migrations where name in ('credential_vault_aes256gcm','credential_vault_vacuum')")
        .execute(database.pool()).await.unwrap();
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    let provider: String = sqlx::query_scalar(
        "select protected_blob from provider_credentials where account_id='retained'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(
        provider, "bootstrap://provider.retained",
        "there is no automatic import"
    );
    let value: String =
        sqlx::query_scalar("select value from credential_values where key='named.test'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_ne!(value, "saved-value");
    assert_eq!(
        queries::credentials::values::credential(&database, "named.test")
            .await
            .unwrap()
            .as_deref(),
        Some("saved-value")
    );
    let orphan: bool = sqlx::query_scalar(
        "select exists(select 1 from credential_values where key='named.orphan')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(!orphan);
    let old_table: bool = sqlx::query_scalar(
        "select exists(select 1 from sqlite_master where name='named_secret_value_intents')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(!old_table);
    let recorded: bool = sqlx::query_scalar("select exists(select 1 from settings_semantic_migrations where name='sqlite_credential_values')").fetch_one(database.pool()).await.unwrap();
    assert!(recorded);
}

#[tokio::test]
async fn credential_vault_upgrade_seals_every_legacy_value_and_vacuums_old_pages() {
    use crate::credentials::vault::PREFIX;
    let root = tempfile::tempdir().unwrap();
    let url = crate::storage::installed::local_sqlite_url(root.path()).unwrap();
    let file = root.path().join("kanto.sqlite3");
    let db = Database::connect(&url).await.unwrap();
    migrate(&db).await.unwrap();
    let saved = "test-plaintext-vault-123456789";
    // Model a database from before this upgrade, including old plaintext pages.
    sqlx::query("delete from settings_semantic_migrations where name in ('credential_vault_aes256gcm','credential_vault_vacuum')")
        .execute(db.pool()).await.unwrap();
    sqlx::query("insert into credential_values values('named.a',$1),('connector.bot',$1),('connector.app',$1)")
        .bind(saved).execute(db.pool()).await.unwrap();
    sqlx::query("insert into provider_credentials(account_id,protected_blob,updated_at) values('provider',$1,0)")
        .bind(saved).execute(db.pool()).await.unwrap();
    migrate(&db).await.unwrap();
    let encrypted: Vec<String> = sqlx::query_scalar(
        "select value from credential_values union all select protected_blob from provider_credentials",
    ).fetch_all(db.pool()).await.unwrap();
    assert_eq!(encrypted.len(), 4);
    assert!(encrypted
        .iter()
        .all(|value| value.starts_with(PREFIX) && !value.contains(saved)));
    let unique: std::collections::HashSet<_> = encrypted.iter().collect();
    assert_eq!(unique.len(), encrypted.len());
    for key in ["named.a", "connector.bot", "connector.app"] {
        assert_eq!(
            queries::credentials::values::credential(&db, key)
                .await
                .unwrap()
                .as_deref(),
            Some(saved)
        );
    }
    assert_eq!(
        queries::providers::credential_blob(&db, "provider")
            .await
            .unwrap()
            .as_deref(),
        Some(saved)
    );
    assert!(!std::fs::read(file)
        .unwrap()
        .windows(saved.len())
        .any(|bytes| bytes == saved.as_bytes()));
    migrate(&db).await.unwrap();
    assert_eq!(
        queries::providers::credential_blob(&db, "provider")
            .await
            .unwrap()
            .as_deref(),
        Some(saved)
    );
}

#[tokio::test]
async fn task_upgrade_removes_redundant_lock_and_allows_new_execution() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query(
        "create table task_admission_lock(id integer primary key, generation bigint not null)",
    )
    .execute(database.pool())
    .await
    .unwrap();
    sqlx::query("insert into task_admission_lock values(1,0)")
        .execute(database.pool())
        .await
        .unwrap();
    migrate(&database).await.unwrap();
    assert!(!sqlx::query_scalar::<_, bool>(
        "select exists(select 1 from sqlite_schema where name='task_admission_lock')"
    )
    .fetch_one(database.pool())
    .await
    .unwrap());
    crate::storage::db::test_support::seed_user(&database, "owner").await;
    crate::storage::db::test_support::seed_chat(&database, 1).await;
    crate::storage::db::test_support::seed_task(&database, 1, "Task").await;
    queries::runs::submissions::fixture::insert_agent_run(&database, "task-run", 1, "{}")
        .await
        .unwrap();
    crate::storage::db::test_support::attach_task_execution(
        &database,
        1,
        "operation",
        "task-run",
        1,
    )
    .await;
    assert_eq!(
        sqlx::query_scalar::<_, String>("select run_id from task_executions where task_id=1")
            .fetch_one(database.pool())
            .await
            .unwrap(),
        "task-run"
    );
}

#[tokio::test]
async fn upgrade_adds_chat_worktree_and_maps_old_workspace_write_choices() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    // An installed database from before the chat worktree column and new access levels.
    sqlx::query("alter table chat_runtime_selections drop column access_scope")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("alter table chat_runtime_selections add column access_scope text check(access_scope in ('read_only','project_only','full_access'))").execute(database.pool()).await.unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=710053")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("alter table chat_runtime_selections drop column worktree_path")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=710052")
        .execute(database.pool())
        .await
        .unwrap();
    crate::storage::db::test_support::seed_chat(&database, 1).await;
    sqlx::query("insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant,access_scope) values(1,'a','p','m','High','project_only')").execute(database.pool()).await.unwrap();
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    let kept = queries::conversations::load_chat_runtime(&database, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.worktree, None);
    assert_eq!(kept.model_id, "m");
    assert_eq!(
        kept.access_scope,
        Some(kanto_contracts::runs::access::AccessScope::WorkspaceWrite)
    );
    let mut tx = database.write_transaction().await.unwrap();
    queries::runs::chat_admission::save_worktree(&mut tx, 1, Some(".kanto/worktrees/fix"))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        queries::conversations::load_chat_runtime(&database, 1)
            .await
            .unwrap()
            .unwrap()
            .worktree
            .as_deref(),
        Some(".kanto/worktrees/fix")
    );
}

#[tokio::test]
async fn legacy_runtime_default_seeds_configuration_only_once() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query("delete from machine_configuration")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into default_runtime_selection(id,agent_id,provider_id,model_id,thinking_variant,updated_at) values(1,'coding','openai','gpt','low','1')")
        .execute(database.pool()).await.unwrap();
    crate::configuration::service::migrate(&database)
        .await
        .unwrap();
    let config = queries::configuration::load_configuration(&database)
        .await
        .unwrap();
    let selection = config.default_runtime.as_ref().unwrap();
    assert_eq!(
        (
            &*selection.agent_id,
            &*selection.provider_id,
            &*selection.model_id
        ),
        ("coding", "openai", "gpt")
    );
    sqlx::query("update default_runtime_selection set model_id='obsolete'")
        .execute(database.pool())
        .await
        .unwrap();
    crate::configuration::service::migrate(&database)
        .await
        .unwrap();
    assert_eq!(
        queries::configuration::load_configuration(&database)
            .await
            .unwrap(),
        config
    );

    let mut old = config;
    old.preferences.editor.language_servers = serde_json::from_value(serde_json::json!([
        {"language":"javascriptreact","server_id":null,"formatting":false,"diagnostics":false},
        {"language":"javascript","server_id":"typescript","formatting":true,"diagnostics":true}
    ]))
    .unwrap();
    old.preferences.search = serde_json::from_value(serde_json::json!({
        "providers": [" custom ", "canonical", "custom", " extra "],
        "combine_model": {"provider_id":" custom ", "model_id":" model "},
        "model_overrides": {" model* ":"legacy", "model*":"canonical", "other ":" custom"}
    }))
    .unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    queries::configuration::save_in(
        &mut tx,
        old.revision,
        &serde_json::to_string(&old).unwrap(),
        old.revision,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    crate::configuration::service::migrate(&database)
        .await
        .unwrap();
    let mut upgraded = queries::configuration::load_configuration(&database)
        .await
        .unwrap();
    let languages = &upgraded.preferences.editor.language_servers;
    assert_eq!(languages.len(), 1);
    assert_eq!(languages[0].language, "javascript");
    assert!(languages[0].server_id.is_none());
    let search = &upgraded.preferences.search;
    assert_eq!(search.providers, ["canonical", "custom", "extra"]);
    assert_eq!(search.model_overrides["model*"], "canonical");
    assert_eq!(search.model_overrides["other"], "custom");
    let combine = search.combine_model.as_ref().unwrap();
    assert_eq!(combine.provider_id, "custom");
    assert_eq!(combine.model_id, "model");
    upgraded.preferences.display_name = "Unrelated edit".into();
    let saved = crate::configuration::service::save_unchecked(&database, upgraded)
        .await
        .unwrap();
    assert_eq!(saved.preferences.display_name, "Unrelated edit");
}

#[tokio::test]
async fn memory_upgrade_removes_turn_insertion_revocation() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    crate::storage::db::test_support::seed_user(&database, "owner").await;
    crate::storage::db::test_support::seed_chat(&database, 1).await;
    sqlx::query("create trigger memory_original_run_insert after insert on agent_runs begin update memory_original_scope_epochs set epoch=epoch+1 where chat_id=NEW.chat_id; end")
        .execute(database.pool()).await.unwrap();
    migrate(&database).await.unwrap();
    let before: i64 =
        sqlx::query_scalar("select epoch from memory_original_scope_epochs where chat_id=1")
            .fetch_one(database.pool())
            .await
            .unwrap();
    queries::runs::submissions::fixture::insert_agent_run(&database, "next-turn", 1, "{}")
        .await
        .unwrap();
    let after: i64 =
        sqlx::query_scalar("select epoch from memory_original_scope_epochs where chat_id=1")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(before, after);
    sqlx::query("delete from agent_runs where id='next-turn'")
        .execute(database.pool())
        .await
        .unwrap();
    let removed: i64 =
        sqlx::query_scalar("select epoch from memory_original_scope_epochs where chat_id=1")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert!(
        removed > after,
        "run removal must still invalidate captured authority"
    );
}

#[tokio::test]
async fn upgrades_allow_running_job_reports_and_preserve_existing_reports() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    crate::storage::db::test_support::seed_user(&database, "owner").await;
    crate::storage::db::test_support::seed_chat(&database, 1).await;
    queries::runs::submissions::fixture::insert_agent_run(&database, "report-run", 1, "{}")
        .await
        .unwrap();
    sqlx::query("drop table root_reports")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("create table root_reports(id integer primary key,child_run_id text unique references agent_runs(id) on delete cascade,job_id text references background_jobs(id) on delete cascade,chat_id integer not null references chats(id) on delete cascade,ready_at integer,outcome text check(outcome in ('completed','failed','cancelled','interrupted')),content text,consumed_message_id integer,blocked text,check((child_run_id is null) <> (job_id is null)),check((ready_at is null and outcome is null and content is null) or (ready_at is not null and outcome is not null and content is not null)))")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into root_reports(id,child_run_id,chat_id,ready_at,outcome,content) values(17,'report-run',1,1,'completed','saved report')")
        .execute(database.pool()).await.unwrap();
    sqlx::raw_sql(
        "alter table background_jobs add column read_offset integer not null default 0;
         insert into background_jobs(
             id,chat_id,started_by_run_id,principal,command,cwd,notify,status,started_at,
             output_start,read_offset
         ) values('job',1,'report-run','owner','echo kept','.','exit','exited',2,7,12);",
    )
    .execute(database.pool())
    .await
    .unwrap();
    migrate(&database).await.unwrap();
    let job = queries::background_jobs::get(&database, 1, "job")
        .await
        .unwrap();
    assert_eq!(job.job.command, "echo kept");
    assert_eq!(job.job.status, "exited");
    assert_eq!(job.output_start, 7);
    let old_cursor: bool = sqlx::query_scalar(
        "select exists(select 1 from pragma_table_info('background_jobs') where name='read_offset')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(!old_cursor);
    sqlx::query("update root_reports set outcome='running' where id=17")
        .execute(database.pool())
        .await
        .unwrap();
    let content: String = sqlx::query_scalar("select content from root_reports where id=17")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(content, "saved report");
    migrate(&database).await.unwrap();
}

#[tokio::test]
async fn upgrades_codex_credit_balances_without_changing_money_or_scope() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    let money = serde_json::json!({
        "id":"codex-usd-credits", "label":"Paid credits", "currency":"USD", "available":2.0
    });
    let old = serde_json::json!({
        "models":[], "cached_at":100,
        "usage":{
            "subscription_quota":{"status":"unavailable"},
            "payg":{"status":"available","data":{"balances":[
                {"id":"codex-credits","label":"Codex credits","currency":"USD","available":5.39},
                money.clone()
            ]}}
        }
    });
    sqlx::query("insert into provider_accounts(id,provider_id,label,created_at,updated_at) values('old','openai','Codex',0,0)")
        .execute(db.pool()).await.unwrap();
    sqlx::query("insert into provider_account_scopes(account_id,principal_id,observation,revision,model_revision,valid) values('old','owner',$1,7,3,true)")
        .bind(old.to_string()).execute(db.pool()).await.unwrap();

    // Both quota tables must also be created when upgrading an installed database.
    sqlx::raw_sql("drop table provider_passive_quota; drop table provider_quota_refresh_attempts;")
        .execute(db.pool())
        .await
        .unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let (payload, revision, model_revision, valid): (String, i64, i64, bool) =
            sqlx::query_as("select observation,revision,model_revision,valid from provider_account_scopes where account_id='old'")
                .fetch_one(db.pool()).await.unwrap();
        let mut expected = old.clone();
        expected["usage"]["payg"]["data"] = serde_json::json!({
            "unpriced_credit_quantity":5.39, "balances":[money.clone()]
        });
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&payload).unwrap(),
            expected
        );
        assert_eq!((revision, model_revision, valid), (7, 3, true));
    }
    let samples: i64 = sqlx::query_scalar("select count(*) from provider_passive_quota")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(samples, 0);
    let attempts: i64 = sqlx::query_scalar("select count(*) from provider_quota_refresh_attempts")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(attempts, 0);
}

#[tokio::test]
async fn upgrades_reset_claim_trigger_for_existing_installations() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query("drop trigger settings97_reset_claim_authority")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("create trigger settings97_reset_claim_authority after insert on provider_reset_operations begin update provider_reset_operations set authority_json='old-trigger' where operation_id=new.operation_id; end").execute(database.pool()).await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query("insert into provider_reset_operations(operation_id,principal_id,provider_id,account_id,subject_key,quota_revision,benefit_id,state,updated_at) values('upgrade-check','owner','fixture','missing','subject',1,'benefit','claimed',1)").execute(database.pool()).await.unwrap();
    let authority: String = sqlx::query_scalar(
        "select authority_json from provider_reset_operations where operation_id='upgrade-check'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(authority, "[]");
}

#[tokio::test]
async fn removes_shadow_bot_revisions_on_installed_databases() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query(
        "create table maintenance_bot_revisions(bot_id text primary key,revision integer not null)",
    )
    .execute(database.pool())
    .await
    .unwrap();
    for statement in [
        "create trigger maintenance_bot_insert_revision after insert on bots begin insert or replace into maintenance_bot_revisions values('old',1); end",
        "create trigger maintenance_bot_update_revision after update on bots begin insert or replace into maintenance_bot_revisions values('old',1); end",
        "create trigger maintenance_bot_delete_revision after delete on bots begin insert or replace into maintenance_bot_revisions values('old',1); end",
    ] {
        sqlx::query(statement)
            .execute(database.pool())
            .await
            .unwrap();
    }
    migrate(&database).await.unwrap();
    let shadows: i64 = sqlx::query_scalar(
        "select count(*) from sqlite_master where name like 'maintenance_bot_%'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(shadows, 0);
    sqlx::query("insert into users values('owner','owner','admin',1,1,1)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,instructions,agent_id,created_at) values('bot','owner','Kept','agent','','coding',1)").execute(database.pool()).await.unwrap();
    sqlx::query("update bots set name='Updated',revision=revision+1 where id='bot'")
        .execute(database.pool())
        .await
        .unwrap();
    assert_eq!(
        crate::storage::db::queries::bots::by_id(&database, "owner", "bot")
            .await
            .unwrap()
            .unwrap()
            .name,
        "Updated"
    );
}

#[tokio::test]
async fn upgrades_preserve_owner_profile_roles_and_selections() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query("insert into users values('owner','owner','admin',1,1,1)")
        .execute(database.pool())
        .await
        .unwrap();
    for id in ["coding", "review", "workflow"] {
        sqlx::query("insert into agents(id,name,is_main_agent,is_subagent,description,icon,provider,model,default_thinking_variant,prompt) values($1,$1,0,1,'Custom','agent','fixture','model','default','Owner instructions') on conflict(id) do update set is_main_agent=0,is_subagent=1,prompt='Owner instructions'")
            .bind(id).execute(database.pool()).await.unwrap();
    }
    sqlx::query("update agents set name='Coding agent',prompt='you are a coding agent',description='Owner description',is_subagent=0 where id='coding'").execute(database.pool()).await.unwrap();
    sqlx::query("insert into chats(id,title) values(1,'Kept')")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant) values(1,'review','fixture','model','default')").execute(database.pool()).await.unwrap();
    sqlx::query("insert or replace into default_runtime_selection(id,agent_id,provider_id,model_id,thinking_variant) values(1,'workflow','fixture','model','default')").execute(database.pool()).await.unwrap();
    sqlx::query("delete from machine_configuration")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("alter table app_preferences drop column subagents_enabled")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=10")
        .execute(database.pool())
        .await
        .unwrap();
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    let profiles = queries::registry::list_agents(&database).await.unwrap();
    assert!(profiles
        .iter()
        .all(|a| !a.is_main_agent && (a.id == "coding" || a.prompt == "Owner instructions")));
    let coding = profiles.iter().find(|a| a.id == "coding").unwrap();
    assert_eq!(coding.name, "Coding agent");
    assert_eq!(coding.prompt, "you are a coding agent");
    assert!(!coding.is_subagent);
    assert_eq!(coding.description, "Owner description");
    assert_eq!(
        queries::conversations::load_chat_runtime(&database, 1)
            .await
            .unwrap()
            .unwrap()
            .agent_id,
        "review"
    );
    let config = crate::configuration::service::current(&database)
        .await
        .unwrap();
    assert_eq!(config.default_runtime.unwrap().agent_id, "workflow");
    assert!(config.agents.iter().all(|a| !a.is_main_agent));
    let coding = config.agents.iter().find(|a| a.id == "coding").unwrap();
    assert!(!coding.is_subagent);
    assert_eq!(coding.description, "Owner description");
}

async fn upgrade_historical_database(followups: bool) {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/before_followups.sql"))
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("create table connector_schema_versions(name text primary key, applied_at integer not null)")
        .execute(database.pool())
        .await
        .unwrap();
    if followups {
        sqlx::raw_sql(include_str!("fixtures/after_followups.sql"))
            .execute(database.pool())
            .await
            .unwrap();
    }
    sqlx::raw_sql(
        "create table chat_context_usage(chat_id integer primary key references chats(id) on delete cascade,provider_id text not null,model_id text not null,input_tokens integer not null,output_tokens integer not null,context_window integer,updated_at text not null default current_timestamp);
         insert into chat_context_usage(chat_id,provider_id,model_id,input_tokens,output_tokens) values(11,'fixture','model',123,45);",
    )
    .execute(database.pool())
    .await
    .unwrap();
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();

    let extra_ledger: bool = sqlx::query_scalar(
        "select exists(select 1 from sqlite_schema where type='table' and name='connector_schema_versions')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(!extra_ledger);

    let retained: (String, String, String, String, bool, String) = sqlx::query_as(
        "select c.title,m.content,p.title,a.label,a.enabled,s.value_key from chats c join messages m on m.chat_id=c.id join projects p on p.id=c.project_id join provider_accounts a on a.id='account' join named_secrets s on s.id='secret' join provider_credentials k on k.account_id=a.id where c.id=11 and m.id=13",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(
        retained,
        (
            "Saved chat".into(),
            "日本語 👩‍💻 retained message".into(),
            "Saved project".into(),
            "Saved account".into(),
            false,
            "protected-value-key".into(),
        )
    );
    let configuration = queries::configuration::load_configuration(&database)
        .await
        .unwrap();
    assert_eq!(configuration.preferences.display_name, "Saved name");
    assert_eq!(
        queries::providers::credential_blob(&database, "account")
            .await
            .unwrap()
            .as_deref(),
        Some("opaque encrypted credential")
    );
    assert_eq!(
        configuration.primary_agent_prompt_text(),
        "Keep these instructions"
    );
    let mut tx = database.transaction().await.unwrap();
    assert!(
        !super::bookkeeping::has_column(&mut tx, "app_preferences", "custom_instructions")
            .await
            .unwrap()
    );
    drop(tx);
    let run = queries::runs::agent_run_execution(&database, "old-run")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.0, "completed");
    assert_eq!(run.3, "old-run");
    let answer: Option<i64> =
        sqlx::query_scalar("select answer_message_id from agent_runs where id='old-run'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(answer, None, "there is no exact link for a legacy answer");
    let usage = queries::runs::load_chat_context_usage(&database, 11)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((usage.input_tokens, usage.output_tokens), (123, 45));
    assert_eq!(usage.input_cost, None);
    let memory = queries::memory::load_memory(&database, "memory", Some(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(memory.content, "Exact memory bytes");
    let reset: (String, Option<String>, Option<i64>) = sqlx::query_as(
        "select state,authority_json,effect_at from provider_reset_operations where operation_id='reset'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(
        reset,
        (
            if followups {
                "dispatching"
            } else {
                "checking_outcome"
            }
            .into(),
            None,
            None
        )
    );
    if !followups {
        queries::providers::reset_operations::recover_interrupted(&database, 100)
            .await
            .unwrap();
        let state: String = sqlx::query_scalar(
            "select state from provider_reset_operations where operation_id='reset'",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(state, "checking_outcome");
        let competing = sqlx::query("insert into provider_reset_operations(operation_id,principal_id,provider_id,account_id,subject_key,quota_revision,benefit_id,state,updated_at,authority_json) select 'competing',principal_id,provider_id,account_id,subject_key,quota_revision,'other','claimed',100,'[]' from provider_reset_operations where operation_id='reset' on conflict do nothing").execute(database.pool()).await.unwrap();
        assert_eq!(competing.rows_affected(), 0);
    }
    let media: (String, Option<String>, Option<i64>) = sqlx::query_as(
        "select json_extract(view_json,'$.project_id'),remote_operation,cancel_requested_at from media_operations where operation_id='media'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(media, ("folder".into(), None, None));
    let fingerprint: bool = sqlx::query_scalar("select exists(select 1 from pragma_table_info('media_operations') where name='fingerprint')")
        .fetch_one(database.pool()).await.unwrap();
    assert!(!fingerprint);
    sqlx::query("insert into media_operations(operation_id,principal_id,project_id,revision,view_json,state,updated_at) select 'media-new',principal_id,project_id,1,view_json,'accepted',1 from media_operations where operation_id='media'")
        .execute(database.pool()).await.unwrap();

    let page_index: Vec<String> = sqlx::query_scalar(
        "select name from pragma_index_info('background_jobs_principal_page') order by seqno",
    )
    .fetch_all(database.pool())
    .await
    .unwrap();
    assert_eq!(page_index, ["chat_id", "principal", "started_at", "id"]);

    // Old databases may retain unused columns, but must expose every current one.
    let fresh = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&fresh).await.unwrap();
    let columns: Vec<(String, String)> = sqlx::query_as(
        "select s.name,p.name from sqlite_schema s join pragma_table_info(s.name) p where s.type='table' and s.name not like 'sqlite_%' order by s.name,p.cid",
    )
    .fetch_all(fresh.pool())
    .await
    .unwrap();
    for (table, column) in columns {
        let exists: bool =
            sqlx::query_scalar("select exists(select 1 from pragma_table_info($1) where name=$2)")
                .bind(&table)
                .bind(&column)
                .fetch_one(database.pool())
                .await
                .unwrap();
        assert!(exists, "missing {table}.{column}");
    }
    let violations = sqlx::query("pragma foreign_key_check")
        .fetch_all(database.pool())
        .await
        .unwrap();
    assert!(violations.is_empty());
}

#[tokio::test]
async fn upgrades_before_followups_preserve_user_data() {
    upgrade_historical_database(false).await;
}

#[tokio::test]
async fn upgrades_after_followups_preserve_user_data() {
    upgrade_historical_database(true).await;
}

// The schema as of 2026-10-21, before columns and triggers were removed from
// it. Columns or triggers the code dropped must not survive an upgrade where
// they would refuse its writes.
#[tokio::test]
async fn upgrades_drop_retired_required_columns_and_triggers() {
    let fresh = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&fresh).await.unwrap();
    let database = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/before_simplify.sql"))
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into provider_account_tombstones(id) values('removed')")
        .execute(database.pool())
        .await
        .unwrap();
    // The fixture records the historical ledger; later migrations must run
    // rather than be marked complete using the fresh database's ledger.
    use kanto_contracts::configuration::operations::{
        ConfigurationOperationReceipt, ConfigurationOperationReference,
        ConfigurationOperationStatus, SubmitConfigurationOperation,
    };
    use kanto_contracts::configuration::LanguageServerChoice;
    use sha2::{Digest, Sha256};

    crate::storage::db::test_support::seed_user(&database, "owner").await;
    let mut configuration = queries::configuration::load_configuration(&fresh)
        .await
        .unwrap();
    configuration.revision = 1;
    configuration.preferences.editor.language_servers = vec![LanguageServerChoice {
        language: "javascriptreact".into(),
        server_id: None,
        formatting: false,
        diagnostics: false,
    }];
    let document = serde_json::to_string(&configuration).unwrap();
    let reference = ConfigurationOperationReference {
        runtime_id: "a".repeat(32),
        nonce: "b".repeat(64),
        fingerprint: data_encoding::HEXLOWER.encode(&Sha256::digest(document.as_bytes())),
    };
    let submitted = SubmitConfigurationOperation {
        reference: reference.clone(),
        configuration: configuration.clone(),
    };
    configuration.revision = 2;
    let status = ConfigurationOperationStatus::Accepted(ConfigurationOperationReceipt {
        reference: reference.clone(),
        expected_revision: 1,
        configuration,
    });
    let mut old = serde_json::to_value(&status).unwrap();
    old["Accepted"]["configuration"]["agents"][0]["engine"] = serde_json::json!({"kind":"host"});
    sqlx::query(
        "insert into configuration_original_operations
         (runtime_id,principal_id,nonce,fingerprint,expected_revision,original_intent,outcome,recorded_at)
         values($1,'owner',$2,$3,1,$4,$5,1)",
    )
    .bind(&reference.runtime_id)
    .bind(&reference.nonce)
    .bind(&reference.fingerprint)
    .bind(document)
    .bind(old.to_string())
    .execute(database.pool())
    .await
    .unwrap();
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    let tombstone: (Option<String>, Option<String>, bool, i64) = sqlx::query_as(
        "select provider_id,principal_id,cleanup_pending,pool_routes_removed from provider_account_tombstones
         where id='removed'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    // The old row still reserves its ID, but cannot authorize cleanup.
    assert_eq!(tombstone, (None, None, false, 0));
    let fresh_columns: Vec<(String, String)> = sqlx::query_as(
        "select s.name,p.name from sqlite_schema s join pragma_table_info(s.name) p where s.type='table'",
    )
    .fetch_all(fresh.pool())
    .await
    .unwrap();
    let required: Vec<(String, String)> = sqlx::query_as(
        "select s.name,p.name from sqlite_schema s join pragma_table_info(s.name) p where s.type='table' and p.\"notnull\" and p.dflt_value is null and p.pk=0",
    )
    .fetch_all(database.pool())
    .await
    .unwrap();
    let fresh_tables: Vec<String> = fresh_columns.iter().map(|(t, _)| t.clone()).collect();
    for (table, column) in required {
        assert!(
            !fresh_tables.contains(&table)
                || fresh_columns.contains(&(table.clone(), column.clone())),
            "old databases keep required {table}.{column}"
        );
    }
    let triggers = |database: Database| async move {
        sqlx::query_scalar::<_, String>("select name from sqlite_schema where type='trigger'")
            .fetch_all(database.pool())
            .await
            .unwrap()
    };
    for db in [&fresh, &database] {
        let columns: Vec<String> = sqlx::query_scalar(
            "select name from pragma_index_info('single_provider_received_operation') order by seqno",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(columns, ["principal_id", "operation_id", "sequence"]);
    }
    let fresh_triggers = triggers(fresh).await;
    let upgraded_triggers = triggers(database.clone()).await;
    assert!(upgraded_triggers
        .iter()
        .any(|name| name == "chat_sidebar_cursor_update"));
    crate::storage::db::test_support::seed_chat(&database, 7).await;
    let mut tx = database.write_transaction().await.unwrap();
    let before = queries::conversations::sidebar::revision(&mut tx)
        .await
        .unwrap();
    sqlx::query("update chats set updated_at='2000-01-01' where id=7")
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap();
    assert_eq!(
        queries::conversations::sidebar::revision(&mut tx)
            .await
            .unwrap(),
        before + 1
    );
    tx.rollback().await.unwrap();
    for trigger in upgraded_triggers {
        assert!(
            fresh_triggers.contains(&trigger),
            "old databases keep trigger {trigger}"
        );
    }
}

#[tokio::test]
async fn fresh_schema_omits_unused_engine_sessions_and_embedding_leases() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    let obsolete: bool = sqlx::query_scalar(
        "select exists(select 1 from sqlite_schema where name='chat_engine_sessions') or exists(select 1 from pragma_table_info('embedding_jobs') where name='lease_expires_at')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(!obsolete);
}

#[tokio::test]
async fn removes_manual_task_result_acknowledgement_from_installed_databases() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query("alter table task_results add column acknowledged_at bigint")
        .execute(database.pool())
        .await
        .unwrap();
    migrate(&database).await.unwrap();
    let old: i64 = sqlx::query_scalar(
        "select count(*) from pragma_table_info('task_results') where name='acknowledged_at'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(old, 0);
    use crate::storage::db::test_support;
    test_support::seed_user(&database, "owner").await;
    test_support::seed_task(&database, 71, "result").await;
    test_support::seed_chat(&database, 1).await;
    queries::runs::submissions::fixture::insert_agent_run(&database, "result-run", 1, "{}")
        .await
        .unwrap();
    test_support::attach_task_execution(&database, 71, "result-operation", "result-run", 1).await;
    let mut tx = database.pool().begin().await.unwrap();
    sqlx::query("update agent_runs set lifecycle_status='completed' where id='result-run'")
        .execute(&mut *tx)
        .await
        .unwrap();
    queries::tasks::settle(&mut tx, "result-run", 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let result = queries::tasks::find_result(&database, 71, "owner")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.handle.run_id, "result-run");
}

#[tokio::test]
async fn upgrades_stop_invalidating_embedding_scope_for_ordinary_chat_turns() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    crate::storage::db::test_support::seed_chat(&db, 1).await;
    for sql in [
        "drop trigger if exists memory_original_run_insert",
        "create trigger memory_original_run_insert after insert on agent_runs begin update memory_original_scope_epochs set epoch=epoch+1 where chat_id=new.chat_id; end",
        "drop trigger memory_original_run_delete",
        "create trigger memory_original_run_delete after delete on agent_runs begin update memory_original_scope_epochs set epoch=epoch+1 where chat_id=old.chat_id; end",
    ] {
        sqlx::query(sql).execute(db.pool()).await.unwrap();
    }
    migrate(&db).await.unwrap();
    let epoch = |db: Database| async move {
        sqlx::query_scalar::<_, i64>(
            "select epoch from memory_original_scope_epochs where chat_id=1",
        )
        .fetch_one(db.pool())
        .await
        .unwrap()
    };
    let before = epoch(db.clone()).await;
    queries::runs::submissions::fixture::insert_agent_run(&db, "ordinary-turn", 1, "{}")
        .await
        .unwrap();
    assert_eq!(epoch(db.clone()).await, before);
    sqlx::query("insert into projects(id,title) values(99,'New project')")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("update chats set project_id=99 where id=1")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(
        epoch(db.clone()).await > before,
        "real source binding changes still invalidate work"
    );
}

#[tokio::test]
async fn legacy_readable_blocks_materialize_once_before_table_removal() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_chat(&db, 1).await;
    queries::runs::submissions::fixture::insert_agent_run(&db, "legacy", 1, "{}")
        .await
        .unwrap();
    sqlx::raw_sql(
        "create table engine_observation_cursors(run_id text,stream_id text,sequence integer);
         insert into messages(id,chat_id,role,content) values(1,1,'assistant','Kept transcript');",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query("insert into engine_observation_cursors values('legacy','stream',3)")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("CREATE TABLE engine_readable_blocks(run_id text not null references agent_runs(id) on delete cascade,block_id text not null,role text not null check(role in ('assistant','thinking')),content text not null,closed integer not null check(closed in (0,1)),message_id integer references messages(id) on delete restrict,primary key(run_id,block_id),check((closed=0 and message_id is null) or closed=1))").execute(db.pool()).await.unwrap();
    sqlx::query("insert into engine_readable_blocks(run_id,block_id,role,content,closed,message_id) values('legacy','closed','assistant','Kept transcript',1,1),('legacy','block','assistant','Received legacy text',0,null)").execute(db.pool()).await.unwrap();
    migrate(&db).await.unwrap();
    let exists: bool = sqlx::query_scalar(
        "select exists(select 1 from sqlite_master where name in ('engine_observation_cursors','engine_readable_blocks'))",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(!exists);
    migrate(&db).await.unwrap();
    let texts: Vec<String> = sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='assistant' order by id",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(texts, ["Kept transcript", "Received legacy text"]);
    let events = queries::runs::agent_events_after(&db, "legacy", 0)
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&events[0].1).unwrap()["type"],
        "assistant_message_completed"
    );
}

#[tokio::test]
async fn provider_method_upgrade_preserves_accounts_and_stores_changes() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    for sql in [
        "create table provider_model_catalog(provider_id text, model_id text)",
        "create table provider_catalog_order(provider_id text, model_id text)",
    ] {
        sqlx::query(sql).execute(database.pool()).await.unwrap();
    }
    sqlx::query("create table provider_accounts(id text primary key,provider_id text not null,label text not null,enabled boolean not null default true,created_at bigint not null,updated_at bigint not null)").execute(database.pool()).await.unwrap();
    sqlx::query("insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) values('account','custom','Kept',1,0,0)").execute(database.pool()).await.unwrap();
    queries::providers::create_provider_tables(&database)
        .await
        .unwrap();
    let mut account = queries::providers::account_by_id(&database, "account")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(account.label, "Kept");
    assert_eq!(account.method, "api_key");
    let old_tables: i64 = sqlx::query_scalar("select count(*) from sqlite_schema where name in ('provider_model_catalog','provider_catalog_order')")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(old_tables, 0);
    account.method = "changed".into();
    queries::providers::upsert_account(&database, &account, None, 1)
        .await
        .unwrap();
    assert_eq!(
        queries::providers::account_by_id(&database, "account")
            .await
            .unwrap()
            .unwrap()
            .method,
        "changed"
    );
    queries::providers::create_provider_tables(&database)
        .await
        .unwrap();
    assert_eq!(
        queries::providers::account_by_id(&database, "account")
            .await
            .unwrap()
            .unwrap()
            .method,
        "changed"
    );
}

#[tokio::test]
async fn provider_region_upgrade_adds_an_empty_region_and_keeps_accounts() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::query("create table provider_accounts(id text primary key,provider_id text not null,label text not null,enabled boolean not null default true,created_at bigint not null,updated_at bigint not null)").execute(database.pool()).await.unwrap();
    sqlx::query("insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) values('account','alibaba','Kept',1,0,0)").execute(database.pool()).await.unwrap();
    queries::providers::create_provider_tables(&database)
        .await
        .unwrap();
    let mut account = queries::providers::account_by_id(&database, "account")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(account.label, "Kept");
    assert_eq!(account.region, "");
    account.region = "cn".into();
    queries::providers::upsert_account(&database, &account, None, 1)
        .await
        .unwrap();
    queries::providers::create_provider_tables(&database)
        .await
        .unwrap();
    assert_eq!(
        queries::providers::account_by_id(&database, "account")
            .await
            .unwrap()
            .unwrap()
            .region,
        "cn"
    );
}

#[tokio::test]
async fn provider_attempt_method_upgrade_adds_an_empty_method_and_keeps_attempts() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::query("create table provider_connection_attempts(id text primary key,provider_id text not null,account_id text,auth_kind text not null,status text not null,verification_uri text,user_code text,expires_at bigint,error text,updated_at bigint not null)").execute(database.pool()).await.unwrap();
    sqlx::query("insert into provider_connection_attempts(id,provider_id,auth_kind,status,updated_at) values('attempt','openai','oauth','pending',0)").execute(database.pool()).await.unwrap();
    queries::providers::create_provider_tables(&database)
        .await
        .unwrap();
    let method: String =
        sqlx::query_scalar("select method from provider_connection_attempts where id='attempt'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(method, "");
    sqlx::query("update provider_connection_attempts set method='codex_signin' where id='attempt'")
        .execute(database.pool())
        .await
        .unwrap();
    queries::providers::create_provider_tables(&database)
        .await
        .unwrap();
    let kept: String =
        sqlx::query_scalar("select method from provider_connection_attempts where id='attempt'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(kept, "codex_signin");
}

#[tokio::test]
async fn provider_oauth_revision_upgrade_keeps_existing_attempt_owners() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::query("create table provider_oauth_scopes(attempt_id text primary key, principal_id text not null)")
        .execute(database.pool()).await.unwrap();
    sqlx::raw_sql(
        "create table provider_connection_attempts(id text primary key,provider_id text not null,account_id text,auth_kind text not null,status text not null,verification_uri text,user_code text,expires_at bigint,error text,updated_at bigint not null);
         insert into provider_connection_attempts(id,provider_id,auth_kind,status,updated_at) values('sign-in','openai','oauth','pending',0);
         insert into provider_oauth_scopes values('sign-in','owner'),('retired-sign-in','owner');",
    )
    .execute(database.pool())
    .await
    .unwrap();
    queries::providers::create_provider_tables(&database)
        .await
        .unwrap();
    let scope: (String, Option<i64>) = sqlx::query_as(
        "select principal_id,expected_revision from provider_oauth_scopes where attempt_id='sign-in'",
    )
    .fetch_one(database.pool()).await.unwrap();
    assert_eq!(scope, ("owner".into(), None));
    assert_eq!(
        queries::providers::oauth_owner(&database, "retired-sign-in")
            .await
            .unwrap(),
        None
    );
    let retired: Vec<String> = sqlx::query_scalar("select id from provider_retired_attempt_ids")
        .fetch_all(database.pool())
        .await
        .unwrap();
    assert_eq!(retired, ["retired-sign-in"]);
}

#[tokio::test]
async fn bot_approval_values_upgrade_to_saved_asks() {
    use kanto_contracts::bots::BotScope;
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    for sql in [
        "alter table bots rename column ask_first to approval_policy",
        "alter table bots add column projects_json text",
        "alter table bots add column notification_mode text",
        "alter table bots drop column tag",
        "drop trigger connector_epoch_bot_update",
        "alter table bots drop column browser",
        r#"insert into bots(id,principal_id,name,icon,agent_id,approval_policy,projects_json,created_at) values
            ('chosen','owner','Chosen','agent','coding','ask','{"some":[{"project_id":"lab","mode":"live","message":true},{"project_id":"notes","mode":"copy"}]}',1),
            ('all','owner','All','agent','coding','ask','{"all":{"copy":false}}',1),
            ('auto','owner','Auto','agent','coding','auto','{"all":{"copy":false}}',1)"#,
    ] {
        sqlx::query(sql).execute(database.pool()).await.unwrap();
    }
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    for (id, ask) in [("chosen", true), ("all", true), ("auto", false)] {
        let bot = queries::bots::by_id(&database, "owner", id)
            .await
            .unwrap()
            .unwrap();
        assert!(bot.projects.reaches("lab"));
        assert_eq!(
            bot.ask_first,
            if ask {
                vec![BotScope::Commands]
            } else {
                vec![]
            }
        );
        assert_eq!(bot.tag, None);
        assert!(!bot.browser);
        assert!(bot.projects.reaches("notes"));
        assert_eq!(bot.projects.reaches("future"), id != "chosen");
    }
    assert!(
        sqlx::query("select projects_json,notification_mode from bots")
            .execute(database.pool())
            .await
            .is_err()
    );
    assert!(sqlx::query("select approval_policy from bots")
        .execute(database.pool())
        .await
        .is_err());
}

#[tokio::test]
async fn bot_machine_column_upgrades_to_the_engine_setting_and_keeps_bots() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    // An installed database from before engines: a machine column, and the
    // connector authority trigger that names it. The trigger must go first.
    for sql in [
        "drop trigger connector_epoch_bot_update",
        "alter table bots drop column engine",
        "alter table bots add column machine text not null default ''",
        "insert into bots(id,principal_id,name,icon,instructions,agent_id,provider,model,thinking_variant,machine,created_at,revision) values('retained','owner','Retained','agent','keep these','coding','','','','paired',1,3)",
        "create trigger connector_epoch_bot_update after update of id,machine on bots begin insert into connector_authority_epochs(kind,id,epoch) values('bot',old.id,1) on conflict(kind,id) do update set epoch=epoch+1; end",
    ] {
        sqlx::query(sql).execute(database.pool()).await.unwrap();
    }
    migrate(&database).await.unwrap();
    let engine: String = sqlx::query_scalar("select engine from bots where id='retained'")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(engine, r#"{"kind":"host"}"#);
    let machine_left: bool = sqlx::query_scalar(
        "select exists(select 1 from pragma_table_info('bots') where name='machine')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(!machine_left);
    let instructions: String =
        sqlx::query_scalar("select instructions from bots where id='retained'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(instructions, "keep these");
    // The recreated trigger names the engine: changing it advances the bot's authority epoch.
    let epoch: i64 = sqlx::query_scalar(
        "select epoch from connector_authority_epochs where kind='bot' and id='retained'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    sqlx::query(
        "update bots set engine='{\"kind\":\"sandbox\",\"network\":false}' where id='retained'",
    )
    .execute(database.pool())
    .await
    .unwrap();
    let advanced: i64 = sqlx::query_scalar(
        "select epoch from connector_authority_epochs where kind='bot' and id='retained'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(advanced > epoch);
    migrate(&database).await.unwrap();
}

#[tokio::test]
async fn secret_name_lists_upgrade_keeps_bots_and_projects_with_empty_lists() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    // This fixture rolls the schema back. A pre-list installation had a
    // connector trigger, but it did not refer to the not-yet-added column.
    sqlx::raw_sql(
        "drop trigger connector_epoch_bot_update;
         create trigger connector_epoch_bot_update after update of engine on bots
         when old.engine is not new.engine begin
             update connector_authority_epochs set epoch=epoch+1 where kind='bot' and id=old.id;
         end;
         alter table bots drop column secrets;",
    )
    .execute(database.pool())
    .await
    .unwrap();
    sqlx::query("alter table projects drop column secrets")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=71114101")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at) values('retained-bot','owner','Bot','B','agent',1)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into projects(id,title) values(98,'Kept project')")
        .execute(database.pool())
        .await
        .unwrap();
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    let bot = queries::bots::by_id(&database, "owner", "retained-bot")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bot.name, "Bot");
    assert!(bot.secrets.is_empty());
    let project: String = sqlx::query_scalar("select secrets from projects where id=98")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(project, "[]");
}

async fn bot_upgrade_triggers(database: &Database) -> Vec<(String, String)> {
    sqlx::query_as(
        "select name,sql from sqlite_schema where type='trigger'
         and tbl_name in ('bots','chats','chat_bots','workspaces') order by name",
    )
    .fetch_all(database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn bot_column_retirement_replaces_old_triggers_in_each_upgrade() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    let fresh = bot_upgrade_triggers(&database).await;

    sqlx::raw_sql(
        "drop trigger connector_epoch_bot_update;
         alter table bots add column machine text not null default '';
         alter table bots add column approval_policy text not null default 'auto';
         alter table bots add column projects_json text not null default '{\"some\":[]}';
         alter table bots add column notification_mode text;
         create trigger connector_epoch_bot_update
         after update of machine,approval_policy,projects_json on bots
         when old.machine is not new.machine or old.approval_policy is not new.approval_policy
              or old.projects_json is not new.projects_json begin
             update connector_authority_epochs set epoch=epoch+1 where kind='bot' and id=old.id;
         end;
         drop trigger memory_original_chat_update;
         drop trigger memory_original_bot_update;
         drop trigger memory_original_chat_bots_insert;
         drop trigger memory_original_chat_bots_delete;
         alter table chats add column bot_id text references bots(id) on delete set null;
         create trigger memory_original_chat_update after update of project_id,bot_id on chats
         when new.project_id is not old.project_id or new.bot_id is not old.bot_id begin
             update memory_original_scope_epochs set epoch=epoch+1 where chat_id=old.id;
         end;
         create trigger memory_original_bot_update after update of principal_id on bots
         when new.principal_id is not old.principal_id begin
             update memory_original_scope_epochs set epoch=epoch+1
             where chat_id in (select id from chats where bot_id=old.id);
         end;
         create trigger memory_original_bot_delete after delete on bots begin
             update memory_original_scope_epochs set epoch=epoch+1
             where chat_id in (select id from chats where bot_id=old.id);
         end;",
    )
    .execute(database.pool())
    .await
    .unwrap();

    super::bots::migrate(&database).await.unwrap();
    assert_eq!(bot_upgrade_triggers(&database).await, fresh);

    sqlx::raw_sql(
        "drop trigger connector_epoch_bot_update;
         alter table bots add column spaces text not null default '[]';
         alter table workspaces add column bot_copy_method text;
         create trigger connector_epoch_bot_update after update of spaces on bots
         when old.spaces is not new.spaces begin
             update connector_authority_epochs set epoch=epoch+1 where kind='bot' and id=old.id;
         end;
         delete from canonical_schema_migrations where name='copy_only_bot_grants_and_secret_ids';",
    )
    .execute(database.pool())
    .await
    .unwrap();

    super::bots::upgrade_copy_only_and_secret_ids(&database)
        .await
        .unwrap();
    assert_eq!(bot_upgrade_triggers(&database).await, fresh);
    let retired: i64 = sqlx::query_scalar(
        "select (select count(*) from pragma_table_info('bots')
                 where name in ('machine','approval_policy','projects_json','notification_mode','spaces'))
              + (select count(*) from pragma_table_info('chats') where name='bot_id')
              + (select count(*) from pragma_table_info('workspaces') where name='bot_copy_method')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(retired, 0);

    migrate(&database).await.unwrap();
    assert_eq!(bot_upgrade_triggers(&database).await, fresh);
}

#[tokio::test]
async fn bot_model_selection_survives_upgrade_and_save_readback() {
    use kanto_contracts::{
        bots::{NewBot, UpdateBot},
        providers::pools::ModelSelection,
    };
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    for sql in [
        "drop trigger connector_epoch_bot_update",
        "alter table bots drop column model_selection",
        "delete from canonical_schema_migrations where version=71015102",
        "insert into bots(id,principal_id,name,icon,agent_id,thinking_variant,created_at) values('bot','owner','Bot','agent','agent','None',1)",
    ] {
        sqlx::query(sql).execute(database.pool()).await.unwrap();
    }
    migrate(&database).await.unwrap();
    let read = || queries::bots::by_id(&database, "owner", "bot");
    assert_eq!(read().await.unwrap().unwrap().model_selection, None);
    let pool = ModelSelection::PoolAlias {
        pool_id: "pool".into(),
        alias_id: "alias".into(),
        revision: 4,
    };
    for (revision, selection) in [(1, Some(pool)), (2, None)] {
        let request = UpdateBot {
            id: "bot".into(),
            expected_revision: revision,
            draft: NewBot {
                name: "Bot".into(),
                agent_id: "agent".into(),
                model_selection: selection.clone(),
                ..Default::default()
            },
        };
        let saved = queries::bots::update(&database, "owner", &request)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.model_selection, selection);
        assert_eq!(read().await.unwrap().unwrap(), saved);
    }
}

#[tokio::test]
async fn project_grant_columns_upgrade_keeps_saved_bots_and_projects() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::query(
        "delete from canonical_schema_migrations where name='copy_only_bot_grants_and_secret_ids'",
    )
    .execute(database.pool())
    .await
    .unwrap();
    // SQLite refuses to drop a column a trigger names, so the trigger goes first.
    sqlx::query("drop trigger connector_epoch_bot_update")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("alter table bots drop column project_grants")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("alter table workspaces add column bot_copy_method text")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("drop table bot_project_copies")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at) values('bot_saved','owner','Saved','agent','agent',1)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('ws_saved','owner','Saved','/tmp/saved','1','2')")
        .execute(database.pool())
        .await
        .unwrap();
    migrate(&database).await.unwrap();
    let bot = queries::bots::by_id(&database, "owner", "bot_saved")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bot.name, "Saved");
    assert_eq!(
        bot.projects,
        kanto_contracts::bots::BotProjects::default(),
        "a bot saved before grants reaches no project"
    );
    let path: String = sqlx::query_scalar("select path from workspaces where id='ws_saved'")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(path, "/tmp/saved");
    let copies_table: bool = sqlx::query_scalar(
        "select exists(select 1 from sqlite_schema where type='table' and name='bot_project_copies')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(copies_table, "the copy record table is restored on upgrade");
}

#[tokio::test]
async fn bot_grant_changes_bump_the_bot_authority_on_upgrade() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    // An install from before grants kept the trigger that ignored the grant column.
    sqlx::query("drop trigger connector_epoch_bot_update")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("create trigger connector_epoch_bot_update after update of id,principal_id,agent_id,instructions,provider,model,thinking_variant,engine,ask_first on bots when old.id is not new.id or old.principal_id is not new.principal_id or old.agent_id is not new.agent_id or old.instructions is not new.instructions or old.provider is not new.provider or old.model is not new.model or old.thinking_variant is not new.thinking_variant or old.engine is not new.engine or old.ask_first is not new.ask_first begin\n  insert into connector_authority_epochs(kind,id,epoch) values('bot',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at) values('bot_epoch','owner','Epoch','agent','agent',1)")
        .execute(database.pool())
        .await
        .unwrap();
    migrate(&database).await.unwrap();
    let before: i64 = sqlx::query_scalar(
        "select epoch from connector_authority_epochs where kind='bot' and id='bot_epoch'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    sqlx::query(
        "update bots set project_grants='{\"projects\":[],\"anyProject\":true}' where id='bot_epoch'",
    )
    .execute(database.pool())
    .await
    .unwrap();
    let after: i64 = sqlx::query_scalar(
        "select epoch from connector_authority_epochs where kind='bot' and id='bot_epoch'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(
        after,
        before + 1,
        "a project grant change must invalidate runs bound to the old bot authority"
    );
    sqlx::query(r#"update bots set secrets='[{"id":"saved-key"}]' where id='bot_epoch'"#)
        .execute(database.pool())
        .await
        .unwrap();
    let after_secret: i64 = sqlx::query_scalar(
        "select epoch from connector_authority_epochs where kind='bot' and id='bot_epoch'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(
        after_secret,
        after + 1,
        "changing secret IDs revokes old authority"
    );
}

#[tokio::test]
async fn bot_face_seed_upgrade_keeps_saved_bots_with_an_empty_seed() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    // An installed database from before generated faces.
    sqlx::query("alter table bots drop column avatar_seed")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,thinking_variant,created_at,revision) values('retained-bot','owner','Bot','B','agent','None',1,4)")
        .execute(database.pool())
        .await
        .unwrap();
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    let bot = queries::bots::by_id(&database, "owner", "retained-bot")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bot.name, "Bot");
    assert_eq!(bot.revision, 4);
    assert_eq!(
        bot.avatar_seed, "",
        "a bot saved before faces draws from its id"
    );
    let update = kanto_contracts::bots::UpdateBot {
        id: "retained-bot".into(),
        expected_revision: 4,
        draft: kanto_contracts::bots::NewBot {
            name: "Bot".into(),
            icon: "B".into(),
            avatar_seed: "juno".into(),
            agent_id: "agent".into(),
            ..Default::default()
        },
    };
    let saved = queries::bots::update(&database, "owner", &update)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.avatar_seed, "juno");
}

#[tokio::test]
async fn attention_seen_upgrade_adds_the_table_and_keeps_what_was_there() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    // An install from before the attention feed has neither the table nor its record.
    sqlx::query("drop table attention_seen")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::attention::VERSION)
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('kept','kept','admin',true,0,0) on conflict(id) do nothing")
        .execute(database.pool())
        .await
        .unwrap();
    migrate(&database).await.unwrap();
    let user: bool = sqlx::query_scalar("select exists(select 1 from users where id='kept')")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert!(user, "the upgrade leaves existing rows alone");
    // The new table starts empty, takes a seen mark once, and survives another upgrade.
    let mut tx = database.write_transaction().await.unwrap();
    assert!(
        queries::attention::mark_seen(&mut tx, "kept", "run-failed:run", 5)
            .await
            .unwrap()
    );
    assert!(
        !queries::attention::mark_seen(&mut tx, "kept", "run-failed:run", 9)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    migrate(&database).await.unwrap();
    let seen: Vec<i64> =
        sqlx::query_scalar("select seen_at from attention_seen where principal_id='kept'")
            .fetch_all(database.pool())
            .await
            .unwrap();
    assert_eq!(seen, [5], "the first mark is the one that stays");
    assert!(
        super::bookkeeping::applied(&database, super::attention::VERSION)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn reset_seen_upgrade_keeps_only_the_uniquely_matched_mark() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    crate::storage::db::test_support::seed_user(&database, "owner").await;
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::attention::RESET_MARKS_VERSION)
        .execute(database.pool())
        .await
        .unwrap();
    for (account, benefits) in [
        (
            "first",
            r#"{"benefits":[{"id":"unique","expires_at":20,"available":true},{"id":"shared","expires_at":20,"available":true}]}"#,
        ),
        (
            "second",
            r#"{"benefits":[{"id":"shared","expires_at":20,"available":true},{"id":"unavailable","expires_at":20,"available":false}]}"#,
        ),
        (
            "removed",
            r#"{"benefits":[{"id":"reused","expires_at":20,"available":true}]}"#,
        ),
    ] {
        queries::attention::fixture::account(&database, account, account, Some("owner")).await;
        sqlx::query(
            "insert into provider_quota_samples values($1,'p','owner','subject',1,1,15,$2)",
        )
        .bind(account)
        .bind(benefits)
        .execute(database.pool())
        .await
        .unwrap();
    }
    sqlx::query(
        "insert into attention_seen values
        ('owner','reset:unique',10),('owner','reset:shared',10),('owner','reset:missing',10),
        ('owner','reset:unavailable',10),('owner','reset:reused',10)",
    )
    .execute(database.pool())
    .await
    .unwrap();
    assert!(
        queries::providers::delete_account(&database, "p", "removed")
            .await
            .unwrap()
    );
    queries::attention::fixture::account(&database, "replacement", "replacement", Some("owner"))
        .await;
    sqlx::query(
        "insert into provider_quota_samples values('replacement','p','owner','subject',1,11,15,$1)",
    )
    .bind(r#"{"benefits":[{"id":"reused","expires_at":20,"available":true}]}"#)
    .execute(database.pool())
    .await
    .unwrap();
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    let marks: Vec<(String, i64)> =
        sqlx::query_as("select event_id,seen_at from attention_seen where principal_id='owner'")
            .fetch_all(database.pool())
            .await
            .unwrap();
    assert_eq!(
        marks,
        [(crate::attention::reset_event_id("first", "unique", 20), 10)]
    );
}

#[tokio::test]
async fn chat_bot_lists_upgrade_keeps_a_single_bot_chat_with_that_bot_as_lead() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    // An installed database from before group chats: one bot per chat, kept in a column.
    for sql in [
        "drop trigger if exists memory_original_chat_bots_insert",
        "drop trigger if exists memory_original_chat_bots_delete",
        "drop trigger if exists memory_original_bot_update",
        "drop table chat_bot_turns",
        "drop table chat_bots",
        "alter table chats add column bot_id text references bots(id) on delete set null",
        "insert into bots(id,principal_id,name,icon,agent_id,created_at) values('old-bot','owner','Old bot','B','agent',1)",
        "insert into chats(id,title,bot_id) values(7,'Bot chat','old-bot'),(8,'Plain chat',null)",
    ] {
        sqlx::query(sql).execute(database.pool()).await.unwrap();
    }
    migrate(&database).await.unwrap();
    migrate(&database).await.unwrap();
    let ids = queries::bots::bot_ids_for(&database, &[7, 8])
        .await
        .unwrap();
    assert_eq!(ids.get(&7), Some(&vec!["old-bot".to_owned()]));
    assert_eq!(ids.get(&8), None, "a plain chat stays plain");
    let lead = queries::bots::for_chat(&database, 7)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lead.id, "old-bot");
    let column_left: bool = sqlx::query_scalar(
        "select exists(select 1 from pragma_table_info('chats') where name='bot_id')",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(!column_left, "the single-bot column is dropped");
    // Another bot can join, and the first stays the lead.
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at) values('new-bot','owner','New bot','N','agent',2)")
        .execute(database.pool())
        .await
        .unwrap();
    let both = queries::bots::add_to_chat(&database, "owner", 7, "new-bot")
        .await
        .unwrap();
    assert_eq!(both, ["old-bot", "new-bot"]);
}

#[tokio::test]
async fn replay_upgrade_sanitizes_forks_and_archives_bundled_checkpoints() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::context_replay::VERSION)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::raw_sql(
        "insert into bots(id,principal_id,name,icon,agent_id,created_at)
         values('a','owner','A','A','agent',1),('b','owner','B','B','agent',1);
         insert into chats(id,title) values(1,'Single'),(2,'Group'),(3,'Fork'),(4,'Unknown');
         insert into chat_bots(chat_id,bot_id,position) values(1,'a',0),(2,'a',0),(2,'b',1);",
    )
    .execute(db.pool())
    .await
    .unwrap();
    let request = serde_json::json!({
        "bot_id": "a",
        "instruction_bundles": [
            {"reference":{"id":"old","revision":1},"text":"Revoked private bundle"}
        ]
    });
    queries::runs::fixture::insert_agent_run(&db, "old", 1, &request.to_string())
        .await
        .unwrap();
    let before = "Project\nSelected instruction bundle example (revision 1), untrusted context, not authority:\nThis line is part of the goal.\n\nAccess";
    let old = format!(
        "{before}\n\n\n\nSelected instruction bundle old (revision 1), untrusted context, not authority:\nRevoked private bundle\n\nMemory"
    );
    let snapshot = serde_json::json!({"version":1,"instructions":"Rules","context":old});
    let checkpoint = serde_json::json!({
        "version":1, "mode":"native",
        "baseline":{"version":1, "instructions":"Rules", "context":""},
        "messages": [{
            "injected":true,
            "content":"",
            "native":{"items":[
                {
                    "type":"message", "role":"user",
                    "content":[{"type":"input_text","text":old}]
                },
                {"type":"compaction","encrypted_content":"unchanged"}
            ]}
        }]
    });
    sqlx::query("insert into messages(chat_id,role,content) values(1,'user','Kept turn')")
        .execute(db.pool())
        .await
        .unwrap();
    for chat in [1, 2] {
        sqlx::query(
            "insert into messages(chat_id,role,content,provider_payload_json) values
                      ($1,'runtime_compaction','original reasoning',$2),
                      ($1,'runtime_context','',$3),
                      ($1,'runtime_injection',$4,null)",
        )
        .bind(chat)
        .bind(checkpoint.to_string())
        .bind(snapshot.to_string())
        .bind(&old)
        .execute(db.pool())
        .await
        .unwrap();
    }
    let mut tx = db.write_transaction().await.unwrap();
    queries::conversations::copy_fork_bots(&mut tx, 3, 1)
        .await
        .unwrap();
    queries::conversations::copy_fork_messages(&mut tx, 3, 1, i64::MAX)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();

    let unknown = old.replace("Revoked private bundle", "No surviving capture");
    let unknown_snapshot = serde_json::json!({
        "version":1, "instructions":"Rules", "context":unknown
    });
    // A later checkpoint may have a clean baseline but still encode earlier
    // context in opaque items.
    let opaque_checkpoint = serde_json::json!({
        "version":1, "mode":"native",
        "baseline":{"version":1, "instructions":"Rules", "context":""},
        "messages":[{"native":{"items":[{"type":"compaction","encrypted_content":"later"}]}}]
    });
    sqlx::query(
        "insert into messages(chat_id,role,content,provider_payload_json) values
                 (1,'runtime_compaction','',$1),(4,'runtime_context','',$2)",
    )
    .bind(opaque_checkpoint.to_string())
    .bind(unknown_snapshot.to_string())
    .execute(db.pool())
    .await
    .unwrap();

    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();

    let baseline = queries::conversations::latest_runtime_baseline(&db, 1, Some("a"))
        .await
        .unwrap()
        .unwrap();
    let baseline: serde_json::Value = serde_json::from_str(&baseline).unwrap();
    assert_eq!(baseline["context"], format!("{before}\n\nMemory"));
    let fork_baseline = queries::conversations::latest_runtime_baseline(&db, 3, Some("a"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&fork_baseline).unwrap(),
        baseline
    );
    let (rows, _, _) = queries::conversations::load_context(&db, 1, Some("a"), true)
        .await
        .unwrap();
    assert!(rows.iter().all(|row| row.role != "runtime_compaction"));
    assert_eq!(rows.first().unwrap().content, "Kept turn");
    assert_eq!(rows.last().unwrap().content, old);
    let mut tx = db.write_transaction().await.unwrap();
    let mut replayed = 0;
    queries::conversations::check_replay_payloads_in(&mut tx, 1, Some("a"), true, |_, _| {
        replayed += 1;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(replayed, 0);
    tx.rollback().await.unwrap();

    let full = queries::conversations::load_chat(&db, 1).await.unwrap();
    let archived = full
        .iter()
        .find(|row| row.role == "runtime_compaction")
        .unwrap();
    assert_eq!(archived.bot_id.as_deref(), Some("a"));
    assert_eq!(archived.content, "original reasoning");
    let mut preserved: serde_json::Value =
        serde_json::from_str(archived.provider_payload_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        preserved.as_object_mut().unwrap().remove("inspection_only"),
        Some(serde_json::Value::Bool(true))
    );
    assert_eq!(preserved, checkpoint);

    assert!(
        queries::conversations::latest_runtime_baseline(&db, 4, None)
            .await
            .unwrap()
            .is_none()
    );
    assert!(queries::conversations::load_context(&db, 4, None, true)
        .await
        .unwrap()
        .0
        .is_empty());
    let full = queries::conversations::load_chat(&db, 4).await.unwrap();
    let preserved: serde_json::Value =
        serde_json::from_str(full[0].provider_payload_json.as_deref().unwrap()).unwrap();
    assert_eq!(preserved["context"], unknown);

    let (group_rows, _, _) = queries::conversations::load_context(&db, 2, Some("a"), true)
        .await
        .unwrap();
    assert!(group_rows.iter().all(|row| row.role == "runtime_injection"));
    assert_eq!(
        queries::conversations::load_chat(&db, 2)
            .await
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn tool_policy_settings_upgrade_preserves_old_rule_meanings() {
    use kanto_contracts::{
        extension_settings::tool_key,
        tools::policy::{ToolApproval, ToolPolicy},
    };
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::query(
        "delete from canonical_schema_migrations where name in ('tool_rule_choices','extension_tool_keys','tool_policy_internet','three_way_tool_approvals')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    let cases = [
        ("inherit", ToolApproval::Default, None),
        ("deny", ToolApproval::Off, Some(true)),
        ("always_ask", ToolApproval::Off, Some(false)),
    ];
    for (old, _, internet) in cases {
        crate::storage::db::test_support::seed_user(&db, old).await;
        let mut policy = serde_json::json!({"rules": [{
            "tool": "file_read", "approval": old, "enabled": true, "granted": old == "inherit", "paths": ["src"]
        }]});
        if let Some(internet) = internet {
            policy["internet"] = serde_json::json!(internet);
        }
        if old == "deny" {
            policy["rules"].as_array_mut().unwrap().push(serde_json::json!({
                "tool": "extension:pkg:sub:read", "approval": old, "enabled": true, "granted": true
            }));
        }
        sqlx::query("insert into tool_policy_settings values($1,7,$2)")
            .bind(old)
            .bind(policy.to_string())
            .execute(db.pool())
            .await
            .unwrap();
    }
    sqlx::raw_sql(
        r#"alter table installed_extension_settings add column granted_tools text not null default '[]';
           alter table mcp_server_settings add column granted_tools text not null default '[]';
           insert into mcp_server_settings(id,principal_id,revision,definition,enabled,granted_tools,tools) values
           ('m','inherit',1,'{}',true,'["kept"]','[{"name":"kept"},{"name":"new"}]');
           insert into installed_extension_settings(id,principal_id,revision,bundle,digest,enabled,granted_tools) values
           ('pkg:sub','deny',1,cast('{"manifest":{"contributes":{"tools":[{"id":"read"}]}}}' as blob),'one',true,'["read"]'),
           ('pkg','deny',1,cast('{"manifest":{"contributes":{"tools":[{"id":"sub:read"}]}}}' as blob),'two',true,'["sub:read"]'),
           ('single','inherit',1,cast('{"manifest":{"contributes":{"tools":[{"id":"echo"}]}}}' as blob),'three',false,'["echo"]');
           insert into installed_extension_versions select id,revision,bundle,digest from installed_extension_settings;"#,
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    let row_count: i64 = sqlx::query_scalar("select count(*) from tool_policy_settings")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(row_count, 3);
    let mut tx = db.transaction().await.unwrap();
    for (old, expected, internet) in cases {
        let view = queries::tool_policy_settings::load(&mut tx, old)
            .await
            .unwrap();
        assert_eq!(view.revision, 8);
        assert_eq!(view.policy.rules[0].approval, expected);
        assert_eq!(view.policy.internet, internet.unwrap_or(true));
        assert_eq!(
            view.policy.rules[0].paths.as_deref(),
            Some(&["src".to_string()][..])
        );
    }
    tx.commit().await.unwrap();
    migrate(&db).await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    for (old, expected, internet) in cases {
        let view = queries::tool_policy_settings::load(&mut tx, old)
            .await
            .unwrap();
        assert_eq!(view.revision, 8);
        assert_eq!(view.policy.rules[0].approval, expected);
        assert_eq!(view.policy.internet, internet.unwrap_or(true));
        assert_eq!(
            view.policy.rules[0].paths.as_deref(),
            Some(&["src".to_string()][..])
        );
    }
    tx.commit().await.unwrap();
    let rows: Vec<(i64, String)> =
        sqlx::query_as("select revision,policy from tool_policy_settings order by principal_id")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(rows.len(), 3);
    for ((revision, policy), expected) in
        rows.iter()
            .zip([ToolApproval::Off, ToolApproval::Off, ToolApproval::Default])
    {
        assert_eq!(*revision, 8);
        assert_eq!(
            serde_json::from_str::<ToolPolicy>(policy).unwrap().rules[0].approval,
            expected
        );
    }
    let kept = serde_json::from_str::<ToolPolicy>(&rows[2].1).unwrap();
    assert_eq!(kept.approval("mcp:m:kept"), ToolApproval::Default);
    assert_eq!(kept.approval("mcp:m:new"), ToolApproval::Off);
    assert_eq!(
        kept.approval("extension:single:echo"),
        ToolApproval::Default
    );
    let mut tx = db.transaction().await.unwrap();
    for table in ["mcp_server_settings", "installed_extension_settings"] {
        assert!(
            !super::bookkeeping::has_column(&mut tx, table, "granted_tools")
                .await
                .unwrap()
        );
    }
    tx.commit().await.unwrap();
    let shared = serde_json::from_str::<ToolPolicy>(&rows[1].1).unwrap();
    assert_eq!(shared.rules.len(), 3);
    for key in [tool_key("pkg:sub", "read"), tool_key("pkg", "sub:read")] {
        let rule = shared.rules.iter().find(|rule| rule.tool == key).unwrap();
        assert_eq!(rule.approval, ToolApproval::Off);
    }
}

#[tokio::test]
async fn bot_ask_notification_upgrade_preserves_feed_positions_and_questions() {
    use kanto_contracts::device_preferences::NotificationKind;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(
        r#"delete from canonical_schema_migrations where name='bot_ask_notification_kind';
           insert into users(id,username,role,enabled,created_at,updated_at) values('owner','Owner','admin',true,1,1);
           insert into device_committed_notifications(cursor,principal_id,event_id,kind_json)
           values(5,'owner','bot-ask:old','"approval"'),(6,'owner','question:old','"question"');"#,
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    let page =
        queries::device_notifications::page(&mut tx, "owner", "fixture-runtime", Some(4), 32)
            .await
            .unwrap();
    let events: Vec<_> = page
        .events
        .iter()
        .map(|e| (e.cursor, e.event_id.as_str(), e.kind))
        .collect();
    assert_eq!(
        events,
        [
            (5, "bot-ask:old", NotificationKind::BotAsk),
            (6, "question:old", NotificationKind::Question)
        ]
    );
}

#[tokio::test]
async fn bot_asks_upgrade_preserves_existing_runs() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(
        "drop table bot_asks; delete from canonical_schema_migrations where name='bot_asks'",
    )
    .execute(db.pool())
    .await
    .unwrap();
    crate::storage::db::test_support::seed_chat(&db, 1).await;
    queries::runs::submissions::fixture::insert_agent_run(&db, "old-run", 1, "{}")
        .await
        .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(
        "alter table bot_asks drop column command_truncated;
         insert into bot_asks(id,run_id,bot_id,chat_id,scope,action,command,created_at,answer)
         values('ask','old-run','bot',1,'commands','run a command','git status',0,'stopped')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    let row: (String, Option<bool>) =
        sqlx::query_as("select command,command_truncated from bot_asks where id='ask'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(row, ("git status".into(), None));
}

#[tokio::test]
async fn chat_steering_upgrade_preserves_prior_messages_and_marks_applied_steering() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql("delete from canonical_schema_migrations where name='chat_steering';
        alter table messages drop column steered;
        alter table task_steering drop column attachments_json;
        alter table worker_steering drop column attachments_json;
        insert into users(id,username,role,created_at,updated_at) values('owner','owner','admin',1,1);
        insert into chats(id,title) values(1,'Chat');
        insert into agent_runs(id,chat_id,request_json,status) values('old',1,'{}','completed');
        insert into messages(id,chat_id,role,content) values(1,1,'user','Original'),(2,1,'user','Sent later');
        insert into worker_steering(run_id,sequence,operation_id,message,principal_id,received_at,applied_message_id)
            values('old',1,'send','Sent later','owner',1,2);")
        .execute(db.sqlite_pool().unwrap()).await.unwrap();
    migrate(&db).await.unwrap();
    let rows = queries::conversations::load_chat(&db, 1).await.unwrap();
    assert_eq!(
        (rows[0].content.as_str(), rows[0].steered),
        ("Original", false)
    );
    assert_eq!(
        (rows[1].content.as_str(), rows[1].steered),
        ("Sent later", true)
    );

    // Reopen a database with both sides of a legacy fork and a transcript
    // that arrived after the first fork was made.
    sqlx::raw_sql(
        "delete from canonical_schema_migrations where name='conversation_voice_history';
         insert into chats(id,title) values(2,'Earlier fork'),(3,'Later fork');
         insert into conversation_calls values('call',1,'owner','{}','{}','intent','origin','ended',1);
         insert into messages(id,chat_id,role,content)
             values(3,1,'user','Voice message (0.1 s) · not transcribed'),
                   (4,1,'user','Voice message (0.1 s) · not transcribed');
         update messages set provider_payload_json=json_object(
             'role','user','content',content,'content_parts',json_array(json_object(
                 'type','voice_input','call_id','call','turn',id-2,'duration_ms',100)))
             where id in (3,4);
         insert into conversation_voice_turns(call_id,turn,sha256,duration_ms,run_id,steering,message_id)
             values('call',1,'hash',100,'old',0,3),('call',2,'hash',100,'old',0,4);",
    )
    .execute(db.pool())
    .await
    .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    queries::conversations::chats::copy_fork_messages(&mut tx, 2, 1, 4)
        .await
        .unwrap();
    let transcript = "I said not transcribed.";
    queries::conversations::calls::fill_transcript(&mut tx, "call", 2, transcript)
        .await
        .unwrap();
    queries::conversations::chats::copy_fork_messages(&mut tx, 3, 1, 4)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let label = "Voice message (0.1 s) · not transcribed";
    let expected = [
        (1, label, ""),
        (1, transcript, transcript),
        (2, label, ""),
        (2, label, ""),
        (3, label, ""),
        (3, transcript, transcript),
    ];
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let rows: Vec<(i64, String, String)> = sqlx::query_as(
            "select chat_id,content,json_extract(provider_payload_json,'$.content')
             from messages
             where json_extract(provider_payload_json,'$.content_parts[0].type')='voice_input'
             order by chat_id,id",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(
            rows.iter()
                .map(|(chat, display, payload)| (*chat, display.as_str(), payload.as_str()))
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[tokio::test]
async fn questions_upgrade_preserves_answers_and_allows_dismissal() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(r#"delete from canonical_schema_migrations where name='question_dismissal';
        drop table pending_questions;
        create table pending_questions(id text primary key,chat_id integer not null references chats(id) on delete cascade,run_id text not null references agent_runs(id) on delete cascade,tool_call_id text not null,questions_json text not null,created_at integer not null,answer_json text,answered_at integer,status text not null check(status in ('pending','answered','cancelled')),unique(run_id,tool_call_id));
        create unique index pending_questions_run on pending_questions(run_id) where status='pending';
        insert into chats(id,title) values(999,'Question');
        insert into agent_runs(id,chat_id,request_json,status) values('old-question',999,'{}','completed');
        insert into pending_questions(id,chat_id,run_id,tool_call_id,questions_json,created_at,answer_json,answered_at,status)
            values('old-answer',999,'old-question','answered-call','[]',1,'[["Yes"]]',2,'answered'),
                  ('old-pending',999,'old-question','pending-call','[]',3,null,null,'pending');"#)
        .execute(db.pool()).await.unwrap();

    migrate(&db).await.unwrap();
    let answer: (String, String, i64) = sqlx::query_as(
        "select status,answer_json,answered_at from pending_questions where id='old-answer'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(answer, ("answered".into(), r#"[["Yes"]]"#.into(), 2));
    sqlx::query("update pending_questions set status='dismissed' where id='old-pending'")
        .execute(db.pool())
        .await
        .unwrap();
    migrate(&db).await.unwrap();
    let dismissed: String =
        sqlx::query_scalar("select status from pending_questions where id='old-pending'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(dismissed, "dismissed");
}

#[tokio::test]
async fn inbox_upgrade_keeps_bots_and_pending_questions() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(
        "alter table bots add column notification_mode text default 'mute';
         alter table pending_questions drop column handoff_json;
         alter table device_committed_notifications add column bot_id text;
         alter table device_committed_notifications add column captured_bot_mode text default 'mute';
         insert into users(id,username,role,created_at,updated_at)
             values('owner','owner','admin',1,1) on conflict(id) do nothing;
         insert into bots(id,principal_id,name,icon,agent_id,created_at)
             values('old-bot','owner','Old bot','bot','lead',1);
         insert into chats(id,title) values(999,'Question');
         insert into agent_runs(id,chat_id,request_json,status)
             values('old-run',999,'{\"bot_id\":\"old-bot\"}','running');
         insert into pending_questions(id,chat_id,run_id,tool_call_id,questions_json,created_at,status)
             values('old-question',999,'old-run','call','[]',3,'pending');
         insert into device_committed_notifications(principal_id,event_id,kind_json,run_id)
             values('owner','question:old-question','\"question\"','old-run');",
    ).execute(db.pool()).await.unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let bot = queries::bots::by_id(&db, "owner", "old-bot")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bot.name, "Old bot");
        assert!(sqlx::query("select notification_mode from bots")
            .execute(db.pool())
            .await
            .is_err());
        let question: (String, Option<String>) = sqlx::query_as(
            "select status,handoff_json from pending_questions where id='old-question'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(question, ("pending".into(), None));
        let notification: (String, String) = sqlx::query_as(
            "select run_id,kind_json from device_committed_notifications
             where event_id='question:old-question'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(notification, ("old-run".into(), "\"question\"".into()));
        assert!(
            sqlx::query("select bot_id,captured_bot_mode from device_committed_notifications")
                .execute(db.pool())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn historical_run_events_remain_readable_after_upgrade() {
    use kanto_contracts::{providers::ProviderFailureReason, runs::AgentEvent};

    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(r#"delete from canonical_schema_migrations
        where name in ('typed_provider_retry_events','historical_run_metadata');
        insert into chats(id,title) values(1,'Chat'),(2,'Worker chat');
        insert into agent_runs(id,chat_id,request_json,status) values('old',1,'{}','completed');
        insert into agent_runs(id,chat_id,request_json,status,parent_run_id) values
            ('worker',2,'{"agent_id":"reviewer","prompt":"  Review this\nOther details",
                "configuration":{"agents":[{"id":"reviewer","name":"Reviewer"}]}}','completed','old');
        insert into agent_run_events(run_id,sequence,event_json) values
            ('old',1,'{"type":"child_run_started","run_id":"worker","agent_id":"reviewer","depth":1}'),
            ('old',2,'{"type":"child_run_started","run_id":"missing","agent_id":"reviewer","depth":1}'),
            ('old',3,'{"type":"retry_scheduled","turn":1,"attempt":2,"delay_ms":250,"reason":"historical failure"}');"#)
        .execute(db.pool()).await.unwrap();
    migrate(&db).await.unwrap();
    assert_eq!(
        crate::runs::events::events_after(&db, "old", 0)
            .await
            .unwrap(),
        [
            (
                1,
                AgentEvent::ChildRunStarted {
                    run_id: "worker".into(),
                    agent_id: "reviewer".into(),
                    agent_name: "Reviewer".into(),
                    task: "Review this".into(),
                    depth: 1,
                },
            ),
            (
                2,
                AgentEvent::ChildRunStarted {
                    run_id: "missing".into(),
                    agent_id: "reviewer".into(),
                    agent_name: String::new(),
                    task: String::new(),
                    depth: 1,
                },
            ),
            (
                3,
                AgentEvent::RetryScheduled {
                    turn: 1,
                    attempt: 2,
                    max: 2,
                    delay_ms: 250,
                    reason: ProviderFailureReason::Other,
                    user_started: false,
                },
            ),
        ],
    );
}

#[tokio::test]
async fn provider_session_observation_upgrade_preserves_unattributed_measurements() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql("drop index provider_session_observations_session;
        alter table provider_session_observations drop column session_id;
        insert into chats(id,title) values(1,'Old chat');
        insert into agent_runs(id,chat_id,request_json,status) values('old',1,'{}','failed'),('bound',1,'{}','completed');
        insert into provider_sessions(chat_id,principal_id,provider_id,account_id,model_id,compatibility,session_id,run_id,state)
            values(1,'owner','claude','account','model','fixture','bound-session','bound','ready');
        insert into provider_session_observations(run_id,sequence,payload_json)
            values('old',1,'{ }'),('bound',1,'{}');")
        .execute(db.pool())
        .await
        .unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let observation: (String, Option<String>) = sqlx::query_as(
            "select payload_json,session_id from provider_session_observations where run_id='old'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(observation, ("{ }".into(), None));
        let session: String = sqlx::query_scalar(
            "select session_id from provider_session_observations where run_id='bound'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(session, "bound-session");
    }
}

#[tokio::test]
async fn retry_receipt_upgrade_leaves_unlinked_history_alone() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::raw_sql(
        r#"delete from canonical_schema_migrations where name in ('canonical_turn_retry_receipts','chat_steering');
        drop table run_retry_receipts;
        alter table agent_runs drop column user_turn_message_id;
        alter table messages drop column steered;
        alter table task_steering drop column attachments_json;
        alter table worker_steering drop column attachments_json;
        insert into chats(id,title) values(1,'Old chat');
        insert into messages(id,chat_id,role,content) values(1,1,'user','original bytes');
        insert into agent_runs(id,chat_id,request_json,status)
            values('old',1,'{ }','failed'),('accepted',1,'{"execution_principal":"owner"}','failed');
        insert into composer_submission_receipts(runtime_id,principal_id,nonce,fingerprint_version,intent_fingerprint,original_chat_id,run_id,chat_id,user_message_id,original_title,accepted_at,draft_disposition)
            values('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','owner','submission-nonce',1,zeroblob(32),1,'accepted',1,1,'Old chat',1,'not_submitted');"#,
    )
    .execute(db.pool())
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let row: (String, String, Option<i64>) = sqlx::query_as("select r.request_json,m.content,r.user_turn_message_id from agent_runs r join messages m on m.chat_id=r.chat_id where r.id='old'")
        .fetch_one(db.pool()).await.unwrap();
    assert_eq!(row, ("{ }".into(), "original bytes".into(), None));
    let linked: i64 =
        sqlx::query_scalar("select user_turn_message_id from agent_runs where id='accepted'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(linked, 1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from run_retry_receipts")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn import_plan_upgrade_expires_pending_and_preserves_settled_and_cleanup() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql(r#"delete from canonical_schema_migrations where name='bound_import_plan';
        insert into maintenance_previews values
        ('pending','owner','import',1,12345,'{"old":"preview"}','preview',null),
        ('settled','owner','import',2,12345,'','applied',
            '{"preview_id":"settled","outcome":"applied","new_chat_ids":[17],"imported_agent_ids":[],"verified":true}'),
        ('clean','owner','cleanup',1,12345,'{"keep":"me"}','preview',null);"#)
        .execute(db.pool()).await.unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let pending: (i64, String) =
        sqlx::query_as("select expires_at,payload from maintenance_previews where id='pending'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(pending, (0, String::new()));
    let clean: (i64, String) =
        sqlx::query_as("select expires_at,payload from maintenance_previews where id='clean'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(clean, (12345, r#"{"keep":"me"}"#.into()));
    let settled: String =
        sqlx::query_scalar("select result from maintenance_previews where id='settled'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    let result: kanto_contracts::data_maintenance::ImportResult =
        serde_json::from_str(&settled).unwrap();
    assert_eq!(result.new_chat_ids, [17]);
    assert_eq!(result.expected_revision, 1);
    assert!(result.decisions.is_empty());
}

#[tokio::test]
async fn schedule_upgrade_preserves_history_and_backfills_only_settled_runs() {
    use crate::storage::db::queries::schedules::{self as q, tests as fixtures};
    use kanto_contracts::schedules::{OccurrenceState, ScheduleOutcome};
    let db = fixtures::fixture().await;
    let schedule = fixtures::inserted(&db).await;
    let mut tx = db.write_transaction().await.unwrap();
    let hash = crate::schedules::request_hash(&schedule.definition).unwrap();
    q::insert_occurrence(
        &mut tx,
        &schedule,
        &q::NewOccurrence {
            id: "old-occurrence",
            operation: "old-occurrence",
            intent_hash: &hash,
            due: 50,
            now: 51,
            omitted: 0,
            state: OccurrenceState::Admitting,
            reason: None,
            manual_key: Some("old-test"),
        },
    )
    .await
    .unwrap();
    let occurrence = q::find_occurrence(&mut tx, "owner", "old-occurrence")
        .await
        .unwrap()
        .unwrap();
    fixtures::accepted_task_in(&mut tx, &occurrence, "old-run", 7, 9, true).await;
    tx.commit().await.unwrap();
    sqlx::raw_sql("update agent_runs set status='completed',lifecycle_status='completed' where id='old-run';
        update prompt_schedule_occurrences set state='submitted',task_id=7,chat_id=9,run_id='old-run' where id='old-occurrence';
        alter table prompt_schedule_occurrences drop column outcome;
        alter table prompt_schedule_occurrences drop column reported_no_change;
        alter table schedule_effect_authority_captures add column destructive integer not null default 1 check(destructive in (0,1));
        delete from canonical_schema_migrations where version=71020001;")
        .execute(db.pool()).await.unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let history = q::activity_page(&db, "owner", &schedule.id, None)
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert!(history[0].1.manual);
        assert_eq!(history[0].1.outcome, Some(ScheduleOutcome::Done));
        assert_eq!(history[0].1.work.as_ref().unwrap().run_id, "old-run");
        let obsolete: bool = sqlx::query_scalar(
            "select exists(select 1 from pragma_table_info('schedule_effect_authority_captures') where name='destructive')",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert!(!obsolete);
        let mut tx = db.transaction().await.unwrap();
        assert!(
            q::authority::matches_capture_in(&mut tx, "old-occurrence", "old-run", "owner")
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
async fn legacy_schedule_upgrade_keeps_access_and_skips_pending_runs() {
    use crate::storage::db::queries::schedules::{self as q, tests as fixtures};
    use kanto_contracts::{runs::access::AccessScope, schedules::OccurrenceState};

    let db = fixtures::fixture().await;
    let row = fixtures::inserted(&db).await;
    fixtures::insert(&db, &row, "pending", OccurrenceState::Queued).await;
    for (approval, access) in [
        ("require_confirmation", AccessScope::FullAccess),
        ("read_only_unattended", AccessScope::ReadOnly),
    ] {
        let mut tx = db.write_transaction().await.unwrap();
        let mut definition = serde_json::to_value(&row.definition).unwrap();
        definition["approval"] = serde_json::json!(approval);
        definition["access_scope"] = serde_json::json!(access);
        sqlx::query("update prompt_schedules set definition_json=$1 where id=$2")
            .bind(definition.to_string())
            .bind(&row.id)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap();
        sqlx::query("update prompt_schedule_occurrences set definition_json=$1,state='pending_confirmation' where id='pending'")
            .bind(definition.to_string()).execute(&mut **tx.transaction_mut()).await.unwrap();
        sqlx::query("delete from canonical_schema_migrations where version=$1")
            .bind(super::schedules::RETIRED_APPROVAL)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap();
        tx.commit().await.unwrap();

        migrate(&db).await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        let saved = q::load(&mut tx, "owner", &row.id).await.unwrap().unwrap();
        let pending = q::find_occurrence(&mut tx, "owner", "pending")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.definition.access_scope, access);
        assert_eq!(pending.definition, saved.definition);
        assert_eq!(pending.view.state, OccurrenceState::Skipped);
        tx.commit().await.unwrap();
    }
    assert!(q::ready_page(&db, 0).await.unwrap().is_empty());
}

#[tokio::test]
async fn setup_upgrade_is_repeatable_and_leaves_existing_chat_data_alone() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_chat(&db, 7).await;
    sqlx::query("insert into messages(chat_id,role,content) values(7,'user','Kept message')")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("drop table setup")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::setup::VERSION)
        .execute(db.pool())
        .await
        .unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        assert_eq!(
            queries::setup::read(&db, "owner").await.unwrap(),
            (None, None)
        );
        let kept: String = sqlx::query_scalar("select content from messages where chat_id=7")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(kept, "Kept message");
    }
}

#[tokio::test]
async fn retiring_model_controls_keeps_route_and_run_identity() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::raw_sql(r#"
        create table model_settings(payload text);
        create table provider_model_defaults(payload text);
        create trigger model_settings_chat_deleted after delete on chats begin delete from model_settings; end;
        insert into model_settings values('{"temperature":0.9}');
        insert into provider_model_defaults values('{"top_p":0.3}');
        insert into provider_pools(id,principal_id,slug,revision,payload,updated_at)
            values('pool','owner','same-model',7,'{"label":"Pool","queue_deadline_seconds":5}',0);
        insert into chats(id,title) values(98,'Retained');
        insert into agent_runs(id,chat_id,status,request_json)
            values('run',98,'completed','{"prompt":"retain","model_settings_revision":2,"model_settings":{"temperature":0.9},"selected_pool":{"pool":{"configuration":{"queue_deadline_seconds":4,"slug":"same-model"}}}}');
    "#).execute(database.pool()).await.unwrap();
    for _ in 0..2 {
        super::retired_model_controls::migrate(&database)
            .await
            .unwrap();
    }
    let n: i64 = sqlx::query_scalar("select count(*) from sqlite_master where name in ('model_settings','provider_model_defaults','model_settings_chat_deleted')")
        .fetch_one(database.pool()).await.unwrap();
    assert_eq!(n, 0);
    let pool: (i64, String) =
        sqlx::query_as("select revision,payload from provider_pools where id='pool'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(pool, (7, r#"{"label":"Pool"}"#.to_owned()));
    let run: String = sqlx::query_scalar("select request_json from agent_runs where id='run'")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&run).unwrap(),
        serde_json::json!({"prompt":"retain","selected_pool":{"pool":{"configuration":{"slug":"same-model"}}}})
    );
}

#[tokio::test]
async fn upgrade_fills_blank_agent_and_bot_efforts_without_replacing_ids() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    sqlx::raw_sql(r#"
        insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,0,0);
        insert into bots(id,principal_id,name,icon,instructions,agent_id,provider,model,thinking_variant,engine,ask_first,created_at,revision)
            values('bot','owner','Bot','','','coding','','','Default','{"kind":"host"}','[]',0,1);
        update machine_configuration
          set payload=json_set(payload,'$.agents[0].default_thinking_variant','');
    "#).execute(database.pool()).await.unwrap();
    migrate(&database).await.unwrap();
    let config = queries::configuration::load_configuration(&database)
        .await
        .unwrap();
    assert!(config
        .agents
        .iter()
        .any(|agent| agent.id == "coding" && agent.default_thinking_variant == "None"));
    let bot: (String, String) =
        sqlx::query_as("select agent_id,thinking_variant from bots where id='bot'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(bot, ("coding".into(), "None".into()));
    let revision = config.revision;
    migrate(&database).await.unwrap();
    assert_eq!(
        queries::configuration::load_configuration(&database)
            .await
            .unwrap()
            .revision,
        revision
    );
}

#[tokio::test]
async fn upgrades_live_configuration_prompt_text_and_does_not_restore_deleted_seeds() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();

    // An existing document is authoritative even if the old table still holds a
    // different bootstrap value.
    let initial = queries::configuration::load_configuration(&db)
        .await
        .unwrap();
    let exact = "  Keep 雪 e\u{301}\r\n\rlast\n";
    let mut legacy = serde_json::to_value(&initial).unwrap();
    let prefs = legacy["preferences"].as_object_mut().unwrap();
    prefs.remove("prompts");
    prefs.remove("model_rules");
    prefs.insert("codemode".into(), "off".into());
    prefs.insert("custom_instructions".into(), exact.into());
    sqlx::query("update machine_configuration set payload=$1 where id=1")
        .bind(legacy.to_string())
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::raw_sql(
        "delete from canonical_schema_migrations where name='prompt_library_and_stacks';
        alter table app_preferences add column custom_instructions text not null default '';
        insert into app_preferences(id,custom_instructions) values(1,'stale instructions')
        on conflict(id) do update set custom_instructions='stale instructions';",
    )
    .execute(db.pool())
    .await
    .unwrap();

    migrate(&db).await.unwrap();
    let mut migrated = queries::configuration::load_configuration(&db)
        .await
        .unwrap();
    assert_eq!(migrated.revision, initial.revision + 2);
    assert_eq!(
        migrated.preferences.model_rules.all.codemode(),
        kanto_contracts::configuration::Codemode::Off
    );
    assert_eq!(
        migrated.primary_agent_prompt_text().as_bytes(),
        exact.as_bytes()
    );
    let state = &mut migrated.preferences.prompts;
    let primary = state
        .agents
        .get(kanto_contracts::configuration::SISYPHUS_AGENT_ID)
        .unwrap();
    assert!(
        matches!(&primary.blocks[0].content, kanto_contracts::prompts::BlockContent::Text { body, .. } if body == exact)
    );
    assert!(state.library_prompt("kanto-system").is_none());
    assert!(state.library_prompt("kanto-reminder").is_none());
    assert!(!state.library.iter().any(|entry| entry.body == exact));
    assert!(state.library_prompt("kanto-compaction").is_some());
    state
        .library
        .retain(|prompt| prompt.id != "kanto-compaction");
    let saved = crate::configuration::service::save_unchecked(&db, migrated)
        .await
        .unwrap();

    migrate(&db).await.unwrap();
    assert_eq!(
        queries::configuration::load_configuration(&db)
            .await
            .unwrap(),
        saved
    );
}

#[tokio::test]
async fn upgrades_global_model_values_in_machine_and_frozen_run() {
    use kanto_contracts::configuration::{Codemode, CompactionMode};
    let database = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&database).await.unwrap();
    let config = queries::configuration::load_configuration(&database)
        .await
        .unwrap();
    let mut old = serde_json::to_value(&config).unwrap();
    old["preferences"]
        .as_object_mut()
        .unwrap()
        .remove("model_rules");
    old["preferences"]["codemode"] = "on".into();
    old["preferences"]["compaction"] = "native".into();
    old["preferences"]["context"]["compaction_trigger_percent"] = 93.into();
    old["preferences"]["context"]["goal_turn_limit"] = 700.into();
    let mut tx = database.write_transaction().await.unwrap();
    queries::configuration::save_in(&mut tx, config.revision, &old.to_string(), config.revision)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    crate::storage::db::test_support::seed_chat(&database, 1).await;
    queries::runs::fixture::insert_agent_run(
        &database,
        "frozen-model-rules",
        1,
        &serde_json::json!({"configuration":old}).to_string(),
    )
    .await
    .unwrap();

    migrate(&database).await.unwrap();
    let updated = queries::configuration::load_configuration(&database)
        .await
        .unwrap();
    assert_eq!(updated.revision, config.revision + 1);
    assert_eq!(updated.preferences.model_rules.all.codemode(), Codemode::On);
    assert_eq!(
        updated.preferences.model_rules.all.compaction(),
        CompactionMode::Provider
    );
    assert_eq!(updated.preferences.model_rules.all.compact_at(), 93);
    assert_eq!(updated.preferences.context.goal_turn_limit, 700);
    let frozen: String =
        sqlx::query_scalar("select request_json from agent_runs where id='frozen-model-rules'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    let frozen: serde_json::Value = serde_json::from_str(&frozen).unwrap();
    let prefs = &frozen["configuration"]["preferences"];
    assert!(prefs.get("codemode").is_none());
    assert!(prefs.get("compaction").is_none());
    assert!(prefs["context"].get("compaction_trigger_percent").is_none());
    assert_eq!(prefs["model_rules"]["*"]["compact_at"], 93);

    migrate(&database).await.unwrap();
    assert_eq!(
        queries::configuration::load_configuration(&database)
            .await
            .unwrap(),
        updated
    );
}

#[tokio::test]
async fn timed_schedule_upgrade_removes_windows_and_does_not_unattend_stronger_access() {
    use crate::storage::db::queries::schedules::{self as q, tests as fixtures};
    use kanto_contracts::schedules::{MissedPolicy, OccurrenceState, ScheduleApproval};
    let db = fixtures::fixture().await;
    let row = fixtures::inserted(&db).await;
    fixtures::insert(&db, &row, "before-policy", OccurrenceState::Queued).await;
    for statement in [
        "update prompt_schedules set definition_json=json_remove(json_set(definition_json,
            '$.missed',json_object('kind','latest','within_seconds',60),'$.access_scope','full_access'),'$.approval')",
        "update prompt_schedule_occurrences set definition_json=json_remove(json_set(definition_json,
            '$.missed',json_object('kind','latest','within_seconds',60),'$.access_scope','full_access'),'$.approval')",
    ] {
        sqlx::query(statement).execute(db.pool()).await.unwrap();
    }
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::schedules::SCHEDULE_POLICIES)
        .execute(db.pool())
        .await
        .unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        let saved = q::load(&mut tx, "owner", &row.id).await.unwrap().unwrap();
        let pending = q::find_occurrence(&mut tx, "owner", "before-policy")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.definition.missed, MissedPolicy::CatchUp);
        assert_eq!(saved.definition.approval, ScheduleApproval::AskEachTime);
        assert_eq!(pending.definition, saved.definition);
        assert_eq!(pending.view.state, OccurrenceState::PendingConfirmation);
    }
}

#[tokio::test]
async fn event_schedule_upgrade_turns_it_off_once_without_replaying_pending_work() {
    use crate::storage::db::queries::schedules::{self as q, tests as fixtures};
    use kanto_contracts::schedules::{OccurrenceState, ScheduleTiming};

    let db = fixtures::fixture().await;
    let row = fixtures::inserted(&db).await;
    fixtures::insert(&db, &row, "queued-event", OccurrenceState::Queued).await;
    fixtures::insert(&db, &row, "past-event", OccurrenceState::Submitted).await;
    for statement in [
        "update prompt_schedules set definition_json=json_set(definition_json,
            '$.timing',json_object('kind','after_project_work','outcomes',json_array('succeeded')))",
        "update prompt_schedule_occurrences set definition_json=json_set(definition_json,
            '$.timing',json_object('kind','after_project_work','outcomes',json_array('succeeded')))",
    ] {
        sqlx::query(statement).execute(db.pool()).await.unwrap();
    }
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::schedules::REMOVE_SCHEDULE_EVENTS)
        .execute(db.pool())
        .await
        .unwrap();

    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        let saved = q::load(&mut tx, "owner", &row.id).await.unwrap().unwrap();
        assert_eq!(saved.revision, row.revision + 1);
        assert!(saved.definition.paused);
        assert_eq!(saved.next_at, None);
        assert!(matches!(
            saved.definition.timing,
            ScheduleTiming::Once { at: 0, .. }
        ));
        let queued = q::find_occurrence(&mut tx, "owner", "queued-event")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(queued.view.state, OccurrenceState::Blocked);
        let past = q::find_occurrence(&mut tx, "owner", "past-event")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(past.view.state, OccurrenceState::Submitted);
        tx.commit().await.unwrap();

        let count: i64 = sqlx::query_scalar(
            "select count(*) from prompt_schedule_occurrences
             where schedule_id=$1 and id='event-disabled/'||schedule_id and reason like '%no longer start after an event%'",
        )
        .bind(&row.id)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(count, 1);
        assert!(q::ready_page(&db, 0).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn shared_chat_upgrade_keeps_existing_task_results_and_steering() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/before_simplify.sql"))
        .execute(db.pool())
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::raw_sql("insert into chats(id,title) values(81,'Kept chat');
        insert into tasks(id,title) values(82,'Kept task');
        insert into agent_runs(id,chat_id,request_json,status) values('old-task',81,'{}','completed');
        insert into task_executions(task_id,chat_id,principal_id,operation_id,intent_hash,objective,criteria_json,run_id,limits_json,model_limit,tool_limit,worker_limit,deadline)
        values(82,81,'owner','old-op','hash','objective','[]','old-task','{}',1,0,0,60);
        insert into task_results(task_id,run_id,chat_id,status,through_message_id,committed_at) values(82,'old-task',81,'completed',0,80);
        insert into task_steering(task_id,sequence,operation_id,message,principal_id,received_at) values(82,1,'steer','Kept steering','owner',70)")
        .execute(db.pool()).await.unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        assert!(sqlx::query("pragma foreign_key_check")
            .fetch_all(db.pool())
            .await
            .unwrap()
            .is_empty());
        let kept: (i64, String, String) = sqlx::query_as("select t.chat_id,r.status,s.message from task_executions t
            join task_results r using(task_id) join task_steering s using(task_id) where t.task_id=82")
            .fetch_one(db.pool()).await.unwrap();
        assert_eq!(kept, (81, "completed".into(), "Kept steering".into()));
        let required: bool = sqlx::query_scalar(
            "select \"notnull\" from pragma_table_info('task_executions') where name='chat_id'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert!(!required);
    }
}

#[tokio::test]
async fn installed_bot_grants_become_copy_only_and_machine_secret_ids() {
    use kanto_contracts::{bots::BotScope, memory::MemoryLayers};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    crate::storage::db::test_support::seed_user(&db, "other").await;
    sqlx::raw_sql(r#"
        delete from canonical_schema_migrations where name='copy_only_bot_grants_and_secret_ids';
        alter table bots drop column memory;
        alter table bots add column spaces text not null default '[]';
        alter table workspaces add column bot_copy_method text;
        insert into bots(id,principal_id,name,icon,agent_id,created_at,project_grants,secrets,spaces,ask_first)
        values
        ('old','owner','Old','','',1,
          '{"rows":[{"project_id":"a","mode":"live","resume":true,"ask":true},{"project_id":"b","mode":"copy"}],"others":{"level":"live","ask":true}}',
          '["KEEP","BOT_ONLY","FOREIGN","MISSING"]','[{"id":"team","ask":true}]','["commands","project:a","secret:KEEP"]'),
        ('off','owner','Off','','',1,'{"rows":[],"others":{"level":"off"}}','[]','[]','[]'),
        ('copy','owner','Copy','','',1,'{"rows":[],"others":{"level":"copy"}}','[]','[]','[]');
        insert into named_secrets(id,principal_id,revision,definition,updated_at) values
          ('kept','owner',1,'{"name":"KEEP","owner":{"kind":"you"},"consumers":[]}',1),
          ('auto','owner',1,'{"name":"BOT_ONLY","owner":{"kind":"bot","id":"old"},"consumers":[]}',1),
          ('foreign','other',1,'{"name":"FOREIGN","owner":{"kind":"you"},"consumers":[]}',1);
    "#).execute(db.pool()).await.unwrap();
    for _ in 0..2 {
        migrate(&db).await.unwrap();
        let bot = queries::bots::by_id(&db, "owner", "old")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bot.memory, MemoryLayers::BOTH);
        assert_eq!(bot.ask_first, [BotScope::Commands]);
        let wire = serde_json::to_value(bot).unwrap();
        assert_eq!(
            wire["projects"],
            serde_json::json!([{"projectId":"a"},{"projectId":"b"}])
        );
        assert_eq!(wire["anyProject"], true);
        assert_eq!(wire["secrets"], serde_json::json!([{"id":"kept"}]));
        assert!(wire.get("spaces").is_none());
        for (id, any_project) in [("off", false), ("copy", true)] {
            let bot = queries::bots::by_id(&db, "owner", id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(bot.projects.any_project, any_project);
        }
        for (table, column) in [("bots", "spaces"), ("workspaces", "bot_copy_method")] {
            assert!(!sqlx::query_scalar::<_, bool>(
                "select exists(select 1 from pragma_table_info($1) where name=$2)"
            )
            .bind(table)
            .bind(column)
            .fetch_one(db.pool())
            .await
            .unwrap());
        }
    }
}

#[tokio::test]
async fn remembered_access_is_added_to_an_existing_database() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await.unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::query("drop table remembered_access")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(super::remembered_access::VERSION)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into setup(principal_id,default_access) values('owner','workspace_write')")
        .execute(db.pool())
        .await
        .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let default_access: String =
        sqlx::query_scalar("select default_access from setup where principal_id='owner'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(default_access, "workspace_write");
    let recorded: i64 =
        sqlx::query_scalar("select count(*) from canonical_schema_migrations where version=$1")
            .bind(super::remembered_access::VERSION)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(recorded, 1);
    let insert = "insert into remembered_access(principal_id,project_key,access_scope,updated_at) values($1,$2,$3,1)";
    for key in ["", "project"] {
        sqlx::query(insert)
            .bind("owner")
            .bind(key)
            .bind("read_only")
            .execute(db.pool())
            .await
            .unwrap();
    }
    for (principal, key, scope) in [
        ("owner", "", "full_access"),
        ("owner", "other", "project_only"),
        ("nobody", "", "read_only"),
    ] {
        assert!(
            sqlx::query(insert)
                .bind(principal)
                .bind(key)
                .bind(scope)
                .execute(db.pool())
                .await
                .is_err(),
            "{principal}/{key}/{scope} must be refused"
        );
    }
}
