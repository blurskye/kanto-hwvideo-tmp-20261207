//! The run list over real SQLite: windows, both timestamp spellings, kinds, origins,
//! visibility and paging.
use crate::identity::Principal;
use crate::runs::history::{list, Failure};
use crate::storage::db::queries::workflows::fixture_principal;
use kanto_contracts::runs::history::{RunKind, RunOrigin, RunRecord};
use kanto_contracts::runs::history::{RunListRequest, RunPage};
use kanto_contracts::runs::RunLifecycleState;

/// A fixed "midnight today", in unix seconds.
const T0: i64 = 1_790_000_000;
const DAY: i64 = 86_400;

struct Run<'a> {
    id: &'a str,
    chat: i64,
    created: i64,
    /// Settled time, and whether it is stored as unix seconds (what the runtime writes
    /// when it settles a run) or as a `current_timestamp` text.
    settled: Option<(i64, bool)>,
    state: &'a str,
    /// Parent run when this is a subagent.
    parent: Option<&'a str>,
    owner: &'a str,
    extra: serde_json::Value,
    error: Option<&'a str>,
}

impl<'a> Run<'a> {
    fn new(id: &'a str, chat: i64, created: i64) -> Self {
        Self {
            id,
            chat,
            created,
            settled: None,
            state: "running",
            parent: None,
            owner: "owner",
            extra: serde_json::json!({}),
            error: None,
        }
    }
    fn done(mut self, settled: i64) -> Self {
        self.settled = Some((settled, true));
        self.state = "completed";
        self
    }
    fn done_as_text(mut self, settled: i64) -> Self {
        self.settled = Some((settled, false));
        self.state = "completed";
        self
    }
    fn failed(mut self, settled: i64, error: &'a str) -> Self {
        self.settled = Some((settled, true));
        self.state = "failed";
        self.error = Some(error);
        self
    }
    fn under(mut self, parent: &'a str) -> Self {
        self.parent = Some(parent);
        self
    }
    fn owned_by(mut self, owner: &'a str) -> Self {
        self.owner = owner;
        self
    }
    fn with(mut self, extra: serde_json::Value) -> Self {
        self.extra = extra;
        self
    }
}

async fn insert(conn: &mut sqlx::SqliteConnection, run: Run<'_>) {
    let mut request = serde_json::json!({"execution_principal": run.owner});
    for (key, value) in run.extra.as_object().unwrap() {
        request[key] = value.clone();
    }
    // The runtime writes unix seconds when it settles a run; before that the column
    // still holds the creation text.
    let (spelling, updated) = match run.settled {
        Some((at, true)) => ("unix", at),
        Some((at, false)) => ("text", at),
        None => ("text", run.created),
    };
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,parent_run_id,root_run_id,depth,error,created_at,updated_at) values($1,$2,$3,$4,$4,$4,$5,coalesce($5,$1),$6,$7,datetime($8,'unixepoch'),case $9 when 'unix' then cast($10 as text) else datetime($10,'unixepoch') end)")
        .bind(run.id)
        .bind(run.chat)
        .bind(request.to_string())
        .bind(run.state)
        .bind(run.parent)
        .bind(i64::from(run.parent.is_some()))
        .bind(run.error)
        .bind(run.created)
        .bind(spelling)
        .bind(updated)
        .execute(conn)
        .await
        .unwrap();
}

async fn say(conn: &mut sqlx::SqliteConnection, chat: i64, run: Option<&str>, content: &str) {
    sqlx::query("insert into messages(chat_id,role,content,run_id) values($1,'assistant',$2,$3)")
        .bind(chat)
        .bind(content)
        .bind(run)
        .execute(conn)
        .await
        .unwrap();
}

async fn event(
    conn: &mut sqlx::SqliteConnection,
    run: &str,
    sequence: i64,
    json: serde_json::Value,
) {
    sqlx::query("insert into agent_run_events(run_id,sequence,event_json) values($1,$2,$3)")
        .bind(run)
        .bind(sequence)
        .bind(json.to_string())
        .execute(conn)
        .await
        .unwrap();
}

