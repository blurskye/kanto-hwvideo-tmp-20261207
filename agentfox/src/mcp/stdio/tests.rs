use super::*;
use serde_json::json;

struct Harness {
    input: mpsc::Sender<Result<Input, String>>,
    output: mpsc::Receiver<Packet>,
    writer: oneshot::Sender<io::Result<()>>,
    task: tokio::task::JoinHandle<Result<(), String>>,
}

impl Harness {
    fn new<F, Fut>(execute: F) -> Self
    where
        F: Fn(Value, Progress) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = Option<Value>> + Send + 'static,
    {
        let (input, rx) = mpsc::channel(MAX_REQUESTS);
        let (output, packets) = Output::new();
        let (writer, done) = oneshot::channel();
        let task = tokio::spawn(serve(rx, output, done, execute, Duration::from_secs(3)));
        Self {
            input,
            output: packets,
            writer,
            task,
        }
    }

    async fn send(&self, message: Value) {
        self.input.send(Ok(Input::Message(message))).await.unwrap();
    }

    async fn next(&mut self) -> Value {
        packet(&mut self.output).await.unwrap()
    }

    async fn finish(self) -> Vec<Value> {
        let Self {
            input,
            mut output,
            writer,
            task,
        } = self;
        drop(input);
        let mut replies = Vec::new();
        while let Some(value) = packet(&mut output).await {
            replies.push(value);
        }
        writer.send(Ok(())).unwrap();
        task.await.unwrap().unwrap();
        replies
    }
}

async fn packet(output: &mut mpsc::Receiver<Packet>) -> Option<Value> {
    tokio::time::timeout(Duration::from_secs(5), output.recv())
        .await
        .unwrap()
        .map(|packet| serde_json::from_slice(&packet.bytes).unwrap())
}

fn ping(id: u32) -> Value {
    json!({"jsonrpc":"2.0","method":"ping","id":id})
}

fn cancel(id: u32) -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}})
}

fn reply(message: &Value) -> Option<Value> {
    Some(super::super::response(
        message.get("id").cloned(),
        json!({}),
    ))
}

#[tokio::test]
async fn run_mcp_drains_every_request_after_eof() {
    let (gate, hold) = watch_gate();
    let (started, mut seen) = mpsc::unbounded_channel();
    let harness = Harness::new(move |message, _| {
        let mut hold = hold.clone();
        started.send(()).unwrap();
        async move {
            hold.wait_for(|open| *open).await.unwrap();
            reply(&message)
        }
    });
    for id in 1..=12 {
        harness.send(ping(id)).await;
    }
    let drained = tokio::spawn(harness.finish());
    for _ in 0..12 {
        tokio::time::timeout(Duration::from_secs(2), seen.recv())
            .await
            .unwrap()
            .unwrap();
    }
    gate.send(true).unwrap();
    let mut ids: Vec<_> = drained
        .await
        .unwrap()
        .iter()
        .map(|reply| reply["id"].as_u64().unwrap())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, (1..=12).collect::<Vec<_>>());
}

fn watch_gate() -> (
    tokio::sync::watch::Sender<bool>,
    tokio::sync::watch::Receiver<bool>,
) {
    tokio::sync::watch::channel(false)
}

#[tokio::test]
async fn run_mcp_rejects_duplicate_and_33rd_request_without_losing_admitted_work() {
    let (gate, hold) = watch_gate();
    let mut harness = Harness::new(move |message, _| {
        let mut hold = hold.clone();
        async move {
            hold.wait_for(|open| *open).await.unwrap();
            reply(&message)
        }
    });
    harness.send(ping(1)).await;
    harness.send(ping(1)).await;
    let duplicate = harness.next().await;
    assert_eq!(duplicate["id"], Value::Null);
    assert_eq!(duplicate["error"]["code"], -32600);
    for id in 2..=33 {
        harness.send(ping(id)).await;
    }
    let excess = harness.next().await;
    assert_eq!(excess["id"], 33);
    assert_eq!(excess["error"]["code"], -32000);
    gate.send(true).unwrap();
    assert_eq!(harness.finish().await.len(), 32);
}

