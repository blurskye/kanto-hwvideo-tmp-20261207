use super::*;
use dioxus::fullstack::{encode_stream_frame, JsonEncoding};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        Poll::Ready(value) => value,
        _ => panic!("synchronous fixture"),
    }
}

/// One scripted stream: what each read gives, then it stays silent forever.
struct Script(VecDeque<Result<Option<AppEvent>, ClientError>>);
impl EventRead for Script {
    async fn next(&mut self) -> Result<Option<AppEvent>, ClientError> {
        match self.0.pop_front() {
            Some(result) => result,
            None => std::future::pending().await,
        }
    }
}

struct Machine(Arc<Mutex<VecDeque<Result<Script, ClientError>>>>);
impl EventConnection for Machine {
    type Reader = Script;
    async fn open_events(&self) -> Result<Script, ClientError> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ClientError::Offline))
    }
}

struct Rig {
    waits: Arc<Mutex<Vec<Duration>>>,
    opened: Arc<Mutex<usize>>,
}
fn connected(
    attempts: Vec<Result<Vec<Result<Option<AppEvent>, ClientError>>, ClientError>>,
) -> (
    Rig,
    Subscription<Machine, impl FnMut() -> Result<Machine, ClientError>>,
) {
    let queue = Arc::new(Mutex::new(
        attempts
            .into_iter()
            .map(|attempt| attempt.map(|reads| Script(reads.into())))
            .collect::<VecDeque<_>>(),
    ));
    let waits = Arc::new(Mutex::new(vec![]));
    let opened = Arc::new(Mutex::new(0));
    let (record, count) = (waits.clone(), opened.clone());
    let subscription = subscribe(
        move || {
            *count.lock().unwrap() += 1;
            Ok(Machine(queue.clone()))
        },
        Box::new(move |wait| {
            record.lock().unwrap().push(wait);
            Box::pin(async {})
        }),
    );
    (Rig { waits, opened }, subscription)
}

fn count(count: u32) -> AppEvent {
    AppEvent::AttentionChanged { count }
}

#[test]
fn heartbeats_are_kept_from_the_app_and_events_arrive_in_order() {
    let (_, mut events) = connected(vec![Ok(vec![
        Ok(Some(count(2))),
        Ok(Some(AppEvent::Heartbeat)),
        Ok(Some(AppEvent::RunSettled {
            run_id: "r".into(),
            schedule_outcome: None,
        })),
    ])]);
    assert_eq!(ready(events.next()), Some(Update::Event(count(2))));
    assert_eq!(
        ready(events.next()),
        Some(Update::Event(AppEvent::RunSettled {
            run_id: "r".into(),
            schedule_outcome: None
        }))
    );
}

#[test]
fn a_closed_stream_reconnects_after_a_wait_and_invalidates_data() {
    let all = AppEvent::DataChanged {
        domain: kanto_contracts::events::ChangeDomain::All,
    };
    let (rig, mut events) = connected(vec![
        Ok(vec![Ok(Some(count(1))), Ok(Some(all.clone())), Ok(None)]),
        Ok(vec![Ok(Some(count(0))), Ok(Some(all.clone()))]),
    ]);
    assert_eq!(ready(events.next()), Some(Update::Event(count(1))));
    assert_eq!(ready(events.next()), Some(Update::Event(all.clone())));
    assert_eq!(
        ready(events.next()),
        Some(Update::Reconnecting {
            error: ClientError::Offline,
            retry_in: Duration::from_millis(500),
        })
    );
    assert_eq!(ready(events.next()), Some(Update::Event(count(0))));
    assert_eq!(ready(events.next()), Some(Update::Event(all)));
    assert_eq!(*rig.opened.lock().unwrap(), 2);
    assert!(rig
        .waits
        .lock()
        .unwrap()
        .contains(&Duration::from_millis(500)));
}

