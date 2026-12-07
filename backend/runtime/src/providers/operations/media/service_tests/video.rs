//! Video generation, cancellation, access checks and restart recovery over real sockets.
use super::{read_request, MediaProject};
use crate::storage::db::test_support;
use crate::{
    providers::{
        accounts::{observation::Observation, ProviderAccount},
        operations::media::{foreground, recover_incomplete, MediaEffects},
    },
    storage::db::{
        queries::{media_remote_jobs, media_settings},
        Database,
    },
};
use kanto_contracts::{
    media_settings::{
        MediaBody, MediaIntent, MediaKind, MediaState, SaveMediaSettings, VideoOptions,
    },
    network_settings::{EgressBinding, NetworkConfiguration, SaveNetworkSettingsRequest},
    providers::{
        catalog::ModelProtocol, metadata::Model, operations::ProviderOperation, payg,
        pools::ModelSelection, quota, usage::ProviderUsage,
    },
};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
};

const VEO_ACCOUNT: &str = "veo-account";
const VEO_MODEL: &str = "veo-test";
const VEO_KEY: &str = "fixture-key";
const VEO_OPERATION: &str = "models/veo-test/operations/op-1";
const VEO_POST: &str = "/v1beta/models/veo-test:predictLongRunning";
const VEO_POLL: &str = "/v1beta/models/veo-test/operations/op-1";
const VEO_FILE: &str = "/v1beta/files/f1:download?alt=media";
const VEO_MP4: &[u8] = include_bytes!("fixture-video.mp4");
const OMNI_MODEL: &str = "gemini-omni-1.1-flash";
const OMNI_CREATE: &str = "/v1beta/interactions";
const OMNI_FILE: &str = "/v1beta/files/f2";
const OMNI_DOWNLOAD: &str = "/v1beta/files/f2:download?alt=media";

/// What the loopback provider does. `running_polls` polls answer "not done" before the job
/// is done. A held request waits for a release that the test never gives, which is how a
/// test stops the process while that request is in flight.
#[derive(Default, Clone, Copy)]
struct Script {
    running_polls: usize,
    hold_post: bool,
    hold_first_poll: bool,
    hold_download: bool,
}

struct VeoState {
    base: String,
    script: Script,
    requests: Mutex<Vec<String>>,
    polls: AtomicUsize,
    never: tokio::sync::Notify,
}

