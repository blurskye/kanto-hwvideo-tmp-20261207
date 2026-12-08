//! One runtime-owned browser per owner and profile, independent of its viewers.
//! The command queue serializes actions and human takeovers; permissions are
//! checked before effects. Releasing control also stops uploads still being staged.
//! While someone watches live, the daemon records the browser's hidden display and
//! sends its pictures and sound on the session stream; viewers' input arrives over a
//! WebRTC data channel and, after the lease check, goes to the browser display's own
//! pointer and keyboard.
use super::{
    downloads,
    launch::{
        self, Cause, Deadline, Failure, HelperSteps, Step, Timings, LAUNCH_DEADLINE, LOG_TARGET,
    },
    live::Live,
    navigation, profiles, webrtc,
};
use crate::{
    execution::{
        browser::{
            helper::{CallCancelled, Helper, NoHello, Refused},
            host::{Host, Renderer, RendererChoice, HELPER_SIZES_WINDOW},
            screen::{self, Packet, PageRect, ResizeFailed, Screen, SocketPathTooLong},
            BrowserRuntime,
        },
        json_process::{last_lines, LOG_TAIL},
    },
    identity::caller::AuthenticatedCaller,
    projects::effect::LiveAuthority,
    resources::{OwnedWork, RuntimeLifecycle},
    runs::context::AdmittedRunRequest,
    storage::db::{queries::browser as grants, Database},
};
use anyhow::{ensure, Context as _, Result};
use base64::Engine as _;
use kanto_browser_input::Injector;
use kanto_contracts::{
    attention::{AttentionKind, AttentionRow},
    browser::*,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};
use str0m::change::SdpOffer;
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch, Mutex as AsyncMutex, Notify},
    task::{JoinHandle, JoinSet},
};

const MAX_SESSIONS: usize = 4;
const COMMAND_QUEUE: usize = 16;
/// Download events can arrive while the session is waiting for a helper reply.
const DOWNLOAD_EVENT_LIMIT: usize = 128;
const DOWNLOAD_EVENT_OVERFLOW: &str = "The browser sent too many download events.";
/// Linux filenames are at most 255 bytes. Never truncate a file lookup key.
const DOWNLOAD_BASENAME_LIMIT: usize = 255;
/// About two seconds of live pictures and sound; a viewer further behind gets a gap and a
/// new key picture.
const EVENT_QUEUE: usize = 256;
/// How long an open waits for its browser to start: the launch deadline, then the
/// failed start's shutdown.
const OPEN_WAIT: Duration = LAUNCH_DEADLINE.saturating_add(Duration::from_secs(5));
/// The helper says hello as soon as it runs.
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// The helper is told this much less time than the launch has left, so its own cause
/// arrives before the daemon stops waiting.
const HELPER_MARGIN: Duration = Duration::from_secs(2);
/// How long a browser ended for holding a profile gets to let go of it.
const HOLDER_EXIT_WAIT: Duration = Duration::from_secs(3);
const COMMAND_DEADLINE: Duration = Duration::from_secs(60);
/// A settings change waits this long for each running browser to take it.
const ADBLOCK_APPLY_WAIT: Duration = Duration::from_secs(15);
// A busy session must not apply old human input after the caller has left.
const PERSON_QUEUE_WAIT: Duration = Duration::from_secs(15);
const OPENING_WAIT: Duration = Duration::from_secs(15);
/// A browser whose start failed or was given up gets this long to close.
const STOP_GRACE: Duration = Duration::from_secs(3);
/// A running browser gets this long to save its session and close.
const RUNNING_STOP_GRACE: Duration = Duration::from_secs(12);
/// Why sessions end that no one needs to look into.
const CLOSED_BY_OWNER: &str = "Closed by its owner.";
const KANTO_STOPPED: &str = "Kanto stopped.";
const START_ABANDONED: &str = "The browser start was cancelled or timed out.";
const PROFILE_DELETED: &str = "The browser profile was deleted.";
/// Return idle human control to the agent.
const PERSON_IDLE: Duration = Duration::from_secs(300);
/// A quiet stream repeats the current view this often, so a closed page is noticed when
/// the write fails and its control is freed for the next page.
const STREAM_KEEPALIVE: Duration = Duration::from_secs(5);
/// The largest site icon data URL a tab carries.
const ICON_LIMIT: usize = 48 * 1024;
const VIEWPORT_WIDTH: u32 = 1280;
const VIEWPORT_HEIGHT: u32 = 800;
const TITLE_LIMIT: usize = 512;
/// The narrowest page the browser lays out; a narrower viewer gets a scaled picture.
const BROWSER_MIN_WIDTH: u32 = 500;
/// How soon the live picture is checked again after the page was not ready to show.
const SHOW_RETRY: Duration = Duration::from_millis(500);
const RECORD_RETRY: Duration = Duration::from_secs(3);

type Key = (String, String);

/// The browser this daemon would start, with the environment its processes get, as
/// JSON, with the environment of a session set up in `run`, which is made private. For
/// package checks that run the browser without the daemon
/// (`kanto-daemon --browser-runtime RUN`).
pub fn installed_browser(run: &Path) -> Result<Value> {
    let runtime = BrowserRuntime::from_installation().context("This package has no browser.")?;
    let missing = runtime.missing();
    ensure!(
        missing.is_empty(),
        "The browser lacks {}.",
        missing.join(", ")
    );
    profiles::ensure_private(run)?;
    let setup = runtime
        .session_environment(run)
        .context("The browser could not be set up for a session.")?;
    Ok(runtime.describe(&setup))
}

/// The runtime's browser sessions. Each runtime has one pool; nothing is process-global.
#[derive(Default)]
pub struct Sessions {
    runtime: Option<BrowserRuntime>,
    sessions: Mutex<HashMap<Key, Arc<Session>>>,
    /// Serializes the check and registration of a start, so two requests for one
    /// profile never launch two browsers. Not held while a browser starts.
    pub(super) opening: Arc<AsyncMutex<()>>,
    /// Whether the GPU display works on this computer, learned once.
    renderers: Arc<RendererChoice>,
    /// Orders saved grants with session initialization and view publication.
    grant_changes: Arc<AsyncMutex<()>>,
}

/// One running session as the rest of the runtime sees it.
pub struct Session {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Envelope>,
}

/// State shared by the session task, requests and stream subscribers. Every event is
/// sent while the lock is held, so a subscriber's snapshot and its receiver agree.
struct Shared {
    state: Mutex<State>,
    events: broadcast::Sender<BrowserStreamEvent>,
    /// Wakes the session task to start, stop or re-show the live picture.
    screen: Notify,
    /// A committed profile deletion stops the session ahead of queued commands.
    deleted: Notify,
    /// Live pictures are sent hidden while false: the page is changing size or tab.
    shown: Arc<AtomicBool>,
    /// How the start went, once it has: every open of a starting browser waits here.
    started: watch::Sender<Option<BrowserResult<()>>>,
}

struct State {
    starting: bool,
    startup_failed: bool,
    view: BrowserSessionView,
    sequence: u64,
    latest_frame: Option<BrowserStreamEvent>,
    person: Option<PersonControl>,
    takeovers: HashMap<u32, Takeover>,
    /// Input ends when the controlling client's last viewer disconnects.
    viewers: HashMap<u64, Viewer>,
    next_id: u64,
    /// Live input peers, once the browser has started.
    live: Option<Live>,
    /// A viewer needs a new key picture to start decoding.
    key_wanted: bool,
    /// The browser display's pointer and keyboard, for the person's live input.
    devices: Option<Injector>,
    /// Where the page last sat in the browser window.
    page: Option<PageRect>,
}

impl State {
    fn holds_input(&self, client: &str, view: &BrowserSessionView) -> bool {
        view.session == self.view.session
            && self
                .person
                .as_ref()
                .is_some_and(|held| held.client == client && view.input_lease == Some(held.lease))
    }
}

/// Commands are serialized by the session task. The guard clears busy even
/// if the helper refuses the command or a stopped session drops the future.
struct AgentBusy<'a>(&'a Shared);

impl<'a> AgentBusy<'a> {
    fn start(shared: &'a Shared) -> Self {
        let mut state = shared.lock();
        state.view.agent_busy = true;
        shared.publish(&mut state);
        Self(shared)
    }
}

impl Drop for AgentBusy<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.view.agent_busy = false;
        self.0.publish(&mut state);
    }
}

struct Takeover {
    owner: String,
    database: Database,
    row: AttentionRow,
}

impl Takeover {
    fn notify(&self) {
        self.database.signals().touch(&self.owner);
    }
}

struct Viewer {
    client: String,
    /// Closing the stream drops this sender and ends its input peers.
    lifetime: watch::Sender<()>,
    peers: usize,
    /// When this viewer last asked for a key picture over HTTP.
    key_asked: Option<Instant>,
}

struct PersonControl {
    client: String,
    lease: BrowserInputLease,
    last: Instant,
}

/// The client or run asking for an action.
pub enum Actor {
    Person(Person),
    Agent {
        run: String,
        authority: Option<LiveAuthority>,
    },
}

/// Rechecks the client's session or paired device before each effect.
pub struct Person {
    client: String,
    authority: LiveAuthority,
    lease: Option<BrowserInputLease>,
    pub(super) upload_caller: Option<AuthenticatedCaller>,
    pub(super) dispatch_by: tokio::time::Instant,
}

impl Person {
    pub fn new(client: String, authority: LiveAuthority) -> Self {
        Self {
            client,
            authority,
            lease: None,
            upload_caller: None,
            dispatch_by: tokio::time::Instant::now() + PERSON_QUEUE_WAIT,
        }
    }

    pub fn input(client: String, authority: LiveAuthority, lease: BrowserInputLease) -> Self {
        Self {
            client,
            authority,
            lease: Some(lease),
            upload_caller: None,
            dispatch_by: tokio::time::Instant::now() + PERSON_QUEUE_WAIT,
        }
    }
}

struct Dispatch {
    by: tokio::time::Instant,
    started: oneshot::Sender<()>,
}

impl Dispatch {
    fn check(&self) -> BrowserResult<()> {
        if self.started.is_closed() || tokio::time::Instant::now() >= self.by {
            return Err(BrowserError::Busy);
        }
        Ok(())
    }

    fn begin(dispatch: Option<Self>) -> BrowserResult<()> {
        if let Some(dispatch) = dispatch {
            dispatch.check()?;
            dispatch.started.send(()).map_err(|_| BrowserError::Busy)?;
        }
        Ok(())
    }
}

pub struct Outcome {
    pub(crate) view: BrowserSessionView,
    pub(crate) text: Option<String>,
    /// What the engine blocked on the tab, for an ad blocking read.
    pub(crate) shields: Option<BrowserPageShields>,
    /// The caller publishes this file as an attachment; its guard removes the file.
    pub(crate) screenshot: Option<TemporaryScreenshot>,
}

/// Removes the temporary screenshot even if its reply or publication is abandoned.
pub(crate) struct TemporaryScreenshot(PathBuf);
impl std::ops::Deref for TemporaryScreenshot {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl Drop for TemporaryScreenshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// An authorized attachment, privately copied before reaching the browser.
pub struct UploadSource {
    pub name: String,
    pub size: u64,
    pub file: Arc<File>,
}

/// A viewer's starting snapshot followed by live events.
pub struct Subscription {
    pending: VecDeque<BrowserStreamEvent>,
    events: broadcast::Receiver<BrowserStreamEvent>,
    done: bool,
    last_view_revision: u64,
    shared: Arc<Shared>,
    viewer: u64,
}

impl Subscription {
    /// The next event, or `None` after the session ended. A slow viewer receives a gap
    /// marker and a fresh status instead of silently missing updates.
    pub async fn next(&mut self) -> Option<BrowserStreamEvent> {
        if self.done {
            return None;
        }
        loop {
            let mut event = match self.pending.pop_front() {
                Some(event) => event,
                None => match tokio::time::timeout(STREAM_KEEPALIVE, self.events.recv()).await {
                    Err(_) => BrowserStreamEvent::Status {
                        view: self.shared.view(),
                        viewer: None,
                    },
                    Ok(Ok(event)) => event,
                    Ok(Err(broadcast::error::RecvError::Lagged(missed))) => {
                        self.shared.want_key();
                        // A missed view change might not be repeated while media keeps flowing.
                        self.pending.push_back(BrowserStreamEvent::Status {
                            view: self.shared.view(),
                            viewer: None,
                        });
                        BrowserStreamEvent::Gap { missed }
                    }
                    Ok(Err(broadcast::error::RecvError::Closed)) => return None,
                },
            };
            if let BrowserStreamEvent::Status { view, .. } = &mut event {
                if view.revision < self.last_view_revision {
                    continue;
                }
                self.last_view_revision = view.revision;
                let state = self.shared.lock();
                if let Some(viewer) = state.viewers.get(&self.viewer) {
                    view.holds_input = state.holds_input(&viewer.client, view);
                }
            }
            if matches!(event, BrowserStreamEvent::Ended { .. }) {
                self.done = true;
            }
            return Some(event);
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.shared.end_stream(self.viewer);
    }
}

enum Envelope {
    Command {
        actor: Actor,
        command: BrowserCommand,
        /// Attachments a file chooser may receive. Empty for every other command.
        sources: Vec<UploadSource>,
        dispatch: Option<Dispatch>,
        reply: oneshot::Sender<BrowserResult<Outcome>>,
    },
    /// A queued take requires its original viewer to remain connected.
    Control {
        person: Person,
        viewer: Option<u64>,
        control: BrowserControl,
        reply: oneshot::Sender<BrowserResult<BrowserSessionView>>,
    },
    /// The owner's changed ad blocking settings. Replies whether the browser refused
    /// the owner's rules.
    Adblock {
        settings: serde_json::Map<String, Value>,
        reply: oneshot::Sender<bool>,
    },
    /// Ends the session and replies after shutdown. Only a committed profile deletion
    /// may close without rechecking the caller.
    Close {
        authority: LiveAuthority,
        reply: oneshot::Sender<BrowserResult<BrowserSessionView>>,
    },
}

/// Shown when this runtime was installed without the browser toolchain.
const NOT_INSTALLED: &str =
    "The browser is not installed on the computer running Kanto. Reinstall Kanto to add it.";

impl Sessions {
    pub(super) async fn lock_opening(&self) -> BrowserResult<tokio::sync::OwnedMutexGuard<()>> {
        tokio::time::timeout(OPENING_WAIT, self.opening.clone().lock_owned())
            .await
            .map_err(|_| BrowserError::Busy)
    }

    pub(crate) fn new(runtime: Option<BrowserRuntime>) -> Self {
        Self {
            runtime,
            ..Self::default()
        }
    }

    /// Starts the owner's browser for `profile`, or returns the running one. Returns
    /// once the browser answers, so a failed start is reported to the caller.
    pub(crate) async fn open(
        &self,
        database: &Database,
        lifecycle: &Arc<RuntimeLifecycle>,
        data_dir: &Path,
        owner: &str,
        profile: &str,
        authority: LiveAuthority,
    ) -> BrowserResult<BrowserSessionView> {
        let runtime = self
            .runtime
            .clone()
            .ok_or_else(|| BrowserError::Unavailable {
                detail: NOT_INSTALLED.into(),
            })?;
        // Every wait of this launch counts against one deadline, made now.
        let deadline = Deadline::after(LAUNCH_DEADLINE);
        // Held only to check the registry and register a new session: a second open of
        // the same profile then finds it and waits for the same start.
        let opening = self.lock_opening().await?;
        super::service::require_profile(database, owner, profile).await?;
        if let Some(session) = self.live(owner, profile)? {
            authority().await.map_err(|_| BrowserError::Unauthorized)?;
            let started = session.shared.started.subscribe();
            drop(opening);
            wait_started(started, &authority).await?;
            return Ok(session.view());
        }
        let grant_change = self.grant_changes.lock().await;
        let agent_grant = grants::profile_grant(database, owner, profile)
            .await
            .map_err(|_| BrowserError::Failed {
                detail: "The browser grant could not be read.".into(),
            })?;
        authority().await.map_err(|_| BrowserError::Unauthorized)?;
        let key = (owner.to_owned(), profile.to_owned());
        let shared = Arc::new(Shared::new(initial_view(profile, agent_grant)));
        // Listening before the task runs, so its outcome always has a listener.
        let started = shared.started.subscribe();
        let (commands, receiver) = mpsc::channel(COMMAND_QUEUE);
        {
            let mut sessions = self.registry()?;
            let mut running = 0;
            sessions.retain(|_, session| {
                let state = session.shared.lock();
                if state.view.phase == BrowserPhase::Ended {
                    state.startup_failed
                } else {
                    running += 1;
                    true
                }
            });
            if running >= MAX_SESSIONS {
                return Err(BrowserError::Busy);
            }
            sessions.insert(
                key.clone(),
                Arc::new(Session {
                    shared: shared.clone(),
                    commands,
                }),
            );
        }
        drop(grant_change);
        let task = Task {
            runtime,
            database: database.clone(),
            owner: owner.to_owned(),
            profile: profile.to_owned(),
            data_dir: data_dir.to_owned(),
            dirs: profiles::dirs(data_dir, owner, profile),
            deadline,
            renderers: self.renderers.clone(),
            shared: shared.clone(),
            commands: receiver,
        };
        let spawned = lifecycle.spawn(
            OwnedWork::Effect,
            None,
            run(lifecycle.clone(), task, authority.clone()),
        );
        // A runtime that is stopping never starts the browser; the caller sees no session.
        let Some(handle) = spawned else {
            self.forget(&key, &shared);
            return Err(BrowserError::Unavailable {
                detail: "The runtime is stopping.".into(),
            });
        };
        // Joined by the lifecycle at shutdown; dropping the handle only detaches it.
        drop(handle);
        drop(opening);
        // The task retains profile exclusion until physical shutdown finishes, even if
        // this waiter times out or is cancelled.
        wait_started(started, &authority).await?;
        Ok(shared.view())
    }

    /// At daemon start, before any browser opens: says once what of the browser is
    /// missing, and removes what a stopped daemon's browsers left behind.
    pub(crate) fn startup(&self, data_dir: &Path) {
        match &self.runtime {
            None => tracing::warn!(
                target: LOG_TARGET,
                step = Step::Toolchain.as_str(),
                "browser sessions are unavailable: the browser is not installed"
            ),
            Some(runtime) => {
                let missing = runtime.missing();
                if !missing.is_empty() {
                    tracing::warn!(
                        target: LOG_TARGET,
                        step = Step::Toolchain.as_str(),
                        missing = %missing.join(", "),
                        "browser sessions are unavailable: part of the browser is missing"
                    );
                }
            }
        }
        super::sweep::run(data_dir);
    }

