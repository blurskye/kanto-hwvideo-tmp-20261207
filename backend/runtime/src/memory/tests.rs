//! Service-level memory tests: the run profile in each mode, the tool surface per
//! mode, the record operations, the File-mode memory file and the memory agent's
//! tool set. Each test runs against the installed schema and the same service
//! boundary that runs and tools use.
use crate::credentials::store::CredentialStore;
use crate::identity::Principal;
use crate::memory::file;
use crate::memory::service::MemoryService;
use crate::storage::db::queries::memory as memory_queries;
use crate::storage::db::{queries, test_support, Database};
use kanto_contracts::memory::MemorySettingsSnapshot;
use kanto_contracts::memory::{
    MemoryKind, MemoryLayers, MemoryScope, MemorySettings, RememberMemoryRequest, StoredMemory,
    UpdateMemoryRequest,
};
use std::path::PathBuf;

// Chats 7 and 8 belong to different projects; chat 9 has no project.
struct Fixture {
    database: Database,
    root: PathBuf,
    credential_store: CredentialStore,
    principal: Principal,
    _database_fixture: test_support::Fixture,
}

impl Fixture {
    async fn new() -> Self {
        let fixture = test_support::Fixture::canonical().await;
        let database = fixture.database.clone();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        test_support::seed_user(&database, "owner").await;
        for chat in [7, 8, 9] {
            test_support::seed_chat(&database, chat).await;
        }
        let mut tx = database.write_transaction().await.unwrap();
        for (chat, name) in [(7, "first"), (8, "second")] {
            let directory = fixture.root.join(name);
            std::fs::create_dir(&directory).unwrap();
            let project = queries::projects::create_owned_project(
                &mut tx,
                name,
                directory.to_str().unwrap(),
                "owner",
            )
            .await
            .unwrap();
            queries::conversations::chats::set_chat_project(&mut tx, Some(project), chat)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        let root = fixture.root.clone();
        let credential_store = CredentialStore::open_in(&root).unwrap();
        Self {
            database,
            root,
            credential_store,
            principal: Principal::verified("owner".into(), "admin".into()),
            _database_fixture: fixture,
        }
    }

    async fn service(&self, chat: i64) -> MemoryService<'_> {
        MemoryService::for_principal(
            &self.database,
            &self.root,
            &self.credential_store,
            &self.principal,
            Some(chat),
        )
        .await
        .unwrap()
    }

    // Saves the memory settings through the same revision-checked writer the
    // Settings page uses, and returns the saved settings.
    async fn set_mode(&self, mode: MemoryLayers) -> MemorySettings {
        let service = self.service(7).await;
        let revision = service.settings_snapshot().await.unwrap().revision;
        let settings = MemorySettings {
            layers: mode,
            agent_model: None,
            embedding_descriptor: None,
            provider_embedding: None,
        };
        service
            .save_settings_snapshot(MemorySettingsSnapshot {
                revision,
                settings: settings.clone(),
            })
            .await
            .unwrap();
        settings
    }

    async fn current_settings(&self) -> MemorySettings {
        self.service(7)
            .await
            .settings_snapshot()
            .await
            .unwrap()
            .settings
    }

    async fn remember(
        &self,
        chat: i64,
        title: &str,
        folder: &str,
        scope: MemoryScope,
        pinned: bool,
        content: &str,
    ) -> StoredMemory {
        self.service(chat)
            .await
            .remember(RememberMemoryRequest {
                chat_id: chat,
                title: title.into(),
                folder: folder.into(),
                kind: MemoryKind::Fact,
                when: None,
                content: content.into(),
                pinned,
                scope: Some(scope),
                mutation_id: format!("test-{title}"),
                call_id: None,
                provenance: Some("user".into()),
            })
            .await
            .unwrap()
    }

    async fn profile_text(&self, chat: i64) -> Option<String> {
        let settings = self.current_settings().await;
        let project = queries::conversations::chat_project_id(&self.database, chat)
            .await
            .unwrap();
        self.service(chat)
            .await
            .profile(chat, project, &settings)
            .await
            .unwrap()
            .map(|profile| profile.text)
    }

