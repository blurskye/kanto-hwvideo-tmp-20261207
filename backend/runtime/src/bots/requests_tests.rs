//! A bot asking for a project it hasn't been given: one request, the run
//! waits, Allow saves a copy grant and the call goes on, Deny is told plainly
//! and the same run isn't asked again.
use super::project_tools::{
    self,
    Selection::{DirectoryId, Name},
};
use super::projects_tests::{grant, Fixture, OWNER};
use super::requests;
use crate::runs::{bot_asks, context::AdmittedRunRequest};
use crate::storage::db::queries;
use kanto_contracts::attention::AttentionKind;
use kanto_contracts::bots::{BotAsk, BotProjects, BotScope};
use kanto_contracts::providers::wire::ToolCall;
use std::time::Duration;

const BOT: &str = "bot_research";

async fn running_run(fixture: &Fixture, run: &str, chat: i64) -> AdmittedRunRequest {
    queries::attention::fixture::run(&fixture.database, run, chat, OWNER, "running", None, 1).await;
    sqlx::query(
        "update agent_runs set request_json=json_set(request_json,'$.bot_id',$2) where id=$1",
    )
    .bind(run)
    .bind(BOT)
    .execute(fixture.database.sqlite_pool().unwrap())
    .await
    .unwrap();
    serde_json::from_value(serde_json::json!({
        "chat_id": chat, "bot_id": BOT, "prompt": "Work", "execution_principal": OWNER,
    }))
    .unwrap()
}

async fn open(fixture: &Fixture) -> Vec<BotAsk> {
    queries::runs::bot_asks::pending_for_principal(&fixture.database, OWNER, 10)
        .await
        .unwrap()
        .into_iter()
        .map(|waiting| waiting.ask)
        .collect()
}

async fn rows(fixture: &Fixture) -> i64 {
    sqlx::query_scalar("select count(*) from bot_asks")
        .fetch_one(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap()
}

/// Wait for the open request, check it is in the attention feed, give the
/// waiting calls a moment to reach it, then answer it as the owner.
async fn answer_first(fixture: &Fixture, project: &str, allow: bool) -> BotAsk {
    let ask = loop {
        if let Some(ask) = open(fixture).await.into_iter().next() {
            break ask;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let feed = crate::attention::feed(
        &fixture.database,
        &fixture.owner,
        Default::default(),
        i64::MAX,
    )
    .await
    .unwrap();
    assert!(
        feed.rows.iter().any(|row| row.event_id == format!("bot-ask:{}", ask.id)
            && row.chat_id == Some(ask.chat_id)
            && matches!(&row.kind, AttentionKind::BotAsk { scope: BotScope::Project(id), .. } if id == project)),
        "the request is on the Dashboard"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut tx = fixture.database.write_transaction().await.unwrap();
    bot_asks::settle_in(&mut tx, OWNER, &ask.id, allow)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    ask
}

#[tokio::test]
async fn allow_saves_one_copy_grant_and_every_waiting_run_goes_on() {
    let fixture = Fixture::new().await;
    let project = fixture.register(&fixture.folder("lambda", false)).await;
    let bot = fixture.save_bot(BotProjects::default()).await;
    let first = running_run(&fixture, "run_first", 1).await;
    let second = running_run(&fixture, "run_second", 2).await;
    let handles = &fixture.resources.handles;
    let (mut a, mut b) = (bot.clone(), bot.clone());
    let by_name = Name("lambda");
    let by_id = DirectoryId(&project.id);
    let (asked_a, asked_b, ask) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(
            requests::before_selection(
                &fixture.database,
                handles,
                &first,
                "run_first",
                "call_a",
                &mut a,
                &by_name
            ),
            async {
                // A second run asks for the same project while the first request is open.
                while open(&fixture).await.is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                requests::before_selection(
                    &fixture.database,
                    handles,
                    &second,
                    "run_second",
                    "call_b",
                    &mut b,
                    &by_id,
                )
                .await
            },
            answer_first(&fixture, &project.id, true),
        )
    })
    .await
    .expect("both runs go on after Allow");
    assert_eq!(asked_a.unwrap(), None);
    assert_eq!(asked_b.unwrap(), None);
    assert_eq!(ask.scope, BotScope::Project(project.id.clone()));
    assert_eq!(
        (ask.run_id.as_str(), ask.chat_id, ask.action.as_str()),
        ("run_first", 1, requests::ACTION)
    );
    assert_eq!(ask.command, None, "a request carries no file contents");
    assert_eq!(
        rows(&fixture).await,
        1,
        "the second run waited on the same request"
    );
    assert!(open(&fixture).await.is_empty());
    let saved = queries::bots::by_id(&fixture.database, OWNER, BOT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.projects, BotProjects::chosen(vec![grant(&project)]));
    assert_eq!(
        (&a.projects, &b.projects),
        (&saved.projects, &saved.projects)
    );
    // The call goes on with the grant: a copy, made on first use.
    let listed = project_tools::list(&fixture.database, &fixture.data_dir(), OWNER, &a)
        .await
        .unwrap();
    assert!(listed.contains(&project.id), "{listed}");
    assert_eq!(
        project_tools::diff(
            &fixture.database,
            &fixture.data_dir(),
            OWNER,
            &a,
            Name("lambda")
        )
        .await
        .unwrap(),
        "This copy has not been made yet. Start a run in it first."
    );
}

#[tokio::test]
async fn deny_is_told_plainly_and_the_run_is_not_asked_again() {
    let fixture = Fixture::new().await;
    let project = fixture.register(&fixture.folder("mu", false)).await;
    fixture.save_bot(BotProjects::default()).await;
    let request = running_run(&fixture, "run_deny", 1).await;
    let handles = &fixture.resources.handles;
    let data_dir = fixture.data_dir();
    let read = |id: &str, path: String| ToolCall {
        id: id.into(),
        name: "file_read".into(),
        arguments: serde_json::json!({ "path": path }),
    };
    let inside = format!("{}/README.md", project.path);
    let (first, again, relative) = (
        read("call_1", inside.clone()),
        read("call_2", inside),
        read("call_3", "README.md".into()),
    );
    let (refused, _) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(
            requests::before_call(
                &fixture.database,
                &data_dir,
                handles,
                &request,
                "run_deny",
                &first
            ),
            answer_first(&fixture, &project.id, false),
        )
    })
    .await
    .expect("Deny reaches the waiting call");
    let told = "The user didn't let this bot use mu. Carry on without it.".to_owned();
    assert_eq!(refused.unwrap(), Some(Err(told.clone())));
    let saved = queries::bots::by_id(&fixture.database, OWNER, BOT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.projects,
        BotProjects::default(),
        "Deny grants nothing"
    );
    // The same run asking again adds nothing and doesn't wait.
    let repeated = tokio::time::timeout(
        Duration::from_secs(5),
        requests::before_call(
            &fixture.database,
            &data_dir,
            handles,
            &request,
            "run_deny",
            &again,
        ),
    )
    .await
    .expect("no second wait");
    assert_eq!(repeated.unwrap(), Some(Err(told)));
    assert_eq!(rows(&fixture).await, 1);
    // A relative path stays in the run's own folders and asks nothing.
    assert_eq!(
        requests::before_call(
            &fixture.database,
            &data_dir,
            handles,
            &request,
            "run_deny",
            &relative
        )
        .await
        .unwrap(),
        None
    );
    assert_eq!(rows(&fixture).await, 1);
}