struct Veo {
    state: Arc<VeoState>,
    task: tokio::task::JoinHandle<()>,
}
impl Veo {
    async fn start(script: Script) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1beta", listener.local_addr().unwrap());
        let state = Arc::new(VeoState {
            base,
            script,
            requests: Mutex::new(Vec::new()),
            polls: AtomicUsize::new(0),
            never: tokio::sync::Notify::new(),
        });
        let serving = Arc::clone(&state);
        let task = tokio::spawn(async move {
            let mut responders = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((socket, _)) = accepted else { break };
                        responders.spawn(answer(socket, Arc::clone(&serving)));
                    }
                    Some(_) = responders.join_next() => {}
                }
            }
        });
        Self { state, task }
    }
    fn endpoint(&self) -> String {
        format!("{}/models/{VEO_MODEL}:predictLongRunning", self.state.base)
    }
    fn requests(&self) -> Vec<String> {
        self.state.requests.lock().unwrap().clone()
    }
    /// How many requests arrived for this method and path, whatever their headers.
    fn count(&self, method: &str, path: &str) -> usize {
        let line = format!("{method} {path} ");
        self.requests()
            .iter()
            .filter(|request| request.starts_with(&line))
            .count()
    }
}
impl Drop for Veo {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn answer(mut socket: TcpStream, state: Arc<VeoState>) {
    let request = read_request(&mut socket).await;
    state.requests.lock().unwrap().push(request.clone());
    let line = request.lines().next().unwrap_or_default();
    let mut words = line.split_whitespace();
    let method = words.next().unwrap_or_default();
    let path = words.next().unwrap_or_default();
    let reply = match (method, path) {
        ("POST", VEO_POST) => {
            if state.script.hold_post {
                state.never.notified().await;
            }
            json_reply(&json!({ "name": VEO_OPERATION }))
        }
        ("GET", VEO_POLL) => {
            let poll = state.polls.fetch_add(1, Ordering::SeqCst);
            if poll == 0 && state.script.hold_first_poll {
                state.never.notified().await;
            }
            if poll < state.script.running_polls {
                json_reply(&json!({ "name": VEO_OPERATION, "done": false }))
            } else {
                let uri = format!("{}/files/f1:download?alt=media", state.base);
                json_reply(&json!({
                    "name": VEO_OPERATION,
                    "done": true,
                    "response": {"generateVideoResponse": {"generatedSamples": [{"video": {"uri": uri}}]}},
                }))
            }
        }
        ("GET", VEO_FILE) => {
            if state.script.hold_download {
                state.never.notified().await;
            }
            http_reply("200 OK", "video/mp4", VEO_MP4)
        }
        ("POST", OMNI_CREATE) => json_reply(&json!({
            "id": "interaction-1",
            "status": "completed",
            "model": OMNI_MODEL,
            "steps": [{"type": "model_output", "content": [{
                "type": "video",
                "mime_type": "video/mp4",
                "uri": format!("{}/files/f2:download?alt=media", state.base),
            }]}],
            "usage": {"total_input_tokens": 12, "total_output_tokens": 340, "total_tokens": 352},
        })),
        ("GET", OMNI_FILE) => json_reply(&json!({"name": "files/f2", "state": "ACTIVE"})),
        ("GET", OMNI_DOWNLOAD) => http_reply("200 OK", "video/mp4", VEO_MP4),
        _ => http_reply("404 Not Found", "text/plain", b""),
    };
    let _ = socket.write_all(&reply).await;
    let _ = socket.shutdown().await;
}

fn json_reply(body: &Value) -> Vec<u8> {
    http_reply("200 OK", "application/json", body.to_string().as_bytes())
}

fn http_reply(status: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    reply.extend_from_slice(body);
    reply
}

fn veo_selection() -> ModelSelection {
    ModelSelection::Direct {
        provider_id: "google".into(),
        account_id: VEO_ACCOUNT.into(),
        model_id: VEO_MODEL.into(),
        protocol: ModelProtocol::OpenAiCompatible,
    }
}

/// Which model a fixture project offers. Both answer from the same loopback provider.
#[derive(Clone, Copy)]
enum Family {
    Veo,
    Omni,
}
impl Family {
    fn name(self) -> &'static str {
        match self {
            Family::Veo => "Veo",
            Family::Omni => "Omni",
        }
    }
    fn model(self) -> &'static str {
        match self {
            Family::Veo => VEO_MODEL,
            Family::Omni => OMNI_MODEL,
        }
    }
    fn endpoint(self, veo: &Veo) -> String {
        match self {
            Family::Veo => veo.endpoint(),
            Family::Omni => format!("{}/interactions", veo.state.base),
        }
    }
    fn selection(self) -> ModelSelection {
        ModelSelection::Direct {
            provider_id: "google".into(),
            account_id: VEO_ACCOUNT.into(),
            model_id: self.model().into(),
            protocol: ModelProtocol::OpenAiCompatible,
        }
    }
}

/// An Omni intent asks for Automatic length, since Omni chooses its own length.
fn omni_intent(project: &MediaProject, operation: &str, revision: i64) -> MediaIntent {
    MediaIntent {
        operation_id: operation.into(),
        project_id: Some(project.id.clone()),
        chat_id: None,
        settings_revision: revision,
        selection: Some(Family::Omni.selection()),
        body: MediaBody::Video {
            prompt: "a marble rolling".into(),
            reference: None,
            options: VideoOptions {
                seconds: None,
                ..VideoOptions::default()
            },
        },
    }
}