#[test]
fn the_wait_grows_while_the_machine_stays_away_and_starts_over_once_it_answers() {
    let (rig, mut events) = connected(vec![]);
    let mut retries = vec![];
    for _ in 0..9 {
        match ready(events.next()) {
            Some(Update::Reconnecting { retry_in, .. }) => retries.push(retry_in.as_millis()),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(
        retries,
        [500, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]
    );
    assert_eq!(*rig.opened.lock().unwrap(), 9);

    let (_, mut events) = connected(vec![
        Err(ClientError::Offline),
        Err(ClientError::Offline),
        Ok(vec![Ok(Some(count(3))), Ok(None)]),
    ]);
    ready(events.next());
    ready(events.next());
    assert_eq!(ready(events.next()), Some(Update::Event(count(3))));
    assert!(matches!(
        ready(events.next()),
        Some(Update::Reconnecting { retry_in, .. }) if retry_in == Duration::from_millis(500)
    ));
}

#[test]
fn a_stream_that_goes_silent_is_treated_as_lost() {
    // The scripted stream has nothing more to say and the test timer fires at once.
    let (rig, mut events) = connected(vec![Ok(vec![Ok(Some(count(1)))]), Ok(vec![])]);
    assert_eq!(ready(events.next()), Some(Update::Event(count(1))));
    assert!(matches!(
        ready(events.next()),
        Some(Update::Reconnecting {
            error: ClientError::Offline,
            ..
        })
    ));
    assert!(rig
        .waits
        .lock()
        .unwrap()
        .contains(&Duration::from_secs(DEAD_AFTER_SECONDS)));
}

#[test]
fn a_refusal_ends_the_subscription_and_a_busy_machine_does_not() {
    let (rig, mut events) = connected(vec![Err(ClientError::Unauthorized)]);
    assert_eq!(
        ready(events.next()),
        Some(Update::Ended(ClientError::Unauthorized))
    );
    assert_eq!(ready(events.next()), None);
    assert_eq!(*rig.opened.lock().unwrap(), 1);

    let (_, mut events) = connected(vec![
        Err(ClientError::Rejected(408)),
        Err(ClientError::Rejected(429)),
        Err(ClientError::Rejected(503)),
        Ok(vec![Ok(Some(count(1)))]),
    ]);
    for status in [408, 429, 503] {
        assert!(matches!(
            ready(events.next()),
            Some(Update::Reconnecting { error: ClientError::Rejected(code), .. }) if code == status
        ));
    }
    assert_eq!(ready(events.next()), Some(Update::Event(count(1))));
}

#[test]
fn a_machine_that_cannot_be_found_is_a_refusal_not_a_retry_loop() {
    let mut events = subscribe::<Machine, _>(
        || {
            Err(ClientError::Refused {
                status: 404,
                message: "That machine is not paired.".into(),
            })
        },
        Box::new(|_| Box::pin(async {})),
    );
    assert!(matches!(ready(events.next()), Some(Update::Ended(_))));
    assert_eq!(ready(events.next()), None);
}

struct Chunks(VecDeque<Vec<u8>>);
impl Body for Chunks {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.pop_front())
    }
}
struct Wire {
    seen: Arc<Mutex<Vec<(String, bool)>>>,
    frames: Vec<AppEvent>,
}
impl Transport for Wire {
    type Body = Chunks;
    async fn post(
        &self,
        path: &str,
        body: serde_json::Value,
        deadline: Deadline,
    ) -> Result<Chunks, ClientError> {
        assert_eq!(body, json!({}));
        self.seen
            .lock()
            .unwrap()
            .push((path.to_owned(), matches!(deadline, Deadline::Stream)));
        Ok(Chunks(
            self.frames
                .iter()
                .map(|event| {
                    encode_stream_frame::<_, JsonEncoding>(event)
                        .unwrap()
                        .to_vec()
                })
                .collect(),
        ))
    }
}

#[test]
fn the_service_connection_reads_the_framed_stream_from_the_events_route() {
    let seen = Arc::new(Mutex::new(vec![]));
    let record = seen.clone();
    let mut events = subscribe(
        move || {
            Ok(ServiceConnection(Wire {
                seen: record.clone(),
                frames: vec![
                    count(4),
                    AppEvent::Heartbeat,
                    AppEvent::DataChanged {
                        domain: kanto_contracts::events::ChangeDomain::Catalog,
                    },
                    count(5),
                ],
            }))
        },
        Box::new(|_| Box::pin(async {})),
    );
    assert_eq!(ready(events.next()), Some(Update::Event(count(4))));
    assert_eq!(
        ready(events.next()),
        Some(Update::Event(AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Catalog,
        }))
    );
    assert_eq!(ready(events.next()), Some(Update::Event(count(5))));
    assert_eq!(
        *seen.lock().unwrap(),
        vec![("/api/events".to_owned(), true)]
    );
    // The stream ended after its frames: that is a drop to reconnect from.
    assert!(matches!(
        ready(events.next()),
        Some(Update::Reconnecting { .. })
    ));
}
