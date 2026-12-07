//! One bounded, owned Podman desktop per owner and bot or chat. The desktop container
//! never receives project roots, host display sockets, browser data or secrets.
use crate::{
    execution::engine::{podman::Container, Place},
    identity::caller::AuthenticatedCaller,
    projects::effect::LiveAuthority,
    resources::{OwnedWork, RuntimeHandles},
    storage::db::{queries, Database},
};
use anyhow::{ensure, Context, Result};
use kanto_contracts::{browser::BrowserStreamEvent, desktops::*};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, oneshot, Mutex, Notify, Semaphore},
    time::{self, Instant},
};

const IDLE: Duration = Duration::from_secs(90);
const LEASE: Duration = Duration::from_secs(30);
const VIEWERS: usize = 2;
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Target {
    Chat(i64),
    Bot(String),
}
type Key = (String, Target);

#[derive(Clone)]
enum Actor {
    Person(AuthenticatedCaller),
    Bot(LiveAuthority),
}

impl Actor {
    fn person(&self) -> Option<&AuthenticatedCaller> {
        match self {
            Self::Person(caller) => Some(caller),
            Self::Bot(_) => None,
        }
    }

    async fn verify(&self, chat: i64, target: &Target) -> Result<()> {
        match self {
            Self::Person(caller) => authorize(caller, chat, target).await,
            Self::Bot(gate) => gate().await,
        }
    }
}

type Reply = oneshot::Sender<Result<DesktopReply>>;
type Command = (Actor, i64, DesktopAction, Reply);
type Watch = (
    AuthenticatedCaller,
    i64,
    oneshot::Sender<Result<tokio::process::Child>>,
);

#[derive(Default)]
pub(crate) struct Desktops(Mutex<HashMap<Key, Arc<Entry>>>);

struct Entry {
    id: String,
    state: Mutex<State>,
    commands: mpsc::Sender<Command>,
    watches: mpsc::Sender<Watch>,
    stop_start: Notify,
    viewers: Arc<Semaphore>,
    agent_busy: std::sync::atomic::AtomicBool,
}

struct State {
    phase: DesktopState,
    holder: Option<Holder>,
}

struct Holder {
    caller: AuthenticatedCaller,
    lease: String,
    until: Instant,
}

struct AgentBusy<'a>(&'a std::sync::atomic::AtomicBool);

impl<'a> AgentBusy<'a> {
    fn begin(entry: &'a Entry, is_bot: bool) -> Option<Self> {
        is_bot.then(|| {
            entry
                .agent_busy
                .store(true, std::sync::atomic::Ordering::Release);
            Self(&entry.agent_busy)
        })
    }
}

impl Drop for AgentBusy<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

impl State {
    fn stop_during_start(&mut self, entry: &Entry) -> bool {
        match self.phase {
            DesktopState::Starting => {
                self.phase = DesktopState::Stopping;
                entry.stop_start.notify_one();
                true
            }
            DesktopState::Stopping => true,
            _ => false,
        }
    }

    fn view(&self, actor: &Actor, entry: &Entry) -> DesktopView {
        let holder = self.holder.as_ref().filter(|h| h.until > Instant::now());
        DesktopView {
            state: self.phase,
            session_id: Some(entry.id.clone()),
            human_holding: holder.is_some(),
            lease: holder
                .filter(|h| {
                    actor
                        .person()
                        .is_some_and(|caller| h.caller.same_origin(caller))
                })
                .map(|h| h.lease.clone()),
            agent_busy: entry.agent_busy.load(std::sync::atomic::Ordering::Acquire),
            warning: None,
        }
    }
    fn require_lease(&self, actor: &Actor, lease: &str) -> Result<()> {
        let Some(caller) = actor.person() else {
            ensure!(
                !self
                    .holder
                    .as_ref()
                    .is_some_and(|h| h.until > Instant::now()),
                "A person has desktop input; wait for them to give it back."
            );
            return Ok(());
        };
        ensure!(
            self.holder
                .as_ref()
                .is_some_and(|h| h.until > Instant::now()
                    && h.caller.same_origin(caller)
                    && h.lease == lease),
            "Desktop control is no longer held."
        );
        Ok(())
    }
}