/// A settled chat run, a live run with two workers, a workflow, a failed run, a
/// connector bot run today, and a schedule bot run yesterday. One run spans midnight,
/// one is too old for either day, and one belongs to another administrator.
async fn seed(fixture: &crate::storage::db::test_support::Fixture) -> (Principal, Principal) {
    let database = &fixture.database;
    let owner = fixture_principal(database, "owner").await;
    let other = fixture_principal(database, "other").await;
    let mut conn = database.pool().acquire().await.unwrap();
    sqlx::query("insert into projects(id,title,location) values(1,'Kanto',null)")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,ask_first,created_at) values('kanto','owner','Kanto','bot','fixture-agent','[]',0)")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,ask_first,created_at) values('lead','owner','Lead','bot','fixture-agent','[]',0)")
        .execute(&mut *conn)
        .await
        .unwrap();
    for (id, title, project, bot) in [
        (1, "Review the pipeline", Some(1), None),
        (2, "Port settings", Some(1), None),
        (3, "Lint worker", Some(1), None),
        (4, "Test worker", Some(1), None),
        (5, "Morning briefing", None, None),
        (6, "Someone else", None, None),
        (7, "Telegram question", None, Some("lead")),
        (8, "Release checklist", Some(1), None),
    ] {
        sqlx::query("insert into chats(id,title,project_id) values($1,$2,$3)")
            .bind(id)
            .bind(title)
            .bind(project)
            .execute(&mut *conn)
            .await
            .unwrap();
        if let Some(bot) = bot {
            sqlx::query("insert into chat_bots(chat_id,bot_id,position) values($1,$2,0)")
                .bind(id)
                .bind(bot)
                .execute(&mut *conn)
                .await
                .unwrap();
        }
    }
    sqlx::query("insert into chat_bots(chat_id,bot_id,position) values(7,'kanto',1)")
        .execute(&mut *conn)
        .await
        .unwrap();
    let runs = [
        Run::new("tg", 7, T0 + 100)
            .with(serde_json::json!({"bot_id":"kanto"}))
            .done(T0 + 200),
        Run::new("settled", 1, T0 + 3600).done(T0 + 7200),
        Run::new("failed", 1, T0 + 4000).failed(T0 + 4100, "Boom\nmore detail"),
        Run::new("live", 2, T0 + 8000)
            .with(serde_json::json!({"agent_id":"sisyphus","preferred_model_id":"asked"})),
        Run::new("w1", 3, T0 + 8100)
            .with(serde_json::json!({
                "prompt":"Check the current assignment\nDetails",
                "agent_id":"removed-agent",
                "configuration":{"agents":[{
                    "id":"removed-agent","name":"Frozen worker","is_main_agent":false,
                    "is_subagent":true,"description":"","icon":"","provider":"","model":"",
                    "default_thinking_variant":"","prompt":""
                }]}
            }))
            .under("live"),
        Run::new("w2", 4, T0 + 8200).under("live").done(T0 + 9000),
        Run::new("wf", 8, T0 + 8300).with(serde_json::json!({"workflow":{"title":"Release"}})),
        // Began yesterday evening and ended after midnight; settled stored as a text date.
        Run::new("late", 1, T0 - 6400).done_as_text(T0 + 1000),
        Run::new("nightly", 5, T0 - DAY + 3600).done(T0 - DAY + 3900),
        Run::new("ancient", 1, T0 - 3 * DAY).done(T0 - 3 * DAY + 60),
        Run::new("foreign", 6, T0 + 10)
            .owned_by("other")
            .done(T0 + 20),
    ];
    for run in runs {
        insert(&mut conn, run).await;
    }
    // A pre-link run can prove its answer with its own completed event segment.
    for (sequence, value) in [
        (
            1,
            serde_json::json!({"type":"assistant_delta","text":"Earlier tool preamble"}),
        ),
        (2, serde_json::json!({"type":"assistant_message_completed"})),
        (
            3,
            serde_json::json!({"type":"assistant_delta","text":"Three places "}),
        ),
        (
            4,
            serde_json::json!({"type":"assistant_delta","text":"leak samples.\nMore on each below."}),
        ),
        (5, serde_json::json!({"type":"assistant_message_completed"})),
        (
            6,
            serde_json::json!({"type":"assistant_delta","text":"Uncompleted suffix"}),
        ),
    ] {
        event(&mut conn, "settled", sequence, value).await;
    }
    say(
        &mut conn,
        1,
        Some("settled"),
        "Three places leak samples.\nMore on each below.",
    )
    .await;
    say(&mut conn, 1, None, "Later answer without attribution.").await;
    say(
        &mut conn,
        5,
        Some("nightly"),
        "  \nSent the morning briefing.",
    )
    .await;
    say(&mut conn, 7, Some("tg"), "Answered a setup question.").await;
    sqlx::query("insert into worker_results(run_id,content) values('w2','Lint is clean.')")
        .execute(&mut *conn)
        .await
        .unwrap();
    event(
        &mut conn,
        "live",
        1,
        serde_json::json!({"type":"runtime_selected","provider_id":"p","model_id":"model-1"}),
    )
    .await;
    event(&mut conn, "live", 2, serde_json::json!({"type":"tool_started","call_id":"a","name":"bash","target":"cargo check"})).await;
    event(&mut conn, "live", 3, serde_json::json!({"type":"tool_started","call_id":"b","name":"bash","target":"cargo test -p kanto-ui"})).await;
    event(&mut conn, "live", 4, serde_json::json!({"type":"tool_result","call_id":"b","name":"bash","output":"ok","ok":true})).await;
    sqlx::raw_sql(
        "insert into prompt_schedules(id,principal_id,revision,definition_json,paused,created_at,updated_at)
         values('schedule','owner',1,'{}',0,1,1);
         insert into prompt_schedule_occurrences(id,schedule_id,principal_id,schedule_revision,due_at,observed_at,manual,state,definition_json,operation_id,intent_hash,chat_id,run_id)
         values('occ-1','schedule','owner',1,1,1,0,'submitted','{}','schedule-op','hash',5,'nightly');
         insert into connector_connections(id,principal_id,revision,bot_id,service,definition,credential_refs)
         values('conn-1','owner',1,'kanto','telegram','{}','{}');",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query("insert into schedule_effect_authority_captures(occurrence_id,run_id,principal_id,owner_epoch,bot_id,bot_epoch) values('occ-1','nightly','owner',1,'kanto',1)")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("insert into connector_inbound(id,connection_id,connection_revision,binding_revision,event_id,conversation_key,sender_id,payload,state,explanation,created_at) values('in-1','conn-1',1,1,'e1','k','s','{}','admitted','',1)")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("insert into connector_work_admissions(event_id,intent_hash,run_id,chat_id,authority,model_limit,tool_limit,deadline) values('in-1','h','tg',7,'a',1,1,0)")
        .execute(&mut *conn)
        .await
        .unwrap();
    (owner, other)
}

