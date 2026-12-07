//! Disposable owner tests for data maintenance: cleanup, export, import and infrastructure effects.
use crate::identity::Principal;
use crate::storage::db::Database;
use crate::storage::db::{migrations, test_support::Fixture};
use crate::storage::maintenance::*;
use kanto_contracts::data_maintenance::*;
use std::sync::atomic::{AtomicBool, Ordering};
struct Guard(AtomicBool);
impl Guard {
    fn live() -> Self {
        Self(AtomicBool::new(true))
    }
}
impl MaintenanceAuthority for Guard {
    async fn revalidate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.0.load(Ordering::SeqCst), Failure::Forbidden);
        Ok(())
    }
}
async fn fixture() -> (Fixture, Maintenance, Principal, Guard) {
    let f = Fixture::canonical().await;
    migrations::canonical::migrate(&f.database).await.unwrap();
    migrations::data_maintenance::migrate(&f.database)
        .await
        .unwrap();
    crate::identity::IdentityService::new(f.database.clone())
        .create_initial_admin("owner", "owner", "opaque-test-hash", 1)
        .await
        .unwrap();
    exec(&f.database,"insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','member',1,1,1)").await;
    exec(&f.database,"insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) values('account','openai','Owned',0,1,1),('foreign','openai','Other',1,1,1)").await;
    exec(&f.database,"insert into provider_account_scopes(account_id,principal_id,revision,model_revision,valid) values('account','owner',1,1,0),('foreign','other',1,1,1)").await;
    let mut tx = f.database.write_transaction().await.unwrap();
    crate::storage::db::queries::providers::set_credential_in(
        &mut tx,
        "account",
        "PROTECTED_CREDENTIAL_SENTINEL",
        1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    exec(&f.database,"insert into provider_remote_usage(provider_id,account_id,usage_json,cached_at) values('openai','account','{\"used\":7}',1),('openai','foreign','{\"used\":9}',1)").await;
    exec(&f.database,"insert into bots(id,principal_id,name,icon,instructions,agent_id,provider,model,thinking_variant,ask_first,created_at) values('bot','owner','Owned bot','agent','exact instructions','coding','openai','exact-pin','future-effort','[\"commands\"]',1),('foreign-bot','other','Other bot','agent','','coding','','','','[\"commands\"]',1)").await;
    exec(
        &f.database,
        "insert into chats(id,title) values(1,'Existing'),(2,'Foreign')",
    )
    .await;
    exec(
        &f.database,
        "insert into chat_bots(chat_id,bot_id,position) values(1,'bot',0),(2,'foreign-bot',0)",
    )
    .await;
    let text = "\r\n日本語 e\u{301} 👩🏽‍💻\r\n\n";
    sqlx::query("insert into messages(id,chat_id,role,content,provider_payload_json) values(1,1,'user',$1,'PROTECTED_REPLAY_SENTINEL')").bind(text).execute(f.database.pool()).await.unwrap();
    exec(&f.database,"insert into messages(id,chat_id,role,content,tool_name) values(2,1,'tool','SECRET_TOOL_BODY','shell'),(3,2,'user','FOREIGN_TRANSCRIPT',null)").await;
    sqlx::query("insert into composer_drafts(principal_id,chat_id,saved_chat_id,revision,text) values('owner',1,1,3,$1)").bind(text).execute(f.database.pool()).await.unwrap();
    exec(&f.database,"insert into attachments(id,name,content_type,original_size,compressed_data,storage_backend,object_key,compression,compressed_size) values('saved','saved.bin','application/octet-stream',4,X'01020304','embedded','sha256/protected','zstd',4)").await;
    exec(&f.database,"insert into attachment_scopes(id,principal_id,workspace_id,chat_id,sha256,retired) values('saved','owner','scope',1,'hash',0)").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let maintenance = Maintenance::new(
        f.database.clone(),
        MaintenanceRoots {
            local_files: f.root.join("blobs"),
            data_dir: f.root.clone(),
        },
    );
    (f, maintenance, owner, Guard::live())
}
async fn exec(db: &Database, sql: &'static str) {
    sqlx::query(sql).execute(db.pool()).await.unwrap();
}
#[tokio::test]
async fn saved_measurement_counts_owned_retained_bodies_once() {
    let (f, m, p, _) = fixture().await;
    exec(&f.database, "insert into attachments(id,name,content_type,original_size,compressed_data,storage_backend,object_key) select 'copy',name,content_type,original_size,compressed_data,storage_backend,object_key from attachments where id='saved'").await;
    exec(&f.database, "insert into attachments(id,name,content_type,original_size,compressed_data) values('retired','r','text/plain',1,X'01'),('foreign','f','text/plain',2,X'0102'),('unscoped','u','text/plain',3,X'010203')").await;
    exec(&f.database, "insert into attachment_scopes(id,principal_id,workspace_id,sha256,retired) values('copy','owner','second','hash',0),('retired','owner','scope','r',1),('foreign','other','other-scope','f',0)").await;
    let usage = m.usage(&p).await.unwrap();
    assert_eq!(usage.saved_bytes.bytes, Some(4));
    assert!(usage.saved_bytes.complete);
    assert_eq!(usage.attachment_stored_bytes, 10);
}

#[tokio::test]
async fn memory_index_measurement_uses_the_owned_index_and_requires_an_admin() {
    let (f, m, p, _) = fixture().await;
    let missing = m.usage(&p).await.unwrap().memory_index_bytes;
    assert_eq!(missing.bytes, None);
    assert!(!missing.complete);

    let shard = crate::memory::vector_store::index_root(&f.root).join("test-index");
    std::fs::create_dir_all(&shard).unwrap();
    std::fs::write(shard.join("segment"), [1; 7]).unwrap();
    let measured = m.usage(&p).await.unwrap().memory_index_bytes;
    assert_eq!(measured.bytes, Some(7));
    assert!(measured.complete);

    let other = Principal::verified("other".into(), "admin".into());
    let error = m.usage(&other).await.unwrap_err();
    assert_eq!(error.downcast_ref::<Failure>(), Some(&Failure::Forbidden));
}

async fn count(db: &Database, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db.pool()).await.unwrap()
}
async fn preservation_bytes(db: &Database) -> (String, String, String, i64, i64) {
    let pool = db.pool();
    (
        sqlx::query_scalar("select payload from machine_configuration where id=1")
            .fetch_one(pool)
            .await
            .unwrap(),
        sqlx::query_scalar(
            "select text from composer_drafts where principal_id='owner' and chat_id=1",
        )
        .fetch_one(pool)
        .await
        .unwrap(),
        sqlx::query_scalar(
            "select protected_blob from provider_credentials where account_id='account'",
        )
        .fetch_one(pool)
        .await
        .unwrap(),
        count(db, "select count(*) from attachments").await,
        count(db, "select count(*) from attachment_scopes where retired=0").await,
    )
}
async fn cleanup(m: &Maintenance, p: &Principal, g: &Guard) -> CleanupPreview {
    m.preview_cleanup(
        p,
        CleanupPreviewRequest {
            expected_retention_revision: 1,
            max_rows: 256,
        },
        g,
    )
    .await
    .unwrap()
}
fn apply(p: &CleanupPreview) -> ApplyCleanupRequest {
    ApplyCleanupRequest {
        preview_id: p.id.clone(),
        expected_revision: p.revision,
    }
}