    async fn tool(&self, chat: i64, arguments: serde_json::Value) -> anyhow::Result<String> {
        self.service(chat)
            .await
            .execute_test_record_tool(chat, &arguments)
            .await
    }
}

#[tokio::test]
async fn fixture_removes_owned_files_on_success_and_unwind() {
    for panic in [false, true] {
        let fixture = Fixture::new().await;
        let path = fixture.root.clone();
        assert!(path.is_dir());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _fixture = fixture;
            if panic {
                panic!("fixture unwind");
            }
        }));
        assert_eq!(result.is_err(), panic);
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn semantic_limit_counts_only_current_visible_folder_matches() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    let other_project = fixture
        .remember(
            8,
            "Other project",
            "wanted",
            MemoryScope::Project,
            false,
            "x",
        )
        .await;
    let other_folder = fixture
        .remember(
            7,
            "Other folder",
            "elsewhere",
            MemoryScope::Project,
            false,
            "x",
        )
        .await;
    let wanted = fixture
        .remember(
            7,
            "Wanted",
            "wanted/nested",
            MemoryScope::Project,
            false,
            "x",
        )
        .await;
    for (memory, version, vector) in [
        (&other_project, 1, vec![1.0, 0.0]),
        (&other_folder, 1, vec![0.99, 0.01]),
        (&wanted, 99, vec![0.98, 0.02]),
        (&wanted, 1, vec![0.9, 0.1]),
    ] {
        crate::memory::vector_store::upsert(
            &fixture.credential_store,
            &fixture.root,
            "filter-test",
            2,
            &memory.id,
            version,
            vector,
        )
        .unwrap();
    }
    let service = fixture.service(7).await;
    let lifecycle = crate::resources::RuntimeLifecycle::new_shared();
    let found = service
        .ranked_memories(7, "filter-test", 2, vec![1.0, 0.0], None, 1, &lifecycle)
        .await
        .unwrap();
    assert_eq!(found[0].id, other_folder.id);
    let found = service
        .ranked_memories(
            7,
            "filter-test",
            2,
            vec![1.0, 0.0],
            Some("wanted"),
            1,
            &lifecycle,
        )
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, wanted.id);
    assert_eq!(found[0].version, 1);
}

#[tokio::test]
async fn learner_profile_lists_visible_pinned_memories_in_scope_order() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    fixture
        .remember(7, "Name", "personal", MemoryScope::User, true, "Ada")
        .await;
    fixture
        .remember(
            7,
            "Rust style",
            "prefs/coding/rust",
            MemoryScope::Project,
            true,
            "Use clippy",
        )
        .await;
    fixture
        .remember(
            7,
            "Chat goal",
            "",
            MemoryScope::Session,
            true,
            "Plan the release",
        )
        .await;
    fixture
        .remember(
            7,
            "Hobby",
            "personal/hobbies",
            MemoryScope::User,
            false,
            "Climbing",
        )
        .await;
    fixture
        .remember(
            8,
            "Other project",
            "",
            MemoryScope::Project,
            true,
            "Not for chat 7",
        )
        .await;

    let profile = fixture.profile_text(7).await.expect("a profile");
    assert!(profile.starts_with("What you know about the user."));
    assert!(profile.contains("Ada"));
    assert!(profile.contains("Use clippy"));
    assert!(profile.contains("Plan the release"));
    assert!(
        !profile.contains("Climbing"),
        "unpinned memories stay out of the profile"
    );
    assert!(
        !profile.contains("Not for chat 7"),
        "another project's memory is not visible"
    );
    let ada = profile.find("Ada").unwrap();
    let clippy = profile.find("Use clippy").unwrap();
    let release = profile.find("Plan the release").unwrap();
    assert!(
        ada < clippy && clippy < release,
        "user, then project, then session"
    );
}