    /// Hands the owner's changed ad blocking settings to each of their running browsers.
    /// A browser still starting takes them once it has started. Returns whether any
    /// browser refused the owner's rules.
    pub(crate) async fn apply_adblock(
        &self,
        owner: &str,
        settings: serde_json::Map<String, Value>,
    ) -> bool {
        let sessions: Vec<Arc<Session>> = match self.registry() {
            Ok(sessions) => sessions
                .iter()
                .filter(|((session_owner, _), session)| session_owner == owner && !session.ended())
                .map(|(_, session)| session.clone())
                .collect(),
            Err(_) => return false,
        };
        let mut rejected = false;
        for session in sessions {
            let (reply, answer) = oneshot::channel();
            if session
                .send(Envelope::Adblock {
                    settings: settings.clone(),
                    reply,
                })
                .is_err()
            {
                continue;
            }
            if let Ok(Ok(refused)) = tokio::time::timeout(ADBLOCK_APPLY_WAIT, answer).await {
                rejected |= refused;
            }
        }
        rejected
    }

    pub(crate) fn view(&self, owner: &str, profile: &str) -> BrowserResult<BrowserSessionView> {
        self.live(owner, profile)?
            .map(|session| session.view())
            .ok_or(BrowserError::NotRunning)
    }

    pub(crate) fn holds_input(&self, owner: &str, client: &str, view: &BrowserSessionView) -> bool {
        self.live(owner, &view.profile)
            .ok()
            .flatten()
            .is_some_and(|session| session.shared.lock().holds_input(client, view))
    }

    /// Streams the session to `client`. Watching never grants input.
    pub(crate) fn subscribe(
        &self,
        owner: &str,
        profile: &str,
        client: &str,
    ) -> BrowserResult<Subscription> {
        let session = self.live(owner, profile)?.ok_or(BrowserError::NotRunning)?;
        Ok(session.subscribe(client))
    }

    /// Answers a viewer's WebRTC input offer. Only a client that is watching the session
    /// may connect; its input still needs the current lease. While it is connected, the
    /// session stream carries the live picture and sound.
    pub(crate) async fn video(
        &self,
        owner: &str,
        client: &str,
        authority: LiveAuthority,
        offer: &BrowserVideoRequest,
    ) -> BrowserResult<BrowserVideoAnswer> {
        if offer.input_offer.len() > MAX_SDP {
            return Err(BrowserError::InvalidRequest);
        }
        let session = self
            .live(owner, &offer.profile)?
            .ok_or(BrowserError::NotRunning)?;
        let viewer_id = offer.viewer;
        authority().await.map_err(|_| BrowserError::Unauthorized)?;
        let (live, devices, lifetime) = {
            let state = session.shared.lock();
            let viewer = state
                .viewers
                .get(&viewer_id)
                .filter(|viewer| state.view.session == offer.session && viewer.client == client)
                .ok_or(BrowserError::ViewRequired)?;
            (
                state.live.clone(),
                state.devices.clone(),
                viewer.lifetime.subscribe(),
            )
        };
        let (Some(live), Some(devices)) = (live, devices) else {
            return Err(BrowserError::NotRunning);
        };
        let input_offer =
            SdpOffer::from_sdp_string(&offer.input_offer).map_err(|_| BrowserError::Failed {
                detail: "The input offer is not valid SDP.".into(),
            })?;
        let slot = live.reserve(viewer_id).await.ok_or(BrowserError::Busy)?;
        authority().await.map_err(|_| BrowserError::Unauthorized)?;
        let shared = session.shared.clone();
        let input_client = client.to_owned();
        let may_input: webrtc::InputCheck = Arc::new(move |lease, activity| {
            expire_person_input(&shared);
            let mut state = shared.lock();
            if !state.viewers.contains_key(&viewer_id) {
                return false;
            }
            if activity {
                person_holds_input(&mut state, &input_client, Some(lease), Instant::now())
            } else {
                state
                    .person
                    .as_ref()
                    .is_some_and(|held| held.client == input_client && held.lease == lease)
            }
        });
        let shared = session.shared.clone();
        let want_key: webrtc::KeyRequest = Arc::new(move || {
            let viewing = shared.lock().viewers.contains_key(&viewer_id);
            if viewing {
                shared.want_key();
            }
        });
        let (input_answer, viewer) =
            webrtc::answer(input_offer, devices, authority, may_input, want_key)
                .await
                .map_err(|error| BrowserError::Failed {
                    detail: error.to_string(),
                })?;
        let watching = Watching::start(session.shared.clone(), viewer_id, client)?;
        tracing::debug!(viewer = viewer_id, "browser video viewer joined");
        if !live.attach(slot, |stop| async move {
            viewer.run(&stop, lifetime).await;
            drop(watching);
        }) {
            return Err(BrowserError::Busy);
        }
        Ok(BrowserVideoAnswer { input_answer })
    }

    /// Sends one action to the session. Authority is checked by the session task.
    pub(crate) async fn command(
        &self,
        owner: &str,
        profile: &str,
        actor: Actor,
        mut command: BrowserCommand,
        sources: Vec<UploadSource>,
    ) -> BrowserResult<Outcome> {
        command.validate()?;
        if let BrowserCommand::Navigate { url, .. } | BrowserCommand::NewTab { url: Some(url) } =
            &mut command
        {
            *url = navigation::parse(url)
                .ok_or(BrowserError::InvalidRequest)?
                .into();
        }
        let session = self.live(owner, profile)?.ok_or(BrowserError::NotRunning)?;
        let (reply, answer) = oneshot::channel();
        let (dispatch, waiting) = match &actor {
            Actor::Person(person) => {
                let by = person.dispatch_by;
                let (started, waiting) = oneshot::channel();
                (Some(Dispatch { by, started }), Some((by, waiting)))
            }
            Actor::Agent { .. } => (None, None),
        };
        session.send(Envelope::Command {
            actor,
            command,
            sources,
            dispatch,
            reply,
        })?;
        let dispatched = if let Some((by, mut waiting)) = waiting {
            tokio::select! {
                biased;
                started = &mut waiting => started.is_ok(),
                _ = tokio::time::sleep_until(by) => {
                    // Refuse an unsent command. If dispatch won the race, wait
                    // for the helper result, which can report an unknown outcome.
                    waiting.close();
                    if waiting.try_recv().is_err() {
                        return Err(BrowserError::Busy);
                    }
                    true
                }
            }
        } else {
            false
        };
        answer.await.map_err(|_| {
            if dispatched {
                BrowserError::UnknownOutcome {
                    detail: "The browser stopped before answering.".into(),
                }
            } else {
                BrowserError::NotRunning
            }
        })?
    }

    pub(crate) fn request_takeover(
        &self,
        owner: &str,
        profile: &str,
        database: &Database,
        request: &AdmittedRunRequest,
        reason: String,
    ) -> BrowserResult<()> {
        let session = self.live(owner, profile)?.ok_or(BrowserError::NotRunning)?;
        session.shared.request_takeover(
            owner,
            database,
            request.chat_id,
            request.bot_id.clone(),
            request.project_directory_id.clone(),
            reason,
        )
    }

    /// Pending requests belong only to the verified owner of the live profile.
    pub fn takeovers(&self, owner: &str) -> Vec<AttentionRow> {
        let Ok(sessions) = self.registry() else {
            return Vec::new();
        };
        sessions
            .iter()
            .filter(|((user, _), _)| user == owner)
            .flat_map(|(_, session)| {
                session
                    .shared
                    .lock()
                    .takeovers
                    .values()
                    .map(|entry| entry.row.clone())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Asks for a key picture for the viewer `person` watches with: its decoder lost its
    /// place and its data channel is not open. Only a viewing client may ask; more than one
    /// request every 250 ms from a viewer asks nothing more.
    pub(crate) async fn key_picture(
        &self,
        owner: &str,
        profile: &str,
        person: Person,
    ) -> BrowserResult<BrowserSessionView> {
        let session = self.live(owner, profile)?.ok_or(BrowserError::NotRunning)?;
        authorize(&person).await?;
        session.shared.ask_key(&person.client, Instant::now())?;
        Ok(session.shared.view())
    }

    /// Changes input control after already-queued commands finish.
    pub(crate) async fn control(
        &self,
        owner: &str,
        profile: &str,
        person: Person,
        control: BrowserControl,
    ) -> BrowserResult<BrowserSessionView> {
        let session = self.live(owner, profile)?.ok_or(BrowserError::NotRunning)?;
        let viewer = session.shared.viewer_of(&person.client);
        if matches!(control, BrowserControl::Release { .. }) {
            authorize(&person).await?;
        }
        let slot = session
            .commands
            .try_reserve()
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => BrowserError::Busy,
                mpsc::error::TrySendError::Closed(_) => BrowserError::NotRunning,
            })?;
        // Refuse uploads still being staged, but wait for dispatched commands before replying.
        if matches!(control, BrowserControl::Release { .. }) {
            session
                .shared
                .take_control(&person.client, viewer, control)?;
        }
        let (reply, answer) = oneshot::channel();
        slot.send(Envelope::Control {
            person,
            viewer,
            control,
            reply,
        });
        match answer.await {
            Ok(outcome) => outcome,
            Err(_) => Err(BrowserError::NotRunning),
        }
    }

    pub(crate) async fn set_agent_grant(
        self: &Arc<Self>,
        caller: &AuthenticatedCaller,
        profile: &str,
        grant: BrowserGrant,
    ) -> BrowserResult<()> {
        let resources = caller.resources();
        let database = &resources.store.database;
        let lifecycle = &resources.handles.lifecycle;
        let owner = caller.principal().user_id();
        let caller = caller.clone();
        let opening = self.lock_opening().await?;
        let change = self.grant_changes.clone().lock_owned().await;
        super::service::require_profile(database, owner, profile).await?;
        let sessions = self.clone();
        let database = database.clone();
        let owner = owner.to_owned();
        let profile = profile.to_owned();
        let failed = || BrowserError::Failed {
            detail: "The browser grant could not be saved.".into(),
        };
        // The request can disappear during COMMIT. Keep the locks until the
        // owned task has both committed and published the new grant.
        let saved = lifecycle
            .spawn(OwnedWork::Effect, None, async move {
                let (_opening, _change) = (opening, change);
                let mut tx = database.write_transaction().await.map_err(|_| failed())?;
                if caller.verify_in_transaction(&mut tx).await.is_err()
                    || !grants::enabled_owner(&mut tx, &owner)
                        .await
                        .map_err(|_| failed())?
                {
                    return Err(BrowserError::Unauthorized);
                }
                let session = sessions
                    .registry()?
                    .get(&(owner.clone(), profile.clone()))
                    .cloned();
                grants::set_profile_grant(&mut tx, &owner, &profile, grant)
                    .await
                    .map_err(|_| failed())?;
                tx.commit().await.map_err(|_| failed())?;
                if let Some(session) = session {
                    session.shared.set_grant(grant);
                }
                Ok(())
            })
            .ok_or_else(|| BrowserError::Unavailable {
                detail: "The runtime is stopping.".into(),
            })?;
        saved.await.map_err(|_| failed())?
    }

    /// Saved access is visible and editable even when no browser is running.
    pub(crate) async fn profile_view(
        &self,
        database: &Database,
        owner: &str,
        profile: &str,
    ) -> BrowserResult<BrowserSessionView> {
        let _change = self.grant_changes.lock().await;
        if let Some(session) = self.registry()?.get(&(owner.into(), profile.into())) {
            // A browser still starting has no stream or video yet, so a viewer that saw it
            // running would connect too early; it opens and waits for the start instead.
            if !session.shared.lock().starting {
                return Ok(session.view());
            }
        }
        let grant = grants::profile_grant(database, owner, profile)
            .await
            .map_err(|_| BrowserError::Failed {
                detail: "The browser grant could not be read.".into(),
            })?;
        let mut view = initial_view(profile, grant);
        view.phase = BrowserPhase::Ended;
        Ok(view)
    }

    pub(super) async fn stop_deleted_profile(
        &self,
        owner: &str,
        profile: &str,
    ) -> BrowserResult<()> {
        let Some(session) = self.live(owner, profile)? else {
            return Ok(());
        };
        let mut events = session.shared.events.subscribe();
        session.shared.deleted.notify_one();
        while !session.ended() {
            tokio::select! {
                _ = events.recv() => {}
                () = session.commands.closed() => {
                    if !session.ended() {
                        return Err(BrowserError::NotRunning);
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn close(
        &self,
        owner: &str,
        profile: &str,
        authority: LiveAuthority,
    ) -> BrowserResult<BrowserSessionView> {
        let session = self.live(owner, profile)?.ok_or(BrowserError::NotRunning)?;
        let (reply, answer) = oneshot::channel();
        session.send(Envelope::Close { authority, reply })?;
        let view = answer.await.map_err(|_| BrowserError::NotRunning)??;
        self.forget(&(owner.to_owned(), profile.to_owned()), &session.shared);
        Ok(view)
    }

    pub(super) fn forget_deleted_profile(&self, owner: &str, profile: &str) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.remove(&(owner.to_owned(), profile.to_owned()));
        }
    }

    fn registry(&self) -> BrowserResult<MutexGuard<'_, HashMap<Key, Arc<Session>>>> {
        self.sessions.lock().map_err(|_| BrowserError::Failed {
            detail: "The browser registry is unavailable.".into(),
        })
    }

    /// The running session for an owner and profile, without discarding its last view.
    fn live(&self, owner: &str, profile: &str) -> BrowserResult<Option<Arc<Session>>> {
        let key = (owner.to_owned(), profile.to_owned());
        Ok(self
            .registry()?
            .get(&key)
            .filter(|session| !session.ended())
            .cloned())
    }

    fn forget(&self, key: &Key, shared: &Arc<Shared>) {
        if let Ok(mut sessions) = self.sessions.lock() {
            if sessions
                .get(key)
                .is_some_and(|session| Arc::ptr_eq(&session.shared, shared))
            {
                sessions.remove(key);
            }
        }
    }
}

impl Session {
    fn send(&self, envelope: Envelope) -> BrowserResult<()> {
        self.commands
            .try_send(envelope)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => BrowserError::Busy,
                mpsc::error::TrySendError::Closed(_) => BrowserError::NotRunning,
            })
    }

    fn ended(&self) -> bool {
        self.shared.lock().view.phase == BrowserPhase::Ended
    }

    fn view(&self) -> BrowserSessionView {
        expire_person_input(&self.shared);
        self.shared.view()
    }

    fn subscribe(&self, client: &str) -> Subscription {
        expire_person_input(&self.shared);
        let mut guard = self.shared.lock();
        let state: &mut State = &mut guard;
        let events = self.shared.events.subscribe();
        let viewer = state.next_id;
        state.next_id += 1;
        state.viewers.insert(
            viewer,
            Viewer {
                client: client.to_owned(),
                lifetime: watch::channel(()).0,
                peers: 0,
                key_asked: None,
            },
        );
        self.shared.screen.notify_one();
        let mut pending = VecDeque::from([BrowserStreamEvent::Status {
            view: state.view.clone(),
            viewer: Some(viewer),
        }]);
        if state.view.phase == BrowserPhase::Ended {
            pending.push_back(BrowserStreamEvent::Ended {
                detail: state
                    .view
                    .detail
                    .clone()
                    .unwrap_or_else(|| "The browser ended.".into()),
            });
        } else if let Some(mut frame) = state.latest_frame.clone() {
            if let BrowserStreamEvent::Frame { replayed, .. } = &mut frame {
                *replayed = true;
            }
            pending.push_back(frame);
        }
        Subscription {
            pending,
            events,
            done: false,
            last_view_revision: 0,
            shared: self.shared.clone(),
            viewer,
        }
    }
}

impl Shared {
    fn new(view: BrowserSessionView) -> Self {
        let (events, _) = broadcast::channel(EVENT_QUEUE);
        Self {
            state: Mutex::new(State {
                starting: true,
                startup_failed: false,
                view,
                sequence: 0,
                latest_frame: None,
                person: None,
                takeovers: HashMap::new(),
                viewers: HashMap::new(),
                next_id: 1,
                live: None,
                key_wanted: false,
                devices: None,
                page: None,
            }),
            events,
            screen: Notify::new(),
            deleted: Notify::new(),
            shown: Arc::new(AtomicBool::new(false)),
            started: watch::Sender::new(None),
        }
    }

    /// Keep session state observable after a task panics.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn view(&self) -> BrowserSessionView {
        self.lock().view.clone()
    }

    /// Publishes a new revision of the view. Callers hold the lock.
    fn publish(&self, state: &mut State) {
        Self::prune_takeovers(state);
        state.view.waiting_for_you = if state.person.is_none() {
            state
                .view
                .tabs
                .iter()
                .find(|tab| tab.active)
                .and_then(|tab| state.takeovers.get(&tab.id))
                .and_then(|pending| {
                    Some(kanto_contracts::browser::BrowserTakeoverRequest {
                        chat_id: pending.row.chat_id?,
                        bot_id: pending.row.bot_id.clone(),
                    })
                })
        } else {
            None
        };
        state.view.revision += 1;
        let _ = self.events.send(BrowserStreamEvent::Status {
            view: state.view.clone(),
            viewer: None,
        });
    }

    /// Publish changes to human control.
    fn sync_input(&self, state: &mut State) {
        let owner = if state.person.is_some() {
            BrowserInputOwner::Person
        } else {
            BrowserInputOwner::Agent
        };
        let lease = state.person.as_ref().map(|held| held.lease);
        if state.view.input_owner != owner || state.view.input_lease != lease {
            state.view.input_owner = owner;
            state.view.input_lease = lease;
            self.publish(state);
        }
    }

    fn set_grant(&self, grant: BrowserGrant) {
        let mut guard = self.lock();
        let state: &mut State = &mut guard;
        if state.view.agent_grant != grant {
            state.view.agent_grant = grant;
            self.publish(state);
        }
    }

    fn request_takeover(
        &self,
        owner: &str,
        database: &Database,
        chat_id: i64,
        bot_id: Option<String>,
        project_id: Option<String>,
        reason: String,
    ) -> BrowserResult<()> {
        let mut state = self.lock();
        if state.starting || state.view.phase != BrowserPhase::Running {
            return Err(BrowserError::NotRunning);
        }
        if !state.view.agent_grant.allows_observation() {
            return Err(BrowserError::NoGrant);
        }
        let tab = state
            .view
            .tabs
            .iter()
            .find(|tab| tab.active)
            .ok_or(BrowserError::NotRunning)?;
        let page = BrowserPage {
            session: state.view.session,
            tab: tab.id,
        };
        let url = reqwest::Url::parse(&tab.url).ok().and_then(|mut url| {
            if !matches!(url.scheme(), "http" | "https") {
                return None;
            }
            url.set_username("").ok()?;
            url.set_password(None).ok()?;
            url.set_query(None);
            url.set_fragment(None);
            Some(url.to_string())
        });
        let entry = Takeover {
            owner: owner.to_owned(),
            database: database.clone(),
            row: AttentionRow {
                event_id: format!("browser-takeover:{:016x}", rand::random::<u64>()),
                kind: AttentionKind::BrowserTakeover {
                    profile: state.view.profile.clone(),
                    page,
                    url,
                    reason,
                },
                chat_id: Some(chat_id),
                bot_id,
                project_id,
                since: time::OffsetDateTime::now_utc().unix_timestamp(),
                seen: false,
            },
        };
        // Repeating a request for the same tab does not create more rows.
        if let std::collections::hash_map::Entry::Vacant(slot) = state.takeovers.entry(page.tab) {
            slot.insert(entry).notify();
            self.publish(&mut state);
        }
        Ok(())
    }