#[tokio::test]
async fn cleanup_is_scoped_bounded_and_preserves_referenced_saved_drafts_credentials_and_defaults()
{
    let (f, m, p, g) = fixture().await;
    let before = preservation_bytes(&f.database).await;
    let preview = cleanup(&m, &p, &g).await;
    assert_eq!(preview.candidate_rows, 1);
    assert_eq!(preview.usage_snapshot_rows, 1);
    assert_eq!(preview.response_event_rows, 0);
    let result = m.apply_cleanup(&p, apply(&preview), &g).await.unwrap();
    assert_eq!(result.deleted_rows, 1);
    assert_eq!(
        count(
            &f.database,
            "select count(*) from provider_remote_usage where account_id='foreign'"
        )
        .await,
        1
    );
    assert_eq!(preservation_bytes(&f.database).await, before);
    assert_eq!(
        count(
            &f.database,
            "select enabled from provider_accounts where id='account'"
        )
        .await,
        0
    );
}
#[tokio::test]
async fn cache_refresh_and_a_b_a_revision_invalidate_the_saved_preview() {
    let (f, m, p, g) = fixture().await;
    let preview = cleanup(&m, &p, &g).await;
    exec(
        &f.database,
        "update provider_remote_usage set usage_json='changed' where account_id='account'",
    )
    .await;
    exec(
        &f.database,
        "update provider_remote_usage set usage_json='{\"used\":7}' where account_id='account'",
    )
    .await;
    let error = m.apply_cleanup(&p, apply(&preview), &g).await.unwrap_err();
    assert_eq!(error.downcast_ref::<Failure>(), Some(&Failure::Conflict));
    assert_eq!(
        count(&f.database, "select count(*) from provider_remote_usage").await,
        2
    );
}
#[tokio::test]
async fn retention_cas_and_ownership_revisions_are_rechecked_at_apply() {
    let (f, m, p, g) = fixture().await;
    let preview = cleanup(&m, &p, &g).await;
    m.save_retention(
        &p,
        SaveRetentionRequest {
            expected_revision: 1,
            usage_cache_days: 30,
        },
        &g,
    )
    .await
    .unwrap();
    assert!(m
        .save_retention(
            &p,
            SaveRetentionRequest {
                expected_revision: 1,
                usage_cache_days: 31
            },
            &g
        )
        .await
        .is_err());
    assert!(m.apply_cleanup(&p, apply(&preview), &g).await.is_err());
    assert_eq!(
        count(&f.database, "select count(*) from provider_remote_usage").await,
        2
    );
    let fresh = m
        .preview_cleanup(
            &p,
            CleanupPreviewRequest {
                expected_retention_revision: 2,
                max_rows: 1,
            },
            &g,
        )
        .await
        .unwrap();
    exec(&f.database,"update provider_account_scopes set principal_id='other',revision=revision+1 where account_id='account'").await;
    exec(&f.database,"update provider_account_scopes set principal_id='owner',revision=revision+1 where account_id='account'").await;
    assert!(m.apply_cleanup(&p, apply(&fresh), &g).await.is_err());
}
#[tokio::test]
async fn expired_or_wrong_owner_preview_cannot_apply_and_revoked_session_cannot_effect() {
    let (f, m, p, g) = fixture().await;
    let preview = cleanup(&m, &p, &g).await;
    let other = Principal::verified("other".into(), "member".into());
    assert!(m.apply_cleanup(&other, apply(&preview), &g).await.is_err());
    g.0.store(false, Ordering::SeqCst);
    assert!(m.apply_cleanup(&p, apply(&preview), &g).await.is_err());
    g.0.store(true, Ordering::SeqCst);
    sqlx::query("update maintenance_previews set expires_at=1 where id=$1")
        .bind(&preview.id)
        .execute(f.database.pool())
        .await
        .unwrap();
    assert!(m.apply_cleanup(&p, apply(&preview), &g).await.is_err());
    assert_eq!(
        count(&f.database, "select count(*) from provider_remote_usage").await,
        2
    );
}
#[tokio::test]
async fn active_work_and_cancellation_preserve_data_and_unknown_ack_does_not_repeat_effect() {
    let (f, m, p, g) = fixture().await;
    let preview = cleanup(&m, &p, &g).await;
    exec(&f.database,"insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,root_run_id,depth) values('active',1,'PROTECTED_RUN_SENTINEL','running','running','running','active',0)").await;
    assert!(m.apply_cleanup(&p, apply(&preview), &g).await.is_err());
    exec(&f.database,"update agent_runs set status='completed',lifecycle_status='completed',phase='terminal' where id='active'").await;
    let cancelled = m.cancel_cleanup(&p, apply(&preview), &g).await.unwrap();
    assert_eq!(cancelled.outcome, MaintenanceOutcome::Cancelled);
    assert_eq!(
        m.apply_cleanup(&p, apply(&preview), &g)
            .await
            .unwrap()
            .outcome,
        MaintenanceOutcome::Cancelled
    );
    let preview = cleanup(&m, &p, &g).await;
    let first = m.apply_cleanup(&p, apply(&preview), &g).await.unwrap(); // simulated lost transport ACK
    let reconciled = m.apply_cleanup(&p, apply(&preview), &g).await.unwrap();
    assert_eq!(first, reconciled);
    let mut wrong_revision = apply(&preview);
    wrong_revision.expected_revision += 1;
    let error = m.cancel_cleanup(&p, wrong_revision, &g).await.unwrap_err();
    assert_eq!(error.downcast_ref::<Failure>(), Some(&Failure::Conflict));
    g.0.store(false, Ordering::SeqCst);
    assert!(m.apply_cleanup(&p, apply(&preview), &g).await.is_err());
    assert_eq!(count(&f.database,"select count(*) from maintenance_audit where operation='cleanup' and outcome='applied'").await,1);
}
#[tokio::test]
async fn ordinary_export_filters_secret_session_run_and_private_replay_and_preserves_exact_text() {
    let (f, m, p, g) = fixture().await;
    exec(&f.database,"insert into auth_sessions(token_hash,user_id,expires_at,created_at) values('AUTH_SESSION_SENTINEL','owner',9999999999,1)").await;
    exec(&f.database,"insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,root_run_id,depth) values('history',1,'PROTECTED_RUN_SENTINEL','completed','completed','terminal','history',0)").await;
    let bundle = m
        .export(
            &p,
            ExportRequest {
                scope: BackupScope::BotTranscripts {
                    bot_id: "bot".into(),
                },
            },
            &g,
        )
        .await
        .unwrap();
    let json = serde_json::to_string(&bundle).unwrap();
    for sentinel in [
        "PROTECTED_CREDENTIAL_SENTINEL",
        "PROTECTED_REPLAY_SENTINEL",
        "AUTH_SESSION_SENTINEL",
        "PROTECTED_RUN_SENTINEL",
        "SECRET_TOOL_BODY",
        "FOREIGN_TRANSCRIPT",
    ] {
        assert!(!json.contains(sentinel));
    }
    let PortableData::Transcripts(chats) = bundle.data else {
        panic!("transcripts")
    };
    assert_eq!(chats[0].messages.len(), 1);
    assert_eq!(
        chats[0].messages[0].text.as_bytes(),
        "\r\n日本語 e\u{301} 👩🏽‍💻\r\n\n".as_bytes()
    );
    assert!(m
        .export(
            &p,
            ExportRequest {
                scope: BackupScope::BotTranscripts {
                    bot_id: "foreign-bot".into()
                }
            },
            &g
        )
        .await
        .is_err());
}
#[tokio::test]
async fn bot_export_scrubs_legacy_title_and_messages_before_sealing() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let (f, maintenance, principal, guard) = fixture().await;
    let saved = "cross-account-secret";
    let mut tx = f.database.write_transaction().await.unwrap();
    crate::storage::db::queries::providers::set_credential_in(&mut tx, "foreign", saved, 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let encoded = STANDARD.encode(saved);
    sqlx::query("update chats set title=$1 where id=1")
        .bind(format!("Title {saved}"))
        .execute(f.database.pool())
        .await
        .unwrap();
    sqlx::query("update messages set content=$1 where id=1")
        .bind(format!("Message {encoded}"))
        .execute(f.database.pool())
        .await
        .unwrap();
    let backup = maintenance
        .export(
            &principal,
            ExportRequest {
                scope: BackupScope::BotTranscripts {
                    bot_id: "bot".into(),
                },
            },
            &guard,
        )
        .await
        .unwrap();
    crate::storage::maintenance::backup::verify(&backup).unwrap();
    let PortableData::Transcripts(chats) = backup.data else {
        panic!("transcripts")
    };
    assert_eq!(chats[0].title, "Title [REDACTED]");
    assert_eq!(chats[0].messages[0].text, "Message [REDACTED]");
}