#[tokio::test]
async fn profile_does_not_recall_a_project_other_than_the_admitted_one() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    fixture
        .remember(7, "Global", "", MemoryScope::User, true, "User preference")
        .await;
    fixture
        .remember(
            8,
            "Other",
            "",
            MemoryScope::Project,
            true,
            "Other project fact",
        )
        .await;
    let admitted = queries::conversations::chat_project_id(&fixture.database, 7)
        .await
        .unwrap();
    assert!(admitted.is_some());
    let settings = fixture.current_settings().await;
    let profile = fixture
        .service(8)
        .await
        .profile(8, admitted, &settings)
        .await
        .unwrap()
        .unwrap();
    assert!(profile.text.contains("User preference"));
    assert!(!profile.text.contains("Other project fact"));
}

#[tokio::test]
async fn profile_caps_automatic_pinned_context() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    let long = "x".repeat(3000);
    for index in 0..10 {
        let stored = fixture
            .remember(
                7,
                &format!("Memory {index}"),
                "",
                MemoryScope::User,
                true,
                &long,
            )
            .await;
        // updated_at has one-second resolution, so give each record its own time.
        // The profile lists the newest records first, so Memory 9 is the newest.
        sqlx::query("update memory_versions set updated_at=$1 where id=$2")
            .bind(format!("2026-10-14 00:00:{index:02}"))
            .bind(&stored.id)
            .execute(fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    }
    let settings = fixture.current_settings().await;
    let profile = fixture
        .service(7)
        .await
        .profile(7, None, &settings)
        .await
        .unwrap()
        .expect("a profile");
    assert!(
        profile.text.len() <= 8_100,
        "the profile stays within the budget"
    );
    assert!(profile.text.contains("Memory 9"));
    assert!(!profile.text.contains("Memory 0"));
    assert!(profile.records.len() < 10);
}

#[tokio::test]
async fn user_scope_memories_appear_in_chats_of_every_project_and_no_project() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    fixture
        .remember(
            7,
            "Language",
            "prefs",
            MemoryScope::User,
            true,
            "Writes Rust",
        )
        .await;
    for chat in [7, 8, 9] {
        let profile = fixture.profile_text(chat).await.expect("a profile");
        assert!(
            profile.contains("Writes Rust"),
            "chat {chat} sees the user memory"
        );
    }
}

#[tokio::test]
async fn a_question_finds_memories_by_its_words_best_match_first() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    fixture
        .remember(7, "Colour", "", MemoryScope::User, false, "Likes indigo")
        .await;
    fixture
        .remember(
            7,
            "Favourite colour",
            "",
            MemoryScope::User,
            false,
            "Favourite colour is green",
        )
        .await;
    fixture
        .remember(7, "Editor", "", MemoryScope::User, false, "Uses helix")
        .await;
    let found = fixture
        .tool(
            7,
            serde_json::json!({"operation":"search","query":"What is my favourite colour?"}),
        )
        .await
        .unwrap();
    let green = found.find("green").expect("the closest memory is found");
    let indigo = found
        .find("indigo")
        .expect("a memory with one word is found");
    assert!(green < indigo, "more matching words come first: {found}");
    assert!(!found.contains("helix"));
}

#[tokio::test]
async fn off_has_no_profile_and_no_memory_operation() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    fixture
        .remember(7, "Name", "", MemoryScope::User, true, "Ada")
        .await;
    fixture.set_mode(MemoryLayers::OFF).await;
    assert!(fixture.profile_text(7).await.is_none());
    let refused = fixture
        .tool(7, serde_json::json!({"operation":"search","query":"Ada"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("Memory records are not used in the current memory mode"));
}

#[tokio::test]
async fn file_profile_reads_the_memory_file_and_never_the_records() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    fixture
        .remember(
            7,
            "Record only",
            "",
            MemoryScope::User,
            true,
            "Lives in a record",
        )
        .await;
    fixture.set_mode(MemoryLayers::FOLDER).await;
    let path = file::path(&fixture.root, "owner").unwrap();
    file::save(&path, "Prefers tabs over spaces", || Ok(())).unwrap();

    let profile = fixture.profile_text(7).await.expect("a profile");
    assert!(profile.starts_with("What you know about the user."));
    assert!(profile.contains("- Prefers tabs over spaces"));
    assert!(!profile.contains("Lives in a record"));
    assert!(!profile.contains("Saved folders"));
}