    /// Clear requests for closed tabs, closed sessions and revoked profiles.
    fn prune_takeovers(state: &mut State) {
        let view = &state.view;
        state.takeovers.retain(|id, request| {
            let current = view.phase == BrowserPhase::Running
                && view.agent_grant.allows_observation()
                && view.tabs.iter().any(|tab| tab.id == *id);
            if !current {
                request.notify();
            }
            current
        });
    }

    /// Release an undelivered lease without resolving a takeover request.
    fn release_unreceived(&self, lease: BrowserInputLease) {
        let mut state = self.lock();
        if state
            .person
            .as_ref()
            .is_some_and(|held| held.lease == lease)
        {
            state.person = None;
            self.sync_input(&mut state);
        }
    }

    /// A take needs its original viewer; a release must name the current control token.
    fn take_control(
        &self,
        client: &str,
        viewer: Option<u64>,
        control: BrowserControl,
    ) -> BrowserResult<BrowserSessionView> {
        let mut guard = self.lock();
        let state: &mut State = &mut guard;
        match control {
            BrowserControl::Take => {
                let viewed = viewer.is_some_and(|viewer| {
                    state
                        .viewers
                        .get(&viewer)
                        .is_some_and(|viewer| viewer.client == client)
                });
                if !viewed {
                    return Err(BrowserError::ViewRequired);
                }
                // Every take replaces input from the previous tab, even when both
                // tabs share a sign-in. A delayed release cannot undo this take.
                let lease = BrowserInputLease(rand::random());
                state.person = Some(PersonControl {
                    client: client.to_owned(),
                    lease,
                    last: Instant::now(),
                });
                self.sync_input(state);
            }
            BrowserControl::Release { lease } => {
                let current = state
                    .person
                    .as_ref()
                    .is_some_and(|held| held.lease == lease);
                if current {
                    if let Some(tab) = state
                        .view
                        .tabs
                        .iter()
                        .find(|tab| tab.active)
                        .map(|tab| tab.id)
                    {
                        if let Some(request) = state.takeovers.remove(&tab) {
                            request.notify();
                        }
                    }
                    state.person = None;
                    self.sync_input(state);
                }
            }
        }
        Ok(state.view.clone())
    }

    /// The newest open viewer of `client`: the one a request made now answers to.
    fn viewer_of(&self, client: &str) -> Option<u64> {
        self.lock()
            .viewers
            .iter()
            .filter(|(_, viewer)| viewer.client == client)
            .map(|(viewer, _)| *viewer)
            .max()
    }

    /// Checks exclusive human input immediately before an effect.
    fn check_input(
        &self,
        actor: &Actor,
        command: &BrowserCommand,
        now: Instant,
    ) -> BrowserResult<()> {
        let mut guard = self.lock();
        let state: &mut State = &mut guard;
        match actor {
            Actor::Agent { .. } => {
                if command.is_input() && state.person.is_some() {
                    return Err(BrowserError::PersonHoldsInput);
                }
            }
            Actor::Person(person) => {
                // Fitting the watched page does not take keyboard/pointer control.
                // The caller's live authority is still checked before dispatch.
                if command.is_input()
                    && !matches!(command, BrowserCommand::Resize { .. })
                    && !person_holds_input(state, &person.client, person.lease, now)
                {
                    return Err(BrowserError::ControlRequired);
                }
            }
        }
        Ok(())
    }

    /// Disconnecting the controlling client's last viewer returns input to the agent.
    fn end_stream(&self, viewer: u64) {
        let mut guard = self.lock();
        let state: &mut State = &mut guard;
        let Some(viewer) = state.viewers.remove(&viewer) else {
            return;
        };
        if state.viewers.is_empty() {
            state.latest_frame = None;
            self.screen.notify_one();
        }
        let still_viewed = state
            .viewers
            .values()
            .any(|other| other.client == viewer.client);
        let holds_input = state
            .person
            .as_ref()
            .is_some_and(|held| held.client == viewer.client);
        if holds_input && !still_viewed {
            state.person = None;
            self.sync_input(state);
        }
        self.screen.notify_one();
    }

    /// Asks the session task for a new key picture, for a viewer that joined or fell behind.
    fn want_key(&self) {
        self.lock().key_wanted = true;
        self.screen.notify_one();
    }

    /// A key picture for `client`'s newest viewer, whose decoder lost its place. False when
    /// that viewer asked less than 250 ms ago: the picture asked for then is on its way.
    fn ask_key(&self, client: &str, now: Instant) -> BrowserResult<bool> {
        let due = {
            let mut state = self.lock();
            let viewer = state
                .viewers
                .iter_mut()
                .filter(|(_, viewer)| viewer.client == client)
                .max_by_key(|(id, _)| **id)
                .map(|(_, viewer)| viewer)
                .ok_or(BrowserError::ViewRequired)?;
            webrtc::key_request_due(&mut viewer.key_asked, now)
        };
        if due {
            self.want_key();
        }
        Ok(due)
    }

