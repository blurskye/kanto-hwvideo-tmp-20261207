use super::*;
use crate::conversations::service::{set_chat_project_id, update_chat_title};
use crate::identity::caller::CallerRevoked;
use crate::projects::service::create_shared;
use crate::resources::RuntimeResources;
use crate::storage::installed::DurableStore;
use kanto_contracts::conversations::sessions::StoredChatSummary;

async fn fixture() -> (
    crate::storage::db::test_support::TestDirectory,
    DurableStore,
    String,
    AuthenticatedCaller,
) {
    let root = crate::storage::db::test_support::TestDirectory::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&*root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let url = format!("sqlite://{}", root.join("state.db").display());
    let store = DurableStore::connect(&url).await.unwrap();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1)").execute(pool).await.unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    (root, store, url, caller)
}
#[tokio::test]
async fn pages_search_all_chats_and_relative_drag_keeps_unloaded_rows() {
    use kanto_contracts::conversations::browse::*;
    let (_root, store, _, caller) = fixture().await;
    let owner = caller.principal();
    let project = create_shared(&store.database, "Specific project", None)
        .await
        .unwrap();
    let mut all = Vec::new();
    for n in 0..135 {
        let id = store.create_chat(&format!("Chat {n}")).await.unwrap();
        if n % 3 == 0 {
            set_chat_project_id(&store.database, id, Some(project))
                .await
                .unwrap();
        }
        all.push(id);
    }
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query(
        "insert into messages(chat_id,role,content) values($1,'user','buried message needle')",
    )
    .bind(all[0])
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("update chats set title='literal %_! name' where id=$1")
        .bind(all[1])
        .execute(pool)
        .await
        .unwrap();
    let request = ChatPageRequest {
        group: ChatGroup::All,
        query: String::new(),
        after: None,
        limit: 9,
    };
    let first = page(&store.database, owner, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.chats.len(), 9);
    assert!(first.next.is_some());
    let mut current = first.clone();
    let mut cursors = Vec::new();
    let mut loaded = Vec::new();
    for remaining in (0..all.len()).rev() {
        assert!(current.chats.len() <= 9);
        loaded.extend(ids(&current.chats));
        let Some(cursor) = current.next.take() else {
            break;
        };
        assert!(!cursors.contains(&cursor), "sidebar cursor repeated");
        assert!(remaining > 0, "sidebar did not finish paging");
        cursors.push(cursor.clone());
        current = page(
            &store.database,
            owner,
            &ChatPageRequest {
                after: Some(cursor),
                ..request.clone()
            },
        )
        .await
        .unwrap()
        .unwrap();
    }
    assert_eq!(loaded.len(), 135);
    assert_eq!(
        loaded
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        135
    );
    let inserted = store.create_chat("New arrival").await.unwrap();
    let continuation = page(
        &store.database,
        owner,
        &ChatPageRequest {
            after: first.next.clone(),
            ..request.clone()
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(ids(&continuation.chats), loaded[9..18]);
    assert!(!continuation.chats.iter().any(|c| c.id == inserted));
    sqlx::query("delete from chats where id=$1")
        .bind(inserted)
        .execute(pool)
        .await
        .unwrap();
    for (query, expected) in [("buried message needle", all[0]), ("%_!", all[1])] {
        let found = page(
            &store.database,
            owner,
            &ChatPageRequest {
                query: query.into(),
                ..request.clone()
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(ids(&found.chats), [expected]);
    }
    let assigned = page(
        &store.database,
        owner,
        &ChatPageRequest {
            group: ChatGroup::Project(project),
            query: "Specific project".into(),
            limit: 100,
            ..request.clone()
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(assigned.chats.len(), 45);
    assert_eq!(assigned.project_count, None);
    assert!(assigned.chats.iter().all(|c| c.project_id == Some(project)));
    let preview = page(
        &store.database,
        owner,
        &ChatPageRequest {
            group: ChatGroup::Project(project),
            limit: 3,
            ..request.clone()
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(preview.chats.len(), 3);
    assert_eq!(preview.project_count, Some(45));
    assert!(preview.next.is_some());
    let unassigned = page(
        &store.database,
        owner,
        &ChatPageRequest {
            group: ChatGroup::Unassigned,
            limit: 100,
            ..request.clone()
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(unassigned.chats.len(), 90);
    assert!(unassigned.chats.iter().all(|c| c.project_id.is_none()));
    // Place a chat beyond the old 100-row cap using only its visible anchor.
    let placement = ChatPlacement {
        chat_id: *loaded.last().unwrap(),
        anchor_id: loaded[0],
        after: false,
        revision: first.revision,
    };
    let revision = place(&caller, &placement).await.unwrap().unwrap();
    assert!(revision > first.revision);
    assert!(place(&caller, &placement).await.unwrap().is_none());
    assert!(page(
        &store.database,
        owner,
        &ChatPageRequest {
            after: first.next,
            ..request.clone()
        }
    )
    .await
    .unwrap()
    .is_none());
    let reordered = page(&store.database, owner, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reordered.chats[0].id, placement.chat_id);
    assert_eq!(reordered.chats[1].id, placement.anchor_id);
    let count: i64 = sqlx::query_scalar("select count(*) from chats")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(count, 135);
    assert!(!ChatPageRequest {
        limit: 101,
        ..request
    }
    .valid());
}

#[tokio::test]
async fn explicit_move_checks_owner_and_membership_without_selecting_or_granting_a_directory() {
    let (root, store, url, caller) = fixture().await;
    let resources = caller.resources().clone();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    let a = store.create_chat("A").await.unwrap();
    let b = store.create_chat("B").await.unwrap();
    let public = create_shared(
        &store.database,
        "Unavailable directory",
        Some("~/not-a-real-directory"),
    )
    .await
    .unwrap();
    let private = create_shared(&store.database, "Other owner", None)
        .await
        .unwrap();
    sqlx::query("insert into project_owners(project_id,principal_id) values($1,'someone-else')")
        .bind(private)
        .execute(pool)
        .await
        .unwrap();
    let request = ChatProjectChange {
        chat_id: a,
        project_id: Some(private),
        expected_project_id: None,
    };
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('reader','reader','user',true,1,1)").execute(pool).await.unwrap();
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    let token = store.identity().issue_session("reader", now).await.unwrap();
    let reader = store
        .identity()
        .authenticate(&token.token, now)
        .await
        .unwrap()
        .unwrap();
    assert!(
        AuthenticatedCaller::from_session(resources.clone(), token.token)
            .await
            .is_err()
    );
    use kanto_contracts::conversations::browse::*;
    let page_request = ChatPageRequest {
        group: ChatGroup::All,
        query: String::new(),
        after: None,
        limit: 10,
    };
    assert!(page(&store.database, &reader, &page_request).await.is_err());
    assert_eq!(
        move_chat(&caller, &request).await.unwrap(),
        MoveChat::Changed
    );
    let request = ChatProjectChange {
        project_id: Some(public),
        ..request
    };

    let identity = store.identity();
    let token = identity.issue_session("owner", now).await.unwrap().token;
    let revoked = AuthenticatedCaller::from_session(resources.clone(), token.clone())
        .await
        .unwrap();
    let before = page(&store.database, caller.principal(), &page_request)
        .await
        .unwrap()
        .unwrap();
    identity.revoke_session(&token).await.unwrap();
    let placement = ChatPlacement {
        chat_id: before.chats[1].id,
        anchor_id: before.chats[0].id,
        after: false,
        revision: before.revision,
    };
    assert!(place(&revoked, &placement)
        .await
        .unwrap_err()
        .is::<CallerRevoked>());
    assert!(move_chat(&revoked, &request)
        .await
        .unwrap_err()
        .is::<CallerRevoked>());
    assert_eq!(
        page(&store.database, caller.principal(), &page_request)
            .await
            .unwrap(),
        Some(before)
    );
    drop(revoked);

    sqlx::query("insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant,updated_at,worktree_path) values($1,'fixture','fixture','fixture','normal','1','.kanto/worktrees/topic')")
        .bind(a)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(move_chat(&caller, &request).await.unwrap(), MoveChat::Moved);
    let saved = store.load_chat_runtime(a).await.unwrap().unwrap();
    assert_eq!(saved.worktree, None);
    assert_eq!(saved.model_id, "fixture");
    assert_eq!(
        move_chat(
            &caller,
            &ChatProjectChange {
                project_id: None,
                ..request
            },
        )
        .await
        .unwrap(),
        MoveChat::Changed
    );
    assert_eq!(
        store
            .list_chats()
            .await
            .unwrap()
            .iter()
            .find(|c| c.id == b)
            .unwrap()
            .project_id,
        None
    );
    for query in [
        "select count(*) from workspaces",
        "select count(*) from workspace_selections",
        "select count(*) from project_directories",
    ] {
        let count: i64 = sqlx::query_scalar(query).fetch_one(pool).await.unwrap();
        assert_eq!(count, 0);
    }
    drop(caller);
    drop(resources);
    drop(store);
    let store = DurableStore::connect(&url).await.unwrap();
    store.migrate().await.unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    assert_eq!(
        store
            .list_chats()
            .await
            .unwrap()
            .iter()
            .find(|c| c.id == a)
            .unwrap()
            .project_id,
        Some(public)
    );
    assert_eq!(
        move_chat(
            &caller,
            &ChatProjectChange {
                chat_id: a,
                project_id: None,
                expected_project_id: Some(public),
            },
        )
        .await
        .unwrap(),
        MoveChat::Moved
    );
    assert_eq!(
        store
            .list_chats()
            .await
            .unwrap()
            .iter()
            .find(|c| c.id == a)
            .unwrap()
            .project_id,
        None
    );
}

#[tokio::test]
async fn bot_group_cursor_does_not_page_out_the_solo_thread() {
    use kanto_contracts::conversations::browse::*;
    let (_root, store, _, caller) = fixture().await;
    let owner = caller.principal();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    let solo = store.create_chat("Solo").await.unwrap();
    let older_group = store.create_chat("Older group").await.unwrap();
    let newer_group = store.create_chat("Newer group").await.unwrap();
    sqlx::query(
        "insert into bots(id,principal_id,name,icon,agent_id,created_at)
         values('first','owner','First','','Build',1),('second','owner','Second','','Build',1)",
    )
    .execute(pool)
    .await
    .unwrap();
    for chat in [solo, older_group, newer_group] {
        sqlx::query("insert into chat_bots(chat_id,bot_id,position) values($1,'first',0)")
            .bind(chat)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "insert into chat_bots(chat_id,bot_id,position) values($1,'second',1),($2,'second',1)",
    )
    .bind(older_group)
    .bind(newer_group)
    .execute(pool)
    .await
    .unwrap();
    let request = ChatPageRequest {
        group: ChatGroup::All,
        query: String::new(),
        after: None,
        limit: 1,
    };
    let normal = page(&store.database, owner, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ids(&normal.chats), [newer_group]);
    assert!(normal.solo_threads.is_empty());

    let request = ChatPageRequest {
        group: ChatGroup::BotThreads,
        ..request
    };
    let first = page(&store.database, &owner, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ids(&first.chats), [newer_group]);
    assert_eq!(ids(&first.solo_threads), [solo]);
    let second = page(
        &store.database,
        owner,
        &ChatPageRequest {
            after: Some(first.next.unwrap()),
            ..request
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(ids(&second.chats), [older_group]);
    assert_eq!(second.solo_threads, first.solo_threads);
    assert!(second.next.is_none());
}

fn ids(rows: &[StoredChatSummary]) -> Vec<i64> {
    rows.iter().map(|r| r.id).collect()
}

#[tokio::test]
async fn unicode_search_matches_titles_projects_and_message_content() {
    use kanto_contracts::conversations::browse::*;
    let (_root, store, _, caller) = fixture().await;
    let owner = caller.principal();
    let title = store.create_chat("План").await.unwrap();
    let project = create_shared(&store.database, "État", None).await.unwrap();
    let by_project = store.create_chat("project chat").await.unwrap();
    set_chat_project_id(&store.database, by_project, Some(project))
        .await
        .unwrap();
    let message = store.create_chat("message chat").await.unwrap();
    sqlx::query("insert into messages(chat_id,role,content) values($1,'user','Résumé')")
        .bind(message)
        .execute(store.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    for (query, id) in [
        ("План", title),
        ("пЛаН", title),
        ("État", by_project),
        ("éTAT", by_project),
        ("Résumé", message),
        ("rÉSUMÉ", message),
    ] {
        let result = page(
            &store.database,
            owner,
            &ChatPageRequest {
                group: ChatGroup::All,
                query: query.into(),
                after: None,
                limit: 20,
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            result.chats.iter().map(|chat| chat.id).collect::<Vec<_>>(),
            vec![id],
            "{query}"
        );
    }
}

#[tokio::test]
async fn match_count_counts_every_page_of_a_search() {
    use kanto_contracts::conversations::browse::*;
    let (_root, store, _, caller) = fixture().await;
    let owner = caller.principal();
    for n in 0..5 {
        store.create_chat(&format!("Plan {n}")).await.unwrap();
    }
    store.create_chat("Other").await.unwrap();
    async fn count(db: &Database, owner: &Principal, query: &str, group: ChatGroup) -> u64 {
        let request = ChatMatchCount {
            group,
            query: query.into(),
        };
        match_count(db, owner, &request).await.unwrap()
    }
    let first = page(
        &store.database,
        owner,
        &ChatPageRequest {
            group: ChatGroup::All,
            query: "plan".into(),
            after: None,
            limit: 2,
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(first.chats.len(), 2);
    assert_eq!(
        count(&store.database, owner, "plan", ChatGroup::All).await,
        5
    );
    assert_eq!(
        count(&store.database, owner, "PLAN 3", ChatGroup::All).await,
        1
    );
    assert_eq!(count(&store.database, owner, "", ChatGroup::All).await, 6);
    assert_eq!(
        count(&store.database, owner, "plan", ChatGroup::Unassigned).await,
        5
    );
    assert_eq!(
        count(&store.database, owner, "100%", ChatGroup::All).await,
        0
    );
}