#[tokio::test]
async fn file_profile_caps_automatic_context() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::FOLDER).await;
    let path = file::path(&fixture.root, "owner").unwrap();
    for index in 0..300 {
        file::save(
            &path,
            &format!("Fact number {index} about the user"),
            || Ok(()),
        )
        .unwrap();
    }
    let profile = fixture.profile_text(7).await.expect("a profile");
    assert!(profile.len() <= 8_250, "the prompt stays within the budget");
    assert!(profile.contains("- Fact number 0 about the user"));
    assert!(!profile.contains("- Fact number 299 about the user"));
    assert!(
        profile.contains("Tighten it"),
        "the agent is told the file must be tightened"
    );
    let found = file::search(&path, "Fact number 299 about the user").unwrap();
    assert_eq!(found, "- Fact number 299 about the user\n");
}

#[tokio::test]
async fn file_mode_refuses_record_operations() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::FOLDER).await;
    let refused = fixture
        .tool(7, serde_json::json!({"operation":"view","id":"record-id"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("Memory records are not used"));
    let remember = fixture
        .service(7)
        .await
        .remember(RememberMemoryRequest {
            chat_id: 7,
            title: "Record".into(),
            folder: String::new(),
            kind: MemoryKind::Fact,
            when: None,
            content: "Not a file line".into(),
            pinned: false,
            scope: Some(MemoryScope::User),
            mutation_id: "file-refuses".into(),
            call_id: None,
            provenance: None,
        })
        .await;
    assert!(remember.is_err(), "file mode never writes records");
}

#[tokio::test]
async fn save_and_update_round_trip_folder_pinned_and_when() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    let saved = fixture
        .service(7)
        .await
        .remember(RememberMemoryRequest {
            chat_id: 7,
            title: "Allergy".into(),
            folder: "personal/health".into(),
            kind: MemoryKind::Fact,
            when: Some("When ordering food".into()),
            content: "Allergic to peanuts".into(),
            pinned: true,
            scope: Some(MemoryScope::User),
            mutation_id: "save-allergy".into(),
            call_id: None,
            provenance: Some("user".into()),
        })
        .await
        .unwrap();
    assert_eq!(saved.folder, "personal/health");
    assert!(saved.pinned);
    assert_eq!(saved.when.as_deref(), Some("When ordering food"));

    let updated = fixture
        .service(7)
        .await
        .update(UpdateMemoryRequest {
            chat_id: 7,
            id: saved.id.clone(),
            expected_version: saved.version,
            title: "Allergy (peanuts)".into(),
            folder: "personal/health/allergies".into(),
            kind: MemoryKind::Lesson,
            when: None,
            content: "Allergic to peanuts and tree nuts".into(),
            pinned: false,
            mutation_id: "update-allergy".into(),
            provenance: Some("user".into()),
        })
        .await
        .unwrap();
    let stored = memory_queries::load_memory(&fixture.database, &saved.id, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored, updated);
    assert_eq!(stored.version, saved.version + 1);
    assert_eq!(stored.folder, "personal/health/allergies");
    assert!(!stored.pinned);
    assert_eq!(stored.when, None);
    assert_eq!(stored.kind, MemoryKind::Lesson);
}