/// A database with the whole canonical schema, as the daemon has it.
async fn fixture() -> crate::storage::db::test_support::Fixture {
    let fixture = crate::storage::db::test_support::Fixture::canonical().await;
    crate::storage::db::migrations::canonical::migrate(&fixture.database)
        .await
        .unwrap();
    fixture
}

fn window(from: i64, to: i64) -> RunListRequest {
    RunListRequest {
        from,
        to,
        before: None,
        limit: 50,
        active_only: false,
    }
}

fn ids(page: &RunPage) -> Vec<&str> {
    page.runs.iter().map(|run| run.run_id.as_str()).collect()
}

fn find<'a>(page: &'a RunPage, id: &str) -> &'a RunRecord {
    page.runs.iter().find(|run| run.run_id == id).unwrap()
}

#[tokio::test]
async fn windows_for_today_and_yesterday_return_the_runs_that_overlap_them() {
    let fixture = fixture().await;
    let (owner, other) = seed(&fixture).await;
    let db = &fixture.database;

    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,created_at) values('malformed',1,'{','queued',datetime($1,'unixepoch'))")
        .bind(T0 + 1200)
        .execute(db.pool())
        .await
        .unwrap();
    let today = list(db, &owner, window(T0, T0 + DAY)).await.unwrap();
    assert_eq!(
        ids(&today),
        ["wf", "w2", "w1", "live", "failed", "settled", "tg", "late"]
    );
    assert_eq!(today.next_before, None);
    let active = list(
        db,
        &owner,
        RunListRequest {
            active_only: true,
            ..window(T0, T0 + DAY)
        },
    )
    .await
    .unwrap();
    assert_eq!(ids(&active), ["wf", "w1", "live"]);

    let yesterday = list(db, &owner, window(T0 - DAY, T0)).await.unwrap();
    assert_eq!(ids(&yesterday), ["late", "nightly"]);

    // A run still going overlaps every window that ends after it began; a settled one only its own.
    let later = list(db, &owner, window(T0 + 7 * DAY, T0 + 8 * DAY))
        .await
        .unwrap();
    assert_eq!(ids(&later), ["wf", "w1", "live"]);
    let before_all = list(db, &owner, window(T0 - 9 * DAY, T0 - 8 * DAY))
        .await
        .unwrap();
    assert!(ids(&before_all).is_empty());

    // Each administrator sees only their own runs.
    let theirs = list(db, &other, window(T0, T0 + DAY)).await.unwrap();
    assert_eq!(ids(&theirs), ["foreign"]);
}

