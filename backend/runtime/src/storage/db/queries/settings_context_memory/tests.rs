use super::*;
use crate::{
    credentials::store::CredentialStore, identity::Principal, memory::service::MemoryService,
};
use kanto_contracts::memory::{
    MemoryKind, MemoryLayers, MemoryScope, MemorySettings, RememberMemoryRequest,
};

// The administrator, chats and project ownership the memory queries read. Chats 7
// and 8 are in projects 10 and 20, both owned by "owner".
async fn fixture() -> Database {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    for q in [
        "create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)",
        "create table users(id text primary key,role text,enabled boolean)",
        "insert into users values('owner','admin',1),('other','admin',1)",
        "create table projects(id integer primary key)",
        "create table project_owners(project_id integer,principal_id text)",
        "create table bots(id integer primary key,principal_id text)",
        "create table chats(id integer primary key,project_id integer)",
        "create table chat_bots(chat_id integer,bot_id text,position integer)",
        "create table task_executions(run_id text,principal_id text)",
        "create table agent_runs(id text,root_run_id text,chat_id integer,previous_run_id text,request_json text)",
        "insert into projects values(10),(20)",
        "insert into project_owners values(10,'owner'),(20,'owner')",
        "insert into chats values(7,10),(8,20)",
    ] {
        sqlx::query(q).execute(db.pool()).await.unwrap();
    }
    crate::storage::db::queries::memory::migrate_memory(&db)
        .await
        .unwrap();
    db
}

fn principal() -> Principal {
    Principal::verified("owner".into(), "admin".into())
}

fn snapshot(revision: i64, mode: MemoryLayers) -> MemorySettingsSnapshot {
    MemorySettingsSnapshot {
        revision,
        settings: MemorySettings {
            layers: mode,
            ..Default::default()
        },
    }
}

#[tokio::test]
async fn revision_compare_and_swap_refuses_a_stale_save() {
    let db = fixture().await;
    let initial = settings(&db, "owner").await.unwrap();
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.settings.layers, MemoryLayers::FOLDER);
    let saved = save_settings(&db, "owner", &snapshot(0, MemoryLayers::LEARNER))
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
    assert!(
        save_settings(&db, "owner", &snapshot(0, MemoryLayers::LEARNER))
            .await
            .is_err(),
        "a save based on revision 0 is stale once revision 1 exists"
    );
    assert_eq!(
        settings(&db, "owner").await.unwrap().settings.layers,
        MemoryLayers::LEARNER
    );
}