#[tokio::test]
async fn correction_uses_current_chat_and_forget_replays_immutable_intent() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    let saved = fixture
        .remember(7, "Project fact", "", MemoryScope::Project, false, "old")
        .await;
    let first = queries::conversations::chat_project_id(&fixture.database, 7)
        .await
        .unwrap();
    let second = queries::conversations::chat_project_id(&fixture.database, 8)
        .await
        .unwrap();
    test_support::seed_chat(&fixture.database, 11).await;
    let mut tx = fixture.database.write_transaction().await.unwrap();
    queries::conversations::chats::set_chat_project(&mut tx, second, 7)
        .await
        .unwrap();
    queries::conversations::chats::set_chat_project(&mut tx, first, 11)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let updated = fixture
        .tool(
            11,
            serde_json::json!({
                "operation":"update", "id":saved.id, "expected_version":1, "content":"corrected"
            }),
        )
        .await
        .unwrap();
    assert!(updated.contains("v2"));
    let current = memory_queries::load_memory(&fixture.database, &saved.id, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.sources.len(), 1);
    assert_eq!(current.sources[0].chat_id, 11);
    assert_eq!(current.sources[0].call_id.as_deref(), Some("call-1"));
    let historical = memory_queries::load_memory(&fixture.database, &saved.id, Some(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(historical.sources[0].chat_id, 7);
    let service = fixture.service(11).await;
    let arguments = serde_json::json!({"operation":"forget", "id":saved.id, "expected_version":current.version});
    let first = service
        .clone()
        .execute_test_record_tool_with_id(11, "forget-call", &arguments)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("select count(*) from embedding_jobs")
        .fetch_one(fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    assert_eq!(
        service
            .clone()
            .execute_test_record_tool_with_id(11, "forget-call", &arguments)
            .await
            .unwrap(),
        first
    );
    assert_eq!(
        memory_queries::load_memory(&fixture.database, &saved.id, None)
            .await
            .unwrap()
            .unwrap()
            .version,
        3
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from embedding_jobs")
            .fetch_one(fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap(),
        count
    );
    let other = serde_json::json!({"operation":"forget", "id":"different", "expected_version":current.version});
    assert!(service
        .execute_test_record_tool_with_id(11, "forget-call", &other)
        .await
        .unwrap_err()
        .to_string()
        .contains("another request"));
}

#[tokio::test]
async fn update_with_a_stale_expected_version_is_refused() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    let saved = fixture
        .remember(7, "Editor", "prefs", MemoryScope::User, false, "Vim")
        .await;
    let first = fixture
        .service(7)
        .await
        .update(UpdateMemoryRequest {
            chat_id: 7,
            id: saved.id.clone(),
            expected_version: saved.version,
            title: "Editor".into(),
            folder: "prefs".into(),
            kind: MemoryKind::Preference,
            when: None,
            content: "Helix".into(),
            pinned: false,
            mutation_id: "first-edit".into(),
            provenance: None,
        })
        .await
        .unwrap();
    assert_eq!(first.version, saved.version + 1);
    let stale = fixture
        .service(7)
        .await
        .update(UpdateMemoryRequest {
            chat_id: 7,
            id: saved.id.clone(),
            expected_version: saved.version,
            title: "Editor".into(),
            folder: "prefs".into(),
            kind: MemoryKind::Preference,
            when: None,
            content: "Emacs".into(),
            pinned: false,
            mutation_id: "stale-edit".into(),
            provenance: None,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(stale.contains("Memory changed"));
    let current = memory_queries::load_memory(&fixture.database, &saved.id, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.content, "Helix");
}

#[test]
fn tool_surface_matches_each_mode() {
    use crate::memory::tools::memory_tools;

    assert!(memory_tools(MemoryLayers::OFF).is_empty());

    let file_tools = memory_tools(MemoryLayers::FOLDER);
    assert_eq!(file_tools.len(), 1);
    assert_eq!(file_tools[0].name, "memory");
    let file_properties = file_tools[0].parameters["properties"].as_object().unwrap();
    let mut keys = file_properties.keys().cloned().collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        [
            "folder",
            "new_text",
            "old_text",
            "operation",
            "query",
            "text"
        ]
    );
    assert_eq!(
        file_properties["operation"]["enum"],
        serde_json::json!(["search", "save", "update", "forget"])
    );

    let direct_tools = [crate::memory::tools::memory_record_tool()];
    assert_eq!(direct_tools.len(), 1);
    assert_eq!(direct_tools[0].name, "memory");
    let direct_properties = direct_tools[0].parameters["properties"]
        .as_object()
        .unwrap();
    for key in ["folder", "pinned", "when", "query", "expected_version"] {
        assert!(
            direct_properties.contains_key(key),
            "record tool offers {key}"
        );
    }
    assert_eq!(
        direct_properties["operation"]["enum"],
        serde_json::json!(["search", "view", "save", "update", "forget"])
    );

    let agent_names = memory_tools(MemoryLayers::LEARNER)
        .into_iter()
        .map(|tool| tool.name)
        .collect::<Vec<_>>();
    assert_eq!(agent_names, ["ask_memory", "tell_memory"]);
    assert_eq!(
        memory_tools(MemoryLayers::BOTH)
            .into_iter()
            .map(|tool| tool.name)
            .collect::<Vec<_>>(),
        ["memory", "ask_memory", "tell_memory"]
    );
}

#[tokio::test]
async fn memory_agent_run_gets_only_the_memory_tool_and_the_configured_model() {
    use crate::runs::context::AdmittedRunRequest;
    use kanto_contracts::providers::pools::ModelSelection;
    use kanto_contracts::runs::{access::AccessScope, AgentChatIntent, AgentRunMode};

    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    let pool = |id: &str| ModelSelection::PoolAlias {
        pool_id: id.into(),
        alias_id: "alias".into(),
        revision: 1,
    };
    let agent_model = pool("memory-pool");
    let intent = |model_selection: Option<ModelSelection>| AgentChatIntent {
        codemode: None,
        project_directory_id: None,
        preferred_account_id: None,
        model_selection,
        chat_id: 7,
        bot_id: None,
        access_scope: AccessScope::WorkspaceWrite,
        mode: AgentRunMode::Build,
        prompt: "Ada is my name".into(),
        agent_id: None,
        preferred_provider_id: None,
        preferred_model_id: None,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    };
    let settings = MemorySettings {
        layers: MemoryLayers::LEARNER,
        agent_model: Some(agent_model.clone()),
        embedding_descriptor: None,
        provider_embedding: None,
    };
    let custody = crate::credentials::CredentialCustody::open(
        &fixture.root,
        std::sync::Arc::new(tokio::sync::Mutex::new(())),
    )
    .unwrap();
    let operation = tokio::sync::Mutex::new(());
    let mut worker = AdmittedRunRequest::from_intent(intent(None));
    worker.execution_principal = Some("owner".into());
    worker.tool_policy_revision = Some(0);
    worker.memory_worker = true;
    worker.memory_settings = Some(MemorySettingsSnapshot {
        revision: 1,
        settings,
    });
    let tools =
        crate::tools::registry::declared_tools(&fixture.database, &custody, &operation, &worker)
            .await
            .unwrap()
            .all();
    let names = tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["memory"]);
    assert_eq!(
        tools[0].parameters["properties"]["operation"]["enum"],
        serde_json::json!(["search", "view", "save", "update", "forget"])
    );
}

#[tokio::test]
async fn read_only_run_and_worker_get_only_their_memory_reads() {
    use crate::runs::context::AdmittedRunRequest;
    use kanto_contracts::runs::{access::AccessScope, AgentChatIntent, AgentRunMode};

    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    let custody = crate::credentials::CredentialCustody::open(
        &fixture.root,
        std::sync::Arc::new(tokio::sync::Mutex::new(())),
    )
    .unwrap();
    let operation = tokio::sync::Mutex::new(());
    let mut request = AdmittedRunRequest::from_intent(AgentChatIntent {
        codemode: None,
        project_directory_id: None,
        preferred_account_id: None,
        model_selection: None,
        chat_id: 7,
        bot_id: None,
        access_scope: AccessScope::ReadOnly,
        mode: AgentRunMode::Build,
        prompt: "What do you know about me?".into(),
        agent_id: None,
        preferred_provider_id: None,
        preferred_model_id: None,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    });
    request.execution_principal = Some("owner".into());
    request.tool_policy_revision = Some(0);
    request.configuration = Some(Box::new(Default::default()));
    request.memory_settings = Some(MemorySettingsSnapshot {
        revision: 1,
        settings: MemorySettings {
            layers: MemoryLayers::LEARNER,
            agent_model: None,
            embedding_descriptor: None,
            provider_embedding: None,
        },
    });
    for worker in [false, true] {
        request.memory_worker = worker;
        request.memory_settings.as_mut().unwrap().settings.layers = if worker {
            MemoryLayers::LEARNER
        } else {
            MemoryLayers::BOTH
        };
        let tools = crate::tools::registry::declared_tools(
            &fixture.database,
            &custody,
            &operation,
            &request,
        )
        .await
        .unwrap()
        .all();
        let memory = tools
            .iter()
            .filter(|tool| tool.name == "memory")
            .collect::<Vec<_>>();
        assert_eq!(memory.len(), 1);
        assert_eq!(
            memory[0].parameters["properties"]["operation"]["enum"],
            if worker {
                serde_json::json!(["search", "view"])
            } else {
                serde_json::json!(["search"])
            }
        );

        let call = |arguments: serde_json::Value| kanto_contracts::providers::wire::ToolCall {
            id: "call".into(),
            name: "memory".into(),
            arguments,
        };
        assert!(crate::policy::access::require_tool(
            &request,
            &call(serde_json::json!({"operation": "search", "query": "tea"}))
        )
        .is_ok());
        for operation in ["save", "update", "forget"] {
            assert!(
                crate::policy::access::require_tool(
                    &request,
                    &call(serde_json::json!({"operation": operation}))
                )
                .is_err(),
                "{operation} needs write access"
            );
        }
    }
}

#[tokio::test]
async fn an_oversized_pin_does_not_hide_smaller_pins() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    // The user-wide record sorts first but is too large for the room; the chat's note still fits.
    fixture
        .remember(
            7,
            "Chat goal",
            "",
            MemoryScope::Session,
            true,
            "Ship the release",
        )
        .await;
    fixture
        .remember(
            7,
            "Long notes",
            "",
            MemoryScope::User,
            true,
            &"x".repeat(9_000),
        )
        .await;
    let profile = fixture.profile_text(7).await.expect("a profile");
    assert!(profile.contains("Ship the release"));
    assert!(profile.len() <= 8_250);
}

#[tokio::test]
async fn folder_names_and_folder_views_do_not_depend_on_the_recent_record_window() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::LEARNER).await;
    let pool = fixture.database.sqlite_pool().expect("sqlite fixture");
    // More recent records than one record scan reads, then one older record in a nested folder.
    sqlx::query("with recursive n(i) as (select 1 union all select i+1 from n where i<1001) insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,folder,kind,content,lifecycle,provenance_json,sources_json,updated_at) select 'bulk-'||i,1,'user',0,'owner','Bulk','bulk','fact','x','active','\"user\"','[]','2026-10-14 00:00:00' from n")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,folder,kind,content,lifecycle,provenance_json,sources_json,updated_at) values('old-health',1,'user',0,'owner','Checkup','personal/health','fact','Annual','active','\"user\"','[]','2000-01-01 00:00:00')")
        .execute(pool)
        .await
        .unwrap();
    // The new profile contains pinned notes, not an automatic folder index.
    assert!(fixture.profile_text(7).await.is_none());
    let root = fixture
        .tool(7, serde_json::json!({"operation":"view","folder":""}))
        .await
        .unwrap();
    assert!(root.contains("bulk") && root.contains("personal"), "{root}");
    let view = fixture
        .tool(
            7,
            serde_json::json!({"operation":"view","folder":"personal"}),
        )
        .await
        .unwrap();
    assert!(view.contains("Subfolders: health"), "{view}");
}