#[tokio::test]
async fn records_say_what_each_run_is_and_where_it_came_from() {
    let fixture = fixture().await;
    let (owner, _) = seed(&fixture).await;
    let today = list(&fixture.database, &owner, window(T0, T0 + DAY))
        .await
        .unwrap();

    let settled = find(&today, "settled");
    assert_eq!(settled.kind, RunKind::Chat);
    assert_eq!(settled.chat_id, 1);
    assert_eq!(settled.title, "Review the pipeline");
    assert_eq!(settled.project_id.as_deref(), Some("1"));
    assert_eq!(settled.origin, RunOrigin::Session);
    assert_eq!(settled.status, RunLifecycleState::Completed);
    assert_eq!(
        (settled.created_at, settled.settled_at),
        (T0 + 3600, Some(T0 + 7200))
    );
    assert_eq!(
        settled.report.as_deref(),
        Some("Three places leak samples.")
    );
    assert_eq!(settled.step, None);

    // Both timestamp spellings turn into seconds.
    assert_eq!(find(&today, "late").settled_at, Some(T0 + 1000));
    assert_eq!(find(&today, "late").created_at, T0 - 6400);
    assert_eq!(find(&today, "late").report, None);

    let live = find(&today, "live");
    assert_eq!(live.status, RunLifecycleState::Running);
    assert_eq!(live.settled_at, None);
    assert_eq!(live.agent_id.as_deref(), Some("sisyphus"));
    assert_eq!(
        live.model.as_deref(),
        Some("model-1"),
        "the chosen model wins over the asked one"
    );
    assert_eq!(live.worker_count, 2);
    // The later call completed; the older, still-open command is the active step.
    assert_eq!(live.step.as_deref(), Some("cargo check"));
    assert_eq!(live.report, None);

    let w1 = find(&today, "w1");
    assert_eq!(w1.kind, RunKind::Subagent);
    assert_eq!(w1.parent_run_id.as_deref(), Some("live"));
    assert_eq!(w1.title, "Lint worker");
    assert_eq!(
        w1.assignment.as_deref(),
        Some("Check the current assignment")
    );
    assert_eq!(w1.agent_name.as_deref(), Some("Frozen worker"));
    assert_eq!(w1.worker_count, 0);
    assert_eq!(find(&today, "w2").report.as_deref(), Some("Lint is clean."));

    assert_eq!(find(&today, "wf").kind, RunKind::Workflow);

    let failed = find(&today, "failed");
    assert_eq!(failed.status, RunLifecycleState::Failed);
    assert_eq!(failed.report.as_deref(), Some("Boom"));

    let tg = find(&today, "tg");
    assert_eq!(tg.kind, RunKind::Bot);
    assert_eq!(tg.bot_id.as_deref(), Some("kanto"));
    assert_eq!(
        tg.origin,
        RunOrigin::Connector {
            connection_id: "conn-1".into()
        }
    );
    assert_eq!(tg.report.as_deref(), Some("Answered a setup question."));

    let yesterday = list(&fixture.database, &owner, window(T0 - DAY, T0))
        .await
        .unwrap();
    let nightly = find(&yesterday, "nightly");
    assert_eq!(nightly.kind, RunKind::Bot);
    assert_eq!(nightly.bot_id.as_deref(), Some("kanto"));
    assert_eq!(
        nightly.origin,
        RunOrigin::Schedule {
            occurrence_id: "occ-1".into()
        }
    );
    assert_eq!(nightly.project_id, None);
    assert_eq!(
        nightly.report.as_deref(),
        Some("Sent the morning briefing.")
    );

    let db = &fixture.database;
    let mut conn = db.pool().acquire().await.unwrap();
    insert(&mut conn, Run::new("nightly-continued", 5, T0 + 10)).await;
    sqlx::query("update agent_runs set previous_run_id='nightly' where id='nightly-continued'")
        .execute(&mut *conn)
        .await
        .unwrap();
    drop(conn);
    let continued = list(db, &owner, window(T0, T0 + DAY)).await.unwrap();
    assert_eq!(find(&continued, "nightly-continued").origin, nightly.origin);
    assert!(!super::user_started(db, "nightly-continued").await.unwrap());
}