#[tokio::test]
async fn transcript_import_allocates_new_ids_verifies_preserves_draft_and_reconciles_same_preview()
{
    let (f, m, p, g) = fixture().await;
    let before = preservation_bytes(&f.database).await;
    let bundle = m
        .export(
            &p,
            ExportRequest {
                scope: BackupScope::BotTranscripts {
                    bot_id: "bot".into(),
                },
            },
            &g,
        )
        .await
        .unwrap();
    let preview = m
        .preview_import(
            &p,
            ImportPreviewRequest {
                backup: bundle.clone(),
                destination_bot_id: Some("bot".into()),
            },
            &g,
        )
        .await
        .unwrap();
    assert!(!preview.collisions.is_empty());
    assert!(preview.can_apply);
    let decisions: Vec<_> = preview
        .collisions
        .iter()
        .map(|item| ImportDecision {
            key: item.key.clone(),
            choice: ImportChoice::KeepBoth,
        })
        .collect();
    let request = preview.apply_request(&decisions, false);
    assert_eq!(
        m.apply_import(&p, preview.apply_request(&decisions, true), &g)
            .await
            .unwrap(),
        None
    );
    let imported = m
        .apply_import(&p, request.clone(), &g)
        .await
        .unwrap()
        .unwrap();
    assert!(imported.verified);
    assert_eq!(imported.new_chat_ids.len(), 1);
    assert!(imported.new_chat_ids[0] > 2);
    assert_eq!(
        m.apply_import(&p, preview.apply_request(&decisions, true), &g)
            .await
            .unwrap(),
        Some(imported.clone())
    );
    assert_eq!(
        m.cancel_import(&p, request.clone(), &g).await.unwrap(),
        imported
    );
    let mut changed = request;
    changed.decisions[0].choice = ImportChoice::Skip;
    assert!(m.apply_import(&p, changed, &g).await.is_err());
    let title: String = sqlx::query_scalar("select title from chats where id=$1")
        .bind(imported.new_chat_ids[0])
        .fetch_one(f.database.pool())
        .await
        .unwrap();
    assert_eq!(title, preview.collisions[0].copy_name);
    assert_eq!(preservation_bytes(&f.database).await, before);
    assert_eq!(
        count(&f.database, "select count(*) from composer_drafts").await,
        1
    );
    assert_eq!(count(&f.database, "select count(*) from chats").await, 3);

    let preview = m
        .preview_import(
            &p,
            ImportPreviewRequest {
                backup: bundle,
                destination_bot_id: Some("bot".into()),
            },
            &g,
        )
        .await
        .unwrap();
    let decisions: Vec<_> = preview
        .collisions
        .iter()
        .map(|item| ImportDecision {
            key: item.key.clone(),
            choice: ImportChoice::KeepBoth,
        })
        .collect();
    let request = preview.apply_request(&decisions, false);
    let cancelled = m.cancel_import(&p, request.clone(), &g).await.unwrap();
    assert_eq!(cancelled.outcome, MaintenanceOutcome::Cancelled);
    assert_eq!(
        m.apply_import(&p, request, &g).await.unwrap(),
        Some(cancelled)
    );
    assert_eq!(count(&f.database, "select count(*) from chats").await, 3);
}
#[tokio::test]
async fn changed_bot_a_b_a_binding_or_revocation_blocks_import() {
    for expected in [None, Some(Failure::Conflict), Some(Failure::Forbidden)] {
        let (f, m, p, g) = fixture().await;
        let bundle = m
            .export(
                &p,
                ExportRequest {
                    scope: BackupScope::BotTranscripts {
                        bot_id: "bot".into(),
                    },
                },
                &g,
            )
            .await
            .unwrap();
        let preview = m
            .preview_import(
                &p,
                ImportPreviewRequest {
                    backup: bundle,
                    destination_bot_id: Some("bot".into()),
                },
                &g,
            )
            .await
            .unwrap();
        assert_eq!(preview.collisions.len(), 1);
        let request = preview.apply_request(
            &[ImportDecision {
                key: preview.collisions[0].key.clone(),
                choice: ImportChoice::KeepBoth,
            }],
            false,
        );
        match expected {
            Some(Failure::Conflict) => {
                let mut bot = crate::storage::db::queries::bots::by_id(&f.database, "owner", "bot")
                    .await
                    .unwrap()
                    .unwrap();
                for name in ["changed", "Owned bot"] {
                    let mut draft: kanto_contracts::bots::NewBot =
                        serde_json::from_value(serde_json::to_value(&bot).unwrap()).unwrap();
                    draft.name = name.into();
                    bot = crate::storage::db::queries::bots::update(
                        &f.database,
                        "owner",
                        &kanto_contracts::bots::UpdateBot {
                            id: bot.id.clone(),
                            expected_revision: bot.revision,
                            draft,
                        },
                    )
                    .await
                    .unwrap()
                    .unwrap();
                }
            }
            Some(Failure::Forbidden) => g.0.store(false, Ordering::SeqCst),
            _ => {}
        }
        let applied = m.apply_import(&p, request, &g).await;
        if let Some(expected) = expected {
            assert_eq!(applied.unwrap_err().downcast_ref(), Some(&expected));
            assert_eq!(count(&f.database, "select count(*) from chats").await, 2);
        } else {
            assert_eq!(applied.unwrap().unwrap().new_chat_ids.len(), 1);
            assert_eq!(count(&f.database, "select count(*) from chats").await, 3);
        }
    }
}
#[tokio::test]
async fn profile_export_refuses_unrepresentable_saved_model_selections() {
    let (f, m, p, g) = fixture().await;
    let selections = [
        serde_json::json!({"kind":"pool_alias","pool_id":"pool","alias_id":"selected-y","revision":1}),
        serde_json::json!({"kind":"direct","provider_id":"openai","account_id":"specific-account","model_id":"selected-y","protocol":"OpenAiResponses"}),
    ];
    let original: String =
        sqlx::query_scalar("select payload from machine_configuration where id=1")
            .fetch_one(f.database.pool())
            .await
            .unwrap();
    for selection in selections {
        let mut payload: serde_json::Value = serde_json::from_str(&original).unwrap();
        payload["agents"][0]["provider"] = "stale-provider".into();
        payload["agents"][0]["model"] = "stale-x".into();
        payload["agents"][0]["model_selection"] = selection;
        sqlx::query("update machine_configuration set payload=$1 where id=1")
            .bind(payload.to_string())
            .execute(f.database.pool())
            .await
            .unwrap();
        let error = m
            .export(
                &p,
                ExportRequest {
                    scope: BackupScope::AgentProfiles,
                },
                &g,
            )
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("saved model selections"),
            "{error:#}"
        );
    }
}

