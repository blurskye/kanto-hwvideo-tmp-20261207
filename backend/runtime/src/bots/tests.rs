use super::*;
use crate::storage::db::queries::bots::for_chat;
use crate::storage::db::Database;
use kanto_contracts::bots::BotProjectDeletion::KeepProjects;

async fn database() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::migrations::canonical::migrate(&database)
        .await
        .unwrap();
    database
}

fn principal(user: &str) -> Principal {
    Principal::verified(user.into(), "admin".into())
}

fn draft(name: &str) -> NewBot {
    NewBot {
        id: None,
        memory: None,
        secrets: Vec::new(),

        name: name.into(),
        icon: "🔭".into(),
        avatar_seed: String::new(),
        instructions: "Cite primary sources.".into(),
        agent_id: "coding".into(),
        model_selection: None,
        provider: "opencode".into(),
        model: "deepseek-chat".into(),
        thinking_variant: "high".into(),
        engine: Default::default(),
        ask_first: vec![kanto_contracts::bots::BotScope::Commands],
        tag: None,
        browser: false,
        projects: Default::default(),
    }
}

fn update_request(bot: &Bot, draft: &NewBot) -> UpdateBot {
    UpdateBot {
        id: bot.id.clone(),
        expected_revision: bot.revision,
        draft: draft.clone(),
    }
}

#[tokio::test]
async fn bots_round_trip_and_stay_principal_scoped() {
    let database = database().await;
    let owner = principal("usr_owner");
    let other = principal("usr_other");
    let bot = create(&database, &owner, &draft("Researcher"))
        .await
        .unwrap();
    assert!(bot.id.starts_with("bot_"));
    assert_eq!(bot.name, "Researcher");
    assert_eq!(
        bot.ask_first,
        vec![kanto_contracts::bots::BotScope::Commands]
    );

    assert_eq!(list(&database, &owner).await.unwrap().len(), 1);
    assert!(list(&database, &other).await.unwrap().is_empty());
    assert!(by_id(&database, &other, &bot.id).await.unwrap().is_none());

    let mut edit = draft("Researcher v2");
    edit.ask_first = vec![];
    edit.instructions = "Prefer primary sources.".into();
    let updated = update(&database, &owner, &update_request(&bot, &edit))
        .await
        .unwrap();
    assert_eq!(updated.name, "Researcher v2");
    assert_eq!(updated.revision, bot.revision + 1);
    assert!(updated.ask_first.is_empty());

    delete(&database, &owner, &bot.id, KeepProjects)
        .await
        .unwrap();
    assert!(list(&database, &owner).await.unwrap().is_empty());
    assert!(delete(&database, &owner, &bot.id, KeepProjects)
        .await
        .is_err());
}