#[tokio::test]
async fn paging_with_before_walks_the_window_newest_first_without_gaps() {
    let fixture = fixture().await;
    let (owner, _) = seed(&fixture).await;
    let db = &fixture.database;
    let mut request = RunListRequest {
        limit: 3,
        ..window(T0, T0 + DAY)
    };

    let first = list(db, &owner, request.clone()).await.unwrap();
    assert_eq!(ids(&first), ["wf", "w2", "w1"]);
    assert_eq!(first.next_before, Some(T0 + 8100));

    request.before = first.next_before;
    let second = list(db, &owner, request.clone()).await.unwrap();
    assert_eq!(ids(&second), ["live", "failed", "settled"]);
    assert_eq!(second.next_before, Some(T0 + 3600));

    request.before = second.next_before;
    let third = list(db, &owner, request.clone()).await.unwrap();
    assert_eq!(ids(&third), ["tg", "late"]);
    assert_eq!(third.next_before, None);

    // A page that ends exactly at the window's oldest run has nothing after it.
    let exact = list(
        db,
        &owner,
        RunListRequest {
            limit: 8,
            ..window(T0, T0 + DAY)
        },
    )
    .await
    .unwrap();
    assert_eq!(exact.runs.len(), 8);
    assert_eq!(exact.next_before, None);
}

#[tokio::test]
async fn runs_made_in_the_same_second_stay_on_one_page() {
    let fixture = fixture().await;
    let (owner, _) = seed(&fixture).await;
    let db = &fixture.database;
    let mut conn = db.pool().acquire().await.unwrap();
    for id in ["twin-a", "twin-b"] {
        insert(&mut conn, Run::new(id, 2, T0 + 20_000).done(T0 + 20_100)).await;
    }
    drop(conn);
    let page = list(
        db,
        &owner,
        RunListRequest {
            limit: 1,
            ..window(T0, T0 + DAY)
        },
    )
    .await
    .unwrap();
    assert_eq!(ids(&page), ["twin-b", "twin-a"]);
    assert_eq!(page.next_before, Some(T0 + 20_000));
    let next = list(
        db,
        &owner,
        RunListRequest {
            limit: 1,
            before: page.next_before,
            ..window(T0, T0 + DAY)
        },
    )
    .await
    .unwrap();
    assert_eq!(ids(&next), ["wf"]);
}

#[tokio::test]
async fn bad_windows_and_non_admins_are_refused() {
    let fixture = fixture().await;
    let (owner, _) = seed(&fixture).await;
    let db = &fixture.database;
    for bad in [
        window(T0, T0),
        RunListRequest {
            limit: 0,
            ..window(T0, T0 + DAY)
        },
        RunListRequest {
            limit: 201,
            ..window(T0, T0 + DAY)
        },
        RunListRequest {
            before: Some(0),
            ..window(T0, T0 + DAY)
        },
    ] {
        assert!(matches!(
            list(db, &owner, bad).await,
            Err(Failure::Invalid(_))
        ));
    }
    let member = Principal::verified("owner".into(), "member".into());
    assert!(matches!(
        list(db, &member, window(T0, T0 + DAY)).await,
        Err(Failure::Forbidden)
    ));
}