    /// Hides live pictures until the session task has checked that the page is ready.
    fn hide_until_ready(&self) {
        self.shown.store(false, Ordering::SeqCst);
        self.screen.notify_one();
    }
}

/// Counts an input peer only for the stream that requested it.
struct Watching {
    shared: Arc<Shared>,
    viewer: u64,
}

impl Watching {
    fn start(shared: Arc<Shared>, viewer: u64, client: &str) -> BrowserResult<Self> {
        {
            let mut state = shared.lock();
            if state.live.is_none() {
                return Err(BrowserError::NotRunning);
            }
            state
                .viewers
                .get_mut(&viewer)
                .filter(|viewer| viewer.client == client)
                .ok_or(BrowserError::ViewRequired)?
                .peers += 1;
            state.key_wanted = true;
        }
        shared.screen.notify_one();
        Ok(Self { shared, viewer })
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        if let Some(viewer) = self.shared.lock().viewers.get_mut(&self.viewer) {
            viewer.peers -= 1;
        }
        self.shared.screen.notify_one();
    }
}

/// Sends recorded pictures and sound to every stream subscriber.
fn media_sink(shared: Arc<Shared>, width: u32, height: u32) -> screen::Sink {
    Arc::new(move |packet| {
        let event = screen_event(packet, width, height);
        let gap = matches!(event, BrowserStreamEvent::Gap { .. });
        let _ = shared.events.send(event);
        if gap {
            // Viewers cannot decode past a missing picture, so they wait for a new key one.
            shared.want_key();
        }
    })
}

/// Convert the common recorder packets to the browser/desktop transport.
pub(crate) fn screen_event(packet: Packet, width: u32, height: u32) -> BrowserStreamEvent {
    use base64::engine::general_purpose::STANDARD;
    let event = match packet {
        Packet::Config { data, encoder } => BrowserStreamEvent::Video {
            width,
            height,
            part: BrowserVideoPart::Config,
            hidden: false,
            data: STANDARD.encode(data),
            scroll: None,
            timing: None,
            encoder: encoder.filter(|encoder| encoder.name.len() <= MAX_ENCODER_NAME),
        },
        Packet::Picture {
            key,
            hidden,
            data,
            captured,
            encoded,
            scroll,
        } => BrowserStreamEvent::Video {
            scroll,
            timing: (captured != 0).then(|| BrowserVideoTiming {
                captured,
                encoded,
                relayed: screen::monotonic_micros(),
            }),
            width,
            height,
            part: if key {
                BrowserVideoPart::Key
            } else {
                BrowserVideoPart::Delta
            },
            hidden,
            data: STANDARD.encode(data),
            encoder: None,
        },
        Packet::Wheel(verdict) => BrowserStreamEvent::Wheel(verdict),
        Packet::Layer { hidden, data } => BrowserStreamEvent::Layer {
            hidden,
            data: STANDARD.encode(data),
        },
        Packet::Sound(data) => BrowserStreamEvent::Sound {
            data: STANDARD.encode(data),
        },
        Packet::Gap => BrowserStreamEvent::Gap { missed: 1 },
    };
    let fits = match &event {
        BrowserStreamEvent::Video { data, .. } => data.len() <= MAX_VIDEO_DATA,
        BrowserStreamEvent::Layer { data, .. } => data.len() <= MAX_LAYER_DATA,
        BrowserStreamEvent::Sound { data } => data.len() <= MAX_SOUND_DATA,
        _ => true,
    };
    if fits {
        event
    } else {
        BrowserStreamEvent::Gap { missed: 1 }
    }
}

/// Whether `client` holds the current input lease `lease`. A match counts as activity,
/// so the lease does not expire while the person is using it.
fn person_holds_input(
    state: &mut State,
    client: &str,
    lease: Option<BrowserInputLease>,
    now: Instant,
) -> bool {
    match state
        .person
        .as_mut()
        .filter(|held| held.client == client && Some(held.lease) == lease)
    {
        Some(held) => {
            held.last = now;
            true
        }
        None => false,
    }
}

/// Waits for a session's start, then checks the caller's access again.
async fn wait_started(
    mut started: watch::Receiver<Option<BrowserResult<()>>>,
    authority: &LiveAuthority,
) -> BrowserResult<()> {
    let outcome = match tokio::time::timeout(OPEN_WAIT, started.wait_for(Option::is_some)).await {
        Ok(Ok(outcome)) => outcome.clone().unwrap_or(Ok(())),
        Ok(Err(_)) | Err(_) => Err(BrowserError::Unavailable {
            detail: "The browser did not start in time.".into(),
        }),
    };
    outcome?;
    authority().await.map_err(|_| BrowserError::Unauthorized)
}

/// Tells waiting openers the start failed when the session task ends without saying.
struct StartHeard(Arc<Shared>);

impl Drop for StartHeard {
    fn drop(&mut self) {
        self.0.started.send_if_modified(|outcome| {
            if outcome.is_some() {
                return false;
            }
            *outcome = Some(Err(BrowserError::Unavailable {
                detail: "The browser did not start.".into(),
            }));
            true
        });
    }
}

struct Task {
    runtime: BrowserRuntime,
    database: Database,
    owner: String,
    profile: String,
    data_dir: PathBuf,
    dirs: profiles::Dirs,
    /// The launch's one deadline, made when the browser was asked for.
    deadline: Deadline,
    renderers: Arc<RendererChoice>,
    shared: Arc<Shared>,
    commands: mpsc::Receiver<Envelope>,
}

/// The processes and paths one running session owns.
struct Physical {
    helper: Helper,
    /// When the browser started, and how, for the log.
    started: Instant,
    attempt: u32,
    renderer: Renderer,
    /// Owns the daemon's input peers.
    live: JoinHandle<()>,
    screen: Screen,
    picture_mode: Option<(bool, bool)>,
    /// When to check again whether a page that was not ready can be shown.
    show_retry: Option<tokio::time::Instant>,
    record_retry: Option<tokio::time::Instant>,
    run_dir: PathBuf,
    display_dir: PathBuf,
    /// Helper download keys mapped to the download records they belong to.
    downloads: HashMap<String, String>,
    pending: DownloadEvents,
    /// Download copies are joined before session shutdown completes.
    finishing: JoinSet<()>,
}

fn initial_view(profile: &str, agent_grant: BrowserGrant) -> BrowserSessionView {
    BrowserSessionView {
        profile: profile.to_owned(),
        session: rand::random(),
        revision: 1,
        phase: BrowserPhase::Running,
        detail: None,
        agent_grant,
        agent_busy: false,
        waiting_for_you: None,
        input_owner: BrowserInputOwner::Agent,
        input_lease: None,
        holds_input: false,
        file_chooser: None,
        url: "about:blank".into(),
        title: String::new(),
        tabs: Vec::new(),
        created_tab: None,
        viewport_width: VIEWPORT_WIDTH,
        viewport_height: VIEWPORT_HEIGHT,
    }
}

/// The owned session task: start, serve until something ends the session, then shut
/// the helper and its host down before reporting the final state. Openers hear how the
/// start went on `started`.
async fn run(lifecycle: Arc<RuntimeLifecycle>, mut task: Task, authority: LiveAuthority) {
    let _heard = StartHeard(task.shared.clone());
    // Clean up interrupted downloads before opening the profile.
    if downloads::recover(&task.database, &task.owner, &task.profile, &task.dirs)
        .await
        .is_err()
    {
        let detail = "Browser downloads could not be prepared.";
        end_session(&task.shared, detail.into());
        task.shared
            .started
            .send_replace(Some(Err(BrowserError::Unavailable {
                detail: detail.into(),
            })));
        return;
    }
    // A profile deleted while its browser starts stops the start.
    let started = tokio::select! {
        biased;
        () = task.shared.deleted.notified() => Err(BrowserError::Unavailable {
            detail: PROFILE_DELETED.into(),
        }),
        started = start_physical(&task, &lifecycle, &authority) => started,
    };
    let mut physical = match started {
        Ok(physical) => physical,
        Err(error) => {
            end_session(&task.shared, error.message_with_details());
            task.shared.started.send_replace(Some(Err(error)));
            return;
        }
    };
    let opened = {
        let mut state = task.shared.lock();
        // Every opener gave up waiting: nobody asked for this browser any more.
        let opened = task.shared.started.receiver_count() > 0;
        state.starting = !opened;
        task.shared.started.send_replace(Some(if opened {
            Ok(())
        } else {
            Err(BrowserError::Unavailable {
                detail: START_ABANDONED.into(),
            })
        }));
        opened
    };
    let (detail, closed) = if !opened {
        (START_ABANDONED.into(), None)
    } else {
        serve(&lifecycle, &mut physical, &mut task).await
    };
    {
        let mut state = task.shared.lock();
        state.live = None;
        state.devices = None;
    }
    physical.live.abort();
    let _ = (&mut physical.live).await;
    physical.screen.stop();
    // A browser that served gets time to save its session; one nobody saw does not.
    let grace = if opened {
        RUNNING_STOP_GRACE
    } else {
        STOP_GRACE
    };
    let closing = Instant::now();
    if !physical.helper.shutdown(grace).await && opened {
        launch::log_close_killed(
            physical.attempt,
            physical.renderer.as_str(),
            closing.elapsed(),
            &physical.helper.stderr_tail(LOG_TAIL).await,
        );
    }
    if detail != CLOSED_BY_OWNER && detail != KANTO_STOPPED {
        log_session_end(&physical, &detail).await;
    }
    let _ = std::fs::remove_dir_all(&physical.run_dir);
    let _ = std::fs::remove_dir_all(&physical.display_dir);
    downloads::stop(&task.database, &task.owner, &task.profile, &task.dirs).await;
    // Blocking file copies cannot be aborted; wait for them to clean up failed downloads.
    while physical.finishing.join_next().await.is_some() {}
    end_session(&task.shared, detail);
    if let Some(reply) = closed {
        let _ = reply.send(Ok(task.shared.view()));
    }
}

/// Logs why a session ended when neither its owner nor Kanto's own stop ended it, with
/// the end of the browser processes' stderr.
async fn log_session_end(physical: &Physical, detail: &str) {
    let tail = physical.helper.stderr_tail(LOG_TAIL).await;
    tracing::warn!(
        target: LOG_TARGET,
        uptime_s = physical.started.elapsed().as_secs(),
        tail = %last_lines(&tail, LOG_TAIL),
        "browser session ended: {detail}"
    );
}

/// Serves commands and events until the session ends. Returns why it ended and, when
/// its owner closed it, the reply to send after shutdown.
async fn serve(
    lifecycle: &RuntimeLifecycle,
    physical: &mut Physical,
    task: &mut Task,
) -> (
    String,
    Option<oneshot::Sender<BrowserResult<BrowserSessionView>>>,
) {
    enum Next {
        Stop,
        Deleted,
        Envelope(Option<Envelope>),
        Event(Option<Result<Value>>),
        Screen,
        RecorderStopped,
        Idle,
        DownloadReaped,
    }
    loop {
        let retry = match (physical.show_retry, physical.record_retry) {
            (Some(show), Some(record)) => Some(show.min(record)),
            (show, record) => show.or(record),
        };
        let idle = task
            .shared
            .lock()
            .person
            .as_ref()
            .map(|held| tokio::time::Instant::from_std(held.last + PERSON_IDLE));
        let next = tokio::select! {
            biased;
            () = lifecycle.wait_for_stop() => Next::Stop,
            () = task.shared.deleted.notified() => Next::Deleted,
            next = async {
                tokio::select! {
                    envelope = task.commands.recv() => Next::Envelope(envelope),
                    event = physical.helper.next_event() => Next::Event(event),
                    () = task.shared.screen.notified() => Next::Screen,
                    () = wait_until(retry) => Next::Screen,
                    () = physical.screen.recorder_stopped() => Next::RecorderStopped,
                    () = wait_until(idle) => Next::Idle,
                    _ = physical.finishing.join_next(), if !physical.finishing.is_empty() => Next::DownloadReaped,
                }
            } => next,
        };
        match next {
            Next::Stop => return (KANTO_STOPPED.into(), None),
            Next::Deleted => return (CLOSED_BY_OWNER.into(), None),
            Next::Idle => expire_person_input(&task.shared),
            Next::DownloadReaped => continue,
            // Every sender is gone: the session was forgotten after a failed start.
            Next::Envelope(None) => return ("The browser was closed.".into(), None),
            Next::Envelope(Some(Envelope::Close { authority, reply })) => {
                if authority().await.is_err() {
                    let _ = reply.send(Err(BrowserError::Unauthorized));
                    continue;
                }
                return (CLOSED_BY_OWNER.into(), Some(reply));
            }
            Next::Envelope(Some(Envelope::Adblock { settings, reply })) => {
                let applied = call_helper(
                    physical,
                    &task.shared,
                    lifecycle,
                    "adblock_settings",
                    Value::Object(settings),
                    false,
                    None,
                )
                .await;
                match applied {
                    Ok(value) => {
                        let _ = reply.send(value["rules_rejected"] == true);
                    }
                    Err(Halt::Refused(error)) => {
                        tracing::warn!(%error, "The browser did not take the ad blocking settings.");
                        let _ = reply.send(false);
                    }
                    Err(Halt::Unknown(detail)) => return (detail, None),
                }
            }
            Next::Envelope(Some(Envelope::Control {
                person,
                viewer,
                control,
                reply,
            })) => {
                if reply.is_closed() {
                    continue;
                }
                let outcome = handoff(&task.shared, &person, viewer, control, &reply).await;
                if let Err(Ok(view)) = reply.send(outcome) {
                    // Do not leave the agent blocked by a lease nobody received.
                    if let (BrowserControl::Take, Some(lease)) = (control, view.input_lease) {
                        task.shared.release_unreceived(lease);
                    }
                }
            }
            Next::Envelope(Some(Envelope::Command {
                actor,
                command,
                sources,
                dispatch,
                mut reply,
            })) => {
                if reply.is_closed() {
                    continue;
                }
                if let Some(dispatch) = &dispatch {
                    if let Err(error) = dispatch.check() {
                        let _ = reply.send(Err(error));
                        continue;
                    }
                }
                let closing_tab = matches!(command, BrowserCommand::CloseTab { .. });
                match perform(
                    actor, command, sources, physical, task, lifecycle, &mut reply, dispatch,
                )
                .await
                {
                    Ok(outcome) => {
                        let last_tab = closing_tab && outcome.view.tabs.is_empty();
                        let _ = reply.send(Ok(outcome));
                        if last_tab {
                            return ("The last browser tab was closed.".into(), None);
                        }
                    }
                    Err(Halt::Refused(error)) => {
                        let _ = reply.send(Err(error));
                    }
                    // The browser may still be acting on this command, so nothing queued
                    // behind it is acknowledged. Serving stops here; `run` awaits the
                    // helper's exit, and then the queued requests are refused.
                    Err(Halt::Unknown(detail)) => {
                        let _ = reply.send(Err(BrowserError::UnknownOutcome {
                            detail: detail.clone(),
                        }));
                        return (detail, None);
                    }
                }
            }
            Next::Event(Some(Ok(event))) => {
                if route_event(&task.shared, &mut physical.pending, event).is_err() {
                    return ("The browser sent an invalid event.".into(), None);
                }
            }
            Next::Event(_) => return ("The browser stopped unexpectedly.".into(), None),
            Next::Screen | Next::RecorderStopped => {
                if let Err(detail) = refresh_screen(
                    physical,
                    task,
                    lifecycle,
                    matches!(next, Next::RecorderStopped),
                )
                .await
                {
                    return (detail, None);
                }
            }
        }
        if let Err(detail) = drain_downloads(physical, task, lifecycle).await {
            return (detail, None);
        }
    }
}

async fn wait_until(deadline: Option<tokio::time::Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

/// Starts, stops or re-shows the live picture after viewers, the display size or the tab
/// changed. Pictures stay hidden until the helper reports the page fills the display.
async fn refresh_screen(
    physical: &mut Physical,
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    recorder_stopped: bool,
) -> Result<(), String> {
    let shared: &Shared = &task.shared;
    physical.show_retry = None;
    // Keep the page at the asked size and the picture cropped to it.
    let page = shared.lock().page;
    let fitted = tokio::select! {
        biased;
        () = lifecycle.wait_for_stop() => return Err("Kanto stopped.".into()),
        fitted = physical.screen.fit(page) => fitted,
    };
    match fitted {
        Ok(true) => {
            shared.shown.store(false, Ordering::SeqCst);
            shared.lock().key_wanted = true;
        }
        Ok(false) => {}
        Err(error) => return Err(format!("{error} The browser was stopped.")),
    }
    let (watched, fallback, has_viewers, key) = {
        let mut state = shared.lock();
        (
            state.viewers.values().any(|viewer| viewer.peers > 0),
            state.viewers.values().any(|viewer| viewer.peers == 0),
            !state.viewers.is_empty(),
            std::mem::take(&mut state.key_wanted),
        )
    };
    tracing::debug!(
        watched,
        fallback,
        has_viewers,
        key,
        recorder_stopped,
        recording = physical.screen.recording(),
        size = ?physical.screen.size(),
        "browser picture refresh"
    );
    if !watched {
        physical.record_retry = None;
        physical.screen.stop();
        return stop_live(physical, shared, lifecycle, has_viewers).await;
    }
    if recorder_stopped {
        physical.screen.stop();
        let _ = shared.events.send(BrowserStreamEvent::Gap { missed: 1 });
        physical.record_retry = Some(tokio::time::Instant::now() + RECORD_RETRY);
    }
    if physical
        .record_retry
        .is_some_and(|at| at > tokio::time::Instant::now())
    {
        return stop_live(physical, shared, lifecycle, has_viewers).await;
    }
    physical.record_retry = None;
    physical.screen.hide();
    if key || !physical.screen.recording() {
        let (width, height, _) =
            physical
                .screen
                .size()
                .unwrap_or((VIEWPORT_WIDTH, VIEWPORT_HEIGHT, 1));
        let sink = media_sink(task.shared.clone(), width, height);
        let recorded = tokio::select! {
            biased;
            () = lifecycle.wait_for_stop() => return Err("Kanto stopped.".into()),
            recorded = physical.screen.record(sink) => recorded,
        };
        if let Err(error) = recorded {
            if physical.screen.pictured() {
                tracing::warn!("the browser display could not be recorded: {error:#}");
            } else {
                let cause = if error.is::<screen::NoPicture>() {
                    Cause::Timeout
                } else {
                    Cause::Failed
                };
                tracing::warn!(
                    target: LOG_TARGET,
                    step = Step::FirstPicture.as_str(),
                    attempt = physical.attempt,
                    elapsed_ms = launch::millis(physical.started.elapsed()),
                    renderer = physical.renderer.as_str(),
                    cause = cause.as_str(),
                    "the browser sent no first picture: {error:#}"
                );
            }
            physical.screen.stop();
            physical.record_retry = Some(tokio::time::Instant::now() + RECORD_RETRY);
            return stop_live(physical, shared, lifecycle, has_viewers).await;
        }
    }
    match show_live(physical, shared, lifecycle, true, fallback).await {
        Ok(()) => Ok(()),
        Err(Halt::Unknown(detail)) => Err(detail),
        Err(Halt::Refused(_)) => {
            physical.screen.stop();
            physical.record_retry = Some(tokio::time::Instant::now() + RECORD_RETRY);
            // A refusal may arrive after the helper changed its capture flags.
            stop_live(physical, shared, lifecycle, has_viewers).await
        }
    }
}

async fn stop_live(
    physical: &mut Physical,
    shared: &Shared,
    lifecycle: &RuntimeLifecycle,
    pictures: bool,
) -> Result<(), String> {
    if physical.picture_mode == Some((false, pictures)) {
        return Ok(());
    }
    match show_live(physical, shared, lifecycle, false, pictures).await {
        Ok(()) => Ok(()),
        Err(Halt::Unknown(detail)) => Err(detail),
        Err(Halt::Refused(_)) => {
            physical.show_retry = Some(tokio::time::Instant::now() + SHOW_RETRY);
            Ok(())
        }
    }
}

async fn show_live(
    physical: &mut Physical,
    shared: &Shared,
    lifecycle: &RuntimeLifecycle,
    active: bool,
    pictures: bool,
) -> Result<(), Halt> {
    physical.picture_mode = None;
    let value = call_helper(
        physical,
        shared,
        lifecycle,
        "live",
        json!({ "active": active, "pictures": pictures }),
        false,
        None,
    )
    .await?;
    let reply: LiveReply = decode_reply(value)?;
    tracing::debug!(
        active,
        pictures,
        ready = reply.ready,
        "browser live pictures"
    );
    apply_reply_state(shared, reply.state)?;
    physical.picture_mode = Some((active, pictures));
    if active {
        if reply.ready {
            physical.screen.show();
        } else {
            physical.show_retry = Some(tokio::time::Instant::now() + SHOW_RETRY);
        }
    }
    Ok(())
}

/// The display size in device pixels and its whole-number scale for a viewer of `width` x
/// `height` CSS pixels at `device_scale_factor`. Pages then lay out in whole CSS pixels,
/// one picture pixel is one screen pixel, and both sides stay even for H.264.
fn display_size(width: u32, height: u32, device_scale_factor: f64) -> (u32, u32, u32) {
    let scale = (device_scale_factor.floor() as u32).clamp(1, 4);
    let step = 2 * scale;
    let (css_width, css_height) = (f64::from(width), f64::from(height));
    // One factor for both sides keeps the shape when the display or page size is capped, or
    // grown to the narrowest page; the viewer scales that picture down to fit.
    let grow = (f64::from(BROWSER_MIN_WIDTH) / css_width).max(1.0);
    let fit = [
        f64::from(MAX_FRAME_DIMENSION) / (css_width.max(css_height) * device_scale_factor),
        f64::from(MAX_VIEWPORT_WIDTH * scale) / (css_width * device_scale_factor),
        f64::from(MAX_VIEWPORT_HEIGHT * scale) / (css_height * device_scale_factor),
    ]
    .into_iter()
    .fold(grow, f64::min);
    let side = |css: f64, min: u32| {
        let device = (css * device_scale_factor * fit).round() as u32;
        (device / step * step).max(min * scale)
    };
    (
        side(css_width, BROWSER_MIN_WIDTH),
        side(css_height, MIN_VIEWPORT_HEIGHT),
        scale,
    )
}

/// A lost helper reply requires stopping the browser; an answered error does not.
enum Halt {
    Refused(BrowserError),
    Unknown(String),
}

impl From<BrowserError> for Halt {
    fn from(error: BrowserError) -> Self {
        Halt::Refused(error)
    }
}

/// Input may have taken effect even when the helper replies with an error.
fn halt_for(error: anyhow::Error, input: bool) -> Halt {
    if error.is::<CallCancelled>() {
        return Halt::Refused(BrowserError::NotRunning);
    } else if error.is::<crate::execution::json_process::InputFull>() {
        return Halt::Refused(BrowserError::Failed {
            detail: error.to_string(),
        });
    }
    match error.downcast_ref::<Refused>() {
        Some(refused) if input => Halt::Refused(BrowserError::UnknownOutcome {
            detail: format!(
                "{refused} This action may have taken effect; inspect the page before retrying."
            ),
        }),
        Some(refused) => Halt::Refused(BrowserError::Failed {
            detail: refused.to_string(),
        }),
        None => Halt::Unknown(format!(
            "{error} The browser was stopped, so this action may or may not have finished."
        )),
    }
}

/// Recheck permission before granting human input.
async fn handoff(
    shared: &Shared,
    person: &Person,
    viewer: Option<u64>,
    control: BrowserControl,
    reply: &oneshot::Sender<BrowserResult<BrowserSessionView>>,
) -> BrowserResult<BrowserSessionView> {
    match control {
        BrowserControl::Take => {
            authorize(person).await?;
            check_reply(reply)?;
            shared.take_control(&person.client, viewer, control)
        }
        // Release already took effect after verification and queue reservation.
        BrowserControl::Release { .. } => Ok(shared.view()),
    }
}

fn check_reply<T>(reply: &oneshot::Sender<T>) -> BrowserResult<()> {
    if reply.is_closed() {
        Err(BrowserError::NotRunning)
    } else {
        Ok(())
    }
}

/// Refuse revoked sessions and devices without exposing their credentials.
async fn authorize(person: &Person) -> BrowserResult<()> {
    (person.authority)()
        .await
        .map_err(|_| BrowserError::Unauthorized)
}

/// Checks permissions before dispatch, including after staging an upload.
async fn ensure_effect_allowed(
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    actor: &Actor,
    command: &BrowserCommand,
) -> Result<(), Halt> {
    super::service::require_profile(&task.database, &task.owner, &task.profile).await?;
    match actor {
        Actor::Person(person) => authorize(person).await?,
        Actor::Agent { run, authority } => {
            agent_may_act(
                &task.database,
                lifecycle,
                &task.owner,
                &task.profile,
                run,
                command,
            )
            .await?;
            if let Some(authority) = authority {
                authority().await.map_err(|_| BrowserError::Unauthorized)?;
            }
        }
    }
    check_dispatch(task, lifecycle, actor, command)
}

// Run these in-memory checks after the last authorization wait.
fn check_dispatch(
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    actor: &Actor,
    command: &BrowserCommand,
) -> Result<(), Halt> {
    if lifecycle.is_stopping() {
        return Err(BrowserError::Unavailable {
            detail: "The browser runtime is stopping.".into(),
        }
        .into());
    }
    task.shared.check_input(actor, command, Instant::now())?;
    Ok(())
}

/// Requires a running, authorized run and the owner's current profile grant.
pub(super) async fn agent_may_act(
    database: &Database,
    lifecycle: &RuntimeLifecycle,
    owner: &str,
    profile: &str,
    run: &str,
    command: &BrowserCommand,
) -> BrowserResult<()> {
    crate::runs::cancellation::ensure_not_cancelled(database, run, lifecycle)
        .await
        .map_err(|_| BrowserError::Unauthorized)?;
    crate::runs::service::require_current_authority(database, run)
        .await
        .map_err(|_| BrowserError::Unauthorized)?;
    if crate::runs::lifecycle::status(database, run)
        .await
        .map_err(|_| BrowserError::Unauthorized)?
        != Some(kanto_contracts::runs::RunLifecycleState::Running)
    {
        return Err(BrowserError::Unauthorized);
    }
    let (_, request, _, _, _) = crate::runs::service::load_execution(database, run)
        .await
        .map_err(|_| BrowserError::Unauthorized)?
        .ok_or(BrowserError::Unauthorized)?;
    if request.execution_principal() != Some(owner) {
        return Err(BrowserError::Unauthorized);
    }
    crate::policy::settings::ToolPolicies::new(database.clone())
        .require_rule(
            owner,
            request.project_directory_id(),
            request.tool_policy_revision.unwrap_or(0),
            "browser",
        )
        .await
        .map_err(|_| BrowserError::NoGrant)?;
    let grant = grants::profile_grant(database, owner, profile)
        .await
        .map_err(|_| BrowserError::Failed {
            detail: "The browser grant could not be read.".into(),
        })?;
    if !permits(grant, command) {
        return Err(BrowserError::NoGrant);
    }
    Ok(())
}

/// Check and dispatch one queued command.
async fn perform(
    actor: Actor,
    command: BrowserCommand,
    sources: Vec<UploadSource>,
    physical: &mut Physical,
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    reply: &mut oneshot::Sender<BrowserResult<Outcome>>,
    dispatch: Option<Dispatch>,
) -> Result<Outcome, Halt> {
    let shared: &Shared = &task.shared;
    expire_person_input(shared);
    ensure_effect_allowed(task, lifecycle, &actor, &command).await?;
    check_reply(reply)?;
    if let BrowserCommand::ChooseFiles { chooser, .. } = &command {
        let busy = matches!(&actor, Actor::Agent { .. }).then(|| AgentBusy::start(shared));
        let mut outcome = choose_files(
            physical, task, lifecycle, &actor, &command, chooser, sources, reply, dispatch,
        )
        .await?;
        drop(busy);
        outcome.view = shared.view();
        return Ok(outcome);
    }
    if let BrowserCommand::Navigate {
        target: Some(target),
        ..
    } = &command
    {
        if shared.lock().view.session != target.session {
            return Err(BrowserError::InvalidRequest.into());
        }
    }
    if let BrowserCommand::TraverseHistory { session, tab, .. }
    | BrowserCommand::ReadSelection { session, tab }
    | BrowserCommand::ClickAtTab { session, tab, .. }
    | BrowserCommand::WheelOnTab { session, tab, .. } = &command
    {
        let state = shared.lock();
        if state.view.session != *session
            || !state
                .view
                .tabs
                .iter()
                .any(|entry| entry.id == *tab && entry.active)
        {
            return Err(BrowserError::InvalidRequest.into());
        }
    }
    // The path is unique and lives in this session's run directory, so no earlier file is
    // ever overwritten. The guard keeps it alive through publication.
    let screenshot = matches!(command, BrowserCommand::Screenshot).then(|| {
        TemporaryScreenshot(
            physical
                .run_dir
                .join("screenshots")
                .join(format!("{:032x}.png", rand::random::<u128>())),
        )
    });
    let size = match command {
        BrowserCommand::Resize {
            width,
            height,
            device_scale_factor,
        } => Some(display_size(width, height, device_scale_factor)),
        _ => None,
    };
    let (operation, mut arguments) = match size {
        Some(size) => resize_request(size),
        None => request_for(&command, screenshot.as_deref())?,
    };
    // A person watches the page draw, so their navigation returns once it starts arriving
    // and the session can show it; an agent waits for the document before acting on it.
    if matches!(actor, Actor::Person(_)) && operation == "navigate" {
        arguments["wait"] = json!("commit");
    }
    // A viewer repeats its size after each reply; only a real change hides the picture.
    let resized = size.filter(|size| physical.screen.size() != Some(*size));
    let changes_picture = resized.is_some()
        || matches!(
            command,
            BrowserCommand::SelectTab { .. }
                | BrowserCommand::NewTab { .. }
                | BrowserCommand::CloseTab { .. }
        );
    Dispatch::begin(dispatch)?;
    let busy = matches!(&actor, Actor::Agent { .. }).then(|| AgentBusy::start(shared));
    if changes_picture {
        shared.hide_until_ready();
    }
    if let Some((width, height, scale)) = resized {
        tracing::debug!(width, height, scale, "browser display resize");
        let result = tokio::select! {
            biased;
            () = lifecycle.wait_for_stop() => return Err(Halt::Unknown("The runtime stopped while resizing the browser.".into())),
            result = physical.screen.set_size(width, height, scale) => result,
        };
        // With no confirmed display geometry we cannot keep using the old input coordinates.
        result.map_err(|error| Halt::Unknown(format!("{error} The browser was stopped.")))?;
        shared.want_key();
    }
    let value = call_helper(
        physical,
        shared,
        lifecycle,
        operation,
        arguments,
        command.is_input(),
        // Once the physical resize ran, settle the helper's geometry too.
        if resized.is_none() { Some(reply) } else { None },
    )
    .await
    .map_err(|halt| match halt {
        Halt::Refused(_) if resized.is_some() => {
            Halt::Unknown("The browser did not accept the new display size and was stopped.".into())
        }
        halt => halt,
    })?;
    let mut created_tab = None;
    let mut shields = None;
    let text = match command {
        BrowserCommand::ReadSelection { .. } => {
            let reply: SelectionReply = decode_reply(value)?;
            match (reply.selection, reply.selection_too_large) {
                (None, true) => return Err(Halt::Refused(BrowserError::SelectionTooLarge)),
                (Some(text), false) if text.len() <= MAX_BROWSER_SELECTION => {
                    (!text.is_empty()).then_some(text)
                }
                _ => return Err(invalid_reply()),
            }
        }
        BrowserCommand::Snapshot | BrowserCommand::Adblock { .. } => {
            let reply: SnapshotReply = decode_reply(value)?;
            shields = reply.shields.map(|page| BrowserPageShields {
                blocked: page.blocked,
            });
            apply_reply_state(shared, reply.state)?;
            Some(reply.text.chars().take(MAX_SNAPSHOT_TEXT).collect())
        }
        BrowserCommand::NewTab { .. } => {
            let reply: NewTabReply = decode_reply(value)?;
            if reply.created_tab == 0 {
                return Err(invalid_reply());
            }
            apply_reply_state(shared, reply.state)?;
            created_tab = Some(reply.created_tab);
            None
        }
        _ => {
            apply_reply_state(shared, decode_reply(value)?)?;
            None
        }
    };
    drop(busy);
    let mut view = shared.view();
    view.created_tab = created_tab;
    Ok(Outcome {
        view,
        text,
        shields,
        screenshot,
    })
}

/// Observation needs any grant; input needs a full grant.
pub(crate) fn permits(grant: BrowserGrant, command: &BrowserCommand) -> bool {
    if command.is_input() {
        grant.allows_input()
    } else {
        grant.allows_observation()
    }
}

/// The helper operation and arguments for one command. `screenshot` is the path the helper
/// writes a screenshot to. The session chooses it, never the caller.
fn request_for(
    command: &BrowserCommand,
    screenshot: Option<&Path>,
) -> BrowserResult<(&'static str, Value)> {
    Ok(match command {
        BrowserCommand::Navigate { url, target } => {
            let mut arguments = json!({ "url": url });
            if let Some(target) = target {
                arguments["tab"] = json!(target.tab);
            }
            ("navigate", arguments)
        }
        BrowserCommand::TraverseHistory { tab, forward, .. } => (
            "traverse_history",
            json!({ "tab": tab, "forward": forward }),
        ),
        BrowserCommand::ReadSelection { tab, .. } => ("read_selection", json!({ "tab": tab })),
        BrowserCommand::Snapshot => ("snapshot", json!({})),
        BrowserCommand::Tabs => ("tabs", json!({})),
        BrowserCommand::Screenshot => {
            let path = screenshot.ok_or(BrowserError::InvalidRequest)?;
            ("screenshot", json!({ "path": path_text(path) }))
        }
        BrowserCommand::ClickAt { x, y } => ("click_at", json!({ "x": x, "y": y })),
        BrowserCommand::ClickAtTab { tab, x, y, .. } => {
            ("click_at", json!({ "tab": tab, "x": x, "y": y }))
        }
        BrowserCommand::Click { selector } => ("click", json!({ "selector": selector })),
        BrowserCommand::Fill { selector, text } => {
            ("fill", json!({ "selector": selector, "text": text }))
        }
        BrowserCommand::Type { text } => ("type", json!({ "text": text })),
        BrowserCommand::Press { key } => ("press", json!({ "key": key })),
        BrowserCommand::Wheel { dx, dy } => ("wheel", json!({ "dx": dx, "dy": dy })),
        BrowserCommand::WheelOnTab { tab, dx, dy, .. } => {
            ("wheel", json!({ "tab": tab, "dx": dx, "dy": dy }))
        }
        BrowserCommand::SelectTab { tab } => ("select_tab", json!({ "tab": tab })),
        BrowserCommand::NewTab { url } => ("new_tab", json!({ "url": url })),
        BrowserCommand::CloseTab { tab } => ("close_tab", json!({ "tab": tab })),
        BrowserCommand::MuteTab { tab, muted } => {
            ("mute_tab", json!({ "tab": tab, "muted": muted }))
        }
        BrowserCommand::Focus { focused } => ("focus", json!({ "focused": focused })),
        BrowserCommand::Adblock { tab, level, scope } => {
            let mut arguments = json!({ "scope": scope });
            if let Some(tab) = tab {
                arguments["tab"] = json!(tab);
            }
            if let Some(level) = level {
                arguments["level"] = json!(level);
            }
            ("adblock", arguments)
        }
        // Resize and file chooser commands need preparation before dispatch.
        BrowserCommand::Resize { .. } | BrowserCommand::ChooseFiles { .. } => {
            return Err(BrowserError::InvalidRequest);
        }
    })
}

fn resize_request((width, height, scale): (u32, u32, u32)) -> (&'static str, Value) {
    (
        "resize",
        json!({ "width": width / scale, "height": height / scale, "scale": scale }),
    )
}

/// Returns a person's exclusive input to the agent after the idle period.
fn expire_person_input(shared: &Shared) {
    let mut guard = shared.lock();
    let state: &mut State = &mut guard;
    let idle = state
        .person
        .as_ref()
        .is_some_and(|lease| lease.last.elapsed() >= PERSON_IDLE);
    if idle {
        state.person = None;
        shared.sync_input(state);
    }
}

/// One launch's progress, for its log lines.
struct Progress {
    deadline: Deadline,
    timings: Timings,
    /// When the step under way began.
    step_started: Instant,
    attempt: u32,
    renderer: Renderer,
}

impl Progress {
    fn new(deadline: Deadline, renderer: Renderer) -> Self {
        Self {
            deadline,
            timings: Timings::default(),
            step_started: Instant::now(),
            attempt: 1,
            renderer,
        }
    }

    /// Records the step that just finished; the next one starts now.
    fn finished(&mut self, step: Step) {
        self.timings.record(step, self.step_started.elapsed());
        self.step_started = Instant::now();
    }

    fn log(&self, failure: &Failure, retrying: bool) {
        launch::log_failure(
            failure,
            self.attempt,
            self.renderer.as_str(),
            &self.deadline,
            self.step_started.elapsed(),
            &self.timings,
            retrying,
        );
    }

    /// Logs a failed attempt and starts the next one with `renderer`.
    fn retry(&mut self, failure: &Failure, renderer: Renderer) {
        self.log(failure, true);
        self.attempt += 1;
        self.renderer = renderer;
        self.step_started = Instant::now();
    }
}

/// Why a launch did not finish: a step failed, which is logged once with its cause, or
/// the start was stopped for a reason that is not the browser's (the caller lost
/// access, Kanto is stopping).
enum Unstarted {
    Failed(Failure),
    Stopped(BrowserError),
}

impl From<Failure> for Unstarted {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

fn runtime_stopping() -> Unstarted {
    Unstarted::Stopped(BrowserError::Unavailable {
        detail: "The runtime is stopping.".into(),
    })
}

fn unauthorized<E>(_: E) -> Unstarted {
    Unstarted::Stopped(BrowserError::Unauthorized)
}

/// A start's scratch folders, removed unless the start finished. A start dropped half
/// way, because its profile was deleted, leaves nothing behind either.
struct Scratch(Vec<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

async fn start_physical(
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    authority: &LiveAuthority,
) -> BrowserResult<Physical> {
    let mut progress = Progress::new(task.deadline, task.renderers.pick());
    let run_dir = profiles::session_directory(&task.data_dir);
    let mut scratch = Scratch(vec![run_dir.clone()]);
    let started = match profiles::display_directory() {
        Ok(display_dir) => {
            scratch.0.push(display_dir.clone());
            start_in(
                task,
                lifecycle,
                &run_dir,
                &display_dir,
                authority,
                &mut progress,
            )
            .await
        }
        Err(error) => Err(Failure::from_error(Step::Dirs, &error).into()),
    };
    match started {
        Ok(physical) => {
            // The session removes them when it ends.
            scratch.0.clear();
            Ok(physical)
        }
        Err(Unstarted::Failed(failure)) => {
            progress.log(&failure, false);
            Err(failure.error())
        }
        Err(Unstarted::Stopped(error)) => Err(error),
    }
}

async fn start_in(
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    run_dir: &Path,
    display_dir: &Path,
    authority: &LiveAuthority,
    progress: &mut Progress,
) -> Result<Physical, Unstarted> {
    let private = |path: &Path| {
        profiles::ensure_private(path).map_err(|error| Failure::from_error(Step::Dirs, &error))
    };
    let screenshots = run_dir.join("screenshots");
    for directory in [
        task.dirs.profile.as_path(),
        task.dirs.home.as_path(),
        run_dir,
        screenshots.as_path(),
    ] {
        private(directory)?;
    }
    // The compiled filter lists hold only public rules, so all sessions share them and
    // they outlive each session.
    let adblock_dir = task.data_dir.join("browser").join("adblock");
    private(&adblock_dir)?;
    // The helper gets the real path of the folder profiles live in. Below it every path
    // stays as Kanto made it, so the helper refuses a link there.
    let profiles_root = profiles::profiles_root(&task.data_dir);
    let real_root = profiles::canonical(&profiles_root).map_err(|error| {
        Failure::new(
            Step::Dirs,
            Cause::of_io(&error),
            format!("The browser profiles folder could not be resolved: {error}"),
        )
    })?;
    let below_root = |path: &Path| match path.strip_prefix(&profiles_root) {
        Ok(inside) => real_root.join(inside),
        Err(_) => path.to_owned(),
    };
    // The owner's level, lists, rules and sites. Unreadable settings start with the defaults.
    let adblock = crate::storage::db::queries::browser::adblock(&task.database, &task.owner)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "Ad blocking settings could not be read.");
            BrowserAdblock::default()
        });
    let mut start_request = json!({
        "profile_root": path_text(&real_root),
        "profile_dir": path_text(&below_root(&task.dirs.profile)),
        "downloads_dir": path_text(&below_root(&downloads::incoming_dir(&task.dirs))),
        "screenshots_dir": path_text(&screenshots),
        "adblock_dir": path_text(&adblock_dir),
    });
    start_request
        .as_object_mut()
        .expect("start request object")
        .extend(super::adblock::helper_settings(&adblock));
    progress.finished(Step::Dirs);
    let host = Host::find(&task.runtime, run_dir)?;
    progress.renderer = host.renderer(progress.renderer);
    progress.finished(Step::Toolchain);
    authority().await.map_err(unauthorized)?;
    let (helper, screen) = start_on(
        task,
        lifecycle,
        &host,
        display_dir,
        authority,
        progress,
        &start_request,
    )
    .await?;
    let (live, viewers) = Live::start();
    task.shared.lock().live = Some(live);
    Ok(Physical {
        helper,
        live: viewers,
        screen,
        started: Instant::now(),
        attempt: progress.attempt,
        renderer: progress.renderer,
        picture_mode: Some((false, false)),
        show_retry: None,
        record_retry: None,
        run_dir: run_dir.to_owned(),
        display_dir: display_dir.to_owned(),
        downloads: HashMap::new(),
        pending: DownloadEvents::default(),
        finishing: JoinSet::new(),
    })
}

/// Opens the picture socket, starts the helper and its browser, sizes the page and
/// connects the person's input. A failure comes back with the helper shut down.
async fn start_on(
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    host: &Host,
    display_dir: &Path,
    authority: &LiveAuthority,
    progress: &mut Progress,
    request: &Value,
) -> Result<(Helper, Screen), Unstarted> {
    // The engine connects to the picture socket as it starts, so it exists first.
    let mut screen = Screen::new(display_dir, task.shared.shown.clone()).map_err(|error| {
        let mut failure = Failure::from_error(Step::Display, &error);
        if error.is::<SocketPathTooLong>() {
            failure.cause = Cause::PathTooLong;
        }
        failure
    })?;
    let mut sockets = vec![("AGENTFOX_VIDEO_SOCKET", path_text(screen.socket()))];
    if screen.layers() {
        sockets.push(("AGENTFOX_VIDEO_LAYERS", "1".to_owned()));
    }
    progress.finished(Step::Display);
    let (mut helper, started) = start_browser(
        task,
        lifecycle,
        host,
        display_dir,
        &sockets,
        request,
        progress,
        authority,
    )
    .await?;
    progress.finished(Step::Helper);
    let steps = HelperSteps::of(&started);
    let mut on_event = |event| {
        apply_event(&task.shared, event).context("The browser sent an invalid startup event.")
    };
    let setup = tokio::select! {
        biased;
        () = lifecycle.wait_for_stop() => None,
        result = async {
            let state = serde_json::from_value::<HelperState>(started)
                .context("The browser sent an invalid startup reply.")?
                .bounded()?;
            // Windows and macOS: the helper sizes the browser's own window to the page.
            if HELPER_SIZES_WINDOW {
                let (operation, arguments) =
                    resize_request((VIEWPORT_WIDTH, VIEWPORT_HEIGHT, 1));
                helper
                    .call(
                        operation,
                        arguments,
                        task.deadline.budget(COMMAND_DEADLINE),
                        &mut on_event,
                        None::<&mut oneshot::Sender<()>>,
                    )
                    .await?;
            }
            // The window's toolbars stay; the display grows by them around the page.
            screen.fit(state.page).await?;
            screen.set_size(VIEWPORT_WIDTH, VIEWPORT_HEIGHT, 1).await?;
            Ok::<_, anyhow::Error>(state)
        } => Some(result),
    };
    let state = match setup {
        Some(Ok(state)) => state,
        Some(Err(error)) => {
            let tail = error
                .downcast_ref::<ResizeFailed>()
                .map(|failed| failed.detail.clone())
                .unwrap_or_default();
            let failure = Failure::from_error(Step::Resize, &error).with_tail(tail);
            return Err(stopped(helper, failure.into()).await);
        }
        None => return Err(stopped(helper, runtime_stopping()).await),
    };
    progress.finished(Step::Resize);
    // The person's input: the display's own pointer and keyboard on Linux, the engine on
    // the picture socket elsewhere.
    match host.input(display_dir, &screen) {
        Ok(devices) => task.shared.lock().devices = Some(devices),
        Err(error) => {
            let failure = Failure::new(
                Step::Input,
                Cause::of_io(&error),
                format!("The browser's input could not start: {error}"),
            );
            return Err(stopped(helper, failure.into()).await);
        }
    }
    progress.finished(Step::Input);
    apply_state(&task.shared, state);
    launch::log_started(
        progress.attempt,
        progress.renderer.as_str(),
        &task.deadline,
        &progress.timings,
        &steps,
    );
    Ok((helper, screen))
}

/// Starts the helper and its browser. A display that died or said nothing on the GPU is
/// tried once more in software, and a profile that a stopped Kanto's browser still
/// holds is freed and tried once more.
#[allow(clippy::too_many_arguments)]
async fn start_browser(
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    host: &Host,
    display_dir: &Path,
    sockets: &[(&'static str, String)],
    request: &Value,
    progress: &mut Progress,
    authority: &LiveAuthority,
) -> Result<(Helper, Value), Unstarted> {
    #[cfg(target_os = "linux")]
    let mut freed_profile = false;
    loop {
        authority().await.map_err(unauthorized)?;
        let attempt = start_helper(
            task,
            lifecycle,
            host,
            display_dir,
            sockets,
            request,
            progress.renderer,
        )
        .await;
        let failure = match attempt {
            Ok(started) => return Ok(started),
            Err(Unstarted::Failed(failure)) => failure,
            Err(stopped) => return Err(stopped),
        };
        if task.deadline.expired() {
            return Err(failure.into());
        }
        if matches!(failure.cause, Cause::NoHello | Cause::Exited) {
            if let Some(software) = progress.renderer.fallback() {
                // Every later launch goes straight to software.
                if task.renderers.gles2_failed() {
                    tracing::info!(
                        target: LOG_TARGET,
                        "browser displays render in software from now on: the GPU display failed"
                    );
                }
                progress.retry(&failure, software);
                continue;
            }
        }
        #[cfg(target_os = "linux")]
        if failure.cause == Cause::ProfileInUse && !freed_profile {
            if let Some(holder) = super::sweep::end_abandoned_holder(&task.dirs.profile) {
                freed_profile = true;
                wait_for_exit(holder, task.deadline.budget(HOLDER_EXIT_WAIT)).await;
                progress.retry(&failure, progress.renderer);
                continue;
            }
        }
        return Err(failure.into());
    }
}

/// Starts the helper once and asks it to start the browser. A failure comes back with
/// the helper shut down and the end of its stderr.
async fn start_helper(
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    host: &Host,
    display_dir: &Path,
    sockets: &[(&'static str, String)],
    request: &Value,
    renderer: Renderer,
) -> Result<(Helper, Value), Unstarted> {
    let deadline = task.deadline;
    let (program, arguments) = host.helper(&task.runtime);
    let mut environment = host.environment(&task.runtime, &task.dirs.home, display_dir, renderer);
    environment.extend_from_slice(sockets);
    let mut helper = Helper::start(&program, &arguments, &task.dirs.home, &environment)
        .await
        .map_err(|error| Failure::from_error(Step::Helper, &error))?;
    let hello = tokio::select! {
        biased;
        () = lifecycle.wait_for_stop() => None,
        hello = helper.hello(deadline.budget(HELLO_WAIT)) => Some(hello),
    };
    let failure = match hello {
        None => return Err(stopped(helper, runtime_stopping()).await),
        Some(Ok(_)) => None,
        Some(Err(NoHello::Exited)) => Some(Failure::new(
            Step::Helper,
            Cause::Exited,
            "The browser helper exited before it said hello.",
        )),
        Some(Err(NoHello::Silent)) => Some(Failure::new(
            Step::Helper,
            Cause::NoHello,
            "The browser helper said nothing in time.",
        )),
    };
    if let Some(failure) = failure {
        return Err(stopped(helper, failure.into()).await);
    }
    // The helper's own waits end first, so its cause arrives before this one gives up.
    let mut request = request.clone();
    request["deadline_ms"] = json!(launch::millis(
        deadline.left().saturating_sub(HELPER_MARGIN)
    ));
    let mut on_event = |event| {
        apply_event(&task.shared, event).context("The browser sent an invalid startup event.")
    };
    let started = tokio::select! {
        biased;
        () = lifecycle.wait_for_stop() => None,
        started = helper.call(
            "start",
            request,
            deadline.left(),
            &mut on_event,
            None::<&mut oneshot::Sender<()>>,
        ) => Some(started),
    };
    let error = match started {
        None => return Err(stopped(helper, runtime_stopping()).await),
        Some(Ok(started)) => return Ok((helper, started)),
        Some(Err(error)) => error,
    };
    let failure = match error.downcast_ref::<Refused>() {
        Some(refused) => {
            let (cause, step) = Cause::from_helper(refused.cause.as_deref());
            let detail = refused
                .detail
                .as_deref()
                .unwrap_or(refused.message.as_str());
            Failure::new(step, cause, detail)
        }
        None if helper.stopped() => Failure::new(Step::Helper, Cause::Exited, format!("{error:#}")),
        None if deadline.expired() => {
            Failure::new(Step::Helper, Cause::Timeout, format!("{error:#}"))
        }
        None => Failure::from_error(Step::Helper, &error),
    };
    Err(stopped(helper, failure.into()).await)
}

/// Shuts down a helper whose start failed and adds the end of its stderr.
async fn stopped(mut helper: Helper, unstarted: Unstarted) -> Unstarted {
    helper.shutdown(STOP_GRACE).await;
    match unstarted {
        Unstarted::Failed(failure) if failure.tail.is_empty() => {
            let tail = helper.stderr_tail(LOG_TAIL).await;
            Unstarted::Failed(failure.with_tail(tail))
        }
        unstarted => unstarted,
    }
}

/// Waits up to `budget` for process `pid` to be gone.
#[cfg(target_os = "linux")]
async fn wait_for_exit(pid: u32, budget: Duration) {
    let until = tokio::time::Instant::now() + budget;
    while super::sweep::started_at(pid).is_some() && tokio::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn end_session(shared: &Shared, detail: String) {
    let mut state = shared.lock();
    state.startup_failed = state.starting;
    state.starting = false;
    state.latest_frame = None;
    state.view.phase = BrowserPhase::Ended;
    state.view.detail = Some(detail.clone());
    shared.publish(&mut state);
    let _ = shared.events.send(BrowserStreamEvent::Ended { detail });
}

async fn call_helper(
    physical: &mut Physical,
    shared: &Shared,
    lifecycle: &RuntimeLifecycle,
    operation: &str,
    arguments: Value,
    input: bool,
    request: Option<&mut oneshot::Sender<BrowserResult<Outcome>>>,
) -> Result<Value, Halt> {
    let caller = physical.helper.caller();
    let deadline = if operation == "live" {
        Duration::from_secs(8)
    } else {
        COMMAND_DEADLINE
    };
    let call = async {
        caller
            .call(operation, arguments, deadline, request)
            .await
            .map_err(|error| halt_for(error, input))
    };
    wait_for_helper(physical, shared, lifecycle, call, input).await
}

/// Applies state and download events while a helper call is pending.
async fn wait_for_helper(
    physical: &mut Physical,
    shared: &Shared,
    lifecycle: &RuntimeLifecycle,
    call: impl Future<Output = Result<Value, Halt>>,
    input: bool,
) -> Result<Value, Halt> {
    let Physical {
        helper, pending, ..
    } = physical;
    let mut on_event =
        |event| route_event(shared, pending, event).context("The browser sent an invalid event.");
    tokio::select! {
        biased;
        () = lifecycle.wait_for_stop() => Err(Halt::Unknown("The runtime stopped during the browser action.".into())),
        reply = helper.with_events(call, &mut on_event) => reply.map_err(|error| halt_for(error, input))?,
    }
}

/// Applies one helper event. A malformed frame or state ends the session instead of
/// being shown; unknown events carry no authority and are ignored.
fn apply_event(shared: &Shared, event: Value) -> Result<()> {
    match event.get("event").and_then(Value::as_str) {
        Some("frame") => apply_frame(shared, &event),
        Some("state") => {
            let state = serde_json::from_value::<HelperState>(event)?.bounded()?;
            apply_state(shared, state);
            Ok(())
        }
        Some("file_chooser") => apply_chooser(shared, &event),
        Some("file_chooser_closed") => {
            clear_chooser(shared, &event);
            Ok(())
        }
        // A new page may open its own window before it joins the fullscreen one.
        Some("page_opened") => {
            shared.hide_until_ready();
            Ok(())
        }
        _ => Ok(()),
    }
}

fn apply_frame(shared: &Shared, event: &Value) -> Result<()> {
    let data = event
        .get("data")
        .and_then(Value::as_str)
        .context("A browser frame had no image.")?;
    ensure!(
        data.len() <= MAX_FRAME_DATA,
        "A browser frame exceeded its bound."
    );
    let tab = bounded_number(event, "tab", u64::from(u32::MAX))?;
    let width = bounded_number(event, "width", u64::from(MAX_FRAME_DIMENSION))?;
    let height = bounded_number(event, "height", u64::from(MAX_FRAME_DIMENSION))?;
    let fallback = event
        .get("fallback")
        .and_then(Value::as_bool)
        .context("A browser frame had no capture mode.")?;
    tracing::trace!(tab, width, height, fallback, "browser still picture");
    let mut state = shared.lock();
    if state.viewers.is_empty() {
        return Ok(());
    }
    // Skipped JPEGs are independent pictures; only losses that may affect
    // live media should make its decoders wait for a key picture.
    state.sequence += 1;
    let frame = BrowserStreamEvent::Frame {
        sequence: state.sequence,
        replayed: false,
        tab: tab as u32,
        width: width as u32,
        height: height as u32,
        fallback,
        data: data.to_owned(),
    };
    state.latest_frame = Some(frame.clone());
    let _ = shared.events.send(frame);
    Ok(())
}

fn bounded_number(event: &Value, key: &str, limit: u64) -> Result<u64> {
    let value = event
        .get(key)
        .and_then(Value::as_u64)
        .with_context(|| format!("A browser frame had no valid {key}."))?;
    ensure!(value <= limit, "A browser frame had an out-of-range {key}.");
    Ok(value)
}

/// The page state shared by command replies and unsolicited state updates.
#[derive(Deserialize)]
struct HelperState {
    url: String,
    title: String,
    tabs: Vec<BrowserTab>,
    viewport_width: u32,
    viewport_height: u32,
    /// Where the page sits in the browser window's picture.
    #[serde(default)]
    page: Option<PageRect>,
}

impl HelperState {
    fn bounded(mut self) -> Result<Self> {
        ensure!(
            (MIN_VIEWPORT_WIDTH..=MAX_VIEWPORT_WIDTH).contains(&self.viewport_width)
                && (MIN_VIEWPORT_HEIGHT..=MAX_VIEWPORT_HEIGHT).contains(&self.viewport_height),
            "The browser reported an invalid viewport."
        );
        ensure!(
            self.tabs.len() <= MAX_TABS,
            "The browser reported too many tabs."
        );
        bound_url(&mut self.url);
        self.title = self.title.chars().take(TITLE_LIMIT).collect();
        self.page = self.page.filter(PageRect::plausible);
        for tab in &mut self.tabs {
            ensure!(tab.id != 0, "The browser reported an invalid tab.");
            bound_url(&mut tab.url);
            tab.title = tab.title.chars().take(TITLE_LIMIT).collect();
            if tab
                .icon
                .as_ref()
                .is_some_and(|icon| !icon.starts_with("data:image/") || icon.len() > ICON_LIMIT)
            {
                tab.icon = None;
            }
        }
        Ok(self)
    }

    fn update(self, view: &mut BrowserSessionView) -> bool {
        if view.url == self.url
            && view.title == self.title
            && view.tabs == self.tabs
            && view.viewport_width == self.viewport_width
            && view.viewport_height == self.viewport_height
        {
            return false;
        }
        view.url = self.url;
        view.title = self.title;
        view.tabs = self.tabs;
        view.viewport_width = self.viewport_width;
        view.viewport_height = self.viewport_height;
        true
    }
}

fn bound_url(url: &mut String) {
    url.truncate(url.floor_char_boundary(MAX_URL));
}

#[derive(Deserialize)]
struct LiveReply {
    ready: bool,
    #[serde(flatten)]
    state: HelperState,
}

#[derive(Deserialize)]
struct SnapshotReply {
    text: String,
    /// Sent only for an ad blocking read.
    #[serde(default)]
    shields: Option<ShieldsReply>,
    #[serde(flatten)]
    state: HelperState,
}

#[derive(Deserialize)]
struct ShieldsReply {
    blocked: u64,
}

#[derive(Deserialize)]
struct NewTabReply {
    created_tab: u32,
    #[serde(flatten)]
    state: HelperState,
}

#[derive(Deserialize)]
struct SelectionReply {
    selection: Option<String>,
    #[serde(default)]
    selection_too_large: bool,
}

fn invalid_reply() -> Halt {
    Halt::Unknown("The browser sent an invalid reply and was stopped.".into())
}

fn decode_reply<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Halt> {
    serde_json::from_value(value).map_err(|_| invalid_reply())
}

fn apply_reply_state(shared: &Shared, state: HelperState) -> Result<(), Halt> {
    apply_state(shared, state.bounded().map_err(|_| invalid_reply())?);
    Ok(())
}

fn apply_state(shared: &Shared, mut page: HelperState) {
    let mut state = shared.lock();
    // The page moving in its window (toolbars, fullscreen) changes the display and crop,
    // and where the pointer lands.
    if let Some(rect) = page.page.take() {
        if let Some(devices) = &state.devices {
            devices.set_area(rect.input_area());
        }
        if state.page != Some(rect) {
            state.page = Some(rect);
            shared.screen.notify_one();
        }
    }
    let active =
        |view: &BrowserSessionView| view.tabs.iter().find(|tab| tab.active).map(|tab| tab.id);
    let before = active(&state.view);
    if page.update(&mut state.view) {
        // A page that opened or closed a tab changes the picture; it is shown once ready.
        if active(&state.view) != before {
            shared.screen.notify_one();
        }
        shared.publish(&mut state);
    }
}

/// Download events waiting for the session task, which writes their records in order.
#[derive(Default)]
struct DownloadEvents {
    events: VecDeque<DownloadEvent>,
    // Live picture updates and refused-download cancellations may ignore call failures.
    overflowed: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum DownloadEvent {
    Started {
        key: String,
        name: String,
    },
    Finished {
        key: String,
        file: Result<String, String>,
    },
}

/// Only bounded download records wait for the session task. Other events apply immediately.
fn route_event(shared: &Shared, pending: &mut DownloadEvents, event: Value) -> Result<()> {
    let download = match event.get("event").and_then(Value::as_str) {
        Some(kind @ ("download_started" | "download_finished")) => {
            let Some(key) = helper_key(&event) else {
                return Ok(());
            };
            if kind == "download_started" {
                let name = event
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                DownloadEvent::Started {
                    key,
                    name: downloads::display_name(name),
                }
            } else {
                let file = match event.get("basename").and_then(Value::as_str) {
                    Some(name)
                        if name.len() <= DOWNLOAD_BASENAME_LIMIT && downloads::plain_name(name) =>
                    {
                        Ok(name.to_owned())
                    }
                    Some(_) => Err("The browser named an invalid download file.".into()),
                    None => Err(event
                        .get("failure")
                        .and_then(Value::as_str)
                        .unwrap_or("The download failed.")
                        .chars()
                        .take(downloads::DETAIL_LIMIT)
                        .collect()),
                };
                DownloadEvent::Finished { key, file }
            }
        }
        _ => return apply_event(shared, event),
    };
    // Only this task drains the queue, so waiting here for space would deadlock.
    if pending.events.len() >= DOWNLOAD_EVENT_LIMIT {
        pending.overflowed = true;
        anyhow::bail!("{DOWNLOAD_EVENT_OVERFLOW}");
    }
    pending.events.push_back(download);
    Ok(())
}

/// Writes download records in event order, even when a refusal queues more events.
async fn drain_downloads(
    physical: &mut Physical,
    task: &Task,
    lifecycle: &RuntimeLifecycle,
) -> Result<(), String> {
    loop {
        if physical.pending.overflowed {
            return Err(DOWNLOAD_EVENT_OVERFLOW.into());
        }
        match physical.pending.events.pop_front() {
            Some(DownloadEvent::Started { key, name }) => {
                download_started(physical, task, lifecycle, key, &name).await?;
            }
            Some(DownloadEvent::Finished { key, file }) => {
                download_finished(physical, task, &key, file).await;
            }
            None => return Ok(()),
        }
    }
    Ok(())
}

/// The browser began a download. Its record takes one of the owner's unsaved slots. When
/// none is free, the browser's download is cancelled and nothing is recorded for it.
async fn download_started(
    physical: &mut Physical,
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    key: String,
    name: &str,
) -> Result<(), String> {
    match downloads::start(&task.database, &task.owner, &task.profile, None, name).await {
        Ok(Some(id)) => {
            physical.downloads.insert(key, id);
        }
        Ok(None) | Err(_) => {
            match call_helper(
                physical,
                &task.shared,
                lifecycle,
                "download_cancel",
                json!({ "key": key }),
                false,
                None,
            )
            .await
            {
                Ok(_) | Err(Halt::Refused(_)) => {}
                Err(Halt::Unknown(detail)) => return Err(detail),
            }
        }
    }
    Ok(())
}

/// The browser finished a download. The copy into the profile runs in its own task, so
/// the session keeps serving frames and commands while a large file is copied.
async fn download_finished(
    physical: &mut Physical,
    task: &Task,
    key: &str,
    file: Result<String, String>,
) {
    // A key with no record was refused or already settled, so nothing here is kept.
    let Some(id) = physical.downloads.remove(key) else {
        if let Ok(basename) = file {
            if let Err(error) = downloads::remove_incoming(&task.dirs, &basename) {
                tracing::warn!(%error, "Could not remove refused browser download");
            }
        }
        return;
    };
    match file {
        Ok(basename) => {
            physical.finishing.spawn(downloads::finish(
                task.database.clone(),
                task.dirs.clone(),
                task.owner.clone(),
                task.profile.clone(),
                id,
                basename,
            ));
        }
        Err(detail) => {
            downloads::fail(&task.database, &task.owner, &task.profile, &id, &detail).await;
        }
    }
}

/// The page opened a file chooser. Its id is a random key the helper chose for it.
fn apply_chooser(shared: &Shared, event: &Value) -> Result<()> {
    let id = helper_key(event).context("A file chooser had no id.")?;
    let tab = bounded_number(event, "tab", u64::from(u32::MAX))?;
    let multiple = event
        .get("multiple")
        .and_then(Value::as_bool)
        .context("A file chooser had no mode.")?;
    let mut state = shared.lock();
    state.view.file_chooser = Some(BrowserFileChooser {
        id,
        tab: tab as u32,
        multiple,
    });
    shared.publish(&mut state);
    Ok(())
}

/// The chooser was answered, or its page went away. Only the chooser named here ends.
fn clear_chooser(shared: &Shared, event: &Value) {
    let Some(id) = helper_key(event) else {
        return;
    };
    let mut state = shared.lock();
    if state
        .view
        .file_chooser
        .as_ref()
        .is_some_and(|open| open.id == id)
    {
        state.view.file_chooser = None;
        shared.publish(&mut state);
    }
}

/// Keys and chooser ids are short tokens chosen by the helper. Anything else is ignored.
fn helper_key(event: &Value) -> Option<String> {
    event
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| (1..=64).contains(&key.len()))
        .map(str::to_owned)
}

/// The chooser the caller named, if it is still the open one.
fn open_chooser(shared: &Shared, chooser: &str) -> BrowserResult<BrowserFileChooser> {
    shared
        .lock()
        .view
        .file_chooser
        .clone()
        .filter(|open| open.id == chooser)
        .ok_or_else(|| BrowserError::Failed {
            detail: "That file chooser is no longer open. Open it again.".into(),
        })
}

/// Answers the open file chooser with the attachments, staged as private copies. The caller
/// must name the chooser open now, so a newer chooser is never answered by mistake. Only
/// staged paths reach the helper, and the copies are removed whatever the outcome.
#[allow(clippy::too_many_arguments)]
async fn choose_files(
    physical: &mut Physical,
    task: &Task,
    lifecycle: &RuntimeLifecycle,
    actor: &Actor,
    command: &BrowserCommand,
    chooser: &str,
    sources: Vec<UploadSource>,
    reply: &mut oneshot::Sender<BrowserResult<Outcome>>,
    dispatch: Option<Dispatch>,
) -> Result<Outcome, Halt> {
    let shared: &Shared = &task.shared;
    let open = open_chooser(shared, chooser)?;
    if !open.multiple && sources.len() != 1 {
        return Err(BrowserError::InvalidRequest.into());
    }
    // Each answer copies into its own folder. The helper accepts only files one level below the
    // root it is given, so that folder is the root.
    let choose_root = physical.run_dir.join("choose");
    let staging = choose_root.join(format!("{:032x}", rand::random::<u128>()));
    let staged = {
        let staging = staging.clone();
        tokio::task::spawn_blocking(move || {
            let staged = stage_uploads(&staging, &sources, dispatch.as_ref());
            (staged, dispatch)
        })
        .await
    };
    let (paths, dispatch) = match staged {
        Ok((Ok(paths), dispatch)) => (paths, dispatch),
        Ok((Err(error), _))
            if error.downcast_ref::<BrowserError>() == Some(&BrowserError::Busy) =>
        {
            return Err(BrowserError::Busy.into());
        }
        _ => {
            return Err(Halt::Refused(BrowserError::Failed {
                detail: "The attachments could not be prepared for the file chooser.".into(),
            }));
        }
    };
    let paths: Vec<String> = paths.iter().map(|path| path_text(path)).collect();
    let caller = physical.helper.caller();
    let count = paths.len();
    let arguments = json!({ "key": chooser, "root": path_text(&staging), "paths": paths });
    let call = async {
        // Staging and waiting for queue capacity can both outlast permission to upload.
        let slot = caller
            .reserve_call()
            .await
            .map_err(|error| halt_for(error, true))?;
        let tx = if let (
            Actor::Person(person),
            BrowserCommand::ChooseFiles {
                project_directory_id,
                attachment_ids,
                ..
            },
        ) = (actor, command)
        {
            let caller = person
                .upload_caller
                .as_ref()
                .ok_or(BrowserError::Unauthorized)?;
            if caller.principal().user_id() != task.owner.as_str()
                || !caller
                    .resources()
                    .store
                    .database
                    .same_instance(&task.database)
            {
                return Err(BrowserError::Unauthorized.into());
            }
            // Order retirement and revocation with enqueueing, not with the helper reply.
            let mut tx = task
                .database
                .write_transaction()
                .await
                .map_err(|_| super::service::unavailable_file())?;
            if !grants::live_profile_in(&mut tx, &task.owner, &task.profile)
                .await
                .unwrap_or(false)
            {
                return Err(BrowserError::InvalidRequest.into());
            }
            let allowed = crate::storage::db::queries::attachments::active_uploads_in(
                &mut tx,
                &task.owner,
                project_directory_id,
                attachment_ids,
            )
            .await
            .unwrap_or(false);
            if !allowed {
                return Err(super::service::unavailable_file().into());
            }
            caller
                .verify_in_transaction(&mut tx)
                .await
                .map_err(|_| BrowserError::Unauthorized)?;
            check_dispatch(task, lifecycle, actor, command)?;
            Some(tx)
        } else {
            ensure_effect_allowed(task, lifecycle, actor, command).await?;
            None
        };
        open_chooser(shared, chooser)?;
        check_reply(reply)?;
        Dispatch::begin(dispatch)?;
        let answer = slot
            .send("choose_files", arguments)
            .map_err(|error| halt_for(error, true))?;
        drop(tx);
        answer.await.map_err(|error| halt_for(error, true))
    };
    let call = async {
        tokio::time::timeout(COMMAND_DEADLINE, call)
            .await
            .context("The browser did not answer in time.")
            .map_err(|error| halt_for(error, true))?
    };
    let answered = wait_for_helper(physical, shared, lifecycle, call, true).await;
    let _ = std::fs::remove_dir_all(&staging);
    apply_reply_state(shared, decode_reply(answered?)?)?;
    Ok(Outcome {
        view: shared.view(),
        text: Some(format!("Chose {count} file(s) for the file chooser.")),
        shields: None,
        screenshot: None,
    })
}

/// Copies each attachment into a private file of its own under `staging`. The copy streams,
/// so no size limit applies, and every file is created exclusively without following links.
/// A failure removes the whole staging folder, so no partial copy is left behind.
fn stage_uploads(
    staging: &Path,
    sources: &[UploadSource],
    dispatch: Option<&Dispatch>,
) -> Result<Vec<PathBuf>> {
    let staged = copy_uploads(staging, sources, dispatch);
    if staged.is_err() {
        let _ = std::fs::remove_dir_all(staging);
    }
    staged
}

fn copy_uploads(
    staging: &Path,
    sources: &[UploadSource],
    dispatch: Option<&Dispatch>,
) -> Result<Vec<PathBuf>> {
    profiles::ensure_private(staging)?;
    let mut paths = Vec::with_capacity(sources.len());
    for (index, source) in sources.iter().enumerate() {
        let directory = staging.join(index.to_string());
        profiles::ensure_private(&directory)?;
        let name = staged_name(&source.name);
        let mut target = downloads::create_file_in(&directory, &name)?;
        let copied = copy_at_offsets(&source.file, &mut target, dispatch)?;
        ensure!(
            copied == source.size,
            "An attachment changed while it was prepared."
        );
        target.sync_all()?;
        paths.push(directory.join(name));
    }
    Ok(paths)
}

/// Copies the whole attachment by absolute offset. The file is shared with the blob cache and
/// with other copies, so reading it through its shared position would let copies interleave or
/// start at the end. Returns the number of bytes copied.
fn copy_at_offsets(source: &File, target: &mut File, dispatch: Option<&Dispatch>) -> Result<u64> {
    let mut block = vec![0u8; downloads::COPY_BLOCK];
    let mut offset = 0u64;
    loop {
        if let Some(dispatch) = dispatch {
            dispatch.check()?;
        }
        let read = match read_at(source, &mut block, offset) {
            Ok(0) => return Ok(offset),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        target.write_all(&block[..read])?;
        offset += read as u64;
    }
}

/// Reads at an absolute offset, never through the file's shared position.
#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, offset)
}

/// Windows reads at an absolute offset too; it also moves the shared position, which no
/// copy relies on.
#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buffer, offset)
}

/// The file name the page sees, cleaned so that it is one plain path component.
fn staged_name(name: &str) -> String {
    let mut name = downloads::display_name(name);
    if !downloads::plain_name(&name) {
        return "file".into();
    }
    if name.len() > 255 {
        // Keep a short extension while truncating only at UTF-8 boundaries.
        let extension = name
            .rfind('.')
            .map(|at| &name[at..])
            .filter(|extension| extension.len() <= 32)
            .unwrap_or("")
            .to_owned();
        let mut end = 255 - extension.len();
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
        name.push_str(&extension);
    }
    name
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_history_does_not_invent_a_negative_when_unknown() {
        let mut tab = json!({ "id": 1, "url": "about:blank", "title": "", "active": true });
        assert_eq!(
            serde_json::from_value::<BrowserTab>(tab.clone())
                .unwrap()
                .can_go_back,
            None
        );
        tab["can_go_back"] = json!(false);
        tab["can_go_forward"] = json!(true);
        let tab: BrowserTab = serde_json::from_value(tab).unwrap();
        assert_eq!(
            (tab.can_go_back, tab.can_go_forward),
            (Some(false), Some(true))
        );
    }

    #[test]
    fn browser_resize_uses_the_helper_and_updates_the_visible_viewport() {
        let command = BrowserCommand::Resize {
            width: 812,
            height: 600,
            device_scale_factor: 1.0,
        };
        assert_eq!(
            resize_request(display_size(812, 600, 1.0)),
            ("resize", json!({"width": 812, "height": 600, "scale": 1}))
        );
        assert!(!permits(BrowserGrant::ReadOnly, &command));
        assert!(permits(BrowserGrant::Full, &command));
        let mut view = initial_view("sandbox", BrowserGrant::ReadOnly);
        let state: HelperState = serde_json::from_value(json!({
            "url": "about:blank", "title": "", "tabs": [], "viewport_width": 812, "viewport_height": 600
        }))
        .unwrap();
        assert!(state.bounded().unwrap().update(&mut view));
        assert_eq!((view.viewport_width, view.viewport_height), (812, 600));
    }

    #[test]
    fn the_display_uses_whole_scales_and_even_device_pixels() {
        assert_eq!(display_size(812, 600, 1.0), (812, 600, 1));
        // A fractional scale keeps one picture pixel per screen pixel at scale 1.
        assert_eq!(display_size(1001, 701, 1.25), (1250, 876, 1));
        assert_eq!(display_size(1000, 700, 2.0), (2000, 1400, 2));
        // The page is never narrower than 500 pixels, so a narrow viewer gets a larger
        // picture of the same shape.
        assert_eq!(display_size(492, 571, 1.0), (500, 580, 1));
        assert_eq!(display_size(320, 240, 1.0), (500, 374, 1));
        assert_eq!(display_size(400, 300, 2.0), (1000, 748, 2));
        // The page never lays out above the largest viewport.
        assert_eq!(display_size(2560, 1600, 3.0), (4092, 2556, 3));
        assert_eq!(display_size(2560, 1600, 1.9), (2560, 1600, 1));
        assert_eq!(display_size(2560, 1600, 1.0), (2560, 1600, 1));
    }

    #[test]
    fn wayland_socket_path_fits_unix_socket_limit() {
        let directory = profiles::display_directory().unwrap();
        assert!(directory.join("wayland-0").as_os_str().len() <= 107);
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn fresh_state() -> Shared {
        Shared::new(initial_view(DEFAULT_PROFILE, BrowserGrant::Full))
    }

    #[tokio::test]
    async fn only_handing_back_the_requested_tab_settles_its_takeover() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        let shared = fresh_state();
        {
            let mut state = shared.lock();
            state.starting = false;
            state.view.tabs = serde_json::from_value(json!([
                {"id": 1, "active": true, "url": "https://example.com/page?session=private", "title": "One"},
                {"id": 2, "active": false, "url": "https://example.net/", "title": "Two"}
            ])).unwrap();
        }
        shared
            .request_takeover("owner", &database, 7, None, None, "Sign in".into())
            .unwrap();
        shared
            .request_takeover("owner", &database, 7, None, None, "Sign in".into())
            .unwrap();
        let session_id = shared.view().session;
        assert_eq!(shared.view().waiting_for_you.unwrap().chat_id, 7);
        assert!(matches!(&shared.lock().takeovers[&1].row.kind,
            AttentionKind::BrowserTakeover { page, url: Some(url), .. }
            if page.session == session_id && page.tab == 1 && url == "https://example.com/page"));
        assert_eq!(shared.lock().takeovers.len(), 1);
        let sessions = Sessions::default();
        let shared = Arc::new(shared);
        sessions.registry().unwrap().insert(
            ("owner".into(), DEFAULT_PROFILE.into()),
            Arc::new(session_of(shared.clone())),
        );
        assert!(sessions.takeovers("someone-else").is_empty());
        assert_eq!(sessions.takeovers("owner").len(), 1);
        let viewer = session_of(shared.clone()).subscribe("phone");
        let lease = shared
            .take_control("phone", Some(viewer.viewer), BrowserControl::Take)
            .unwrap()
            .input_lease
            .unwrap();
        assert!(shared.view().waiting_for_you.is_none());
        let mut wrong = lease.0;
        wrong[0] ^= 1;
        let stale = BrowserInputLease(wrong);
        shared
            .take_control("phone", None, BrowserControl::Release { lease: stale })
            .unwrap();
        assert_eq!(sessions.takeovers("owner").len(), 1);
        {
            let mut state = shared.lock();
            state.view.tabs[0].active = false;
            state.view.tabs[1].active = true;
        }
        shared
            .take_control("phone", None, BrowserControl::Release { lease })
            .unwrap();
        assert_eq!(sessions.takeovers("owner").len(), 1);
        {
            let mut state = shared.lock();
            state.view.tabs[0].active = true;
            state.view.tabs[1].active = false;
        }
        let lease = shared
            .take_control("phone", Some(viewer.viewer), BrowserControl::Take)
            .unwrap()
            .input_lease
            .unwrap();
        shared
            .take_control("phone", None, BrowserControl::Release { lease })
            .unwrap();
        assert!(sessions.takeovers("owner").is_empty());
        assert!(shared.view().waiting_for_you.is_none());
        assert!(database.signals().take_touched().contains("owner"));
    }

    fn typing() -> BrowserCommand {
        BrowserCommand::Type { text: "x".into() }
    }

    /// A session authority that holds, as a live HTTP session or paired device does.
    fn live_authority() -> LiveAuthority {
        Arc::new(|| Box::pin(async { Ok::<(), anyhow::Error>(()) }))
    }

    /// A session authority revoked after its request was accepted.
    fn revoked_authority() -> LiveAuthority {
        Arc::new(|| Box::pin(async { Err::<(), anyhow::Error>(anyhow::anyhow!("revoked")) }))
    }

    fn session_of(shared: Arc<Shared>) -> Session {
        let (commands, _receiver) = mpsc::channel(1);
        Session { shared, commands }
    }

    #[test]
    fn agent_work_publishes_busy_and_clears_it_even_when_abandoned() {
        let shared = fresh_state();
        let mut events = shared.events.subscribe();
        let before = shared.view().revision;
        let guard = AgentBusy::start(&shared);
        assert!(shared.view().agent_busy);
        assert!(
            matches!(events.try_recv(), Ok(BrowserStreamEvent::Status { view, .. }) if view.agent_busy && view.revision == before + 1)
        );
        drop(guard);
        assert!(!shared.view().agent_busy);
        assert!(
            matches!(events.try_recv(), Ok(BrowserStreamEvent::Status { view, .. }) if !view.agent_busy && view.revision == before + 2)
        );
    }

    #[test]
    fn naturally_ended_sessions_release_cached_frames() {
        let shared = fresh_state();
        shared.lock().latest_frame = Some(BrowserStreamEvent::Ended {
            detail: "cached".into(),
        });
        end_session(&shared, "helper ended".into());
        assert!(shared.lock().latest_frame.is_none());
    }

    #[tokio::test]
    async fn subscription_created_after_end_also_terminates() {
        let shared = Arc::new(fresh_state());
        end_session(&shared, "Startup failed.".into());
        let session = session_of(shared);
        let mut subscription = session.subscribe("viewer");
        assert!(
            matches!(subscription.next().await, Some(BrowserStreamEvent::Status { view, .. }) if view.phase == BrowserPhase::Ended)
        );
        assert!(matches!(
            subscription.next().await,
            Some(BrowserStreamEvent::Ended { .. })
        ));
        assert!(subscription.next().await.is_none());
    }

    #[tokio::test]
    async fn a_starting_browser_is_not_shown_as_running() {
        let fixture = crate::storage::db::test_support::Fixture::canonical().await;
        crate::storage::db::migrations::canonical::migrate(&fixture.database)
            .await
            .unwrap();
        crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
        let sessions = Sessions::new(None);
        let shared = Arc::new(fresh_state());
        sessions.registry().unwrap().insert(
            ("owner".into(), DEFAULT_PROFILE.into()),
            Arc::new(session_of(shared.clone())),
        );
        let starting = sessions
            .profile_view(&fixture.database, "owner", DEFAULT_PROFILE)
            .await
            .unwrap();
        assert_eq!(starting.phase, BrowserPhase::Ended);
        shared.lock().starting = false;
        let started = sessions
            .profile_view(&fixture.database, "owner", DEFAULT_PROFILE)
            .await
            .unwrap();
        assert_eq!(started.phase, BrowserPhase::Running);
        end_session(
            &shared,
            "The browser display did not resize in time.".into(),
        );
        let ended = sessions
            .profile_view(&fixture.database, "owner", DEFAULT_PROFILE)
            .await
            .unwrap();
        assert_eq!(ended.phase, BrowserPhase::Ended);
        assert_eq!(
            ended.detail.as_deref(),
            Some("The browser display did not resize in time.")
        );
    }

    #[tokio::test]
    async fn concurrent_grant_saves_agree_with_database_views_and_streams() {
        let fixture = crate::storage::db::test_support::Fixture::canonical().await;
        let url = format!(
            "sqlite://{}",
            fixture.root.join("installed.sqlite3").display()
        );
        let store = crate::storage::installed::DurableStore::connect_at(&url, &fixture.root)
            .await
            .unwrap();
        crate::storage::db::test_support::seed_user(&store.database, "owner").await;
        let resources =
            crate::resources::RuntimeResources::from_store(store, &fixture.root).unwrap();
        let identity = resources.store.identity();
        let now = crate::storage::unix_timestamp().unwrap() as i64;
        let login = identity.issue_session("owner", now).await.unwrap();
        let caller = crate::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            login.token.clone(),
        )
        .await
        .unwrap();
        let database = &resources.store.database;
        grants::initialize_profiles(database, "owner")
            .await
            .unwrap();
        let sessions = Arc::new(Sessions::new(None));
        let shared = Arc::new(fresh_state());
        shared.lock().starting = false;
        let session = Arc::new(session_of(shared.clone()));
        let mut subscription = session.subscribe("viewer");
        sessions
            .registry()
            .unwrap()
            .insert(("owner".into(), DEFAULT_PROFILE.into()), session);
        let (first, second) = tokio::join!(
            sessions.set_agent_grant(&caller, DEFAULT_PROFILE, BrowserGrant::None),
            sessions.set_agent_grant(&caller, DEFAULT_PROFILE, BrowserGrant::Full),
        );
        first.unwrap();
        second.unwrap();
        let stored = grants::profile_grant(database, "owner", DEFAULT_PROFILE)
            .await
            .unwrap();
        assert_eq!(shared.view().agent_grant, stored);
        assert_eq!(
            sessions
                .profile_view(database, "owner", DEFAULT_PROFILE)
                .await
                .unwrap()
                .agent_grant,
            stored
        );
        // Initial Full, then Off, then Full, in the same order as the saves.
        for expected in [BrowserGrant::Full, BrowserGrant::None, BrowserGrant::Full] {
            assert!(
                matches!(subscription.next().await, Some(BrowserStreamEvent::Status { view, .. }) if view.agent_grant == expected)
            );
        }
        end_session(&shared, "Stopped".into());
        assert_eq!(
            sessions
                .profile_view(database, "owner", DEFAULT_PROFILE)
                .await
                .unwrap()
                .agent_grant,
            stored
        );
        sessions
            .set_agent_grant(&caller, DEFAULT_PROFILE, BrowserGrant::None)
            .await
            .unwrap();
        assert_eq!(
            sessions
                .profile_view(database, "owner", DEFAULT_PROFILE)
                .await
                .unwrap()
                .agent_grant,
            BrowserGrant::None
        );
        // A daemon restart has no session cache, but still shows the saved access.
        let restarted = Arc::new(Sessions::new(None));
        restarted
            .set_agent_grant(&caller, DEFAULT_PROFILE, BrowserGrant::Full)
            .await
            .unwrap();
        let view = restarted
            .profile_view(database, "owner", DEFAULT_PROFILE)
            .await
            .unwrap();
        assert_eq!(view.phase, BrowserPhase::Ended);
        assert_eq!(view.agent_grant, BrowserGrant::Full);

        identity.revoke_session(&login.token).await.unwrap();
        assert!(matches!(
            restarted
                .set_agent_grant(&caller, DEFAULT_PROFILE, BrowserGrant::None)
                .await,
            Err(BrowserError::Unauthorized)
        ));
        assert_eq!(
            grants::profile_grant(database, "owner", DEFAULT_PROFILE)
                .await
                .unwrap(),
            BrowserGrant::Full
        );
    }

    async fn grant_caller(
        fixture: &crate::storage::db::test_support::Fixture,
    ) -> (AuthenticatedCaller, String) {
        use crate::{resources::RuntimeResources, storage::installed::DurableStore};

        let store = DurableStore::connect_at(
            &format!("sqlite://{}", fixture.root.join("grants.sqlite3").display()),
            &fixture.root,
        )
        .await
        .unwrap();
        let now = crate::storage::unix_timestamp().unwrap() as i64;
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", now)
            .await
            .unwrap();
        let token = store
            .identity()
            .issue_session("owner", now)
            .await
            .unwrap()
            .token;
        grants::initialize_profiles(&store.database, "owner")
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
        let caller = AuthenticatedCaller::from_session(resources, token.clone())
            .await
            .unwrap();
        (caller, token)
    }

    #[tokio::test]
    async fn a_revoked_caller_cannot_change_a_browser_grant() {
        let fixture = crate::storage::db::test_support::Fixture::canonical().await;
        let (caller, token) = grant_caller(&fixture).await;
        let resources = caller.resources();
        let sessions = &resources.handles.browsers;
        let opening = sessions.opening.lock().await;
        let grant = sessions.set_agent_grant(&caller, DEFAULT_PROFILE, BrowserGrant::None);
        tokio::pin!(grant);
        assert!(futures_util::poll!(&mut grant).is_pending());
        resources
            .store
            .identity()
            .revoke_session(&token)
            .await
            .unwrap();
        drop(opening);
        assert!(matches!(grant.await, Err(BrowserError::Unauthorized)));
        assert_eq!(
            grants::profile_grant(&resources.store.database, "owner", DEFAULT_PROFILE)
                .await
                .unwrap(),
            BrowserGrant::Full
        );
    }

    #[test]
    fn abandoned_screenshot_is_removed() {
        let path =
            std::env::temp_dir().join(format!("kanto-abandoned-{}.png", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"png").unwrap();
        drop(TemporaryScreenshot(path.clone()));
        assert!(!path.exists());
    }

    #[test]
    fn resize_does_not_need_or_replace_an_input_lease() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let phone_viewer = session.subscribe("phone");
        let laptop = Actor::Person(Person::new("laptop".into(), live_authority()));
        let resize = BrowserCommand::Resize {
            width: 812,
            height: 600,
            device_scale_factor: 1.0,
        };
        assert_eq!(shared.check_input(&laptop, &resize, Instant::now()), Ok(()));
        let taken = shared
            .take_control("phone", Some(phone_viewer.viewer), BrowserControl::Take)
            .unwrap();
        assert_eq!(shared.check_input(&laptop, &resize, Instant::now()), Ok(()));
        assert_eq!(shared.view().input_lease, taken.input_lease);
        assert_eq!(
            shared.check_input(&laptop, &typing(), Instant::now()),
            Err(BrowserError::ControlRequired)
        );
    }

    #[test]
    fn only_the_client_that_took_control_sends_input() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let phone_viewer = session.subscribe("phone");
        let now = Instant::now();
        let phone = Actor::Person(Person::new("phone".into(), live_authority()));
        let agent = Actor::Agent {
            run: "run-a".into(),
            authority: None,
        };
        assert_eq!(
            shared.check_input(&phone, &typing(), now),
            Err(BrowserError::ControlRequired)
        );
        let taken = shared
            .take_control("phone", Some(phone_viewer.viewer), BrowserControl::Take)
            .unwrap();
        let proof = taken.input_lease.unwrap();
        let phone = Actor::Person(Person::input("phone".into(), live_authority(), proof));
        let laptop = Actor::Person(Person::input("laptop".into(), live_authority(), proof));
        assert_eq!(shared.check_input(&phone, &typing(), now), Ok(()));
        assert_eq!(
            shared.check_input(&laptop, &typing(), now),
            Err(BrowserError::ControlRequired)
        );
        assert_eq!(
            shared.check_input(&agent, &typing(), now),
            Err(BrowserError::PersonHoldsInput)
        );
        let lease = taken.input_lease.expect("a person's take names its lease");
        shared
            .take_control("phone", None, BrowserControl::Release { lease })
            .unwrap();
        assert_eq!(shared.check_input(&agent, &typing(), now), Ok(()));
        let other_run = Actor::Agent {
            run: "run-b".into(),
            authority: None,
        };
        assert_eq!(shared.check_input(&other_run, &typing(), now), Ok(()));
    }

    #[test]
    fn a_closed_stream_ends_only_its_clients_input_lease() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let phone = session.subscribe("phone");
        let laptop = session.subscribe("laptop");
        shared
            .take_control("phone", Some(phone.viewer), BrowserControl::Take)
            .unwrap();
        drop(laptop);
        assert_eq!(shared.view().input_owner, BrowserInputOwner::Person);
        // The lease ends with the client's last viewer, not its first.
        let phone_again = session.subscribe("phone");
        drop(phone);
        assert_eq!(shared.view().input_owner, BrowserInputOwner::Person);
        drop(phone_again);
        assert_eq!(shared.view().input_owner, BrowserInputOwner::Agent);
    }

    #[test]
    fn each_viewer_asks_for_key_pictures_at_most_every_250_ms() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let _phone = session.subscribe("phone");
        let _laptop = session.subscribe("laptop");
        let now = Instant::now();
        let later = |millis| now + Duration::from_millis(millis);
        assert_eq!(shared.ask_key("phone", now), Ok(true));
        assert!(std::mem::take(&mut shared.lock().key_wanted));
        assert_eq!(shared.ask_key("phone", later(249)), Ok(false));
        assert!(!shared.lock().key_wanted);
        // Each viewer has its own limit.
        assert_eq!(shared.ask_key("laptop", later(100)), Ok(true));
        assert_eq!(shared.ask_key("phone", later(250)), Ok(true));
        assert_eq!(
            shared.ask_key("tablet", later(1000)),
            Err(BrowserError::ViewRequired)
        );
    }

    #[tokio::test]
    async fn only_a_client_viewing_the_session_may_ask_for_a_key_picture() {
        let shared = Arc::new(fresh_state());
        let sessions = Sessions::default();
        sessions.registry().unwrap().insert(
            ("owner".into(), DEFAULT_PROFILE.into()),
            Arc::new(session_of(shared.clone())),
        );
        let person = |client: &str| Person::new(client.into(), live_authority());
        async fn ask(sessions: &Sessions, owner: &str, person: Person) -> Option<BrowserError> {
            sessions
                .key_picture(owner, DEFAULT_PROFILE, person)
                .await
                .err()
        }
        assert_eq!(
            ask(&sessions, "owner", person("phone")).await,
            Some(BrowserError::ViewRequired)
        );
        let phone = session_of(shared.clone()).subscribe("phone");
        assert_eq!(
            ask(&sessions, "someone-else", person("phone")).await,
            Some(BrowserError::NotRunning)
        );
        let revoked = Person::new("phone".into(), revoked_authority());
        assert_eq!(
            ask(&sessions, "owner", revoked).await,
            Some(BrowserError::Unauthorized)
        );
        assert!(!shared.lock().key_wanted, "refused requests ask nothing");
        assert_eq!(ask(&sessions, "owner", person("phone")).await, None);
        assert!(std::mem::take(&mut shared.lock().key_wanted));
        // Within 250 ms the request is answered but asks nothing more.
        assert_eq!(ask(&sessions, "owner", person("phone")).await, None);
        assert!(!shared.lock().key_wanted);
        drop(phone);
        assert_eq!(
            ask(&sessions, "owner", person("phone")).await,
            Some(BrowserError::ViewRequired)
        );
    }

    #[test]
    fn a_take_is_refused_once_the_viewer_that_asked_has_closed() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let asked = session.subscribe("phone");
        let viewer = shared.viewer_of("phone");
        drop(asked);
        // The client reconnects before the queued take runs. The take still answers to
        // the viewer that closed, so it is refused.
        let _reconnected = session.subscribe("phone");
        assert_eq!(
            shared.take_control("phone", viewer, BrowserControl::Take),
            Err(BrowserError::ViewRequired)
        );
        assert_eq!(shared.view().input_owner, BrowserInputOwner::Agent);
        let current = shared.viewer_of("phone");
        assert!(shared
            .take_control("phone", current, BrowserControl::Take)
            .is_ok());
    }