#[tokio::test]
async fn run_mcp_cancel_unknown_completed_and_reuse_active_id() {
    let mut harness = Harness::new(|message, progress| async move {
        if message["params"]["park"] == true {
            progress(json!({"method":"notifications/progress"}));
            std::future::pending::<()>().await;
        }
        reply(&message)
    });
    harness.send(cancel(99)).await;
    harness.send(ping(2)).await;
    assert_eq!(harness.next().await["id"], 2);
    harness.send(cancel(2)).await;
    harness.send(ping(2)).await;
    assert_eq!(harness.next().await["id"], 2);

    let mut held = ping(3);
    held["params"] = json!({"park":true});
    harness.send(held).await;
    assert_eq!(harness.next().await["method"], "notifications/progress");
    harness.send(cancel(3)).await;
    harness.send(ping(3)).await;
    assert_eq!(harness.next().await["id"], 3);
    assert!(harness.finish().await.is_empty());
}

#[test]
fn run_mcp_completion_queued_before_cancel_cannot_clear_replacement_generation() {
    let mut schedule = Schedule::default();
    schedule.admit(ping(8)).unwrap();
    let old = schedule.generation;
    let key = request_key(&json!(8)).unwrap();
    let completed = Notice::Complete(key.clone(), old, reply(&ping(8)).unwrap());
    schedule.cancel(&json!(8));
    schedule.admit(ping(8)).unwrap();
    assert!(schedule.on_notice(completed).is_none());
    assert!(schedule
        .on_notice(Notice::Progress(key.clone(), old, json!({})))
        .is_none());
    assert_eq!(schedule.ids[&key], schedule.generation);
    assert_eq!(
        schedule
            .on_notice(Notice::Complete(
                key,
                schedule.generation,
                reply(&ping(8)).unwrap()
            ))
            .unwrap()["id"],
        8
    );
}

#[tokio::test]
async fn run_mcp_resynchronizes_after_an_oversized_frame() {
    let mut wire = vec![b'x'; MAX_REQUEST_BYTES * 2];
    wire.extend_from_slice(b"\n{\"jsonrpc\":\"2.0\",\"method\":\"ping\",\"id\":3}\n");
    let mut reader = io::Cursor::new(wire);
    let mut buffer = Vec::new();
    let harness = Harness::new(|message, _| async move { reply(&message) });
    while let Some(frame) = read_frame(&mut reader, &mut buffer).unwrap() {
        harness.input.send(Ok(frame)).await.unwrap();
    }
    let replies = harness.finish().await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["error"]["code"], -32600);
    assert_eq!(replies[1]["id"], 3);
}

#[tokio::test]
async fn run_mcp_panic_releases_the_slot_and_replies_internal_error() {
    let mut harness = Harness::new(|message, _| async move {
        assert_ne!(message["id"], 1, "scripted execution panic");
        reply(&message)
    });
    harness.send(ping(1)).await;
    let response = harness.next().await;
    assert_eq!(response["id"], 1);
    assert_eq!(response["error"]["code"], -32603);
    harness.send(ping(2)).await;
    assert_eq!(harness.next().await["id"], 2);
    assert!(harness.finish().await.is_empty());
}

#[tokio::test]
async fn run_mcp_orders_one_session_while_another_runs() {
    let (gate, hold) = watch_gate();
    let (started, mut seen) = mpsc::unbounded_channel();
    let mut harness = Harness::new(move |message, _| {
        let mut hold = hold.clone();
        let started = started.clone();
        async move {
            let id = message["id"].as_u64().unwrap();
            started.send(id).unwrap();
            if id == 1 {
                hold.wait_for(|open| *open).await.unwrap();
            }
            reply(&message)
        }
    });
    let see = |id, session| {
        json!({
            "jsonrpc":"2.0","method":"tools/call","id":id,
            "params":{"name":"browser.see","arguments":{"session":session,"view":"get","kind":"title"}},
        })
    };
    harness.send(see(1, "first")).await;
    harness.send(see(2, "first")).await;
    harness.send(see(3, "second")).await;
    let mut before = Vec::new();
    for _ in 0..2 {
        before.push(
            tokio::time::timeout(Duration::from_secs(2), seen.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    before.sort_unstable();
    assert_eq!(before, vec![1, 3]);
    assert_eq!(harness.next().await["id"], 3);
    gate.send(true).unwrap();
    assert_eq!(harness.next().await["id"], 1);
    assert_eq!(harness.next().await["id"], 2);
    assert!(harness.finish().await.is_empty());
}