async fn authorize(caller: &AuthenticatedCaller, chat: i64, target: &Target) -> Result<()> {
    caller.verify().await?;
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    ensure!(principal.is_admin(), "Desktop access is restricted.");
    let mut tx = database.transaction().await?;
    ensure!(
        crate::storage::db::queries::tasks::admission::chat_exists(&mut tx, chat).await?,
        "Chat is unavailable."
    );
    drop(tx);
    crate::tasks::authorize_chat(database, principal, chat).await?;
    let bot_id = match target {
        Target::Chat(_) => None,
        Target::Bot(id) => Some(id.as_str()),
    };
    crate::bots::resolve_for_run(database, principal, chat, bot_id).await?;
    crate::projects::selection::for_chat(database, principal.user_id(), chat).await?;
    Ok(())
}

fn empty(state: DesktopState) -> DesktopReply {
    DesktopReply {
        view: DesktopView {
            state,
            session_id: None,
            human_holding: false,
            lease: None,
            agent_busy: false,
            warning: None,
        },
        jpeg: None,
    }
}

pub async fn request(
    caller: &AuthenticatedCaller,
    request: DesktopRequest,
) -> Result<DesktopReply> {
    let DesktopRequest {
        chat_id,
        bot_id,
        action,
    } = request;
    let target = bot_id.map_or(Target::Chat(chat_id), Target::Bot);
    authorize(caller, chat_id, &target).await?;
    let resources = caller.resources();
    interact(
        &resources.store.database,
        &resources.handles,
        &resources.data_dir,
        caller.principal().user_id(),
        target,
        chat_id,
        Actor::Person(caller.clone()),
        action,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn interact(
    database: &Database,
    handles: &RuntimeHandles,
    data_dir: &Path,
    owner: &str,
    target: Target,
    chat_id: i64,
    actor: Actor,
    action: DesktopAction,
) -> Result<DesktopReply> {
    if let Target::Bot(id) = &target {
        let bot = queries::bots::by_id(database, owner, id)
            .await?
            .context("Bot is unavailable.")?;
        if let Some(warning) = desktop_warning(&bot) {
            let mut reply = empty(DesktopState::Unavailable);
            reply.view.warning = Some(warning.into());
            return Ok(reply);
        }
    }
    let key = (owner.to_owned(), target.clone());
    let pool = &handles.desktops;
    let mut entries = pool.0.lock().await;
    let mut entry = entries.get(&key).cloned();
    if matches!(action, DesktopAction::Start) {
        if let Some(existing) = &entry {
            let view = existing.state.lock().await.view(&actor, existing);
            if !matches!(view.state, DesktopState::Failed | DesktopState::Stopped) {
                return Ok(DesktopReply { view, jpeg: None });
            }
        }
        let Ok(image) = std::env::var("KANTO_DESKTOP_IMAGE") else {
            let mut reply = empty(DesktopState::Unavailable);
            reply.view.warning =
                Some("This machine has no trusted desktop image configured.".into());
            return Ok(reply);
        };
        ensure!(
            !image.trim().is_empty() && image.len() <= 512,
            "Desktop image is not configured."
        );
        // Keep failures briefly visible without allowing old chats to grow the pool.
        entries.retain(|_, item| !item.commands.is_closed());
        ensure!(entries.len() < 4, "Desktop capacity is full.");
        let (commands, rx) = mpsc::channel(4);
        let (watches, video) = mpsc::channel(2);
        let started = Arc::new(Entry {
            id: uuid::Uuid::new_v4().simple().to_string(),
            state: Mutex::new(State {
                phase: DesktopState::Starting,
                holder: None,
            }),
            commands,
            watches,
            stop_start: Notify::new(),
            viewers: Arc::new(Semaphore::new(VIEWERS)),
            agent_busy: Default::default(),
        });
        let lifecycle = handles.lifecycle.clone();
        let owner_lifecycle = lifecycle.clone();
        let worker = started.clone();
        let worker_key = key.clone();
        let data_dir = data_dir.to_path_buf();
        let database = database.clone();
        let launch_actor = actor.clone();
        lifecycle
            .spawn(OwnedWork::Effect, None, async move {
                let launch = launch_actor.verify(chat_id, &worker_key.1).await;
                let result = match launch {
                    Ok(()) => {
                        run(
                            &database,
                            &owner_lifecycle,
                            &data_dir,
                            &worker_key,
                            &worker,
                            &image,
                            rx,
                            video,
                        )
                        .await
                    }
                    Err(error) => Err(error),
                };
                let mut state = worker.state.lock().await;
                state.holder = None;
                state.phase = if let Err(error) = result {
                    tracing::warn!(%error, "Desktop session did not settle normally");
                    DesktopState::Failed
                } else {
                    DesktopState::Stopped
                };
            })
            .context("Desktop did not start; runtime is stopping.")?;
        entries.insert(key, started.clone());
        entry = Some(started);
    }
    drop(entries);
    let Some(entry) = entry else {
        return Ok(empty(DesktopState::Stopped));
    };
    let id = match &action {
        DesktopAction::Start | DesktopAction::View => {
            return Ok(DesktopReply {
                view: entry.state.lock().await.view(&actor, &entry),
                jpeg: None,
            });
        }
        DesktopAction::Take { session_id }
        | DesktopAction::Release { session_id, .. }
        | DesktopAction::Frame { session_id }
        | DesktopAction::Click { session_id, .. }
        | DesktopAction::Type { session_id, .. }
        | DesktopAction::Press { session_id, .. }
        | DesktopAction::Stop { session_id } => session_id,
    };
    ensure!(id == &entry.id, "Desktop session changed.");
    if matches!(action, DesktopAction::Stop { .. }) {
        ensure!(
            actor.person().is_some(),
            "Only a person can stop a desktop."
        );
        let mut state = entry.state.lock().await;
        if state.stop_during_start(&entry) {
            return Ok(DesktopReply {
                view: state.view(&actor, &entry),
                jpeg: None,
            });
        }
    }
    let (send, receive) = oneshot::channel();
    entry
        .commands
        .try_send((actor, chat_id, action, send))
        .map_err(|_| anyhow::anyhow!("Desktop is not ready or is busy."))?;
    time::timeout(Duration::from_secs(12), receive)
        .await
        .context("Desktop did not reply.")??
}

pub async fn subscribe(
    caller: &AuthenticatedCaller,
    request: DesktopStreamRequest,
) -> Result<mpsc::Receiver<BrowserStreamEvent>> {
    use crate::execution::browser::{flv, screen};
    use std::sync::atomic::{AtomicBool, Ordering};

    let DesktopStreamRequest {
        chat_id,
        bot_id,
        session_id,
    } = request;
    let target = bot_id.map_or(Target::Chat(chat_id), Target::Bot);
    authorize(caller, chat_id, &target).await?;
    let resources = caller.resources();
    let key = (caller.principal().user_id().to_owned(), target);
    verify_target(&resources.store.database, &key).await?;
    let entry = resources
        .handles
        .desktops
        .0
        .lock()
        .await
        .get(&key)
        .cloned()
        .context("Desktop is not running.")?;
    ensure!(entry.id == session_id, "Desktop session changed.");
    ensure!(
        entry.state.lock().await.phase == DesktopState::Running,
        "Desktop is not running."
    );
    let permit = entry
        .viewers
        .clone()
        .try_acquire_owned()
        .context("Desktop viewer limit reached.")?;
    let (send, receive) = oneshot::channel();
    entry
        .watches
        .try_send((caller.clone(), chat_id, send))
        .map_err(|_| anyhow::anyhow!("Desktop cannot start another recorder."))?;
    let mut child = time::timeout(Duration::from_secs(8), receive).await???;
    let mut output = child
        .stdout
        .take()
        .context("Desktop recorder has no output.")?;
    let (send, events) = mpsc::channel(8);
    let overflow = Arc::new(AtomicBool::new(false));
    let sink: screen::Sink = Arc::new({
        let send = send.clone();
        let overflow = overflow.clone();
        move |packet| {
            if overflow.load(Ordering::Acquire) {
                return;
            }
            let event = crate::browser::sessions::screen_event(packet, 1024, 768);
            if send.try_send(event).is_err() {
                // Never send a delta as if its dropped prerequisite was received.
                overflow.store(true, Ordering::Release);
            }
        }
    });
    let caller = caller.clone();
    let database = resources.store.database.clone();
    let lifecycle = resources.handles.lifecycle.clone();
    let stop = lifecycle.clone();
    lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            let _permit = permit;
            let shown = AtomicBool::new(true);
            let first = Notify::new();
            let read = flv::read_flv(&mut output, &shown, &first, &sink);
            tokio::pin!(read);
            let mut check = time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    biased;
                    _ = stop.wait_for_stop() => break,
                    _ = send.closed() => break,
                    _ = check.tick() => {
                        if overflow.load(Ordering::Acquire)
                            || authorize(&caller, chat_id, &key.1).await.is_err()
                            || verify_target(&database, &key).await.is_err()
                        {
                            break;
                        }
                    }
                    _ = &mut read => break,
                }
            }
            let _ = child.kill().await;
            let _ = send.try_send(BrowserStreamEvent::Ended {
                detail: "Desktop viewing ended.".into(),
            });
        })
        .context("Desktop stream refused because the runtime is stopping.")?;
    Ok(events)
}