#[tokio::test]
async fn captured_policy_is_not_revived_by_a_round_trip_to_the_same_settings() {
    let db = fixture().await;
    let direct = save_settings(&db, "owner", &snapshot(0, MemoryLayers::LEARNER))
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    let captured = capture_for_admission(&mut tx, "owner", 7)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    let off = save_settings(&db, "owner", &snapshot(direct.revision, MemoryLayers::OFF))
        .await
        .unwrap();
    save_settings(
        &db,
        "owner",
        &MemorySettingsSnapshot {
            revision: off.revision,
            settings: captured.settings.clone(),
        },
    )
    .await
    .unwrap();
    // The settings are equal again, but the revision moved on, so the run's captured
    // snapshot is still refused.
    let mut tx = db.write_transaction().await.unwrap();
    assert!(require_captured_settings(&mut tx, &captured).await.is_err());
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn inspection_pages_stay_inside_the_chat_scope() {
    let root = crate::storage::db::test_support::TestDirectory::new();
    let db = fixture().await;
    let credential_store = CredentialStore::open_in(&*root).unwrap();
    let principal = principal();
    let first_chat =
        MemoryService::for_principal(&db, &root, &credential_store, &principal, Some(7))
            .await
            .unwrap();
    let revision = first_chat.settings_snapshot().await.unwrap().revision;
    first_chat
        .save_settings_snapshot(snapshot(revision, MemoryLayers::LEARNER))
        .await
        .unwrap();
    for (chat, title, scope) in [
        (7, "Project ten", MemoryScope::Project),
        (8, "Project twenty", MemoryScope::Project),
        (7, "This chat", MemoryScope::Session),
        (7, "Everyone", MemoryScope::User),
    ] {
        MemoryService::for_principal(&db, &root, &credential_store, &principal, Some(chat))
            .await
            .unwrap()
            .remember(RememberMemoryRequest {
                chat_id: chat,
                title: title.into(),
                folder: String::new(),
                kind: MemoryKind::Fact,
                when: None,
                content: title.into(),
                pinned: false,
                scope: Some(scope),
                mutation_id: format!("scope-{title}"),
                call_id: None,
                provenance: Some("user".into()),
            })
            .await
            .unwrap();
    }
    let first = inspect(&db, "owner", 7, "", None, 1).await.unwrap();
    assert_eq!(first.records.len(), 1);
    assert!(first.more, "a page of one reports that more records follow");
    let after = first.records[0].id.clone();
    let rest = inspect(&db, "owner", 7, "", Some(&after), 10)
        .await
        .unwrap();
    let mut titles = first
        .records
        .iter()
        .chain(rest.records.iter())
        .map(|record| record.title.as_str())
        .collect::<Vec<_>>();
    titles.sort_unstable();
    assert_eq!(titles, ["Everyone", "Project ten", "This chat"]);
    let none = inspect(&db, "owner", 0, "", None, 10).await.unwrap();
    let titles = none
        .records
        .iter()
        .map(|record| record.title.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        titles,
        ["Everyone"],
        "no chat shows only the user's own memories"
    );

    // The Settings knowledge search is a different view: no chat required, no
    // session facts, and project selection and ownership both apply.
    let found = search_knowledge(&db, "owner", Some("project:20"), "project", None)
        .await
        .unwrap();
    assert_eq!(found.facts.len(), 1);
    assert_eq!(found.facts[0].scope, "project:20");
    assert_eq!(found.facts[0].text, "Project twenty");
    let all = search_knowledge(&db, "owner", None, "", None)
        .await
        .unwrap();
    assert_eq!(all.facts.len(), 3);
    let foreign = search_knowledge(&db, "other", Some("project:20"), "", None)
        .await
        .unwrap();
    assert!(foreign.facts.is_empty());
}

#[tokio::test]
async fn embedding_setup_is_single_flight_and_recovery_never_replays() {
    let db = fixture().await;
    let descriptor = kanto_contracts::memory::LOCAL_MINILM_ID;
    let saved = save_settings(
        &db,
        "owner",
        &MemorySettingsSnapshot {
            revision: 0,
            settings: MemorySettings {
                layers: MemoryLayers::LEARNER,
                embedding_descriptor: Some(descriptor.into()),
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    let refused = claim_initialization(&db, "owner", "stale-op", saved.revision - 1, descriptor)
        .await
        .unwrap_err();
    assert!(refused.is::<EmbeddingRevisionConflict>());
    assert!(initialization(&db, "owner", "stale-op").await.is_err());
    assert!(
        claim_initialization(&db, "owner", "op-1", saved.revision, descriptor)
            .await
            .unwrap()
    );
    assert!(
        !claim_initialization(&db, "owner", "op-1", saved.revision, descriptor)
            .await
            .unwrap(),
        "the same operation identity is observed, not claimed twice"
    );
    start_initialization(&db, "owner", "op-1").await.unwrap();
    assert!(
        claim_initialization(&db, "owner", "op-2", saved.revision, descriptor)
            .await
            .is_err(),
        "a different operation cannot claim the same active descriptor"
    );
    assert!(initialization(&db, "owner", "op-2").await.is_err());
    assert_eq!(recover_initializations(&db).await.unwrap(), 1);
    assert_eq!(
        initialization(&db, "owner", "op-1").await.unwrap().state,
        kanto_contracts::memory::EmbeddingInitializationState::Failed
    );
    assert!(
        claim_initialization(&db, "owner", "op-2", saved.revision, descriptor)
            .await
            .unwrap(),
        "a restart ends the interrupted attempt, so a new explicit initialization can start"
    );
}

#[tokio::test]
async fn local_rebuild_resets_existing_jobs_only_in_the_requested_scope() {
    let db = fixture().await;
    let descriptor = kanto_contracts::memory::LOCAL_MINILM_ID;
    let mut selected = snapshot(0, MemoryLayers::LEARNER);
    selected.settings.embedding_descriptor = Some(descriptor.into());
    let saved = save_settings(&db, "owner", &selected).await.unwrap();
    for (id, scope, scope_id, owner) in [
        ("mine", "user", 0, "owner"),
        ("not-mine", "user", 0, "other"),
        ("in-chat", "session", 7, ""),
        ("other-chat", "session", 8, ""),
        ("leased", "user", 0, "owner"),
    ] {
        sqlx::query("insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,kind,content,lifecycle,provenance_json,sources_json)
            values($1,1,$2,$3,$4,'test','decision','text','active','{}','[]')")
            .bind(id).bind(scope).bind(scope_id).bind(owner).execute(db.pool()).await.unwrap();
    }
    sqlx::query("insert into embedding_jobs(id,memory_id,memory_version,embedding_space,action,state,attempts) values
        ('legacy-id','mine',1,$1,'upsert','committed',2),
        ('running-id','leased',1,$1,'upsert','leased',1)")
        .bind(descriptor).execute(db.pool()).await.unwrap();
    let request = kanto_contracts::memory::ReembedMemory {
        operation_id: "local-start-over".into(),
        revision: saved.revision,
        chat_id: Some(7),
    };
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        records::rebuild_local_index(&mut tx, "owner", &request)
            .await
            .unwrap(),
        2
    );
    tx.commit().await.unwrap();
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("select id,memory_id,state from embedding_jobs order by memory_id")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(
        rows,
        vec![
            (
                format!("emb_in-chat_1_upsert_{descriptor}"),
                "in-chat".into(),
                "pending".into()
            ),
            ("running-id".into(), "leased".into(), "leased".into()),
            ("legacy-id".into(), "mine".into(), "pending".into()),
        ]
    );
    sqlx::query("update embedding_jobs set state='committed' where id='legacy-id'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        records::rebuild_local_index(&mut tx, "owner", &request)
            .await
            .unwrap(),
        2
    );
    tx.commit().await.unwrap();
    let state: String = sqlx::query_scalar("select state from embedding_jobs where id='legacy-id'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(
        state, "committed",
        "same intent must not start another rebuild"
    );
}

#[tokio::test]
async fn rebuild_and_index_without_a_chat_cover_every_owned_memory() {
    let db = fixture().await;
    let descriptor = kanto_contracts::memory::LOCAL_MINILM_ID;
    let mut selected = snapshot(0, MemoryLayers::LEARNER);
    selected.settings.embedding_descriptor = Some(descriptor.into());
    let saved = save_settings(&db, "owner", &selected).await.unwrap();
    for (id, scope, scope_id, owner) in [
        ("mine", "user", 0, "owner"),
        ("not-mine", "user", 0, "other"),
        ("in-chat", "session", 7, ""),
        ("other-chat", "session", 8, ""),
    ] {
        sqlx::query("insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,kind,content,lifecycle,provenance_json,sources_json)
            values($1,1,$2,$3,$4,'test','decision','text','active','{}','[]')")
            .bind(id).bind(scope).bind(scope_id).bind(owner).execute(db.pool()).await.unwrap();
    }
    let request = kanto_contracts::memory::ReembedMemory {
        operation_id: "rebuild-everything".into(),
        revision: saved.revision,
        chat_id: None,
    };
    let mut tx = db.write_transaction().await.unwrap();
    // Both chats are the owner's; the other user's memory is not.
    assert_eq!(
        records::rebuild_local_index(&mut tx, "owner", &request)
            .await
            .unwrap(),
        3
    );
    tx.commit().await.unwrap();
    let queued: Vec<String> = sqlx::query_scalar(
        "select memory_id from embedding_jobs where state='pending' order by memory_id",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(queued, ["in-chat", "mine", "other-chat"]);
    assert_eq!(index_state(&db, "owner", None).await.unwrap().pending, 3);
    assert_eq!(index_state(&db, "owner", Some(7)).await.unwrap().pending, 2);
    let mut tx = db.write_transaction().await.unwrap();
    let in_chat = kanto_contracts::memory::ReembedMemory {
        chat_id: Some(7),
        ..request.clone()
    };
    assert!(
        records::rebuild_local_index(&mut tx, "owner", &in_chat)
            .await
            .is_err(),
        "one operation id cannot change its scope"
    );
}

// A task owned by another administrator keeps its worker's chat closed to this
// administrator after the task is continued, because the continuation's attempt
// is linked back through previous_run_id.
#[tokio::test]
async fn a_continued_task_keeps_its_worker_chat_closed() {
    let db = fixture().await;
    for q in [
        "insert into agent_runs(id,root_run_id,chat_id) values('task-1',null,7)",
        "insert into agent_runs(id,root_run_id,chat_id) values('worker','task-1',8)",
        "insert into task_executions values('task-1','other')",
    ] {
        sqlx::query(q).execute(db.pool()).await.unwrap();
    }
    let mut tx = db.write_transaction().await.unwrap();
    assert!(authorize(&mut tx, "owner", Some(8)).await.is_err());
    tx.commit().await.unwrap();
    for q in [
        "insert into agent_runs(id,root_run_id,chat_id,previous_run_id) values('task-2',null,7,'task-1')",
        "update task_executions set run_id='task-2' where run_id='task-1'",
    ] {
        sqlx::query(q).execute(db.pool()).await.unwrap();
    }
    let mut tx = db.write_transaction().await.unwrap();
    assert!(authorize(&mut tx, "owner", Some(8)).await.is_err());
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn unrelated_setting_save_does_not_duplicate_an_indexed_revision() {
    let db = fixture().await;
    let mut value = snapshot(0, MemoryLayers::LEARNER);
    value.settings.embedding_descriptor = Some("local-test".into());
    value = save_settings(&db, "owner", &value).await.unwrap();
    sqlx::query("insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,kind,content,lifecycle,provenance_json,sources_json) values('indexed',1,'user',0,'owner','Title','fact','Content','active','\"fixture\"','[]')").execute(db.pool()).await.unwrap();
    sqlx::query("insert into embedding_jobs(id,memory_id,memory_version,embedding_space,action,state) values('emb_indexed','indexed',1,'local-test','upsert','committed')").execute(db.pool()).await.unwrap();
    value.settings.layers.file = !value.settings.layers.file;
    save_settings(&db, "owner", &value).await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "select count(*) from embedding_jobs where memory_id='indexed' and action='upsert'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(count, 1);
    value = settings(&db, "owner").await.unwrap();
    value.settings.embedding_descriptor = Some("another-space".into());
    save_settings(&db, "owner", &value).await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "select count(*) from embedding_jobs where memory_id='indexed' and action='upsert'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(count, 2, "a genuinely new space still needs indexing");
}

#[tokio::test]
async fn inspection_and_tool_search_use_the_same_unicode_case_matching() {
    let db = fixture().await;
    for (index, (upper, lower)) in [("ЦВЕТ", "цвет"), ("ΑΘΉΝΑ", "αθήνα"), ("ÉCOLE", "école")]
        .into_iter()
        .enumerate()
    {
        for field in ["title", "content"] {
            let id = format!("{index}-{field}");
            sqlx::query("insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,kind,content,lifecycle,provenance_json,sources_json) values($1,1,'user',0,'owner',$2,'fact',$3,'active','\"fixture\"','[]')")
                .bind(&id).bind(if field == "title" { upper } else { "" }).bind(if field == "content" { upper } else { "" }).execute(db.pool()).await.unwrap();
        }
        let page = inspect(&db, "owner", 7, lower, None, 10).await.unwrap();
        assert_eq!(page.records.len(), 2, "inspection: {lower}");
        let results = records::search_visible(&db, "owner", 7, lower, None, 10, false)
            .await
            .unwrap();
        assert_eq!(results.len(), 2, "tool search: {lower}");
    }
}
