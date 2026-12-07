//! The watcher over a disposable database: what it announces and what it runs.
use super::*;
use crate::hooks::{dispatch::tests::Fixture, CommandAdapter, HookEffectResult, HookInstallation};
use crate::storage::db::queries::attention::fixture as seed;
use kanto_contracts::{
    hooks::HookEventKind,
    runs::questions::{Question, QuestionKind, QuestionOption},
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};

const OWNER: &str = "owner";

fn nothing_outside() -> OutsideSource {
    Arc::new(|_, _| Box::pin(async { Default::default() }))
}

fn prompt() -> String {
    serde_json::to_string(&[Question {
        question: "Delete the build folder?".into(),
        header: Some("Choice".into()),
        options: vec![QuestionOption {
            label: "Yes".into(),
            description: None,
        }],
        multi_select: false,
        kind: QuestionKind::Choice,
        allow_other: false,
    }])
    .unwrap()
}

fn now() -> i64 {
    crate::storage::unix_timestamp().unwrap() as i64
}

struct Rig {
    fixture: Fixture,
    calls: Arc<AtomicUsize>,
    told: Arc<Mutex<Vec<serde_json::Value>>>,
}

/// One machine with a Needs you hook for the fixture's project that counts its runs and keeps
/// what it was told. The seeded runs work in that project, since a Needs you hook is for one.
async fn rig() -> Rig {
    let calls = Arc::new(AtomicUsize::new(0));
    let told = Arc::new(Mutex::new(Vec::new()));
    let (count, sink) = (calls.clone(), told.clone());
    let command: CommandAdapter = Arc::new(move |request| {
        let (count, sink) = (count.clone(), sink.clone());
        Box::pin(async move {
            let value: serde_json::Value = serde_json::from_slice(&request.stdin_metadata).unwrap();
            sink.lock().unwrap().push(value["needs_you"].clone());
            count.fetch_add(1, Ordering::SeqCst);
            Ok(HookEffectResult::Passed)
        })
    });
    let mut fixture = Fixture::new().await;
    let installation = HookInstallation {
        events: crate::hooks::installed_events(),
        command: Some(command),
        ..Default::default()
    };
    fixture
        .save("push", HookEventKind::NeedsYou, 0, &installation)
        .await;
    fixture.resources.hook_installation = Some(installation);
    Rig {
        fixture,
        calls,
        told,
    }
}

impl Rig {
    fn watch(
        &self,
    ) -> (
        Watch,
        tokio::sync::mpsc::Receiver<(Principal, NeedsYouPayload)>,
    ) {
        let (sender, receiver) = tokio::sync::mpsc::channel(HOOK_QUEUE_LIMIT);
        let watch = Watch {
            resources: self.fixture.resources.clone(),
            outside: nothing_outside(),
            machine: "fixture-machine".into(),
            people: HashMap::new(),
            needs_you: Some(sender),
            pending_needs_you: VecDeque::new(),
        };
        (watch, receiver)
    }

    async fn run_queued(
        &self,
        watch: &mut Watch,
        receiver: &mut tokio::sync::mpsc::Receiver<(Principal, NeedsYouPayload)>,
    ) {
        while !watch.pending_needs_you.is_empty() {
            watch.send_next_hook().await;
            let (principal, payload) = receiver.try_recv().unwrap();
            hooks::needs_you(&self.fixture.resources, &principal, payload)
                .await
                .unwrap();
        }
    }