pub(crate) const TOOL: &str = "desktop";

pub(crate) fn definition() -> kanto_contracts::providers::wire::ToolDefinition {
    crate::tools::registry::tool(
        TOOL,
        "Start and use your own isolated desktop. A person can take over; input is refused until handback. Coordinates refer to the 1024×768 desktop.",
        serde_json::json!({"type":"object","additionalProperties":false,"properties":{
            "kind":{"enum":["start","view","screenshot","click","type","press"]},
            "x":{"type":"integer","minimum":0,"maximum":1023},
            "y":{"type":"integer","minimum":0,"maximum":767},
            "text":{"type":"string","maxLength":256},
            "key":{"enum":["enter","escape","tab","backspace","delete","left","right","up","down"]}
        },"required":["kind"]}),
    )
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum BotInput {
    Start,
    View,
    Screenshot,
    Click { x: u16, y: u16 },
    Type { text: String },
    Press { key: DesktopKey },
}

pub(crate) async fn call(
    database: &Database,
    handles: &RuntimeHandles,
    data_dir: &Path,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
    args: serde_json::Value,
) -> Result<kanto_contracts::tools::ProjectToolResult> {
    ensure!(
        request.connector_delegation.is_none(),
        "Connector authority cannot use desktops."
    );
    ensure!(
        matches!(
            request.engine(),
            Some(kanto_contracts::bots::EngineConfig::Container { desktop: true, .. })
        ),
        "This turn was not admitted with a desktop grant."
    );
    let owner = request
        .execution_principal()
        .context("Desktop has no owner.")?;
    let bot = request
        .bot_id()
        .context("Only a bot can use its desktop.")?;
    let gate = crate::tools::dispatch::current_effect_authority()
        .context("Desktop has no run authority.")?;
    gate().await?;
    let input: BotInput = serde_json::from_value(args)?;
    let target = Target::Bot(bot.into());
    let actor = Actor::Bot(gate.clone());
    let action = match input {
        BotInput::Start => DesktopAction::Start,
        BotInput::View => DesktopAction::View,
        action => {
            let entry = handles
                .desktops
                .0
                .lock()
                .await
                .get(&(owner.to_owned(), target.clone()))
                .cloned()
                .context("Start the bot desktop before sending input.")?;
            let session_id = entry.id.clone();
            let lease = String::new(); // Bot authority is separate and not a human lease.
            match action {
                BotInput::Click { x, y } => DesktopAction::Click {
                    session_id,
                    lease,
                    x,
                    y,
                },
                BotInput::Type { text } => DesktopAction::Type {
                    session_id,
                    lease,
                    text,
                },
                BotInput::Press { key } => DesktopAction::Press {
                    session_id,
                    lease,
                    key,
                },
                BotInput::Screenshot => DesktopAction::Frame { session_id },
                BotInput::Start | BotInput::View => unreachable!(),
            }
        }
    };
    let reply = interact(
        database,
        handles,
        data_dir,
        owner,
        target,
        request.chat_id,
        actor,
        action,
    )
    .await?;
    let mut result = crate::tools::presentation::ok(serde_json::to_string(&reply.view)?);
    if let Some(image) = reply.jpeg {
        let project = request
            .project_directory_id()
            .context("Select a project before saving a desktop screenshot.")?;
        let bytes = data_encoding::BASE64.decode(image.as_bytes())?;
        let principal = crate::bots::grants::principal_of(database, owner).await?;
        let prepared = crate::attachments::service::stage_bytes(
            database,
            data_dir,
            &handles.blobs,
            &principal,
            kanto_contracts::attachments::UploadStart {
                project_directory_id: project.into(),
                chat_id: Some(request.chat_id),
                name: "desktop.jpg".into(),
                content_type: "image/jpeg".into(),
                size: bytes.len() as u64,
            },
            move || Ok(bytes),
        )
        .await?;
        gate().await?;
        let mut tx = database.write_transaction().await?;
        queries::runs::original_authority::require_current_local_in(&mut tx, run).await?;
        ensure!(
            queries::runs::lifecycle::running_in(&mut tx, run).await?,
            "Bot desktop run stopped."
        );
        let bot = queries::bots::by_id_in(&mut tx, owner, bot)
            .await?
            .context("Bot is unavailable.")?;
        ensure!(desktop_warning(&bot).is_none(), "Bot desktop grant ended.");
        ensure!(
            queries::attachments::chat_output_allowed(&mut tx, owner, request.chat_id, project)
                .await?,
            "The chat no longer has this project."
        );
        crate::attachments::service::insert_prepared_in(&mut tx, owner, &prepared, Some(run))
            .await?;
        tx.commit().await?;
        result.output = format!(
            "Desktop screenshot saved as attachment {}.",
            prepared.attachment.file.id
        );
        result.project_details = Some(
            kanto_contracts::tools::project::ProjectToolDetails::Attachments {
                files: vec![prepared.attachment.file],
            },
        );
    }
    Ok(result)
}

fn desktop_warning(bot: &kanto_contracts::bots::Bot) -> Option<&'static str> {
    match &bot.engine {
        kanto_contracts::bots::EngineConfig::Container { desktop: true, .. } => None,
        kanto_contracts::bots::EngineConfig::VirtualMachine {} => Some(
            "QEMU/KVM desktop support is unavailable on this runtime; no Podman fallback was started.",
        ),
        _ => Some("Enable Desktop for this bot's Podman engine."),
    }
}