#[tokio::test]
async fn memory_agent_keeps_its_memory_tool_under_scripting() {
    use crate::runs::context::AdmittedRunRequest;
    use kanto_contracts::configuration::{AppPreferences, Codemode, Configuration};
    use kanto_contracts::runs::{access::AccessScope, AgentChatIntent, AgentRunMode};

    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    let settings = MemorySettings {
        layers: MemoryLayers::LEARNER,
        agent_model: None,
        embedding_descriptor: None,
        provider_embedding: None,
    };
    let custody = crate::credentials::CredentialCustody::open(
        &fixture.root,
        std::sync::Arc::new(tokio::sync::Mutex::new(())),
    )
    .unwrap();
    let operation = tokio::sync::Mutex::new(());
    let mut worker = AdmittedRunRequest::from_intent(AgentChatIntent {
        codemode: None,
        project_directory_id: None,
        preferred_account_id: None,
        model_selection: None,
        chat_id: 7,
        bot_id: None,
        access_scope: AccessScope::FullAccess,
        mode: AgentRunMode::Build,
        prompt: "Ada is my name".into(),
        agent_id: None,
        preferred_provider_id: None,
        preferred_model_id: None,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    });
    worker.execution_principal = Some("owner".into());
    worker.tool_policy_revision = Some(0);
    worker.memory_worker = true;
    worker.memory_settings = Some(MemorySettingsSnapshot {
        revision: 1,
        settings,
    });
    worker.configuration = Some(Box::new(Configuration {
        preferences: AppPreferences {
            model_rules: kanto_contracts::providers::model_rules::ModelRules {
                all: kanto_contracts::providers::model_rules::ModelRule {
                    codemode: Some(Codemode::Only),
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    }));
    let tools =
        crate::tools::registry::definitions(&fixture.database, &custody, &operation, &worker)
            .await
            .unwrap();
    let names = tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["memory"], "the memory agent is not wrapped in exec");
}

#[tokio::test]
async fn bot_layers_stay_on_and_bot_facts_do_not_follow_the_agent_into_other_chats() {
    let fixture = Fixture::new().await;
    fixture.set_mode(MemoryLayers::OFF).await;
    let pool = fixture.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at) values('scout','owner','Scout','','shared',1)")
        .execute(pool).await.unwrap();
    sqlx::query("insert into chat_bots(chat_id,bot_id,position) values(7,'scout',0),(8,'scout',0)")
        .execute(pool)
        .await
        .unwrap();
    let global = file::path(&fixture.root, "owner").unwrap();
    let bot = file::bot_path(&fixture.root, "scout").unwrap();
    file::save(&global, "Global note", || Ok(())).unwrap();
    file::save(&bot, "Scout note", || Ok(())).unwrap();
    let project = queries::conversations::chat_project_id(&fixture.database, 8)
        .await
        .unwrap()
        .unwrap();
    let project_note = file::project_path(&fixture.root, project);
    file::save(&project_note, "Project note", || Ok(())).unwrap();
    let record = fixture
        .remember(
            7,
            "Scout fact",
            "study",
            MemoryScope::Bot,
            true,
            "A local fact",
        )
        .await;
    assert_eq!(record.owner_id, "scout");
    let second_chat = fixture.profile_text(8).await.unwrap();
    assert!(second_chat.find("Global note").unwrap() < second_chat.find("Scout note").unwrap());
    assert!(second_chat.find("Scout note").unwrap() < second_chat.find("Project note").unwrap());
    assert!(second_chat.contains("A local fact"));
    assert!(fixture.profile_text(9).await.is_none());
    assert_eq!(fixture.service(7).await.knowledge_count().await.unwrap(), 1);

    for (layers, notes, facts) in [
        (MemoryLayers::FOLDER, true, false),
        (MemoryLayers::LEARNER, false, true),
        (MemoryLayers::OFF, false, false),
    ] {
        sqlx::query("update bots set memory=$1 where id='scout'")
            .bind(serde_json::to_string(&layers).unwrap())
            .execute(pool)
            .await
            .unwrap();
        let profile = fixture.profile_text(8).await.unwrap_or_default();
        assert_eq!(profile.contains("Scout note"), notes, "{layers:?}");
        assert_eq!(profile.contains("A local fact"), facts, "{layers:?}");
    }
}