/// A project with a Google API-key account whose discovered Veo model points at the
/// loopback provider, direct egress, and saved media settings that choose that model.
/// Returns the settings revision the intents must carry.
async fn veo_project(script: Script) -> (MediaProject, Veo, i64) {
    veo_project_on(MediaProject::unaccepted().await, script, Family::Veo).await
}

/// The media account, model and settings for a given project, against a loopback Veo server.
/// A test passes an accepted project when the job's original proof must belong to a run.
async fn veo_project_on(
    project: MediaProject,
    script: Script,
    family: Family,
) -> (MediaProject, Veo, i64) {
    let veo = Veo::start(script).await;
    let database = &project.fixture.database;
    let principal = project.caller.principal();
    let account = ProviderAccount {
        region: String::new(),
        method: String::new(),
        id: VEO_ACCOUNT.into(),
        provider_id: "google".into(),
        label: "Studio".into(),
        enabled: true,
        credential_present: true,
    };
    crate::credentials::service::upsert_account(
        database,
        &project.credentials,
        &account,
        Some(VEO_KEY),
        crate::storage::unix_timestamp().unwrap() as i64,
    )
    .await
    .unwrap();
    crate::storage::db::queries::providers::claim_account_scope(database, "owner", VEO_ACCOUNT)
        .await
        .unwrap();
    let observation = Observation {
        model_revision: 0,
        models: vec![Model {
            name: family.name().into(),
            id: family.model().into(),
            endpoint: family.endpoint(&veo),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![ProviderOperation::VideoGeneration],
            capabilities: Default::default(),
            metadata: json!({}),
        }],
        usage: ProviderUsage {
            subscription_quota: quota::Status::Unavailable,
            payg: payg::Status::Unavailable,
        },
        cached_at: 1,
        account_label: None,
    };
    crate::storage::db::queries::providers::publish_account_observation(
        database,
        "owner",
        VEO_ACCOUNT,
        &serde_json::to_string(&observation).unwrap(),
        0,
        true,
    )
    .await
    .unwrap();
    crate::configuration::network::NetworkSettings::new(
        database.clone(),
        project.credentials.clone(),
    )
    .save(
        &project.caller,
        SaveNetworkSettingsRequest {
            expected_revision: 0,
            configuration: NetworkConfiguration {
                default_egress: EgressBinding::Direct,
                proxies: vec![],
                overrides: vec![],
            },
        },
    )
    .await
    .unwrap();
    let saved = crate::configuration::media_settings::load(database, principal)
        .await
        .unwrap();
    let mut settings = saved.settings;
    settings
        .selections
        .set(MediaKind::Video, Some(family.selection()));
    crate::configuration::media_settings::save(
        &project.caller,
        SaveMediaSettings {
            expected_revision: saved.revision,
            settings,
        },
    )
    .await
    .unwrap();
    let revision = crate::configuration::media_settings::load(database, principal)
        .await
        .unwrap()
        .revision;
    (project, veo, revision)
}

fn video_intent(project: &MediaProject, operation: &str, revision: i64) -> MediaIntent {
    MediaIntent {
        operation_id: operation.into(),
        project_id: Some(project.id.clone()),
        chat_id: None,
        settings_revision: revision,
        selection: Some(veo_selection()),
        body: MediaBody::Video {
            prompt: "a crab on a beach".into(),
            reference: None,
            options: VideoOptions::default(),
        },
    }
}

async fn find_state(database: &Database, operation: &str) -> Option<MediaState> {
    let mut tx = database.transaction().await.unwrap();
    let view = media_settings::operation(&mut tx, "owner", operation)
        .await
        .unwrap()
        .map(|operation| operation.view.state);
    tx.rollback().await.unwrap();
    view
}

async fn state_of(database: &Database, operation: &str) -> MediaState {
    find_state(database, operation)
        .await
        .expect("the operation is stored")
}