async fn verify_target(database: &Database, target: &Key) -> Result<()> {
    if let Target::Bot(id) = &target.1 {
        let bot = queries::bots::by_id(database, &target.0, id)
            .await?
            .context("Bot is unavailable.")?;
        ensure!(desktop_warning(&bot).is_none(), "Bot desktop grant ended.");
    }
    Ok(())
}

async fn wait_for_start_stop(entry: &Entry, lifecycle: &crate::resources::RuntimeLifecycle) {
    tokio::select! {
        _ = entry.stop_start.notified() => {},
        _ = lifecycle.wait_for_stop() => {},
    }
}

async fn run(
    database: &Database,
    lifecycle: &Arc<crate::resources::RuntimeLifecycle>,
    data_dir: &Path,
    key: &Key,
    entry: &Entry,
    image: &str,
    mut rx: mpsc::Receiver<Command>,
    mut video: mpsc::Receiver<Watch>,
) -> Result<()> {
    let mut hash = Sha256::new();
    hash.update(key.0.as_bytes());
    match &key.1 {
        Target::Chat(chat) => {
            hash.update([0]);
            hash.update(chat.to_le_bytes());
        }
        Target::Bot(bot) => {
            hash.update([1]);
            hash.update(bot.as_bytes());
        }
    }
    let name = format!(
        "desktop_{}",
        data_encoding::HEXLOWER.encode(&hash.finalize()[..16])
    );
    let container = Container::new_desktop(data_dir, &name, image)?;
    let home = container.desktop_home().to_path_buf();
    let place = Place {
        granted_roots: vec![home.clone()],
        cwd: home,
    };
    let mut session = tokio::select! {
        biased;
        _ = wait_for_start_stop(entry, lifecycle) => return Ok(()),
        session = async {
            let lock = container.lock(lifecycle).await?;
            container.claim(lifecycle, lock).await
        } => session?,
    };
    let processing = async {
        let cancelled = async { wait_for_start_stop(entry, lifecycle).await; Ok(()) };
        tokio::pin!(cancelled);
        if !container.prepare(&mut session, &place, cancelled.as_mut()).await? {
            return Ok(());
        }
        verify_target(database, key).await?;
        tokio::select! {
            biased;
            _ = wait_for_start_stop(entry, lifecycle) => return Ok(()),
            result = time::timeout(Duration::from_secs(8), container.start_desktop(&session)) => result??,
        }
        {
            let mut state = entry.state.lock().await;
            if state.phase == DesktopState::Stopping {
                return Ok(());
            }
            state.phase = DesktopState::Running;
        }
        let mut idle = Instant::now() + IDLE;
        let mut recheck = time::interval(Duration::from_secs(1));
        loop {
            let (actor, chat, action, response) = tokio::select! {
                biased;
                _ = lifecycle.wait_for_stop() => break,
                _ = time::sleep_until(idle), if entry.viewers.available_permits() == VIEWERS => break,
                Some((caller, chat, reply)) = video.recv() => {
                    if !reply.is_closed() {
                        let result = async {
                            authorize(&caller, chat, &key.1).await?;
                            verify_target(database, key).await?;
                            container.desktop_recording(&session)
                        }.await;
                        let _ = reply.send(result);
                    }
                    continue;
                },
                _ = recheck.tick() => {
                    verify_target(database, key).await?;
                    if entry.viewers.available_permits() < VIEWERS { idle = Instant::now() + IDLE; }
                    continue;
                },
                command = rx.recv() => match command { Some(command) => command, None => break },
            };
            if response.is_closed() { continue; }
            let stop = matches!(action, DesktopAction::Stop { .. });
            let bot = actor.person().is_none();
            let result = async {
                actor.verify(chat, &key.1).await?;
                verify_target(database, key).await?;
                ensure!(!lifecycle.is_stopping(), "Desktop is stopping.");
                let mut state = entry.state.lock().await;
                let jpeg = match action {
                    DesktopAction::Take { .. } => {
                        let actor = actor.person().context("Only a person can take desktop input.")?;
                        ensure!(!state.holder.as_ref().is_some_and(|h| h.until > Instant::now()
                            && !h.caller.same_origin(actor)), "Another client holds desktop input.");
                        if let Some(holder) = state.holder.as_mut().filter(|h| h.until > Instant::now()) {
                            holder.until = Instant::now() + LEASE;
                        } else {
                            state.holder = Some(Holder { caller: actor.clone(),
                                lease: uuid::Uuid::new_v4().simple().to_string(), until: Instant::now() + LEASE });
                        }
                        None
                    }
                    DesktopAction::Release { lease, .. } => {
                        ensure!(actor.person().is_some(), "Only a person can give desktop input back.");
                        state.require_lease(&actor, &lease)?;
                        state.holder = None;
                        None
                    }
                    DesktopAction::Frame { .. } => {
                        drop(state);
                        let bytes = container.desktop_frame(&session).await?;
                        state = entry.state.lock().await;
                        Some(data_encoding::BASE64.encode(&bytes))
                    }
                    DesktopAction::Click { lease, x, y, .. } => {
                        state.require_lease(&actor, &lease)?;
                        ensure!(x < 1024 && y < 768, "Desktop position is outside the display.");
                        let _busy = AgentBusy::begin(entry, bot);
                        drop(state);
                        container.desktop_input(&session, &["click", &x.to_string(), &y.to_string()]).await?;
                        state = entry.state.lock().await;
                        if let Some(h) = state.holder.as_mut().filter(|_| !bot) { h.until = Instant::now() + LEASE; }
                        None
                    }
                    DesktopAction::Type { lease, text, .. } => {
                        state.require_lease(&actor, &lease)?;
                        ensure!(!text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control), "Desktop text is invalid.");
                        let _busy = AgentBusy::begin(entry, bot);
                        drop(state);
                        container.desktop_input(&session, &["type", &text]).await?;
                        state = entry.state.lock().await;
                        if let Some(h) = state.holder.as_mut().filter(|_| !bot) { h.until = Instant::now() + LEASE; }
                        None
                    }
                    DesktopAction::Press { lease, key, .. } => {
                        state.require_lease(&actor, &lease)?;
                        let key = match key {
                            DesktopKey::Enter => "Return",
                            DesktopKey::Escape => "Escape",
                            DesktopKey::Tab => "Tab",
                            DesktopKey::Backspace => "BackSpace",
                            DesktopKey::Delete => "Delete",
                            DesktopKey::Left => "Left",
                            DesktopKey::Right => "Right",
                            DesktopKey::Up => "Up",
                            DesktopKey::Down => "Down",
                        };
                        let _busy = AgentBusy::begin(entry, bot);
                        drop(state);
                        container.desktop_input(&session, &["key", key]).await?;
                        state = entry.state.lock().await;
                        if let Some(h) = state.holder.as_mut().filter(|_| !bot) { h.until = Instant::now() + LEASE; }
                        None
                    }
                    DesktopAction::Stop { .. } => {
                        ensure!(actor.person().is_some(), "Only a person can stop a desktop.");
                        state.phase = DesktopState::Stopping;
                        state.holder = None;
                        None
                    }
                    DesktopAction::Start | DesktopAction::View => unreachable!("handled before dispatch"),
                };
                Ok(DesktopReply { view: state.view(&actor, entry), jpeg })
            }.await;
            let succeeded = result.is_ok();
            let _ = response.send(result);
            if succeeded {
                if stop { break; }
                idle = Instant::now() + IDLE;
            }
        }
        Ok(())
    }.await;
    // Stop the namespace even after input, startup or transport failure.
    ensure!(
        !session.managed() || session.settle().await,
        "Could not confirm the desktop stopped."
    );
    processing
}