    fn database(&self) -> &Database {
        &self.fixture.resources.store.database
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
    async fn ask(&self, id: &str) {
        let run = format!("run-{id}");
        seed::run(self.database(), &run, 1, OWNER, "running", None, now()).await;
        seed::in_project(self.database(), &run, &self.fixture.directory).await;
        seed::question(self.database(), id, &run, 1, now(), &prompt()).await;
    }
}

fn changed(
    events: &mut tokio::sync::broadcast::Receiver<crate::storage::db::signals::Scoped>,
) -> Vec<u32> {
    let mut counts = Vec::new();
    while let Ok(scoped) = events.try_recv() {
        assert_eq!(scoped.principal, OWNER);
        if let AppEvent::AttentionChanged { count } = scoped.event {
            counts.push(count);
        }
    }
    counts
}

#[tokio::test]
async fn rows_that_were_there_at_start_are_not_news() {
    let rig = rig().await;
    rig.ask("before").await;
    let mut events = rig.database().signals().subscribe();
    let (mut watch, mut queue) = rig.watch();
    watch.observe(rig.database(), OWNER).await;
    watch.observe(rig.database(), OWNER).await;
    rig.run_queued(&mut watch, &mut queue).await;
    assert!(changed(&mut events).is_empty());
    assert_eq!(rig.calls(), 0);
}

#[tokio::test]
async fn a_new_question_is_announced_and_pushed_once_and_its_answer_is_announced() {
    let rig = rig().await;
    let (mut watch, mut queue) = rig.watch();
    watch.observe(rig.database(), OWNER).await;
    let mut events = rig.database().signals().subscribe();

    rig.ask("q1").await;
    watch.observe(rig.database(), OWNER).await;
    rig.run_queued(&mut watch, &mut queue).await;
    assert_eq!(changed(&mut events), vec![1]);
    assert_eq!(rig.calls(), 1);

    // Reading the same list again says nothing and pushes nothing.
    watch.observe(rig.database(), OWNER).await;
    rig.run_queued(&mut watch, &mut queue).await;
    assert!(changed(&mut events).is_empty());
    assert_eq!(rig.calls(), 1);

    seed::edit_question(
        rig.database(),
        "q1",
        &prompt().replace("Delete the build folder?", "Keep the build folder?"),
    )
    .await;
    watch.observe(rig.database(), OWNER).await;
    assert_eq!(changed(&mut events), vec![1]);
    assert_eq!(rig.calls(), 1);

    seed::answer(rig.database(), "q1").await;
    watch.observe(rig.database(), OWNER).await;
    rig.run_queued(&mut watch, &mut queue).await;
    assert_eq!(changed(&mut events), vec![0]);
    assert_eq!(rig.calls(), 1);

    let told = rig.told.lock().unwrap();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0]["kind"], "question");
    assert_eq!(told[0]["machine"], "fixture-machine");
    assert_eq!(told[0]["chat_id"], 1);
    assert_eq!(told[0]["project"], rig.fixture.directory.as_str());
    assert_eq!(told[0]["event_id"], "question:q1");
    // What the model asked is not handed to a command; only that something asks.
    assert!(!told[0].to_string().contains("build folder"));
}

#[tokio::test]
async fn a_dismissed_row_pushes_nothing_and_a_second_new_row_pushes_once_more() {
    let rig = rig().await;
    let (mut watch, mut queue) = rig.watch();
    watch.observe(rig.database(), OWNER).await;
    seed::run(
        rig.database(),
        "failed-1",
        2,
        OWNER,
        "failed",
        Some("It broke"),
        now(),
    )
    .await;
    seed::in_project(rig.database(), "failed-1", &rig.fixture.directory).await;
    watch.observe(rig.database(), OWNER).await;
    rig.run_queued(&mut watch, &mut queue).await;
    assert_eq!(rig.calls(), 1);

    let caller = crate::identity::caller::test_support::caller(&rig.fixture.resources, OWNER)
        .await
        .unwrap();
    crate::attention::dismiss(&caller, "run-failed:failed-1", now())
        .await
        .unwrap();
    watch.observe(rig.database(), OWNER).await;
    rig.run_queued(&mut watch, &mut queue).await;
    assert_eq!(rig.calls(), 1);

    rig.ask("q2").await;
    watch.observe(rig.database(), OWNER).await;
    rig.run_queued(&mut watch, &mut queue).await;
    assert_eq!(rig.calls(), 2);
}

#[tokio::test]
async fn a_person_who_cannot_be_read_is_forgotten_and_never_pushed() {
    let rig = rig().await;
    let (mut watch, mut queue) = rig.watch();
    watch.observe(rig.database(), "stranger").await;
    rig.run_queued(&mut watch, &mut queue).await;
    assert!(watch.people.is_empty());
    assert_eq!(rig.calls(), 0);
}

#[tokio::test]
async fn a_touch_wakes_the_running_watcher_without_any_polling() {
    let rig = rig().await;
    let read = Arc::new(AtomicUsize::new(0));
    let counted = read.clone();
    let outside: OutsideSource = Arc::new(move |_, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Default::default() })
    });
    let watcher = Watcher::start(&rig.fixture.resources, outside);
    let mut events = rig.database().signals().subscribe();
    // The first read is the baseline.
    tokio::time::timeout(Duration::from_secs(5), async {
        while read.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // A touch with nothing new is read after the baseline, so the baseline is done.
    rig.database().signals().touch(OWNER);
    tokio::time::timeout(Duration::from_secs(5), async {
        while read.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    rig.ask("q3").await;
    rig.database().signals().touch(OWNER);
    let heard = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        heard.event,
        AppEvent::AttentionChanged { count: 1 }
    ));
    // The daemon asks the whole runtime to stop before it joins the watcher.
    rig.fixture.resources.handles.lifecycle.request_stop();
    assert!(watcher.stop(Duration::from_secs(5)).await);
}