async fn wait_for_state(database: &Database, operation: &str, wanted: MediaState) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let state = find_state(database, operation).await;
        if state == Some(wanted) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{operation} stayed {state:?}, not {wanted:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "the expected request never arrived"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn waiting_for_the_credential_lock_ends_when_the_attempt_is_cancelled() {
    use crate::providers::inference::attempt::AttemptControl;

    let (project, veo, revision) = veo_project(Script::default()).await;
    let database = &project.fixture.database;
    let principal = project.caller.principal();
    let media = MediaEffects::new(
        database.clone(),
        project.credentials.clone(),
        project.resources.handles.blobs.clone(),
        project.resources.data_dir.clone(),
    );
    let operation = "media-cancel-lock";
    let mut view = media
        .admit_foreground(
            &project.caller,
            video_intent(&project, operation, revision),
            veo_selection(),
        )
        .await
        .unwrap()
        .view;
    let control = AttemptControl::new();
    let held = project.credentials.operations().lock().await;
    {
        let wait = media.lock_refresh(principal, &mut view, &control);
        tokio::pin!(wait);
        assert!(futures_util::poll!(wait.as_mut()).is_pending());
        control.cancel();
        assert!(tokio::time::timeout(Duration::from_secs(5), wait)
            .await
            .expect("a cancelled wait for the lock must end")
            .unwrap()
            .is_none());
    }
    assert_eq!(view.state, MediaState::CancelledBeforeDispatch);
    assert_eq!(state_of(database, operation).await, view.state);
    assert!(veo.requests().is_empty());
    drop(held);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acknowledged_job_is_polled_until_done_then_saved_with_one_request() {
    let (project, veo, revision) = veo_project(Script {
        running_polls: 1,
        ..Script::default()
    })
    .await;
    let view = foreground::start(
        &project.resources,
        &project.caller,
        video_intent(&project, "media-veo-1", revision),
    )
    .await
    .unwrap();
    assert_eq!(view.state, MediaState::Completed, "{:?}", view.explanation);
    assert_eq!(view.attachments.len(), 1);
    assert_eq!(veo.count("POST", VEO_POST), 1);
    assert_eq!(
        veo.count("GET", VEO_POLL),
        2,
        "one running poll, one done poll"
    );
    assert_eq!(veo.count("GET", VEO_FILE), 1);
    let key = format!("x-goog-api-key: {VEO_KEY}");
    assert!(veo
        .requests()
        .iter()
        .all(|request| request.to_ascii_lowercase().contains(&key)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_interrupts_stalled_video_poll_and_download_without_resending() {
    for download in [false, true] {
        let (project, veo, revision) = veo_project(Script {
            hold_first_poll: !download,
            hold_download: download,
            ..Script::default()
        })
        .await;
        let (resources, caller) = (project.resources.clone(), project.caller.clone());
        let intent = video_intent(&project, "media-cancel-stalled", revision);
        let started =
            tokio::spawn(async move { foreground::start(&resources, &caller, intent).await });
        let path = if download { VEO_FILE } else { VEO_POLL };
        wait_until(|| veo.count("GET", path) == 1).await;
        let media = MediaEffects::new(
            project.fixture.database.clone(),
            project.credentials.clone(),
            project.resources.handles.blobs.clone(),
            project.resources.data_dir.clone(),
        );
        media
            .cancel(&project.caller, "media-cancel-stalled")
            .await
            .unwrap();
        let view = tokio::time::timeout(Duration::from_secs(2), started)
            .await
            .expect("cancellation must interrupt a stalled read")
            .unwrap()
            .unwrap();
        assert_eq!(view.state, MediaState::OutcomeUnknown);
        assert!(view
            .explanation
            .unwrap()
            .contains("You cancelled this video"));
        assert!(view.attachments.is_empty());
        assert_eq!(veo.count("POST", VEO_POST), 1);
        assert_eq!(veo.count("GET", path), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recorded_job_is_interrupted_after_a_restart_without_sending_it_again() {
    let (project, veo, revision) = veo_project(Script {
        hold_first_poll: true,
        ..Script::default()
    })
    .await;
    let database = project.fixture.database.clone();
    let (resources, caller) = (project.resources.clone(), project.caller.clone());
    let intent = video_intent(&project, "media-veo-2", revision);
    let started = tokio::spawn(async move { foreground::start(&resources, &caller, intent).await });
    // The acknowledgement commits before the first poll, so the poll being in flight means
    // the job name is recorded. The process stops there.
    wait_until(|| veo.count("GET", VEO_POLL) == 1).await;
    started.abort();
    assert!(started.await.unwrap_err().is_cancelled());
    let mut tx = database.transaction().await.unwrap();
    assert!(
        media_remote_jobs::remote_job(&mut tx, "owner", "media-veo-2")
            .await
            .unwrap()
            .is_some(),
        "the acknowledged job name must survive the stop"
    );
    tx.rollback().await.unwrap();
    recover_incomplete(&database).await.unwrap();
    wait_for_state(&database, "media-veo-2", MediaState::OutcomeUnknown).await;
    assert_eq!(
        veo.count("POST", VEO_POST),
        1,
        "a recorded job is never re-sent"
    );
    assert_eq!(veo.count("GET", VEO_POLL), 1);
    assert_eq!(veo.count("GET", VEO_FILE), 0);
    assert!(operation_explanation(&database, "media-veo-2")
        .await
        .contains("Kanto restarted"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unacknowledged_send_is_unknown_after_a_restart_and_is_not_sent_again() {
    let (project, veo, revision) = veo_project(Script {
        hold_post: true,
        ..Script::default()
    })
    .await;
    let database = project.fixture.database.clone();
    let (resources, caller) = (project.resources.clone(), project.caller.clone());
    let intent = video_intent(&project, "media-veo-3", revision);
    let started = tokio::spawn(async move { foreground::start(&resources, &caller, intent).await });
    wait_until(|| veo.count("POST", VEO_POST) == 1).await;
    // The request is in flight with no acknowledgement. The process stops there.
    started.abort();
    assert!(started.await.unwrap_err().is_cancelled());
    recover_incomplete(&database).await.unwrap();
    wait_for_state(&database, "media-veo-3", MediaState::OutcomeUnknown).await;
    assert_eq!(
        veo.count("POST", VEO_POST),
        1,
        "an unconfirmed send is not replayed"
    );
    assert_eq!(
        veo.count("GET", VEO_POLL),
        0,
        "no job name was ever recorded to poll"
    );
}

async fn operation_explanation(database: &Database, operation: &str) -> String {
    let mut tx = database.transaction().await.unwrap();
    let stored = media_settings::operation(&mut tx, "owner", operation)
        .await
        .unwrap()
        .expect("the operation is stored");
    tx.rollback().await.unwrap();
    stored.view.explanation.unwrap_or_default()
}

/// The poll guard reads the project grant in its own writer, for the initial check and for
/// the final one. A grant withdrawn between those two checks stops the poll before it reaches
/// the provider, although the foreground proof still holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_poll_whose_project_grant_is_withdrawn_before_its_final_check_is_never_sent() {
    let (project, veo, revision) = veo_project(Script {
        hold_first_poll: true,
        ..Script::default()
    })
    .await;
    let database = project.fixture.database.clone();
    let (resources, caller) = (project.resources.clone(), project.caller.clone());
    let intent = video_intent(&project, "media-veo-2", revision);
    let started = tokio::spawn(async move { foreground::start(&resources, &caller, intent).await });
    wait_until(|| veo.count("GET", VEO_POLL) == 1).await;
    started.abort();
    assert!(started.await.unwrap_err().is_cancelled());
    let transport = crate::providers::inference::network::capture(
        &database,
        &project.credentials,
        &project.resources.handles.provider_operations,
        "owner",
        "google",
        Some(VEO_ACCOUNT),
    )
    .await
    .unwrap();
    let guard = Arc::new(crate::providers::operations::media::video::RemoteSend {
        database: database.clone(),
        principal: "owner".into(),
        operation: "media-veo-2".into(),
        control: crate::providers::inference::attempt::AttemptControl::new(),
    });
    let url = format!("{}/{VEO_OPERATION}", veo.state.base);
    // The grant still holds here, so this poll is sent. That makes the refusal below real.
    transport
        .get(&url)
        .guarded(guard.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(veo.count("GET", VEO_POLL), 2);
    // Keep the real final guard waiting on its proof writer. Cancellation
    // during that wait must still stop the GET after the writer is released.
    let control = crate::providers::inference::attempt::AttemptControl::new();
    let cancelled_guard = Arc::new(crate::providers::operations::media::video::RemoteSend {
        database: database.clone(),
        principal: "owner".into(),
        operation: "media-veo-2".into(),
        control: control.clone(),
    });
    // Observe Pending from the actual RemoteSend final proof future, rather
    // than guessing that transport preparation reached it after a sleep.
    struct ObserveFinal {
        inner: Arc<crate::providers::operations::media::video::RemoteSend>,
        parked: Arc<tokio::sync::Notify>,
    }
    impl crate::configuration::network::HttpDispatchGuard for ObserveFinal {
        fn authorize(
            &self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>>
        {
            crate::configuration::network::HttpDispatchGuard::authorize(self.inner.as_ref())
        }
        fn authorize_after_transport(
            &self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>>
        {
            Box::pin(async {
                let mut check =
                    crate::configuration::network::HttpDispatchGuard::authorize_after_transport(
                        self.inner.as_ref(),
                    );
                std::future::poll_fn(|context| {
                    let result = std::future::Future::poll(check.as_mut(), context);
                    if result.is_pending() {
                        self.parked.notify_one();
                    }
                    result
                })
                .await
            })
        }
    }
    let final_parked = Arc::new(tokio::sync::Notify::new());
    let observed = Arc::new(ObserveFinal {
        inner: cancelled_guard,
        parked: final_parked.clone(),
    });
    let (park, parked) = tokio::sync::oneshot::channel();
    let cancelled = transport
        .get(&url)
        .guarded(observed)
        .send_with_guard(|| async {
            let writer = database.write_transaction().await?;
            park.send(writer)
                .map_err(|_| anyhow::anyhow!("Fixture receiver dropped."))?;
            Ok::<(), anyhow::Error>(())
        });
    tokio::pin!(cancelled);
    let writer = tokio::select! {
        writer = parked => writer.unwrap(),
        result = &mut cancelled => panic!("Final guard did not park: {result:?}"),
    };
    tokio::select! {
        _ = final_parked.notified() => {},
        result = &mut cancelled => panic!("Final proof did not wait for its writer: {result:?}"),
        _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("Final proof was not reached."),
    }
    control.cancel();
    writer.rollback().await.unwrap();
    let error = cancelled
        .await
        .expect_err("Cancelled final proof check must refuse the GET.");
    assert!(
        error.is::<crate::providers::inference::attempt::AttemptCancelled>(),
        "{error:#}"
    );
    assert_eq!(
        veo.count("GET", VEO_POLL),
        2,
        "cancelled final guard sent no GET"
    );
    // The grant is withdrawn after the initial check has passed and before the final one.
    let withdrawn = transport
        .get(&url)
        .guarded(guard)
        .send_with_guard(|| async {
            test_support::execute(
                &project.fixture.database,
                "delete from workspaces where principal_id='owner'",
            )
            .await
            .unwrap();
            Ok::<(), anyhow::Error>(())
        })
        .await;
    assert!(withdrawn.is_err());
    assert_eq!(
        veo.count("GET", VEO_POLL),
        2,
        "no poll is sent once its project grant is withdrawn"
    );
}

/// A finished video is checked again in the writer that saves it. Storage is held busy here,
/// so the video waits after its Importing state is recorded. Then only the origin's proof is
/// withdrawn (the owner epoch changes), while the role, the workspace and admission still hold.
/// The save refuses, and nothing is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_video_is_not_saved_when_its_origin_is_withdrawn_while_storage_is_busy() {
    let (project, veo, revision) = veo_project(Script::default()).await;
    let database = project.fixture.database.clone();
    let slots = crate::attachments::service::WORKERS
        .acquire_many(4)
        .await
        .unwrap();
    let (resources, caller) = (project.resources.clone(), project.caller.clone());
    let intent = video_intent(&project, "media-veo-4", revision);
    let started = tokio::spawn(async move { foreground::start(&resources, &caller, intent).await });
    wait_for_state(&database, "media-veo-4", MediaState::Importing).await;
    test_support::execute(
        &database,
        "update connector_authority_epochs set epoch=epoch+1 where kind='owner' and id='owner'",
    )
    .await
    .unwrap();
    drop(slots);
    wait_for_state(&database, "media-veo-4", MediaState::OutcomeUnknown).await;
    let _ = started.await;
    let pool = database.sqlite_pool().expect("sqlite fixture");
    let saved: i64 = sqlx::query_scalar("select count(*) from attachments")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(saved, 0, "a withdrawn origin saves no attachment");
    assert!(operation_explanation(&database, "media-veo-4")
        .await
        .contains("Your access changed"));
    assert_eq!(veo.count("POST", VEO_POST), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_media_cleanup_settles_even_after_caller_revocation() {
    let (project, veo, revision) = veo_project_on(
        MediaProject::new().await,
        Script {
            hold_first_poll: true,
            ..Script::default()
        },
        Family::Veo,
    )
    .await;
    let (resources, caller) = (project.resources.clone(), project.caller.clone());
    let intent = video_intent(&project, "media-cleanup", revision);
    let started = tokio::spawn(async move { foreground::start(&resources, &caller, intent).await });
    wait_until(|| veo.count("GET", VEO_POLL) == 1).await;
    started.abort();
    assert!(started.await.unwrap_err().is_cancelled());
    crate::storage::db::queries::settings_fixtures::disable_principal(
        &project.fixture.database,
        "owner",
    )
    .await;
    let media = MediaEffects::new(
        project.fixture.database.clone(),
        project.credentials.clone(),
        project.resources.handles.blobs.clone(),
        project.resources.data_dir.clone(),
    );
    let view = media
        .close_open(project.caller.principal(), "media-cleanup")
        .await
        .unwrap();
    assert_eq!(view.state, MediaState::OutcomeUnknown);
    assert_eq!(
        media
            .close_open(project.caller.principal(), "media-cleanup")
            .await
            .unwrap(),
        view
    );
    assert_eq!(veo.count("POST", VEO_POST), 1);
    assert_eq!(veo.count("GET", VEO_POLL), 1);
}

/// A cancelled run cannot poll, download or save its acknowledged video.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recorded_job_owned_by_a_cancelled_run_is_settled_without_any_provider_request() {
    let (project, veo, revision) = veo_project_on(
        MediaProject::new().await,
        Script {
            hold_first_poll: true,
            ..Script::default()
        },
        Family::Veo,
    )
    .await;
    let database = project.fixture.database.clone();
    let (resources, caller) = (project.resources.clone(), project.caller.clone());
    let intent = video_intent(&project, "media-veo-2", revision);
    let started = tokio::spawn(async move { foreground::start(&resources, &caller, intent).await });
    wait_until(|| veo.count("GET", VEO_POLL) == 1).await;
    started.abort();
    assert!(started.await.unwrap_err().is_cancelled());
    // The acknowledged job now carries a run's proof, as a tool call's job does. The proof is
    // immutable once written, so the operation is moved, not updated in place.
    test_support::execute(
        &database,
        "delete from media_operation_authority where operation_id='media-veo-2'",
    )
    .await
    .unwrap();
    test_support::execute(
        &database,
        "update media_operations set operation_id='media-veo-run', view_json=replace(view_json,'media-veo-2','media-veo-run') where operation_id='media-veo-2'",
    )
    .await
    .unwrap();
    test_support::execute(
        &database,
        "insert into media_operation_authority(operation_id,principal_id,origin,run_id,chat_id) values('media-veo-run','owner','run','effect-run',1)",
    )
    .await
    .unwrap();
    assert!(crate::runs::cancellation::request_cancellation(
        &project.fixture.database,
        "effect-run"
    )
    .await
    .unwrap());
    let transport = crate::providers::inference::network::capture(
        &database,
        &project.credentials,
        &project.resources.handles.provider_operations,
        "owner",
        "google",
        Some(VEO_ACCOUNT),
    )
    .await
    .unwrap();
    MediaEffects::new(
        database.clone(),
        project.credentials.clone(),
        project.resources.handles.blobs.clone(),
        project.resources.data_dir.clone(),
    )
    .follow_remote_job(
        project.caller.principal(),
        stored_view(&database, "media-veo-run").await,
        &transport,
        crate::providers::inference::attempt::AttemptControl::new(),
        &project.resources.handles.lifecycle,
    )
    .await
    .unwrap();
    wait_for_state(&database, "media-veo-run", MediaState::OutcomeUnknown).await;
    assert!(operation_explanation(&database, "media-veo-run")
        .await
        .contains("cancelled or ended"));
    assert_eq!(
        veo.count("GET", VEO_POLL),
        1,
        "no poll is sent for a run that has ended"
    );
    assert_eq!(veo.count("POST", VEO_POST), 1);
}

async fn stored_view(
    database: &Database,
    operation: &str,
) -> kanto_contracts::media_settings::MediaOperationView {
    let mut tx = database.transaction().await.unwrap();
    let stored = media_settings::operation(&mut tx, "owner", operation)
        .await
        .unwrap()
        .expect("the operation is stored");
    tx.rollback().await.unwrap();
    stored.view
}

/// An Omni video is created once, its file is polled until it is active, and then it is
/// downloaded and saved. The one create request carries the documented flags and options, and
/// the counts the create response reports are kept with the saved operation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_omni_video_is_created_once_downloaded_and_saved_with_its_counts() {
    let (project, veo, revision) = veo_project_on(
        MediaProject::unaccepted().await,
        Script::default(),
        Family::Omni,
    )
    .await;
    let database = project.fixture.database.clone();
    let intent = omni_intent(&project, "media-omni-1", revision);
    let view = foreground::start(&project.resources, &project.caller, intent)
        .await
        .unwrap();
    assert_eq!(view.state, MediaState::Completed);
    assert_eq!(
        veo.count("POST", OMNI_CREATE),
        1,
        "the video is created exactly once"
    );
    assert_eq!(veo.count("GET", OMNI_FILE), 1);
    assert_eq!(veo.count("GET", OMNI_DOWNLOAD), 1);
    let create = veo
        .requests()
        .into_iter()
        .find(|request| request.starts_with("POST /v1beta/interactions "))
        .expect("one create request");
    for flag in [
        r#""input":"a marble rolling""#,
        r#""aspect_ratio":"16:9""#,
        r#""resolution":"720p""#,
        r#""delivery":"uri""#,
        r#""task":"text_to_video""#,
        r#""background":false"#,
        r#""store":false"#,
        r#""stream":false"#,
    ] {
        assert!(create.contains(flag), "{flag} is sent in {create}");
    }
    assert_eq!(
        view.attachments.len(),
        1,
        "the video is saved as one attachment"
    );
    assert_eq!(view.attachments[0].content_type, "video/mp4");
    let stored = stored_view(&database, "media-omni-1").await;
    assert_eq!(
        (
            stored.usage.input_tokens,
            stored.usage.output_tokens,
            stored.usage.total_tokens
        ),
        (Some(12), Some(340), Some(352)),
    );
}