#[tokio::test]
async fn profile_collisions_reject_and_noncolliding_import_keeps_unrelated_config_values() {
    let (f, m, p, g) = fixture().await;
    let profiles = m
        .export(
            &p,
            ExportRequest {
                scope: BackupScope::AgentProfiles,
            },
            &g,
        )
        .await
        .unwrap();
    let conflict = m
        .preview_import(
            &p,
            ImportPreviewRequest {
                backup: profiles,
                destination_bot_id: None,
            },
            &g,
        )
        .await
        .unwrap();
    assert!(!conflict.ready(&[]));
    assert!(m
        .apply_import(&p, conflict.apply_request(&[], false), &g)
        .await
        .is_err());
    let before = preservation_bytes(&f.database).await;
    let skips: Vec<_> = conflict
        .collisions
        .iter()
        .map(|item| ImportDecision {
            key: item.key.clone(),
            choice: ImportChoice::Skip,
        })
        .collect();
    assert!(m
        .apply_import(&p, conflict.apply_request(&skips, false), &g)
        .await
        .unwrap()
        .unwrap()
        .imported_agent_ids
        .is_empty());
    assert_eq!(preservation_bytes(&f.database).await, before);
    let new = backup::seal(
        PortableData::AgentProfiles(vec![PortableAgent {
            id: "new-import".into(),
            name: "New".into(),
            description: "exact".into(),
            instructions: " \r\n日本語\n ".into(),
            provider: "direct-provider".into(),
            model: "exact-model".into(),
            thinking_variant: "unknown-future".into(),
        }]),
        1,
    )
    .unwrap();
    let preview = m
        .preview_import(
            &p,
            ImportPreviewRequest {
                backup: new,
                destination_bot_id: None,
            },
            &g,
        )
        .await
        .unwrap();
    let result = m
        .apply_import(
            &p,
            ApplyImportRequest {
                preview_id: preview.id,
                expected_revision: preview.revision,
                decisions: Vec::new(),
                observe_only: false,
            },
            &g,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.imported_agent_ids, ["new-import"]);
    let after = preservation_bytes(&f.database).await;
    assert_eq!(
        (&after.1, &after.2, after.3, after.4),
        (&before.1, &before.2, before.3, before.4)
    );
    let existing: serde_json::Value = serde_json::from_str(&before.0).unwrap();
    let actual: serde_json::Value = serde_json::from_str(&after.0).unwrap();
    for (key, value) in existing.as_object().unwrap() {
        if key != "agents" && key != "revision" {
            assert_eq!(&actual[key], value);
        }
    }
    assert_eq!(
        actual["revision"].as_i64(),
        Some(existing["revision"].as_i64().unwrap() + 1)
    );
    let agent = actual["agents"].as_array().unwrap().last().unwrap();
    assert_eq!(agent["is_main_agent"], false);
    assert_eq!(agent["is_subagent"], false);
    assert_eq!(agent["prompt"], " \r\n日本語\n ");
}

