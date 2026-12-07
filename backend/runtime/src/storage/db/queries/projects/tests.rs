use super::*;
use crate::storage::db::Database;

async fn database() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    for statement in [
        "create table users(id text primary key,role text not null,enabled boolean not null)",
        "create table if not exists projects (id integer primary key autoincrement, title text not null, location text, created_at text not null default current_timestamp, updated_at text not null default current_timestamp)",
        "create table if not exists workspaces(id text primary key, principal_id text not null, label text not null, path text not null, device text not null, inode text not null)",
        "create table if not exists workspace_selections(principal_id text primary key, workspace_id text not null references workspaces(id))",
    ] {
        sqlx::query(statement).execute(pool).await.unwrap();
    }
    migrate(&database).await.unwrap();
    crate::storage::db::migrations::projects::migrate(&database)
        .await
        .unwrap();
    database
}

async fn workspace(database: &Database, id: &str, principal: &str, label: &str, path: &str) {
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values($1,$2,$3,$4,'dev','1')")
        .bind(id)
        .bind(principal)
        .bind(label)
        .bind(path)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn owned_project_sidebar_change_waits_for_commit_and_skips_rollback() {
    let database = database().await;
    let mut events = database.signals().subscribe();
    let mut tx = database.write_transaction().await.unwrap();
    create_owned_project(&mut tx, "Discarded", "/tmp/discarded", "owner")
        .await
        .unwrap();
    assert!(events.try_recv().is_err());
    tx.rollback().await.unwrap();
    assert!(events.try_recv().is_err());
    let mut tx = database.write_transaction().await.unwrap();
    for title in ["First", "Second"] {
        create_owned_project(&mut tx, title, "/tmp/project", "owner")
            .await
            .unwrap();
    }
    assert!(events.try_recv().is_err());
    tx.commit().await.unwrap();
    let changed = events.try_recv().unwrap();
    assert_eq!(changed.principal, "owner");
    assert_eq!(
        changed.event,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar
        }
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn shared_project_creation_only_notifies_enabled_administrators_once() {
    let database = database().await;
    sqlx::query("insert into users values('one','admin',true),('two','admin',true),('disabled','admin',false),('member','member',true)")
        .execute(database.pool()).await.unwrap();
    let mut events = database.signals().subscribe();
    let id = create_project(&database, "Shared", None).await.unwrap();
    let mut recipients = Vec::new();
    while let Ok(changed) = events.try_recv() {
        assert_eq!(
            changed.event,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar
            }
        );
        assert_eq!(
            list_authorized(&database, &changed.principal)
                .await
                .unwrap()[0]
                .id,
            id
        );
        recipients.push(changed.principal);
    }
    recipients.sort();
    assert_eq!(recipients, ["one", "two"]);
}

#[tokio::test]
async fn shared_project_failed_commit_leaves_no_project_or_event() {
    let database = database().await;
    for statement in [
        "insert into users values('one','admin',true)",
        "create table commit_fault(project_id integer references projects(id) deferrable initially deferred)",
        "create trigger reject_project after insert on projects begin insert into commit_fault values(-1); end",
    ] {
        sqlx::query(statement).execute(database.pool()).await.unwrap();
    }
    let mut events = database.signals().subscribe();
    assert!(create_project(&database, "Discarded", None).await.is_err());
    assert!(list_sidebar_projects(&database).await.unwrap().is_empty());
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn migrate_is_idempotent_and_creates_the_link_tables() {
    let database = database().await;
    migrate(&database).await.unwrap();
    let project = create_project(&database, "Fixture", Some("/tmp/fixture"))
        .await
        .unwrap();
    workspace(&database, "ws", "owner-a", "Fixture", "/tmp/fixture").await;
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into project_owners(project_id,principal_id) values($1,'owner-a')")
        .bind(project)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("insert into project_directories(principal_id,project_id,directory_id) values('owner-a',$1,'ws')")
        .bind(project)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        directory_links(&database, "owner-a").await.unwrap(),
        vec![("ws".into(), project)]
    );
    assert!(directory_links(&database, "owner-b")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn project_creation_and_sidebar_listing() {
    let database = database().await;
    let first = create_project(&database, "Alpha", None).await.unwrap();
    let second = create_project(&database, "Beta", Some("/tmp/beta"))
        .await
        .unwrap();
    let listed = list_sidebar_projects(&database).await.unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, second, "newest project first");
    assert_eq!(listed[1].id, first);
    assert_eq!(listed[1].location, None);
}

#[tokio::test]
async fn listing_authorized_hides_another_principals_private_project() {
    let database = database().await;
    let shared = create_project(&database, "Shared", None).await.unwrap();
    let mine = create_project(&database, "Mine", None).await.unwrap();
    let theirs = create_project(&database, "Theirs", None).await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query(
        "insert into project_owners(project_id,principal_id) values($1,'owner-a'),($2,'owner-b')",
    )
    .bind(mine)
    .bind(theirs)
    .execute(pool)
    .await
    .unwrap();
    let mut ids: Vec<i64> = list_authorized(&database, "owner-a")
        .await
        .unwrap()
        .into_iter()
        .map(|p| p.id)
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, [shared, mine]);
}

#[tokio::test]
async fn choices_join_the_registered_directory_of_an_authorized_project() {
    let database = database().await;
    let mine = create_project(&database, "Mine", Some("/tmp/mine"))
        .await
        .unwrap();
    let theirs = create_project(&database, "Theirs", None).await.unwrap();
    workspace(&database, "ws-a", "owner-a", "Mine directory", "/tmp/mine").await;
    workspace(
        &database,
        "ws-b",
        "owner-b",
        "Their directory",
        "/tmp/theirs",
    )
    .await;
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query(
        "insert into project_owners(project_id,principal_id) values($1,'owner-a'),($2,'owner-b')",
    )
    .bind(mine)
    .bind(theirs)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("insert into project_directories(principal_id,project_id,directory_id) values('owner-a',$1,'ws-a'),('owner-b',$2,'ws-b')")
        .bind(mine)
        .bind(theirs)
        .execute(pool)
        .await
        .unwrap();
    let offered = choices(&database, "owner-a", Some(mine)).await.unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].record.as_ref().unwrap().id, mine);
    let directory = offered[0].directory.as_ref().unwrap();
    assert_eq!(
        (directory.id.as_str(), directory.label.as_str()),
        ("ws-a", "Mine directory")
    );
    assert_eq!(directory.record_id, Some(mine));
    assert!(
        choices(&database, "owner-a", Some(theirs))
            .await
            .unwrap()
            .is_empty(),
        "another principal's project is not offered"
    );
    let all = choices(&database, "owner-a", None).await.unwrap();
    assert_eq!(all.len(), 1, "only authorized projects are listed");
}