    #[test]
    fn a_stale_release_cannot_end_a_newer_lease() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let phone = session.subscribe("phone");
        let laptop = session.subscribe("laptop");
        let first = shared
            .take_control("phone", Some(phone.viewer), BrowserControl::Take)
            .unwrap()
            .input_lease
            .unwrap();
        let second = shared
            .take_control("laptop", Some(laptop.viewer), BrowserControl::Take)
            .unwrap()
            .input_lease
            .unwrap();
        // The earlier holder's release arrives late and must not end the newer lease.
        shared
            .take_control("phone", None, BrowserControl::Release { lease: first })
            .unwrap();
        assert_eq!(shared.view().input_lease, Some(second));
        assert_eq!(shared.view().input_owner, BrowserInputOwner::Person);
        shared
            .take_control("laptop", None, BrowserControl::Release { lease: second })
            .unwrap();
        assert_eq!(shared.view().input_owner, BrowserInputOwner::Agent);
    }

    #[test]
    fn two_tabs_with_one_sign_in_can_take_over_and_either_can_release() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let first_tab = session.subscribe("browser");
        let second_tab = session.subscribe("browser");
        let first = shared
            .take_control("browser", Some(first_tab.viewer), BrowserControl::Take)
            .unwrap();
        let second = shared
            .take_control("browser", Some(second_tab.viewer), BrowserControl::Take)
            .unwrap();
        assert_ne!(first.input_lease, second.input_lease);
        assert!(second.revision > first.revision);
        let stale = Actor::Person(Person::input(
            "browser".into(),
            live_authority(),
            first.input_lease.unwrap(),
        ));
        assert_eq!(
            shared.check_input(&stale, &typing(), Instant::now()),
            Err(BrowserError::ControlRequired)
        );
        shared
            .take_control(
                "browser",
                None,
                BrowserControl::Release {
                    lease: first.input_lease.unwrap(),
                },
            )
            .unwrap();
        assert_eq!(shared.view().input_lease, second.input_lease);
        let agent = Actor::Agent {
            run: "run".into(),
            authority: None,
        };
        assert_eq!(
            shared.check_input(&agent, &typing(), Instant::now()),
            Err(BrowserError::PersonHoldsInput)
        );
        // The other tab can release the current token shown by its stream.
        shared
            .take_control(
                "browser",
                Some(first_tab.viewer),
                BrowserControl::Release {
                    lease: second.input_lease.unwrap(),
                },
            )
            .unwrap();
        assert_eq!(
            shared.check_input(&agent, &typing(), Instant::now()),
            Ok(())
        );
        let third = shared
            .take_control("browser", Some(second_tab.viewer), BrowserControl::Take)
            .unwrap();
        // A different authenticated device of this owner can release it too.
        shared
            .take_control(
                "phone",
                None,
                BrowserControl::Release {
                    lease: third.input_lease.unwrap(),
                },
            )
            .unwrap();
        assert_eq!(shared.view().input_owner, BrowserInputOwner::Agent);
    }

    #[test]
    fn reopening_a_profile_cannot_reuse_the_old_input_proof() {
        let old = Arc::new(fresh_state());
        let first_session = session_of(old.clone());
        let first_viewer = first_session.subscribe("phone");
        let proof = old
            .take_control("phone", Some(first_viewer.viewer), BrowserControl::Take)
            .unwrap()
            .input_lease
            .unwrap();
        let current = Arc::new(fresh_state());
        let next_session = session_of(current.clone());
        let viewer = next_session.subscribe("phone");
        let lease = current
            .take_control("phone", Some(viewer.viewer), BrowserControl::Take)
            .unwrap()
            .input_lease
            .unwrap();
        current
            .take_control("phone", None, BrowserControl::Release { lease: proof })
            .unwrap();
        assert_eq!(current.view().input_lease, Some(lease));
        let delayed = Actor::Person(Person::input("phone".into(), live_authority(), proof));
        assert_eq!(
            current.check_input(&delayed, &typing(), Instant::now()),
            Err(BrowserError::ControlRequired)
        );
    }

    #[tokio::test]
    async fn a_revoked_session_cannot_take_or_act_on_input() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let phone = session.subscribe("phone");
        let revoked = Person::new("phone".into(), revoked_authority());
        assert_eq!(authorize(&revoked).await, Err(BrowserError::Unauthorized));
        let (reply, _answer) = oneshot::channel();
        let refused = handoff(
            &shared,
            &revoked,
            Some(phone.viewer),
            BrowserControl::Take,
            &reply,
        )
        .await;
        assert_eq!(refused, Err(BrowserError::Unauthorized));
        assert_eq!(shared.view().input_owner, BrowserInputOwner::Agent);
        let live = Person::new("phone".into(), live_authority());
        assert!(authorize(&live).await.is_ok());
    }

    /// The final check a staged chooser passes before dispatch: a revoked authority, or a lease
    /// released while the files were copied, or a stopping runtime, stops the command.
    #[tokio::test]
    async fn the_final_check_refuses_a_revoked_or_released_person_before_dispatch() {
        let shared = Arc::new(fresh_state());
        let session = session_of(shared.clone());
        let phone = session.subscribe("phone");
        let taken = shared
            .take_control("phone", Some(phone.viewer), BrowserControl::Take)
            .unwrap();
        let lease = taken.input_lease.expect("a person's take names its lease");
        let task = test_task(shared.clone()).await;
        let lifecycle = RuntimeLifecycle::new_shared();
        let live = Actor::Person(Person::input("phone".into(), live_authority(), lease));
        assert!(ensure_effect_allowed(&task, &lifecycle, &live, &typing())
            .await
            .is_ok());
        let revoked = Actor::Person(Person::input("phone".into(), revoked_authority(), lease));
        assert!(matches!(
            ensure_effect_allowed(&task, &lifecycle, &revoked, &typing()).await,
            Err(Halt::Refused(BrowserError::Unauthorized))
        ));
        let stopping = RuntimeLifecycle::new_shared();
        stopping.request_stop();
        assert!(matches!(
            ensure_effect_allowed(&task, &stopping, &live, &typing()).await,
            Err(Halt::Refused(BrowserError::Unavailable { .. }))
        ));
        shared
            .take_control("phone", None, BrowserControl::Release { lease })
            .unwrap();
        assert!(matches!(
            ensure_effect_allowed(&task, &lifecycle, &live, &typing()).await,
            Err(Halt::Refused(BrowserError::ControlRequired))
        ));
    }

    #[tokio::test]
    async fn a_runtime_without_the_browser_says_how_to_get_it() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        let lifecycle = RuntimeLifecycle::new_shared();
        let opened = Sessions::new(None)
            .open(
                &database,
                &lifecycle,
                Path::new(""),
                "owner-a",
                DEFAULT_PROFILE,
                live_authority(),
            )
            .await;
        assert_eq!(
            opened,
            Err(BrowserError::Unavailable {
                detail: NOT_INSTALLED.into()
            })
        );
        assert!(NOT_INSTALLED.contains("Reinstall Kanto"));
    }

    #[tokio::test]
    async fn a_second_open_waits_for_the_same_start() {
        let shared = Arc::new(fresh_state());
        let first = shared.started.subscribe();
        let second = shared.started.subscribe();
        let publisher = shared.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            publisher.started.send_replace(Some(Ok(())));
        });
        assert_eq!(wait_started(first, &live_authority()).await, Ok(()));
        // An open that arrives after the start is answered at once.
        assert_eq!(wait_started(second, &live_authority()).await, Ok(()));
        // A start that failed tells every opener why.
        let failed = Arc::new(fresh_state());
        let waiting = failed.started.subscribe();
        failed
            .started
            .send_replace(Some(Err(BrowserError::Unavailable {
                detail: Cause::ProfileInUse.message().into(),
            })));
        assert_eq!(
            wait_started(waiting, &live_authority()).await,
            Err(BrowserError::Unavailable {
                detail: Cause::ProfileInUse.message().into()
            })
        );
        // A session task that ended without saying still answers its openers.
        let silent = Arc::new(fresh_state());
        let waiting = silent.started.subscribe();
        drop(StartHeard(silent.clone()));
        assert!(matches!(
            wait_started(waiting, &live_authority()).await,
            Err(BrowserError::Unavailable { .. })
        ));
    }

    async fn test_task(shared: Arc<Shared>) -> Task {
        let (_sender, commands) = mpsc::channel(1);
        Task {
            runtime: BrowserRuntime {
                agentfox: PathBuf::new(),
                engine: PathBuf::new(),
                #[cfg(target_os = "linux")]
                cage: None,
                #[cfg(target_os = "linux")]
                package: None,
                environment: Vec::new(),
            },
            database: Database::connect("sqlite::memory:").await.unwrap(),
            owner: "owner-a".into(),
            profile: DEFAULT_PROFILE.into(),
            data_dir: PathBuf::new(),
            dirs: profiles::dirs(Path::new(""), "owner-a", DEFAULT_PROFILE),
            deadline: Deadline::after(LAUNCH_DEADLINE),
            renderers: Default::default(),
            shared,
            commands,
        }
    }

    #[test]
    fn input_errors_preserve_possible_effects_and_lost_replies_require_cleanup() {
        let refused = halt_for(anyhow::Error::new(Refused::new("No such element.")), false);
        assert!(matches!(
            refused,
            Halt::Refused(BrowserError::Failed { ref detail }) if detail == "No such element."
        ));
        let after_click = halt_for(
            anyhow::Error::new(Refused::new("Navigation timed out.")),
            true,
        );
        assert!(matches!(
            after_click,
            Halt::Refused(BrowserError::UnknownOutcome { .. })
        ));
        let lost = halt_for(anyhow::anyhow!("The browser did not answer in time."), true);
        assert!(matches!(
            lost,
            Halt::Unknown(ref detail) if detail.starts_with("The browser did not answer in time.")
        ));
    }
}