#[tokio::test]
async fn replace_swaps_the_existing_agent_in_place_and_a_stale_preview_changes_nothing() {
    let (f, m, p, g) = fixture().await;
    let agents = |payload: &str| -> Vec<serde_json::Value> {
        serde_json::from_str::<serde_json::Value>(payload).unwrap()["agents"]
            .as_array()
            .unwrap()
            .clone()
    };
    let before = preservation_bytes(&f.database).await;
    let existing = agents(&before.0);
    let target = existing[0]["id"].as_str().unwrap().to_owned();
    let name = existing[0]["name"].as_str().unwrap().to_owned();
    async fn preview(
        m: &Maintenance,
        p: &Principal,
        g: &Guard,
        name: &str,
        prompt: &str,
    ) -> anyhow::Result<ImportPreview> {
        let backup = backup::seal(
            PortableData::AgentProfiles(vec![PortableAgent {
                id: "from-backup".into(),
                name: name.to_uppercase(),
                description: "imported".into(),
                instructions: prompt.into(),
                provider: "direct-provider".into(),
                model: "exact-model".into(),
                thinking_variant: "".into(),
            }]),
            1,
        )?;
        m.preview_import(
            p,
            ImportPreviewRequest {
                backup,
                destination_bot_id: None,
            },
            g,
        )
        .await
    }
    let replace = |preview: &ImportPreview| {
        let decisions: Vec<_> = preview
            .collisions
            .iter()
            .map(|item| ImportDecision {
                key: item.key.clone(),
                choice: ImportChoice::Replace,
            })
            .collect();
        preview.apply_request(&decisions, false)
    };

    // A preview made stale by another save fails whole and changes nothing.
    let stale = preview(&m, &p, &g, &name, "stale").await.unwrap();
    assert!(stale.collisions[0].can_replace);
    exec(
        &f.database,
        "update machine_configuration set revision=revision+1 where id=1",
    )
    .await;
    let bumped = preservation_bytes(&f.database).await;
    assert!(m.apply_import(&p, replace(&stale), &g).await.is_err());
    assert_eq!(preservation_bytes(&f.database).await, bumped);

    let fresh = preview(&m, &p, &g, &name, "fresh").await.unwrap();
    assert_eq!(fresh.collisions.len(), 1);
    assert!(fresh.collisions[0].can_replace);
    let result = m
        .apply_import(&p, replace(&fresh), &g)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.imported_agent_ids, [target.clone()]);
    let after = agents(&preservation_bytes(&f.database).await.0);
    assert_eq!(after.len(), existing.len());
    assert_eq!(after[0]["id"], target.as_str());
    assert_eq!(after[0]["name"], name.to_uppercase());
    assert_eq!(after[0]["prompt"], "fresh");
    assert_eq!(after[0]["is_main_agent"], false);
    assert_eq!(&after[1..], &existing[1..]);
}
#[tokio::test]
async fn redacted_diagnostic_audit_is_bounded_and_filters_untrusted_raw_records() {
    let (f, m, p, _) = fixture().await;
    exec(&f.database, "with recursive seed(at) as (select 1 union all select at+1 from seed where at<105) insert into maintenance_audit(principal_id,at,operation,outcome) select 'owner',at,'cleanup','previewed' from seed order by at").await;
    exec(&f.database,"insert into maintenance_audit(principal_id,at,operation,outcome) values('owner',106,'https://secret@host.test','RAW_PROTECTED_BODY')").await;
    const DRAFT: &str = "設定 👩‍💻 e\u{301}\r\n\r▎\n  trailing  \r\n";
    sqlx::query("update composer_drafts set text=$1 where principal_id='owner' and chat_id=1")
        .bind(DRAFT)
        .execute(f.database.pool())
        .await
        .unwrap();
    let bundle = m.diagnostics(&p, "diagnostics-runtime").await.unwrap();
    let metadata = bundle.runtime_metadata.as_ref().unwrap();
    assert_eq!(metadata.runtime_id, "diagnostics-runtime");
    assert_eq!(metadata.platform, std::env::consts::OS);
    fn contains(value: &serde_json::Value, needle: &str) -> bool {
        match value {
            serde_json::Value::String(text) => text.contains(needle),
            serde_json::Value::Array(values) => values.iter().any(|value| contains(value, needle)),
            serde_json::Value::Object(fields) => fields
                .iter()
                .any(|(key, value)| key.contains(needle) || contains(value, needle)),
            _ => false,
        }
    }

    let report = serde_json::to_value(&bundle).unwrap();
    for private in [
        DRAFT,
        "RAW_PROTECTED_BODY",
        "host.test",
        "PROTECTED_CREDENTIAL_SENTINEL",
    ] {
        assert!(!contains(&report, private));
    }
    assert_eq!(bundle.events.len(), 99);
    assert_eq!(bundle.events.first().unwrap().at, 105);
    assert_eq!(bundle.events.last().unwrap().at, 7);
}
#[tokio::test]
async fn transcript_collision_preview_never_reports_foreign_chat_existence() {
    let (_f, m, p, g) = fixture().await;
    let portable = |id| {
        backup::seal(
            PortableData::Transcripts(vec![PortableChat {
                source_id: id,
                title: "Imported".into(),
                messages: vec![],
            }]),
            1,
        )
        .unwrap()
    };
    for id in [2, 999] {
        let preview = m
            .preview_import(
                &p,
                ImportPreviewRequest {
                    backup: portable(id),
                    destination_bot_id: Some("bot".into()),
                },
                &g,
            )
            .await
            .unwrap();
        assert!(
            preview.collisions.is_empty(),
            "foreign and missing source IDs must be indistinguishable"
        );
        assert!(preview.can_apply);
    }
    let owned = m
        .preview_import(
            &p,
            ImportPreviewRequest {
                backup: portable(1),
                destination_bot_id: Some("bot".into()),
            },
            &g,
        )
        .await
        .unwrap();
    assert_eq!(owned.collisions.len(), 1);
}

