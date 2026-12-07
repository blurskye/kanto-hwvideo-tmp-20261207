//! Workflow run listing over real SQLite: scoped keyset pages, reopen persistence
//! and ownership changes that hide runs on the next read.
use crate::{
    storage::db::{queries::workflows as queries, test_support::TestDirectory, Database},
    workflows::{list_runs, Capture, Failure},
};
use kanto_contracts::runs::RunLifecycleState;
use kanto_contracts::workflows::*;

/// Unix seconds for `2026-10-20 00:00:00 UTC`; fixture run `n` is `n` seconds later.
const BASE_EPOCH: i64 = 1_792_454_400;

async fn connect(path: &std::path::Path) -> Database {
    Database::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap()
}

fn created(n: usize) -> String {
    format!("2026-10-20 00:{:02}:{:02}", n / 60, n % 60)
}

fn capture(n: usize) -> Capture {
    Capture {
        reference: Reference {
            id: "review-projects".into(),
            revision: 1,
        },
        definition: Definition {
            title: format!("Review {n}"),
            description: String::new(),
            code: "args".into(),
        },
        args: serde_json::json!({ "topic": n }),
        worker_limit: None,
    }
}

async fn seed_chats(db: &Database) {
    sqlx::query("insert into projects(id,title,location) values(1,'Project',null)")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query(
        "insert into chats(id,title,project_id) values(1,'Project chat',1),(2,'Loose chat',null)",
    )
    .execute(db.pool())
    .await
    .unwrap();
}

/// Stores a run the way admission does: every request names its execution
/// principal, and only workflow runs carry the captured `workflow` object.
async fn insert_run(
    db: &Database,
    id: &str,
    chat: i64,
    owner: &str,
    created_at: &str,
    workflow: Option<Capture>,
    state: &str,
) {
    let mut request = serde_json::Map::new();
    request.insert("execution_principal".into(), owner.into());
    if let Some(workflow) = workflow {
        request.insert("workflow".into(), serde_json::to_value(workflow).unwrap());
    }
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,created_at) values($1,$2,$3,$4,$4,$4,$5)")
        .bind(id)
        .bind(chat)
        .bind(serde_json::Value::Object(request).to_string())
        .bind(state)
        .bind(created_at)
        .execute(db.pool())
        .await
        .unwrap();
}

fn ids(page: &WorkflowRunPage) -> Vec<&str> {
    page.runs.iter().map(|run| run.run_id.as_str()).collect()
}

#[tokio::test]
async fn pages_show_only_the_callers_captured_runs_newest_first() {
    let root = TestDirectory::new();
    let db = connect(&root.join("runs.sqlite3")).await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    let owner = queries::fixture_principal(&db, "owner").await;
    let other = queries::fixture_principal(&db, "other").await;
    seed_chats(&db).await;
    for n in 0..35 {
        insert_run(
            &db,
            &format!("run-{n:02}"),
            2,
            "owner",
            &created(n),
            Some(capture(n)),
            "completed",
        )
        .await;
    }
    insert_run(&db, "ordinary", 2, "owner", &created(40), None, "completed").await;
    insert_run(
        &db,
        "foreign",
        2,
        "other",
        &created(41),
        Some(capture(41)),
        "running",
    )
    .await;

    let first = list_runs(&db, &owner, None).await.unwrap();
    assert_eq!(first.runs.len(), 32);
    let newest = &first.runs[0];
    assert_eq!(newest.run_id, "run-34");
    assert_eq!(newest.chat_id, 2);
    assert_eq!(
        newest.reference,
        Reference {
            id: "review-projects".into(),
            revision: 1
        }
    );
    assert_eq!(newest.title, "Review 34");
    assert_eq!(newest.status, RunLifecycleState::Completed);
    assert!(!newest.paused);
    assert_eq!(newest.created_at, BASE_EPOCH + 34);
    let cursor = first.next_before.clone().expect("three older runs remain");
    assert_eq!(
        cursor,
        WorkflowRunCursor {
            created_at: BASE_EPOCH + 3,
            run_id: "run-03".into()
        }
    );

    let rest = list_runs(&db, &owner, Some(cursor)).await.unwrap();
    assert_eq!(ids(&rest), ["run-02", "run-01", "run-00"]);
    assert!(rest.next_before.is_none());

    let foreign = list_runs(&db, &other, None).await.unwrap();
    assert_eq!(ids(&foreign), ["foreign"]);
    assert_eq!(foreign.runs[0].status, RunLifecycleState::Running);

    // Only an active run reports a pause, and a finished run never does.
    sqlx::query("update agent_runs set workflow_paused=1 where id in ('foreign','run-34')")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(list_runs(&db, &other, None).await.unwrap().runs[0].paused);
    assert!(!list_runs(&db, &owner, None).await.unwrap().runs[0].paused);

    for cursor in [
        WorkflowRunCursor {
            created_at: -1,
            run_id: "run-03".into(),
        },
        WorkflowRunCursor {
            created_at: BASE_EPOCH,
            run_id: String::new(),
        },
    ] {
        assert!(matches!(
            list_runs(&db, &owner, Some(cursor)).await,
            Err(Failure::Invalid(_))
        ));
    }
}

#[tokio::test]
async fn run_list_survives_reopen_and_hides_runs_after_ownership_changes() {
    let root = TestDirectory::new();
    let path = root.join("runs.sqlite3");
    let db = connect(&path).await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    let owner = queries::fixture_principal(&db, "owner").await;
    seed_chats(&db).await;
    sqlx::query("insert into project_owners(project_id,principal_id) values(1,'owner')")
        .execute(db.pool())
        .await
        .unwrap();
    insert_run(
        &db,
        "project-run",
        1,
        "owner",
        &created(1),
        Some(capture(1)),
        "completed",
    )
    .await;
    insert_run(
        &db,
        "loose-run",
        2,
        "owner",
        &created(2),
        Some(capture(2)),
        "running",
    )
    .await;
    let before_reopen = list_runs(&db, &owner, None).await.unwrap();
    assert_eq!(ids(&before_reopen), ["loose-run", "project-run"]);
    drop(db);

    let db = connect(&path).await;
    assert_eq!(list_runs(&db, &owner, None).await.unwrap(), before_reopen);

    // Another owner takes the project: its run disappears on the next read, while
    // the loose chat's run stays visible.
    sqlx::query("update project_owners set principal_id='other' where project_id=1")
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(
        ids(&list_runs(&db, &owner, None).await.unwrap()),
        ["loose-run"]
    );

    // A disabled principal fails the whole list closed.
    crate::storage::db::queries::settings_fixtures::disable_principal(&db, owner.user_id()).await;
    assert!(matches!(
        list_runs(&db, &owner, None).await,
        Err(Failure::Forbidden)
    ));
}