#[cfg(test)]
mod downloads_and_choosers {
    use super::*;

    fn shared() -> Shared {
        Shared::new(initial_view(DEFAULT_PROFILE, BrowserGrant::Full))
    }

    #[test]
    fn a_file_chooser_is_offered_and_revoked_only_by_its_own_id() {
        let shared = shared();
        apply_event(
            &shared,
            json!({"event": "file_chooser", "key": "c1", "tab": 2, "multiple": false}),
        )
        .unwrap();
        assert_eq!(
            shared.view().file_chooser,
            Some(BrowserFileChooser {
                id: "c1".into(),
                tab: 2,
                multiple: false,
            })
        );
        clear_chooser(
            &shared,
            &json!({"event": "file_chooser_closed", "key": "other"}),
        );
        assert!(shared.view().file_chooser.is_some());
        clear_chooser(
            &shared,
            &json!({"event": "file_chooser_closed", "key": "c1"}),
        );
        assert_eq!(shared.view().file_chooser, None);
    }

    #[test]
    fn download_events_wait_for_the_session_task_while_page_state_applies_now() {
        let shared = shared();
        let mut pending = DownloadEvents::default();
        route_event(
            &shared,
            &mut pending,
            json!({"event": "download_started", "key": "k1", "name": "a.bin"}),
        )
        .unwrap();
        route_event(
            &shared,
            &mut pending,
            json!({"event": "download_finished", "key": "k1", "basename": "b"}),
        )
        .unwrap();
        route_event(
            &shared,
            &mut pending,
            json!({"event": "state", "url": "https://example.com/", "title": "t", "tabs": [],
                "viewport_width": VIEWPORT_WIDTH, "viewport_height": VIEWPORT_HEIGHT}),
        )
        .unwrap();
        assert_eq!(pending.events.len(), 2);
        assert_eq!(
            pending.events[0],
            DownloadEvent::Started {
                key: "k1".into(),
                name: "a.bin".into(),
            }
        );
        assert_eq!(
            pending.events[1],
            DownloadEvent::Finished {
                key: "k1".into(),
                file: Ok("b".into()),
            }
        );
        assert_eq!(shared.view().url, "https://example.com/");
    }