#[cfg(test)]
mod smoke;

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Entry {
        let (commands, _) = mpsc::channel(1);
        let (watches, _) = mpsc::channel(1);
        Entry {
            id: "desktop".into(),
            state: Mutex::new(State {
                phase: DesktopState::Running,
                holder: None,
            }),
            commands,
            watches,
            stop_start: Notify::new(),
            viewers: Arc::new(Semaphore::new(VIEWERS)),
            agent_busy: Default::default(),
        }
    }

    #[tokio::test]
    async fn stop_during_start_publishes_stopping_and_wakes_a_late_worker() {
        let entry = entry();
        {
            let mut state = entry.state.lock().await;
            assert!(!state.stop_during_start(&entry));
            state.phase = DesktopState::Starting;
            assert!(state.stop_during_start(&entry));
            assert_eq!(state.phase, DesktopState::Stopping);
            assert!(state.stop_during_start(&entry));
        }

        time::timeout(Duration::from_secs(1), entry.stop_start.notified())
            .await
            .expect("startup stop must not be lost before the worker observes it");
    }

    #[tokio::test]
    async fn bot_busy_only_covers_bot_actions_and_clears_on_drop() {
        let entry = entry();
        let actor = Actor::Bot(Arc::new(|| Box::pin(async { Ok(()) })));
        assert!(AgentBusy::begin(&entry, false).is_none());
        assert!(!entry.state.lock().await.view(&actor, &entry).agent_busy);
        let action = AgentBusy::begin(&entry, true);
        let view = entry.state.lock().await.view(&actor, &entry);
        assert!(view.agent_busy);
        assert!(view.lease.is_none());
        drop(action);
        assert!(!entry.state.lock().await.view(&actor, &entry).agent_busy);
    }

    #[tokio::test]
    async fn held_input_blocks_the_bot_until_the_persons_lease_expires() {
        use crate::storage::db::test_support::{self, Fixture};

        let fixture = Fixture::sqlite().await;
        let caller = test_support::owner_caller(&fixture.database, &fixture.root).await;
        let person = Actor::Person(caller.clone());
        let bot = Actor::Bot(Arc::new(|| Box::pin(async { Ok(()) })));
        let entry = entry();
        let mut state = entry.state.lock().await;
        state.holder = Some(Holder {
            caller,
            lease: "desktop-lease".into(),
            until: Instant::now() + LEASE,
        });

        assert!(state.require_lease(&person, "desktop-lease").is_ok());
        assert!(state.require_lease(&bot, "").is_err());
        let observed = state.view(&bot, &entry);
        assert!(observed.human_holding);
        assert!(observed.lease.is_none());

        state.holder.as_mut().unwrap().until = Instant::now();
        assert!(state.require_lease(&person, "desktop-lease").is_err());
        assert!(!state.view(&person, &entry).human_holding);
        assert!(state.require_lease(&bot, "").is_ok());
    }

    #[test]
    fn bot_call_has_no_way_to_take_or_release_a_persons_lease() {
        for command in [
            r#"{"kind":"take"}"#,
            r#"{"kind":"release","lease":"x"}"#,
            r#"{"kind":"click","x":11,"y":15,"session_id":"somebody-else"}"#,
        ] {
            assert!(serde_json::from_str::<BotInput>(command).is_err());
        }
    }
}