#[tokio::test]
async fn selection_steps_bind_owner_directory_and_workspace_in_one_transaction() {
    let database = database().await;
    workspace(&database, "ws-a", "owner-a", "Fixture", "/tmp/fixture").await;
    let pool = database.sqlite_pool().expect("sqlite fixture");
    let mut tx = database.transaction().await.unwrap();
    assert_eq!(
        linked_project(&mut tx, "owner-a", "ws-a").await.unwrap(),
        None
    );
    let project = create_owned_project(&mut tx, "Created", "/tmp/fixture", "owner-a")
        .await
        .unwrap();
    let row = authorized_project(&mut tx, project, "owner-a")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.0.as_str(), row.1.as_deref()),
        ("Created", Some("/tmp/fixture"))
    );
    assert!(authorized_project(&mut tx, project, "owner-b")
        .await
        .unwrap()
        .is_none());
    bind_directory(&mut tx, "owner-a", project, "ws-a")
        .await
        .unwrap();
    set_selected_workspace(&mut tx, "owner-a", "ws-a")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut committed = database.transaction().await.unwrap();
    assert_eq!(
        linked_project(&mut committed, "owner-a", "ws-a")
            .await
            .unwrap(),
        Some(project)
    );
    committed.rollback().await.unwrap();
    assert_eq!(
        directory_links(&database, "owner-a").await.unwrap(),
        vec![("ws-a".into(), project)]
    );
    let selected: Option<String> = sqlx::query_scalar(
        "select workspace_id from workspace_selections where principal_id='owner-a'",
    )
    .fetch_optional(pool)
    .await
    .unwrap();
    assert_eq!(selected.as_deref(), Some("ws-a"));
    let mut tx = database.transaction().await.unwrap();
    clear_selected_workspace(&mut tx, "owner-a").await.unwrap();
    tx.commit().await.unwrap();
    let selected: Option<String> = sqlx::query_scalar(
        "select workspace_id from workspace_selections where principal_id='owner-a'",
    )
    .fetch_optional(pool)
    .await
    .unwrap();
    assert_eq!(selected, None);
}