    #[test]
    fn deferred_download_events_are_bounded_before_the_next_reply() {
        let shared = shared();
        let mut pending = DownloadEvents::default();
        let event = json!({
            "event": "download_started",
            "key": "k1",
            "name": "a".repeat(4096),
            "extra": "ignored".repeat(4096),
        });
        for _ in 0..DOWNLOAD_EVENT_LIMIT {
            route_event(&shared, &mut pending, event.clone()).unwrap();
        }
        assert!(route_event(&shared, &mut pending, event).is_err());
        assert!(pending.overflowed);
        assert_eq!(pending.events.len(), DOWNLOAD_EVENT_LIMIT);
        assert_eq!(
            pending.events[0],
            DownloadEvent::Started {
                key: "k1".into(),
                name: "a".repeat(255),
            }
        );
    }

    #[test]
    fn a_chooser_answer_is_staged_as_private_copies_and_never_overwrites() {
        let root =
            std::env::temp_dir().join(format!("kanto-choose-{:032x}", rand::random::<u128>()));
        let staging = root.join("choose").join("one");
        let source = root.join("payload");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&source, b"attached bytes").unwrap();
        let file = Arc::new(File::open(&source).unwrap());
        let sources = vec![UploadSource {
            name: "../notes.txt".into(),
            size: 14,
            file: file.clone(),
        }];
        let paths = stage_uploads(&staging, &sources, None).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].file_name().unwrap(), "notes.txt");
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"attached bytes");
        // A staging name is never reused, and a failed copy leaves nothing behind.
        assert!(stage_uploads(&staging, &sources, None).is_err());
        assert!(!staging.exists());
        // A source that does not match its recorded size is refused the same way.
        let wrong = vec![UploadSource {
            name: "x".into(),
            size: 99,
            file,
        }];
        let mismatched = root.join("choose").join("two");
        assert!(stage_uploads(&mismatched, &wrong, None).is_err());
        assert!(!mismatched.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn multilingual_upload_names_fit_filesystem_components_and_keep_the_extension() {
        let root = std::env::temp_dir().join(format!("kanto-upload-name-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("source");
        std::fs::write(&source, b"source bytes").unwrap();
        let paths = stage_uploads(
            &root.join("staging"),
            &[UploadSource {
                name: format!("{}.txt", "語".repeat(100)),
                size: 12,
                file: Arc::new(File::open(source).unwrap()),
            }],
            None,
        )
        .unwrap();
        let name = paths[0].file_name().unwrap().to_str().unwrap();
        assert!(name.len() <= 255);
        assert!(name.ends_with(".txt"));
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"source bytes");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copies_of_one_attachment_each_receive_its_own_bytes() {
        let root = std::env::temp_dir().join(format!("kanto-copy-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&root).unwrap();
        let bytes: Vec<u8> = (0..3 * downloads::COPY_BLOCK + 17)
            .map(|index| (index % 251) as u8)
            .collect();
        let source = root.join("payload");
        std::fs::write(&source, &bytes).unwrap();
        // One open file serves every copy, as the blob cache shares it.
        let file = Arc::new(File::open(&source).unwrap());
        let attachment = || UploadSource {
            name: "report.bin".into(),
            size: bytes.len() as u64,
            file: file.clone(),
        };
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| stage_uploads(&root.join("one"), &[attachment()], None));
            let second = scope.spawn(|| stage_uploads(&root.join("two"), &[attachment()], None));
            (first.join().unwrap(), second.join().unwrap())
        });
        assert_eq!(std::fs::read(&first.unwrap()[0]).unwrap(), bytes);
        assert_eq!(std::fs::read(&second.unwrap()[0]).unwrap(), bytes);
        // A later copy starts at the beginning again, not where an earlier copy stopped.
        let third = stage_uploads(&root.join("three"), &[attachment()], None).unwrap();
        assert_eq!(std::fs::read(&third[0]).unwrap(), bytes);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