#[tokio::test]
async fn deleting_a_bot_releases_its_connector_identity_even_if_its_definition_is_unreadable() {
    let f = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&f.database, "owner").await;
    let owner = principal("owner");
    let bot = create(&f.database, &owner, &draft("Original"))
        .await
        .unwrap();
    sqlx::query("insert into connector_connections(id,principal_id,revision,bot_id,service,definition,credential_refs,identity,active) values('old','owner',1,$1,'telegram','{}','saved-reference','same-platform-id',1)")
        .bind(&bot.id).execute(f.database.sqlite_pool().unwrap()).await.unwrap();
    sqlx::query("insert into connector_bot_bindings(bot_id,principal_id,revision,connection_id) values($1,'owner',1,'old')")
        .bind(&bot.id).execute(f.database.sqlite_pool().unwrap()).await.unwrap();
    delete(&f.database, &owner, &bot.id, KeepProjects)
        .await
        .unwrap();
    let retained: (bool, String, String) = sqlx::query_as(
        "select active,status,credential_refs from connector_connections where id='old'",
    )
    .fetch_one(f.database.sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(
        retained,
        (false, "retired".into(), r#"{"bot":"","app":null}"#.into())
    );
    let bound: Option<String> =
        sqlx::query_scalar("select connection_id from connector_bot_bindings where bot_id=$1")
            .bind(&bot.id)
            .fetch_one(f.database.sqlite_pool().unwrap())
            .await
            .unwrap();
    assert!(bound.is_none());
    let replacement = create(&f.database, &owner, &draft("Replacement"))
        .await
        .unwrap();
    sqlx::query("insert into connector_connections(id,principal_id,revision,bot_id,service,definition,credential_refs,identity,active) values('new','owner',1,$1,'telegram','{}','new-reference','same-platform-id',1)")
        .bind(&replacement.id).execute(f.database.sqlite_pool().unwrap()).await.unwrap();
}

#[tokio::test]
async fn stale_bot_editor_cannot_overwrite_newer_instructions_or_ask_first() {
    let database = database().await;
    let owner = principal("usr_owner");
    let original = draft("Researcher");
    let opened = create(&database, &owner, &original).await.unwrap();
    let stale = by_id(&database, &owner, &opened.id).await.unwrap().unwrap();
    let mut newer = original.clone();
    newer.instructions = "Newer standing instructions".into();
    newer.ask_first = vec![];
    let saved = update(&database, &owner, &update_request(&opened, &newer))
        .await
        .unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.created_at, opened.created_at);

    let mut stale_edit = original.clone();
    stale_edit.name = "Rename from stale editor".into();
    let error = update(&database, &owner, &update_request(&stale, &stale_edit))
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<UpdateError>(),
        Some(&UpdateError::Conflict)
    );
    assert_eq!(
        by_id(&database, &owner, &opened.id).await.unwrap(),
        Some(saved.clone())
    );

    // Reverting content is still a new revision, even with no time between saves.
    let reverted = update(&database, &owner, &update_request(&saved, &original))
        .await
        .unwrap();
    assert_eq!(reverted.revision, 3);
    assert_eq!(reverted.created_at, opened.created_at);
    let error = update(&database, &owner, &update_request(&stale, &stale_edit))
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<UpdateError>(),
        Some(&UpdateError::Conflict)
    );
    crate::storage::db::migrations::bots::migrate(&database)
        .await
        .unwrap();
    assert_eq!(
        by_id(&database, &owner, &opened.id).await.unwrap(),
        Some(reverted)
    );
}

#[tokio::test]
async fn bot_updates_hide_foreign_records_and_leave_them_unchanged() {
    let database = database().await;
    let owner = principal("usr_owner");
    let other = principal("usr_other");
    let bot = create(&database, &owner, &draft("Private")).await.unwrap();
    let mut request = update_request(&bot, &draft("Take over"));
    request.draft.instructions = "Foreign instructions".into();
    request.draft.ask_first = vec![];
    for revision in [bot.revision, bot.revision + 1] {
        request.expected_revision = revision;
        let error = update(&database, &other, &request).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<UpdateError>(),
            Some(&UpdateError::NotFound)
        );
        assert!(list(&database, &other).await.unwrap().is_empty());
        assert_eq!(
            by_id(&database, &owner, &bot.id).await.unwrap(),
            Some(bot.clone())
        );
    }
    request.id = "missing".into();
    let error = update(&database, &other, &request).await.unwrap_err();
    assert_eq!(
        error.downcast_ref::<UpdateError>(),
        Some(&UpdateError::NotFound)
    );
}

#[tokio::test]
async fn competing_bot_edits_accept_only_one_revision() {
    let database = database().await;
    let owner = principal("usr_owner");
    let bot = create(&database, &owner, &draft("Original")).await.unwrap();
    let first = update_request(&bot, &draft("First"));
    let mut second = update_request(&bot, &draft("Second"));
    second.draft.instructions = "Second editor's instructions".into();
    second.draft.ask_first = vec![];
    let (a, b) = tokio::join!(
        update(&database, &owner, &first),
        update(&database, &owner, &second)
    );
    let (saved, error) = match (a, b) {
        (Ok(saved), Err(error)) | (Err(error), Ok(saved)) => (saved, error),
        other => panic!("Expected one saved edit and one conflict: {other:?}"),
    };
    assert_eq!(saved.revision, 2);
    assert_eq!(
        error.downcast_ref::<UpdateError>(),
        Some(&UpdateError::Conflict)
    );
    assert_eq!(
        by_id(&database, &owner, &bot.id).await.unwrap(),
        Some(saved)
    );
}