#[tokio::test]
async fn infrastructure_effect_rechecks_role_and_continuation_under_writer() {
    for revoke_role in [false, true] {
        let (f, m, p, g) = fixture().await;
        if revoke_role {
            exec(
                &f.database,
                "update users set role='member' where id='owner'",
            )
            .await;
        } else {
            g.0.store(false, Ordering::SeqCst);
        }
        let called = AtomicBool::new(false);
        assert!(m
            .apply_infrastructure(&p, 1, &g, async {
                called.store(true, Ordering::SeqCst);
                Ok(())
            })
            .await
            .is_err());
        assert!(!called.load(Ordering::SeqCst));
        assert_eq!(super::gate(&f.database).await.unwrap(), (1, "idle".into()));
    }
}

#[tokio::test]
async fn infrastructure_write_failure_can_be_retried_and_stale_revisions_are_refused() {
    let (f, m, p, g) = fixture().await;
    // Existing interrupted records must not permanently disable local writes.
    exec(
        &f.database,
        "update infrastructure_write_gate set state='unknown'",
    )
    .await;
    assert!(m
        .apply_infrastructure(&p, 1, &g, async {
            anyhow::bail!("disposable filesystem failure")
        })
        .await
        .is_err());
    assert_eq!(
        m.infrastructure_revision(&p).await.unwrap(),
        (1, "idle".into())
    );
    m.apply_infrastructure(&p, 1, &g, async { Ok(()) })
        .await
        .unwrap();
    assert_eq!(
        m.infrastructure_revision(&p).await.unwrap(),
        (2, "idle".into())
    );
    let called = AtomicBool::new(false);
    assert!(m
        .apply_infrastructure(&p, 1, &g, async {
            called.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await
        .is_err());
    assert!(!called.load(Ordering::SeqCst));
}