#[tokio::test]
async fn bot_updates_reject_missing_or_exhausted_revisions_without_writing() {
    let database = database().await;
    let owner = principal("usr_owner");
    let bot = create(&database, &owner, &draft("Original")).await.unwrap();
    let mut request = update_request(&bot, &draft("Invalid revision"));
    for revision in [-1, 0, i64::MAX] {
        request.expected_revision = revision;
        let error = update(&database, &owner, &request).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<UpdateError>(),
            Some(&UpdateError::InvalidRevision)
        );
    }
    assert_eq!(by_id(&database, &owner, &bot.id).await.unwrap(), Some(bot));
}

#[tokio::test]
async fn same_named_bots_created_back_to_back_keep_distinct_ids() {
    let database = database().await;
    let owner = principal("usr_owner");
    let first = create(&database, &owner, &draft("Researcher"))
        .await
        .unwrap();
    let second = create(&database, &owner, &draft("Researcher"))
        .await
        .unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(list(&database, &owner).await.unwrap().len(), 2);
}

#[tokio::test]
async fn raster_avatars_survive_create_update_and_reload_without_truncation() {
    use base64::Engine as _;
    fn photo(offset: u8) -> String {
        let image = image::RgbImage::from_fn(32, 32, |x, y| {
            image::Rgb([(x * 17 + y * 73) as u8, (x * 37 + y * 11) as u8, offset])
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let value = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
        );
        assert!(value.len() > 256);
        value
    }
    let database = database().await;
    let owner = principal("usr_owner");
    let mut input = draft("Avatar fixture");
    input.icon = photo(32);
    let mut bot = create(&database, &owner, &input).await.unwrap();
    assert_eq!(bot.icon, input.icon);
    assert_eq!(
        by_id(&database, &owner, &bot.id)
            .await
            .unwrap()
            .unwrap()
            .icon,
        input.icon
    );
    input.icon = photo(96);
    bot = update(&database, &owner, &update_request(&bot, &input))
        .await
        .unwrap();
    assert_eq!(bot.icon, input.icon);
    assert_eq!(list(&database, &owner).await.unwrap()[0].icon, input.icon);
    let retained = input.icon.clone();
    input.icon = "data:image/svg+xml;base64,PHN2Zz4=".into();
    assert!(update(&database, &owner, &update_request(&bot, &input))
        .await
        .is_err());
    assert_eq!(
        by_id(&database, &owner, &bot.id)
            .await
            .unwrap()
            .unwrap()
            .icon,
        retained
    );
    input.icon = String::new();
    assert_eq!(
        update(&database, &owner, &update_request(&bot, &input))
            .await
            .unwrap()
            .icon,
        ""
    );
}

#[tokio::test]
async fn invalid_drafts_never_create_a_bot() {
    let database = database().await;
    let owner = principal("usr_owner");
    let mut empty_name = draft("   ");
    assert!(create(&database, &owner, &empty_name).await.is_err());
    empty_name.name = "Named".into();
    empty_name.agent_id = "invalid\nagent".into();
    assert!(create(&database, &owner, &empty_name).await.is_err());
    assert!(list(&database, &owner).await.unwrap().is_empty());
}

#[tokio::test]
async fn run_resolution_cannot_borrow_or_replace_another_principals_bot() {
    let database = database().await;
    let owner = principal("usr_owner");
    let other = principal("usr_other");
    let bot = create(&database, &owner, &draft("Private owner"))
        .await
        .unwrap();
    let other_bot = create(&database, &other, &draft("Other owner"))
        .await
        .unwrap();
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "Private thread")
        .await
        .unwrap();
    set_chat_bot(&database, &owner, chat, &bot.id)
        .await
        .unwrap();
    assert!(
        resolve_for_run(&database, &other, chat, None)
            .await
            .is_err(),
        "An omitted bot id must not bypass principal authorization"
    );
    assert!(
        resolve_for_run(&database, &other, chat, Some(&other_bot.id))
            .await
            .is_err(),
        "Selecting an owned bot must not take over a foreign bot thread"
    );
    assert!(set_chat_bot(&database, &other, chat, &other_bot.id)
        .await
        .is_err());
    assert!(set_chat_bot(&database, &other, chat, &bot.id)
        .await
        .is_err());
    let replacement = create(&database, &owner, &draft("Replacement"))
        .await
        .unwrap();
    assert!(
        resolve_for_run(&database, &owner, chat, Some(&replacement.id))
            .await
            .is_err()
    );
    assert!(set_chat_bot(&database, &owner, chat, &replacement.id)
        .await
        .is_err());
    assert_eq!(for_chat(&database, chat).await.unwrap().unwrap().id, bot.id);
    assert_eq!(
        resolve_for_run(&database, &owner, chat, None)
            .await
            .unwrap()
            .unwrap()
            .id,
        bot.id
    );
    assert_eq!(
        resolve_for_run(&database, &owner, chat, Some(&bot.id))
            .await
            .unwrap()
            .unwrap()
            .id,
        bot.id
    );
    assert_eq!(
        resolve_for_run(&database, &owner, 0, Some(&replacement.id))
            .await
            .unwrap()
            .unwrap()
            .id,
        replacement.id
    );
    assert!(resolve_for_run(&database, &other, 0, Some(&bot.id))
        .await
        .is_err());
    assert!(resolve_for_run(&database, &owner, chat, Some(" "))
        .await
        .is_err());
    let plain =
        crate::storage::db::queries::conversations::create_chat(&database, "Ordinary thread")
            .await
            .unwrap();
    assert!(resolve_for_run(&database, &owner, plain, None)
        .await
        .unwrap()
        .is_none());
    assert!(resolve_for_run(&database, &owner, 0, None)
        .await
        .unwrap()
        .is_none());
    assert!(resolve_for_run(&database, &owner, plain, Some(&bot.id))
        .await
        .is_err());
}

#[tokio::test]
async fn competing_initial_bindings_cannot_overwrite_the_winner() {
    let database = database().await;
    let owner = principal("usr_owner");
    let first = create(&database, &owner, &draft("First identity"))
        .await
        .unwrap();
    let second = create(&database, &owner, &draft("Second identity"))
        .await
        .unwrap();
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "New thread")
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        set_chat_bot(&database, &owner, chat, &first.id),
        set_chat_bot(&database, &owner, chat, &second.id),
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let winner = if a.is_ok() { &first.id } else { &second.id };
    let loser = if a.is_ok() { &second.id } else { &first.id };
    assert_eq!(
        &for_chat(&database, chat).await.unwrap().unwrap().id,
        winner
    );
    assert!(set_chat_bot(&database, &owner, chat, loser).await.is_err());
    set_chat_bot(&database, &owner, chat, winner).await.unwrap();
}

#[tokio::test]
async fn a_chat_remembers_its_bot_and_reopens_its_newest_thread() {
    let database = database().await;
    let owner = principal("usr_owner");
    let bot = create(&database, &owner, &draft("Researcher"))
        .await
        .unwrap();
    let first = crate::storage::db::queries::conversations::create_chat(&database, "First")
        .await
        .unwrap();
    let second = crate::storage::db::queries::conversations::create_chat(&database, "Second")
        .await
        .unwrap();
    set_chat_bot(&database, &owner, first, &bot.id)
        .await
        .unwrap();
    assert_eq!(
        for_chat(&database, first).await.unwrap().unwrap().id,
        bot.id
    );
    assert!(for_chat(&database, second).await.unwrap().is_none());
    assert_eq!(
        newest_chat(&database, &owner, &bot.id).await.unwrap(),
        Some(first)
    );
    set_chat_bot(&database, &owner, second, &bot.id)
        .await
        .unwrap();
    assert_eq!(
        newest_chat(&database, &owner, &bot.id).await.unwrap(),
        Some(second)
    );
    let stranger = principal("usr_other");
    assert_eq!(
        newest_chat(&database, &stranger, &bot.id).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn a_new_bot_gets_a_random_face_seed_and_an_edit_keeps_the_given_one() {
    let database = database().await;
    let owner = principal("usr_owner");
    let first = create(&database, &owner, &draft("First")).await.unwrap();
    let second = create(&database, &owner, &draft("Second")).await.unwrap();
    for seed in [&first.avatar_seed, &second.avatar_seed] {
        assert_eq!(seed.len(), 8);
        assert!(seed
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()));
    }
    let mut chosen = draft("Chosen");
    chosen.avatar_seed = "juno".into();
    let chosen = create(&database, &owner, &chosen).await.unwrap();
    assert_eq!(chosen.avatar_seed, "juno");
    let mut edit = draft("Chosen");
    edit.avatar_seed = "quill".into();
    let saved = update(&database, &owner, &update_request(&chosen, &edit))
        .await
        .unwrap();
    assert_eq!(saved.avatar_seed, "quill");
    assert_eq!(
        by_id(&database, &owner, &chosen.id)
            .await
            .unwrap()
            .unwrap()
            .avatar_seed,
        "quill"
    );
}

async fn group_bot(database: &Database, owner: &Principal, name: &str) -> Bot {
    create(database, owner, &draft(name)).await.unwrap()
}

#[tokio::test]
async fn activity_is_the_newest_owner_message_per_bot() {
    let database = database().await;
    let owner = principal("usr_owner");
    let ada = group_bot(&database, &owner, "Ada").await;
    let grace = group_bot(&database, &owner, "Grace").await;
    // A bot nobody has written to is left out.
    group_bot(&database, &owner, "Quiet").await;
    let first = crate::storage::db::queries::conversations::create_chat(&database, "Ada one")
        .await
        .unwrap();
    let second = crate::storage::db::queries::conversations::create_chat(&database, "Grace")
        .await
        .unwrap();
    chat_bots::add(&database, &owner, first, &ada.id)
        .await
        .unwrap();
    chat_bots::add(&database, &owner, second, &grace.id)
        .await
        .unwrap();
    let pool = database.sqlite_pool().unwrap();
    for (chat, role, at, run) in [
        (first, "user", "2026-01-01 00:00:10", None),
        (first, "assistant", "2026-01-01 00:00:50", None),
        (second, "user", "2026-01-01 00:00:20", None),
        // A connector's message is not the owner writing.
        (first, "user", "2026-01-01 00:01:00", Some("connector-run")),
    ] {
        sqlx::query(
            "insert into messages(chat_id,role,content,created_at,run_id) values($1,$2,'hi',$3,$4)",
        )
        .bind(chat)
        .bind(role)
        .bind(at)
        .bind(run)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('connector-run',$1,'{\"connector_delegation\":{}}','completed','completed')")
        .bind(first)
        .execute(pool)
        .await
        .unwrap();
    let expected = vec![
        kanto_contracts::bots::BotActivity {
            bot_id: grace.id.clone(),
            last_user_message_at: 1_767_225_620,
        },
        kanto_contracts::bots::BotActivity {
            bot_id: ada.id.clone(),
            last_user_message_at: 1_767_225_610,
        },
    ];
    assert_eq!(activity(&database, &owner).await.unwrap(), expected);
    assert!(activity(&database, &principal("usr_other"))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn events_are_runs_and_chats_newest_first_with_a_short_failure_reason() {
    use kanto_contracts::bots::{BotEventCursor, BotEventKind};
    let database = database().await;
    crate::storage::db::test_support::seed_user(&database, "usr_owner").await;
    let owner = principal("usr_owner");
    let ada = group_bot(&database, &owner, "Ada").await;
    let grace = group_bot(&database, &owner, "Grace").await;
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "Price check")
        .await
        .unwrap();
    let pool = database.sqlite_pool().unwrap();
    // 2026-01-01 00:00:00 is 1767225600.
    for (id, bot, state, created, updated, error) in [
        (
            "done",
            &ada.id,
            "completed",
            "2026-01-01 00:00:10",
            "1767225640",
            None,
        ),
        (
            "broke",
            &ada.id,
            "failed",
            "2026-01-01 00:01:00",
            "1767225700",
            Some("\nKey rejected\ntrace"),
        ),
        (
            "other",
            &grace.id,
            "completed",
            "2026-01-01 00:00:30",
            "1767225650",
            None,
        ),
    ] {
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,error,created_at,updated_at) values($1,$2,$3,$4,$4,$5,$6,$7)")
            .bind(id)
            .bind(chat)
            .bind(serde_json::json!({"execution_principal": "usr_owner", "bot_id": bot}).to_string())
            .bind(state)
            .bind(error)
            .bind(created)
            .bind(updated)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query("insert into messages(chat_id,role,content,created_at,bot_id) values($1,'assistant','Done.','2026-01-01 00:00:45',$2)")
        .bind(chat)
        .bind(&ada.id)
        .execute(pool)
        .await
        .unwrap();

    let page = events(&database, &owner, &ada.id, None).await.unwrap();
    let seen: Vec<_> = page
        .events
        .iter()
        .map(|event| (event.kind, event.at, event.run_id.as_deref()))
        .collect();
    assert_eq!(
        seen,
        [
            (BotEventKind::RunFailed, 1_767_225_700, Some("broke")),
            (BotEventKind::RunStarted, 1_767_225_660, Some("broke")),
            (BotEventKind::Wrote, 1_767_225_645, None),
            (BotEventKind::RunFinished, 1_767_225_640, Some("done")),
            (BotEventKind::RunStarted, 1_767_225_610, Some("done")),
        ]
    );
    assert_eq!(page.events[0].reason.as_deref(), Some("Key rejected"));
    assert_eq!(page.events[2].chat_id, chat);
    assert_eq!(page.events[2].chat_title, "Price check");
    assert!(page.events[1..].iter().all(|event| event.reason.is_none()));
    assert_eq!(page.next, None);

    let wrote = &page.events[2];
    let older = events(
        &database,
        &owner,
        &ada.id,
        Some(BotEventCursor {
            at: wrote.at,
            id: wrote.id.clone(),
        }),
    )
    .await
    .unwrap();
    assert_eq!(older.events, page.events[3..]);
    assert!(events(&database, &principal("usr_other"), &ada.id, None)
        .await
        .is_err());
}

#[tokio::test]
async fn group_chat_add_keeps_the_lead_and_remove_hands_it_to_the_next() {
    let database = database().await;
    let owner = principal("usr_owner");
    let ada = group_bot(&database, &owner, "Ada").await;
    let grace = group_bot(&database, &owner, "Grace").await;
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "Team")
        .await
        .unwrap();
    // A plain chat takes its first bot as the lead, then a second joins behind it.
    assert_eq!(
        chat_bots::add(&database, &owner, chat, &ada.id)
            .await
            .unwrap(),
        [ada.id.clone()]
    );
    assert_eq!(
        chat_bots::add(&database, &owner, chat, &grace.id)
            .await
            .unwrap(),
        [ada.id.clone(), grace.id.clone()]
    );
    // Adding one already there changes nothing.
    assert_eq!(
        chat_bots::add(&database, &owner, chat, &grace.id)
            .await
            .unwrap(),
        [ada.id.clone(), grace.id.clone()]
    );
    assert_eq!(for_chat(&database, chat).await.unwrap().unwrap().id, ada.id);
    // Without a mention the lead answers; a requested member answers instead.
    let routed = route_turn(&database, &owner, chat, None, "hello team")
        .await
        .unwrap();
    assert_eq!(routed.bot.unwrap().id, ada.id);
    assert!(routed.later.is_empty() && routed.group);
    let routed = route_turn(&database, &owner, chat, Some(&grace.id), "hello team")
        .await
        .unwrap();
    assert_eq!(routed.bot.unwrap().id, grace.id);
    // The lead leaving hands the lead to the next bot; the last one leaving ends the group.
    assert_eq!(
        chat_bots::remove(&database, &owner, chat, &ada.id)
            .await
            .unwrap(),
        [grace.id.clone()]
    );
    assert_eq!(
        for_chat(&database, chat).await.unwrap().unwrap().id,
        grace.id
    );
    assert!(chat_bots::remove(&database, &owner, chat, &ada.id)
        .await
        .is_err());
    assert!(chat_bots::remove(&database, &owner, chat, &grace.id)
        .await
        .unwrap()
        .is_empty());
    assert!(for_chat(&database, chat).await.unwrap().is_none());
    assert!(resolve_for_run(&database, &owner, chat, None)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn group_chat_routes_a_message_to_every_mentioned_bot_in_order() {
    let database = database().await;
    let owner = principal("usr_owner");
    let ada = group_bot(&database, &owner, "Ada").await;
    let grace = group_bot(&database, &owner, "Grace").await;
    let linus = group_bot(&database, &owner, "Linus").await;
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "Team")
        .await
        .unwrap();
    for bot in [&ada, &grace, &linus] {
        chat_bots::add(&database, &owner, chat, &bot.id)
            .await
            .unwrap();
    }
    let routed = route_turn(
        &database,
        &owner,
        chat,
        Some(&ada.id),
        "@Linus review this, then @ada summarise",
    )
    .await
    .unwrap();
    assert_eq!(routed.bot.unwrap().id, linus.id);
    assert_eq!(routed.later, [ada.id.clone()]);
    // A mention of someone outside the chat addresses nobody.
    let outsider = group_bot(&database, &owner, "Mallory").await;
    let routed = route_turn(&database, &owner, chat, None, "@Mallory are you there")
        .await
        .unwrap();
    assert_eq!(routed.bot.unwrap().id, ada.id);
    assert!(routed.later.is_empty());
    // The run cannot bring in a bot the chat does not hold.
    assert!(
        route_turn(&database, &owner, chat, Some(&outsider.id), "hello")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn group_chat_bots_stay_with_their_owner() {
    let database = database().await;
    let owner = principal("usr_owner");
    let other = principal("usr_other");
    let mine = group_bot(&database, &owner, "Mine").await;
    let theirs = group_bot(&database, &other, "Theirs").await;
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "Team")
        .await
        .unwrap();
    chat_bots::add(&database, &owner, chat, &mine.id)
        .await
        .unwrap();
    assert!(chat_bots::add(&database, &owner, chat, &theirs.id)
        .await
        .is_err());
    assert!(chat_bots::add(&database, &other, chat, &theirs.id)
        .await
        .is_err());
    assert!(chat_bots::remove(&database, &other, chat, &mine.id)
        .await
        .is_err());
    assert!(route_turn(&database, &other, chat, None, "hi")
        .await
        .is_err());
}

#[tokio::test]
async fn group_chat_refuses_connector_and_task_chats_with_a_plain_message() {
    use crate::storage::db::test_support::{attach_task_execution, seed_task, seed_user};

    let database = database().await;
    let owner = principal("owner");
    seed_user(&database, owner.user_id()).await;
    let ada = group_bot(&database, &owner, "Ada").await;
    let grace = group_bot(&database, &owner, "Grace").await;
    let pool = database.sqlite_pool().expect("sqlite fixture");
    for (title, message) in [
        ("From Slack", "A connector chat keeps its one bot."),
        ("From a task", "A task chat keeps its one bot."),
    ] {
        let chat = crate::storage::db::queries::conversations::create_chat(&database, title)
            .await
            .unwrap();
        chat_bots::add(&database, &owner, chat, &ada.id)
            .await
            .unwrap();
        if title == "From Slack" {
            sqlx::query("insert into connector_conversations(conversation_key,connection_id,binding_revision,chat_id) values('slack:1','conn',1,$1)")
                .bind(chat)
                .execute(pool)
                .await
                .unwrap();
        } else {
            seed_task(&database, 1, title).await;
            sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('task-run',$1,'{}','completed','completed')")
                .bind(chat)
                .execute(pool)
                .await
                .unwrap();
            attach_task_execution(&database, 1, "task-op", "task-run", chat).await;
        }
        let error = chat_bots::add(&database, &owner, chat, &grace.id)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), message);
        let error = chat_bots::remove(&database, &owner, chat, &ada.id)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), message);
        let members =
            crate::storage::db::queries::bots::chat_bots(&database, owner.user_id(), chat)
                .await
                .unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].id, ada.id);
    }
}
