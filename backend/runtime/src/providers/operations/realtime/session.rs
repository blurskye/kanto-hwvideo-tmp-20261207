//! Runtime-owned voice sockets and temporary audio; runs own tool execution.
use super::{configuration, decode, last_answer, response, Event};
use crate::{
    configuration::{
        media_settings::{audio_upload_allowed, require_audio_upload},
        network::{CapturedHttpClient, HttpDispatchEffect, HttpDispatchGuard},
    },
    credentials::CredentialCustody,
    identity::caller::AuthenticatedCaller,
    providers::{
        inference::{
            attempt::{AttemptCancelled, AttemptControl},
            client, network, session as transport,
        },
        operations::media::dispatch::Reservation,
    },
    resources::{OwnedWork, RuntimeResources},
    runs::{context::AdmittedRunRequest, execution::dispatch},
    storage::db::Database,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use kanto_contracts::{conversations::calls::*, providers::wire::*};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest,
    protocol::{Message, WebSocketConfig},
};

const MAX_PCM: usize = 64 * 1024 * 1024;
const CAPACITY: usize = 8;
// Retention is bounded even for calls that never upload PCM. Evicted actors
// keep their separate slot until socket close or an admitted drain completes.
pub(crate) const MAX_RETAINED: usize = 16;
pub(crate) const MAX_ACTORS: usize = 32;
#[derive(Default)]
struct Registry {
    entries: HashMap<String, Arc<Session>>,
    actors: usize,
}
const RETAIN: Duration = Duration::from_secs(30 * 60);
#[derive(Default)]
pub struct Sessions(
    Arc<Mutex<Registry>>,
    #[cfg(test)] Mutex<Option<String>>,
    #[cfg(test)] Mutex<Option<Arc<SendGate>>>,
    #[cfg(test)] Mutex<Option<Arc<SendGate>>>,
);
/// Turn numbers keep delayed presses and releases from interrupting newer input.
#[derive(Default)]
pub(crate) struct PressState {
    held: u32,
    closed: u32,
}
impl PressState {
    /// Returns whether the interrupt took effect. A delayed interrupt for an older press never
    /// replaces the newest hold.
    pub(crate) fn interrupt(&mut self, turn: u32) -> bool {
        if turn <= self.closed || turn < self.held {
            return false;
        }
        self.held = turn;
        true
    }
    /// Closes a press that was released without admission, admitted, or discarded. Returns
    /// whether it cleared a hold.
    pub(crate) fn close(&mut self, turn: u32) -> bool {
        self.closed = self.closed.max(turn);
        if self.held != 0 && self.held <= turn {
            self.held = 0;
            return true;
        }
        false
    }
    /// The call ended: every press is closed, so no late interrupt can hold output again.
    pub(crate) fn close_all(&mut self) -> bool {
        let cleared = self.held != 0;
        self.closed = u32::MAX;
        self.held = 0;
        cleared
    }
    pub(crate) fn held(&self) -> bool {
        self.held != 0
    }
}
/// Not Debug/serde: this retains original caller authority, never frontend credentials.
pub(crate) struct Session {
    pub(crate) caller: AuthenticatedCaller,
    pub(crate) view: Mutex<CallView>,
    pub(crate) intent: StartCall,
    pub(crate) turns: Mutex<HashMap<u32, Arc<[u8]>>>,
    pub(crate) admission: Arc<tokio::sync::Mutex<()>>,
    commands: mpsc::Sender<Command>,
    output: Mutex<Option<mpsc::Sender<CallStreamEvent>>>,
    #[cfg(test)]
    endpoint: Option<String>,
    #[cfg(test)]
    pub(crate) before_generation_send: Mutex<Option<Arc<SendGate>>>,
    opened: Instant,
    live: AtomicBool,
    /// Keeps Hang Up and the first accounted ASR send from passing each other.
    first_append: tokio::sync::Mutex<()>,
    end_saved: tokio::sync::Mutex<bool>,
    retired: AtomicBool,
    press: Mutex<PressState>,
    interrupt_epoch: AtomicU64,
    interrupted: Notify,
    ended: Notify,
}
struct Registration {
    entries: std::sync::Weak<Mutex<Registry>>,
    id: String,
}
impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(entries) = self.entries.upgrade() {
            let mut registry = entries.lock().unwrap_or_else(|poison| poison.into_inner());
            registry.entries.remove(&self.id);
            registry.actors -= 1;
        }
    }
}
struct Connection {
    socket: transport::Socket,
    network: CapturedHttpClient,
}
#[cfg(test)]
#[derive(Default)]
pub(crate) struct SendGate {
    pub(crate) ready: Notify,
    pub(crate) release: Notify,
}
struct Exchange {
    frame: Arc<Value>,
    network: CapturedHttpClient,
    guard: Arc<dyn HttpDispatchGuard>,
    control: Arc<AttemptControl>,
    tx: mpsc::Sender<ChatStreamEvent>,
}
pub(super) struct Transcribe {
    pcm: Arc<[u8]>,
    run: String,
    request: AdmittedRunRequest,
    reservation: Arc<Reservation>,
    // Keeps the original physical run claim until the actor is done.
    _physical_owner: Box<dyn Send + Sync>,
    pub guard: Arc<dyn HttpDispatchGuard>,
    pub reply: oneshot::Sender<anyhow::Result<(String, Value)>>,
}
enum Command {
    Respond(Exchange, oneshot::Sender<anyhow::Result<()>>),
    Transcribe(Transcribe),
}
/// The actor stopped before it could start the queued command.
#[derive(Debug)]
pub(super) struct MediaEnded;
impl std::fmt::Display for MediaEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Media ended before generation.")
    }
}
impl std::error::Error for MediaEnded {}

/// Consent was refused before response.create was attempted.
#[derive(Debug)]
pub(crate) struct AudioUploadRefused(anyhow::Error);
impl std::fmt::Display for AudioUploadRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}
impl std::error::Error for AudioUploadRefused {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

#[derive(Debug)]
pub(super) struct TranscriptionBudgetRefused(pub(super) anyhow::Error);
impl std::fmt::Display for TranscriptionBudgetRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}
impl std::error::Error for TranscriptionBudgetRefused {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

impl Sessions {
    #[cfg(test)]
    pub(crate) fn before_call_start(&self, gate: Arc<SendGate>) {
        *self.3.lock().unwrap() = Some(gate);
    }
    #[cfg(test)]
    pub(crate) async fn pause_call_start(&self) {
        let gate = self.3.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.ready.notify_one();
            gate.release.notified().await;
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_endpoint(&self) -> Option<String> {
        self.1.lock().unwrap().clone()
    }
    #[cfg(test)]
    pub(crate) fn before_text_dial(&self, gate: Arc<SendGate>) {
        *self.2.lock().unwrap() = Some(gate);
    }
    #[cfg(test)]
    pub(crate) fn test_endpoint(&self, endpoint: String) {
        let url = url::Url::parse(&endpoint).unwrap();
        assert_eq!(url.scheme(), "ws");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        *self.1.lock().unwrap() = Some(endpoint);
    }
    pub(crate) fn retained(
        &self,
        id: &str,
        principal: &str,
    ) -> anyhow::Result<Option<Arc<Session>>> {
        let entries = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Realtime registry unavailable."))?;
        Ok(entries
            .entries
            .get(id)
            .filter(|s| s.caller.principal().user_id() == principal)
            .cloned())
    }
    fn live_response_input(
        &self,
        id: &str,
        principal: &str,
        request: &ChatRequest,
    ) -> anyhow::Result<Option<(Arc<Session>, HashMap<u32, Arc<[u8]>>)>> {
        let registry = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Realtime registry unavailable."))?;
        let Some(session) = registry.entries.get(id).filter(|session| {
            session.caller.principal().user_id() == principal && session.is_live()
        }) else {
            return Ok(None);
        };
        // Keep the referenced PCM before any authority wait can let retirement clear it.
        let turns = session
            .turns
            .lock()
            .map_err(|_| anyhow::anyhow!("Voice PCM custody unavailable."))?;
        let mut input = HashMap::new();
        for part in request
            .messages
            .iter()
            .flat_map(|message| &message.content_parts)
        {
            if let ChatContentPart::VoiceInput { call_id, turn, .. } = part {
                if call_id == id {
                    if let Some(pcm) = turns.get(turn) {
                        input.insert(*turn, pcm.clone());
                    }
                }
            }
        }
        Ok(Some((session.clone(), input)))
    }
    pub(crate) fn get(&self, id: &str, principal: &str) -> anyhow::Result<Arc<Session>> {
        self.retained(id, principal)?
            .ok_or_else(|| anyhow::anyhow!("The voice recording isn't available anymore."))
    }
    #[cfg(test)]
    pub(crate) fn fixture_counts(&self) -> (usize, usize) {
        let registry = self.0.lock().unwrap();
        (registry.entries.len(), registry.actors)
    }
    #[cfg(test)]
    pub(crate) fn expire_media(&self, id: &str) {
        if let Some(session) = self.0.lock().unwrap().entries.remove(id) {
            assert!(!session.is_live());
            session.retire();
        }
    }
    pub(crate) async fn open(
        &self,
        resources: &RuntimeResources,
        caller: AuthenticatedCaller,
        view: CallView,
        intent: StartCall,
    ) -> anyhow::Result<Arc<Session>> {
        caller.verify().await?;
        let (commands, mut rx) = mpsc::channel(2);
        let session = Arc::new(Session {
            caller,
            view: Mutex::new(view.clone()),
            intent,
            turns: Mutex::new(HashMap::new()),
            admission: Arc::new(tokio::sync::Mutex::new(())),
            commands,
            output: Mutex::new(None),
            #[cfg(test)]
            endpoint: self.1.lock().unwrap().clone(),
            #[cfg(test)]
            before_generation_send: Mutex::new(None),
            opened: Instant::now(),
            live: AtomicBool::new(true),
            first_append: tokio::sync::Mutex::new(()),
            end_saved: tokio::sync::Mutex::new(false),
            retired: AtomicBool::new(false),
            press: Mutex::new(PressState::default()),
            interrupt_epoch: AtomicU64::new(0),
            interrupted: Notify::new(),
            ended: Notify::new(),
        });
        {
            let mut registry = self
                .0
                .lock()
                .map_err(|_| anyhow::anyhow!("Realtime registry unavailable."))?;
            anyhow::ensure!(
                registry.entries.values().filter(|s| s.is_live()).count() < CAPACITY
                    && !registry.entries.contains_key(&view.id),
                "Realtime session capacity is full."
            );
            if registry.entries.len() >= MAX_RETAINED {
                let oldest = registry
                    .entries
                    .iter()
                    .filter(|(_, session)| !session.is_live())
                    .min_by_key(|(_, session)| session.opened)
                    .map(|(id, _)| id.clone());
                if let Some(id) = oldest {
                    if let Some(ended) = registry.entries.remove(&id) {
                        ended.retire();
                    }
                }
            }
            anyhow::ensure!(registry.entries.len()<MAX_RETAINED && registry.actors<MAX_ACTORS,"Realtime media owner capacity is full; ended responses are still draining. No socket was opened.");
            registry.entries.insert(view.id.clone(), session.clone());
            registry.actors += 1;
        }
        let (ready, opened) = oneshot::channel();
        let owned = session.clone();
        let entries = Arc::downgrade(&self.0);
        let registration = Registration {
            entries: entries.clone(),
            id: view.id.clone(),
        };
        let lifecycle = resources.handles.lifecycle.clone();
        let spawned=resources.handles.lifecycle.spawn(OwnedWork::RealtimeSession,None,async move {
            let _registration=registration;
            let mut socket=match connect_media(&owned).await {
                Ok(socket)=>{let _=ready.send(Ok(()));Some(socket)},
                Err(error)=>{let _=ready.send(Err(error));None}
            };
            if socket.is_none(){let _=owned.finish(CallEndReason::TransportUnknown).await;}
            let started=Instant::now();
            let mut last=Instant::now();
            let mut ended_at=None;
            loop {
                if lifecycle.is_stopping(){
                    if owned.finish(CallEndReason::RuntimeRestarted).await.is_ok(){break;}
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
                if !owned.is_live() {
                    if let Some(mut old)=socket.take(){let _=tokio::time::timeout(Duration::from_secs(2),old.socket.close(None)).await;}
                    if let Err(error)=owned.finish(CallEndReason::ProviderClosed).await {
                        tracing::warn!(%error,"Could not save call end; retrying.");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                    let at=ended_at.get_or_insert_with(Instant::now);
                    if owned.retired.load(Ordering::SeqCst) || at.elapsed()>=RETAIN { break; }
                } else if started.elapsed()>=Duration::from_secs(3600) || last.elapsed()>=Duration::from_secs(300) {
                    let reason=if started.elapsed()>=Duration::from_secs(3600){CallEndReason::Expired}else{CallEndReason::Idle};
                    let _=owned.finish(reason).await;continue;
                }
                tokio::select! { biased;
                    _=owned.ended.notified()=>{},
                    command=rx.recv()=>match command {
                        Some(Command::Respond(exchange,reply))=>{
                            last=Instant::now();
                            let result=async {
                                if !owned.is_live(){return Err(MediaEnded.into());}
                                let connection=socket.as_mut().ok_or_else(||anyhow::anyhow!("Realtime media socket is unavailable; no generation was replayed."))?;
                                run_exchange(
                                    Some(&owned),
                                    &owned.caller.resources().store.database,
                                    owned.caller.principal().user_id(),
                                    &view,
                                    connection,
                                    &exchange,
                                )
                                .await
                            }.await;
                            if result.as_ref().is_err_and(|error|!error.is::<AttemptCancelled>() && !error.is::<MediaEnded>()) && owned.is_live(){let _=owned.finish(CallEndReason::TransportUnknown).await;}
                            let _=reply.send(result);
                        }
                        Some(Command::Transcribe(exchange))=>{
                            last=Instant::now();
                            let mut result=match socket.as_mut(){Some(socket)=>transcribe(&owned,socket,&exchange).await,None=>Err(MediaEnded.into())};
                            if result.is_err() && !owned.is_live() && !exchange.reservation.dispatch_started().await {
                                result = Err(MediaEnded.into());
                            }
                            if result.as_ref().is_err_and(|error| {
                                !error.is::<MediaEnded>() && !error.is::<TranscriptionBudgetRefused>()
                            }) {
                                let _=owned.finish(CallEndReason::TransportUnknown).await;
                            }
                            let _=exchange.reply.send(result);
                        }
                        None=>break,
                    },
                    idle=async {
                        match socket.as_mut(){Some(socket)=>socket.socket.next().await,None=>std::future::pending().await}
                    }=>{
                        match idle {
                            None | Some(Err(_)) | Some(Ok(Message::Close(_)))=>{let _=owned.finish(CallEndReason::ProviderClosed).await;socket=None;},
                            Some(Ok(Message::Text(text)))=>{
                                match decode(text.as_bytes(),&view.model){
                                    Ok(Event::Other | Event::Ready)=>{},
                                    _=>{let _=owned.finish(CallEndReason::TransportUnknown).await;socket=None;},
                                }
                            },_=>{},
                        }
                    },
                    _=tokio::time::sleep(Duration::from_secs(1))=>{
                        if owned.is_live() && owned.caller.verify().await.is_err(){let _=owned.finish(CallEndReason::AuthorityRevoked).await;}
                        if let Some(connection)=socket.as_ref(){
                            if owned.is_live() && current_origin(&connection.network,&owned.caller).await.is_err(){let _=owned.finish(CallEndReason::AuthorityRevoked).await;}
                        }
                    }
                }
            }
            rx.close();
            while let Some(command) = rx.recv().await {
                match command {
                    Command::Respond(_, reply) => {
                        let _ = reply.send(Err(MediaEnded.into()));
                    }
                    Command::Transcribe(exchange) => {
                        let _ = exchange.reply.send(Err(MediaEnded.into()));
                    }
                }
            }
            if let Some(mut socket)=socket{let _=tokio::time::timeout(Duration::from_secs(1),socket.socket.close(None)).await;}
        });
        anyhow::ensure!(spawned.is_some(), "Runtime stopped before realtime open.");
        opened
            .await
            .map_err(|_| anyhow::anyhow!("Realtime opening was interrupted."))??;
        Ok(session)
    }
    pub(crate) fn add_pcm(
        &self,
        session: &Arc<Session>,
        turn: u32,
        pcm: Arc<[u8]>,
    ) -> anyhow::Result<()> {
        let entries = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Realtime registry unavailable."))?;
        anyhow::ensure!(
            entries
                .entries
                .get(&session.snapshot()?.id)
                .is_some_and(|retained| Arc::ptr_eq(retained, session)),
            "Call media was retired; voice input was not admitted."
        );
        let total: usize = entries
            .entries
            .values()
            .map(|s| {
                s.turns
                    .lock()
                    .map(|t| t.values().map(|p| p.len()).sum::<usize>())
                    .unwrap_or(MAX_PCM)
            })
            .sum();
        let mut turns = session
            .turns
            .lock()
            .map_err(|_| anyhow::anyhow!("Voice PCM custody unavailable."))?;
        if let Some(old) = turns.get(&turn) {
            anyhow::ensure!(
                old.as_ref() == pcm.as_ref(),
                "Turn number already belongs to different voice input."
            );
            return Ok(());
        }
        anyhow::ensure!(
            total.saturating_add(pcm.len()) <= MAX_PCM,
            "Voice PCM retention is full; audio was not admitted."
        );
        turns.insert(turn, pcm);
        Ok(())
    }
}
impl Session {
    pub(crate) fn is_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }
    fn retire(&self) {
        debug_assert!(!self.is_live());
        self.retired.store(true, Ordering::SeqCst);
        self.turns
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
        self.ended.notify_one();
    }
    pub(crate) fn snapshot(&self) -> anyhow::Result<CallView> {
        Ok(self
            .view
            .lock()
            .map_err(|_| anyhow::anyhow!("Call view unavailable."))?
            .clone())
    }
    /// Makes a stopped session show the row that was settled for it.
    pub(crate) fn settle(&self, view: CallView) {
        *self
            .view
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = view;
    }
    pub(crate) async fn authorize(&self, caller: &AuthenticatedCaller) -> anyhow::Result<()> {
        anyhow::ensure!(
            caller.runtime_matches(self.caller.resources()),
            "Call belongs to another runtime."
        );
        caller.verify().await?;
        self.caller.verify().await?;
        anyhow::ensure!(
            caller.same_origin(&self.caller),
            "This call belongs to its starting session or device."
        );
        Ok(())
    }
    pub(crate) fn subscribe(&self) -> anyhow::Result<mpsc::Receiver<CallStreamEvent>> {
        let mut output = self
            .output
            .lock()
            .map_err(|_| anyhow::anyhow!("Call subscription unavailable."))?;
        anyhow::ensure!(
            output.as_ref().is_none_or(|sender| sender.is_closed()),
            "The starting device already subscribed to this call."
        );
        let (sender, receiver) = mpsc::channel(64);
        let _ = sender.try_send(CallStreamEvent::State {
            view: self.snapshot()?,
        });
        *output = Some(sender);
        Ok(receiver)
    }
    fn emit(&self, event: CallStreamEvent) -> anyhow::Result<()> {
        let mut output = self
            .output
            .lock()
            .map_err(|_| anyhow::anyhow!("Call stream unavailable."))?;
        if output.as_ref().is_some_and(|sender| sender.is_closed()) {
            *output = None;
        }
        if let Some(sender) = output.as_ref() {
            sender
                .try_send(event)
                .map_err(|_| anyhow::anyhow!("Call audio consumer exceeded its bounded queue."))?;
        }
        Ok(())
    }
    /// Holds output for a press unless its turn is already closed.
    pub(crate) fn interrupt(&self, turn: u32) {
        let mut fence = self.press.lock().unwrap();
        if !fence.interrupt(turn) {
            return;
        }
        self.interrupt_epoch.fetch_add(1, Ordering::SeqCst);
        self.interrupted.notify_one();
    }
    /// Closes the press for this turn, clearing only its own hold or an older one.
    pub(crate) fn release(&self, turn: u32) {
        self.press.lock().unwrap().close(turn);
    }
    /// The call ended: no press holds output any more.
    pub(crate) fn close_all(&self) {
        self.press.lock().unwrap().close_all();
    }
    fn holding(&self) -> bool {
        self.press.lock().unwrap().held()
    }
    pub(crate) fn pcm_optional(&self, turn: u32) -> anyhow::Result<Option<Arc<[u8]>>> {
        Ok(self
            .turns
            .lock()
            .map_err(|_| anyhow::anyhow!("Voice PCM custody unavailable."))?
            .get(&turn)
            .cloned())
    }
    pub(crate) fn pcm(&self, turn: u32) -> anyhow::Result<Arc<[u8]>> {
        self.pcm_optional(turn)?.ok_or_else(||anyhow::anyhow!("Original voice input is unavailable; no replay or model substitution was attempted."))
    }
    pub(crate) async fn finish(&self, reason: CallEndReason) -> anyhow::Result<()> {
        let mut saved = self.end_saved.lock().await;
        if *saved {
            return Ok(());
        }
        let first = {
            let _append = self.first_append.lock().await;
            self.live.swap(false, Ordering::SeqCst)
        };
        let view = if first {
            let mut v = self
                .view
                .lock()
                .map_err(|_| anyhow::anyhow!("Call state unavailable."))?;
            v.state = if reason == CallEndReason::TransportUnknown {
                CallState::Unknown
            } else {
                CallState::Ended
            };
            v.end_reason = Some(reason);
            v.clone()
        } else {
            self.view
                .lock()
                .map_err(|_| anyhow::anyhow!("Call state unavailable."))?
                .clone()
        };
        self.ended.notify_one();
        crate::storage::db::queries::conversations::calls::end(
            &self.caller.resources().store.database,
            &view,
        )
        .await?;
        *saved = true;
        let _ = self.emit(CallStreamEvent::Ended {
            reason: view.end_reason.unwrap_or(reason),
        });
        self.ended.notify_one();
        // Hang-up ends capture/playback, not the already admitted model
        // turn. Drain that response with audio suppressed so its completed
        // native tool intent and workers survive; subsequent turns dial
        // short-lived text-only sockets on the same route.
        Ok(())
    }
}

/// Rechecks identity on an already guarded transport. A caller is not an effect owner:
/// session/run guards authorize transport probes and generations at their existing sites.
async fn current_origin(
    network: &CapturedHttpClient,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    network::dispatch(network).await?;
    caller.verify().await?;
    // Verification may wait for authority metadata; never use the earlier egress proof afterward.
    network::dispatch(network).await?;
    Ok(())
}

/// A captured egress dialer shared with Responses' TLS and dispatch machinery.
/// No browser credentials, alternate endpoint, provider/account fallback or retry.
async fn connect_media(session: &Session) -> anyhow::Result<Connection> {
    let caller = &session.caller;
    let resources = caller.resources();
    let view = session.snapshot()?;
    let network = network::capture(
        &resources.store.database,
        &resources.credentials,
        &resources.handles.provider_operations,
        caller.principal().user_id(),
        &view.provider_id,
        Some(&view.account_id),
    )
    .await?;
    #[cfg(not(test))]
    let endpoint = None;
    #[cfg(test)]
    let endpoint = session.endpoint.as_deref();
    connect_for(
        &view,
        network,
        &resources.store.database,
        &resources.credentials,
        &resources.handles.provider_operations,
        session,
        Some(session),
        endpoint,
    )
    .await
}

async fn connect_for(
    view: &CallView,
    network: CapturedHttpClient,
    database: &Database,
    custody: &CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    guard: &dyn HttpDispatchGuard,
    media: Option<&Session>,
    _endpoint: Option<&str>,
) -> anyhow::Result<Connection> {
    guard.authorize_effect(HttpDispatchEffect::Current).await?;
    let request = ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_text_only: true,
        realtime_call: Some(view.id.clone()),
        provider_id: view.provider_id.clone(),
        model_id: view.model.clone(),
        account_id: Some(view.account_id.clone()),
        api_key: String::new(),
        messages: vec![],
        thinking_variant: None,
        speed_variant: None,
        tools: vec![],
        tool_choice: Default::default(),
    };
    let operation_lock = operation.lock().await;
    let credential_lock = custody.try_lock_account(&view.account_id)?;
    guard.authorize_effect(HttpDispatchEffect::Current).await?;
    let key = client::api_key_for_request(database, custody, &request).await?;
    #[cfg(not(test))]
    let mut url = url::Url::parse("wss://api.openai.com/v1/realtime")?;
    #[cfg(test)]
    let mut url = url::Url::parse(_endpoint.unwrap_or("wss://api.openai.com/v1/realtime"))?;
    url.query_pairs_mut().append_pair("model", &view.model);
    let mut req = url.as_str().into_client_request()?;
    req.headers_mut()
        .insert("authorization", format!("Bearer {key}").parse()?);
    network.apply_user_agent_headers(req.headers_mut());
    drop(credential_lock);
    drop(operation_lock);
    transport::websocket_dispatch(&network, guard, HttpDispatchEffect::TransportProbe).await?;
    if let Some(media) = media {
        current_origin(&network, &media.caller).await?;
    }
    guard.authorize_effect(HttpDispatchEffect::Current).await?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(16 * 1024 * 1024))
        .max_frame_size(Some(16 * 1024 * 1024));
    let (mut socket, _) = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::connect_async_tls_with_config(
            req,
            Some(config),
            true,
            Some(transport::tls_connector()?),
        ),
    )
    .await?
    .map_err(|_| anyhow::anyhow!("Realtime connection failed; no model response was sent."))?;
    transport::websocket_dispatch(&network, guard, HttpDispatchEffect::Current).await?;
    if let Some(media) = media {
        current_origin(&network, &media.caller).await?;
    }
    // Preserve the final read-only guard after every caller and egress wait.
    // Configuration is not a model Generation, and never claims one.
    guard.authorize_effect(HttpDispatchEffect::Current).await?;
    let transcription = media.and(view.transcription_model.as_deref());
    tokio::time::timeout(
        Duration::from_secs(10),
        socket.send(Message::Text(
            configuration(&view.model, &view.voice, transcription)?
                .to_string()
                .into(),
        )),
    )
    .await??;
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(message) = socket.next().await {
            if let Message::Text(text) = message? {
                if matches!(decode(text.as_bytes(), &view.model)?, Event::Ready) {
                    return Ok(());
                }
            }
        }
        anyhow::bail!("Realtime session closed before configuration.")
    })
    .await??;
    Ok(Connection { socket, network })
}

fn exact_binding(request: &ChatRequest, view: &CallView) -> anyhow::Result<()> {
    anyhow::ensure!(
        request.provider_id == view.provider_id
            && request.account_id.as_deref() == Some(view.account_id.as_str())
            && request.model_id == view.model,
        "Realtime exact account/model binding changed."
    );
    Ok(())
}

pub(crate) async fn stream(
    sessions: &Sessions,
    database: &Database,
    custody: &CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    request: &ChatRequest,
    principal: &str,
    network: CapturedHttpClient,
    guard: Arc<dyn HttpDispatchGuard>,
    control: Arc<AttemptControl>,
    tx: mpsc::Sender<ChatStreamEvent>,
) -> anyhow::Result<()> {
    let id = request
        .realtime_call
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Realtime must be started from an admitted call."))?;
    let mut unsent_frame = None;
    let live_input = if request.realtime_text_only {
        None
    } else {
        sessions.live_response_input(id, principal, request)?
    };
    if let Some((session, input)) = live_input {
        session.caller.verify().await?;
        let view = session.snapshot()?;
        exact_binding(request, &view)?;
        let frame = Arc::new(response(request, true, |call, turn| {
            anyhow::ensure!(call == id, "Voice input belongs to another call.");
            Ok(input.get(&turn).cloned())
        })?);
        drop(input);
        let (reply, result) = oneshot::channel();
        let exchange = Exchange {
            frame: frame.clone(),
            network: network.clone(),
            guard: guard.clone(),
            control: control.clone(),
            tx: tx.clone(),
        };
        let sent = tokio::select! {
            biased;
            _ = control.cancelled() => return Err(AttemptCancelled.into()),
            sent = session.commands.send(Command::Respond(exchange, reply)) => sent,
        };
        if sent.is_ok() {
            match result
                .await
                .map_err(|_| anyhow::anyhow!("Lost the connection before the reply."))?
            {
                Err(error) if error.is::<MediaEnded>() => {}
                result => return result,
            }
        }
        // The command never started. Keep its validated input even if the
        // retired call has already dropped the original audio.
        unsent_frame = Some(frame);
    }
    text_dial(
        sessions,
        database,
        custody,
        operation,
        request,
        principal,
        network,
        guard,
        control,
        tx,
        unsent_frame,
    )
    .await
}

async fn text_dial(
    sessions: &Sessions,
    database: &Database,
    custody: &CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    request: &ChatRequest,
    principal: &str,
    network: CapturedHttpClient,
    guard: Arc<dyn HttpDispatchGuard>,
    control: Arc<AttemptControl>,
    tx: mpsc::Sender<ChatStreamEvent>,
    unsent_frame: Option<Arc<Value>>,
) -> anyhow::Result<()> {
    let id = request
        .realtime_call
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Admitted realtime call binding is missing."))?;
    let view =
        crate::storage::db::queries::conversations::calls::binding(database, principal, id).await?;
    exact_binding(request, &view)?;
    let frame = match unsent_frame {
        Some(frame) => frame,
        None => {
            let mut retained = sessions.retained(id, principal)?;
            let after_answer = last_answer(&request.messages).map_or(0, |index| index + 1);
            if retained.is_some()
                && request.messages[after_answer..].iter().any(|message| {
                    message.content_parts.iter().any(|part| {
                        matches!(part, ChatContentPart::VoiceInput { call_id, .. } if call_id == id)
                    })
                })
                && !audio_upload_allowed(database, principal).await?
            {
                retained = None;
            }
            Arc::new(response(request, false, |call, turn| {
                anyhow::ensure!(call == id, "Voice input belongs to another call.");
                retained
                    .as_ref()
                    .map_or(Ok(None), |session| session.pcm_optional(turn))
            })?)
        }
    };
    // Missing unanswered PCM fails above, before any credential, dial or claim.
    #[cfg(test)]
    {
        let gate = sessions.2.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.ready.notify_one();
            gate.release.notified().await;
        }
    }
    control.ensure_active()?;
    guard.authorize_effect(HttpDispatchEffect::Current).await?;
    #[cfg(not(test))]
    let endpoint = None::<String>;
    #[cfg(test)]
    let endpoint = sessions
        .1
        .lock()
        .map_err(|_| anyhow::anyhow!("Realtime fixture endpoint unavailable."))?
        .clone();
    let mut connection = connect_for(
        &view,
        network.clone(),
        database,
        custody,
        operation,
        guard.as_ref(),
        None,
        endpoint.as_deref(),
    )
    .await?;
    let exchange = Exchange {
        frame,
        network,
        guard,
        control,
        tx,
    };
    let result = run_exchange(None, database, principal, &view, &mut connection, &exchange).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), connection.socket.close(None)).await;
    result
}

async fn run_exchange(
    media: Option<&Session>,
    database: &Database,
    principal: &str,
    view: &CallView,
    connection: &mut Connection,
    exchange: &Exchange,
) -> anyhow::Result<()> {
    let transport_network = &connection.network;
    let socket = &mut connection.socket;
    if media.is_some_and(|session| !session.is_live()) {
        return Err(MediaEnded.into());
    }
    exchange.control.ensure_active()?;
    let has_audio = exchange.frame["response"]["input"]
        .as_array()
        .is_some_and(|items| {
            items.iter().any(|item| {
                item["content"]
                    .as_array()
                    .is_some_and(|content| content.iter().any(|part| part["type"] == "input_audio"))
            })
        });
    if has_audio {
        require_audio_upload(database, principal).await?;
        if media.is_some_and(|session| !session.is_live()) {
            return Err(MediaEnded.into());
        }
    }
    transport::websocket_dispatch(
        &exchange.network,
        exchange.guard.as_ref(),
        HttpDispatchEffect::Generation,
    )
    .await?;
    if let Some(media) = media {
        media.caller.verify().await?;
        current_origin(transport_network, &media.caller).await?;
    } else {
        transport::websocket_dispatch(
            transport_network,
            exchange.guard.as_ref(),
            HttpDispatchEffect::Current,
        )
        .await?;
    }
    #[cfg(test)]
    if let Some(media) = media {
        let gate = media.before_generation_send.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.ready.notify_one();
            gate.release.notified().await;
        }
    }
    // All caller/socket-egress waits precede this read-only native guard.
    // Generation is claimed exactly once above.
    exchange
        .guard
        .authorize_effect(HttpDispatchEffect::Current)
        .await?;
    exchange.control.ensure_active()?;
    let interrupt_epoch = media.map_or(0, |s| s.interrupt_epoch.load(Ordering::SeqCst));
    let mut frame = (*exchange.frame).clone();
    if has_audio {
        require_audio_upload(database, principal)
            .await
            .map_err(AudioUploadRefused)?;
    }
    let audible =
        media.is_some_and(|s| s.is_live()) && frame["response"]["output_modalities"][0] == "audio";
    if !audible {
        frame["response"]["output_modalities"] = json!(["text"]);
    }
    tokio::select! { biased;
        _=exchange.control.cancelled()=>return Err(AttemptCancelled.into()),
        sent=tokio::time::timeout(Duration::from_secs(10),socket.send(Message::Text(frame.to_string().into())))=>sent??,
    }
    let mut response_id = None;
    let mut cancelled = false;
    let mut cancel_at = None;
    let mut cancel_sent = false;
    let mut sequence = 0;
    let started = Instant::now();
    let mut last = Instant::now();
    loop {
        if let Some(media) = media {
            if media.is_live()
                && (media.opened.elapsed() >= Duration::from_secs(3600)
                    || i64::try_from(crate::storage::unix_timestamp()?)? >= view.ends_at)
            {
                media.finish(CallEndReason::Expired).await?;
            }
        }
        let interrupted = audible
            && media.is_some_and(|s| {
                s.holding() || s.interrupt_epoch.load(Ordering::SeqCst) != interrupt_epoch
            });
        if exchange.control.is_cancelled() || exchange.tx.is_closed() || interrupted {
            cancelled = true;
        }
        if cancelled && cancel_at.is_none() {
            cancel_at = Some(Instant::now());
        }
        if cancelled && !cancel_sent {
            if let Some(id) = response_id.as_ref() {
                if let Some(media) = media {
                    current_origin(&exchange.network, &media.caller).await?;
                } else {
                    // Cancelling this already-owned response creates no model
                    // work. Retain captured egress even when Stop revoked sending.
                    transport_network
                        .for_dispatch(crate::providers::usage_reporting::now())
                        .await?;
                }
                tokio::time::timeout(
                    Duration::from_secs(5),
                    socket.send(Message::Text(
                        json!({"type":"response.cancel","response_id":id})
                            .to_string()
                            .into(),
                    )),
                )
                .await??;
                cancel_sent = true;
            }
        }
        anyhow::ensure!(
            !cancel_at.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(5)),
            "Realtime cancellation outcome is unknown; socket retired and tool calls discarded."
        );
        anyhow::ensure!(
            started.elapsed() < Duration::from_secs(3600)
                && last.elapsed() < Duration::from_secs(120),
            "The voice reply timed out."
        );
        let interrupted = async {
            if let Some(media) = media {
                media.interrupted.notified().await
            } else {
                std::future::pending().await
            }
        };
        let message = tokio::select! {biased;_=interrupted=>{continue;},message=socket.next()=>message,_=tokio::time::sleep(Duration::from_millis(75))=>continue};
        let message = message.ok_or_else(|| {
            anyhow::anyhow!("Realtime socket closed; generation outcome is unknown.")
        })??;
        let Message::Text(text) = message else {
            if matches!(message, Message::Close(_)) {
                anyhow::bail!("The provider closed the voice connection.");
            }
            continue;
        };
        last = Instant::now();
        let event = decode(text.as_bytes(), &view.model)?;
        match event {
            Event::Created(id) => {
                anyhow::ensure!(
                    response_id.is_none(),
                    "Unexpected overlapping realtime response."
                );
                response_id = Some(id);
            }
            Event::Audio { response, pcm } => {
                anyhow::ensure!(
                    response_id.as_deref() == Some(response.as_str()),
                    "Realtime response identity changed."
                );
                if let Some(media) = media.filter(|s| !cancelled && s.is_live()) {
                    media.caller.verify().await?;
                    if media
                        .emit(CallStreamEvent::Audio {
                            response,
                            sequence,
                            pcm16_b64: pcm,
                        })
                        .is_err()
                    {
                        let _ = media.finish(CallEndReason::TransportUnknown).await;
                    }
                    sequence += 1;
                }
            }
            Event::Delta { response, text } => {
                anyhow::ensure!(
                    response_id.as_deref() == Some(response.as_str()),
                    "Realtime response identity changed."
                );
                if let Some(media) = media {
                    media.caller.verify().await?;
                }
                if !exchange.tx.is_closed() {
                    exchange
                        .tx
                        .send(ChatStreamEvent::Delta { text })
                        .await
                        .map_err(|_| anyhow::anyhow!("Native response reader closed."))?;
                }
            }
            Event::Finished {
                response,
                completed,
                cancelled: provider_cancelled,
                calls,
                usage,
            } => {
                anyhow::ensure!(
                    response_id.as_deref() == Some(response.as_str()),
                    "Realtime terminal identity changed."
                );
                if let Some(media) = media {
                    media.caller.verify().await?;
                }
                if exchange.tx.is_closed() {
                    return Err(AttemptCancelled.into());
                }
                exchange
                    .tx
                    .send(usage)
                    .await
                    .map_err(|_| AttemptCancelled)?;
                if let Some(media) = media {
                    let _ = media.emit(CallStreamEvent::ResponseAudioDone { response });
                }
                if audible
                    && media.is_some_and(|s| {
                        s.holding() || s.interrupt_epoch.load(Ordering::SeqCst) != interrupt_epoch
                    })
                {
                    cancelled = true;
                }
                if completed && !cancelled && !exchange.control.is_cancelled() {
                    let has_calls = !calls.is_empty();
                    for call in calls {
                        exchange.tx.send(ChatStreamEvent::ToolCall { call }).await?;
                    }
                    exchange
                        .tx
                        .send(ChatStreamEvent::Finish {
                            reason: if has_calls {
                                FinishReason::ToolCalls
                            } else {
                                FinishReason::Stop
                            },
                        })
                        .await?;
                    exchange.tx.send(ChatStreamEvent::Done).await?;
                    return Ok(());
                }
                if exchange.control.is_cancelled() {
                    return Err(AttemptCancelled.into());
                }
                if cancelled && (completed || provider_cancelled) {
                    if let Some(media) = media.filter(|_| audible) {
                        let capture_deadline = Instant::now()
                            + Duration::from_secs(u64::from(view.capture_limit_seconds) + 5);
                        while media.is_live() && media.holding() {
                            if exchange.control.is_cancelled() || exchange.tx.is_closed() {
                                return Err(AttemptCancelled.into());
                            }
                            media.caller.verify().await?;
                            exchange
                                .guard
                                .authorize_effect(HttpDispatchEffect::Current)
                                .await?;
                            if Instant::now() >= capture_deadline {
                                media.close_all();
                                media.finish(CallEndReason::Idle).await?;
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                    exchange
                        .tx
                        .send(ChatStreamEvent::Finish {
                            reason: FinishReason::Stop,
                        })
                        .await?;
                    exchange.tx.send(ChatStreamEvent::Done).await?;
                    return Ok(());
                }
                if provider_cancelled {
                    exchange
                        .tx
                        .send(ChatStreamEvent::Finish {
                            reason: FinishReason::Error,
                        })
                        .await
                        .map_err(|_| AttemptCancelled)?;
                    exchange
                        .tx
                        .send(ChatStreamEvent::Done)
                        .await
                        .map_err(|_| AttemptCancelled)?;
                    return Ok(());
                }
                anyhow::bail!("Realtime response failed or exceeded its context/output bound; no tools were dispatched.");
            }
            _ => {}
        }
    }
}

impl Session {
    pub(super) async fn transcribe(
        &self,
        turn: u32,
        run: &str,
        request: &AdmittedRunRequest,
        guard: Arc<dyn HttpDispatchGuard>,
        reservation: Arc<Reservation>,
        physical_owner: Box<dyn Send + Sync>,
    ) -> anyhow::Result<(String, Value)> {
        if !self.is_live() {
            return Err(MediaEnded.into());
        }
        let (reply, result) = oneshot::channel();
        self.commands
            .send(Command::Transcribe(Transcribe {
                pcm: self.pcm(turn).map_err(|error| {
                    if self.is_live() {
                        error
                    } else {
                        MediaEnded.into()
                    }
                })?,
                run: run.to_owned(),
                request: request.clone(),
                reservation,
                _physical_owner: physical_owner,
                guard,
                reply,
            }))
            .await
            .map_err(|_| MediaEnded)?;
        result
            .await
            .map_err(|_| anyhow::anyhow!("Couldn't confirm the transcription."))?
    }
}
async fn transcribe(
    session: &Session,
    connection: &mut Connection,
    exchange: &Transcribe,
) -> anyhow::Result<(String, Value)> {
    let transport_network = &connection.network;
    let socket = &mut connection.socket;
    if !session.is_live() {
        return Err(MediaEnded.into());
    }
    let view = session.snapshot()?;
    let resources = session.caller.resources();
    let network = network::capture(
        &resources.store.database,
        &resources.credentials,
        &resources.handles.provider_operations,
        session.caller.principal().user_id(),
        &view.provider_id,
        Some(&view.account_id),
    )
    .await?;
    let database = &resources.store.database;
    let principal = session.caller.principal().user_id();
    for (index, chunk) in exchange.pcm.chunks(48000).enumerate() {
        current_origin(transport_network, &session.caller).await?;
        session.caller.verify().await?;
        if !session.is_live() {
            return Err(MediaEnded.into());
        }
        transport::websocket_dispatch(
            &network,
            exchange.guard.as_ref(),
            HttpDispatchEffect::Current,
        )
        .await?;
        let message = Message::Text(
            json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(chunk)})
                .to_string()
                .into(),
        );
        if index == 0 {
            let task = crate::storage::db::queries::tasks::task_for_run(database, &exchange.run)
                .await?
                .is_some();
            let mut tx = database.write_transaction().await?;
            if !session.is_live() {
                return Err(MediaEnded.into());
            }
            // These transport checks only read the capture; run them after the
            // writer wait, before making changes in the transaction.
            current_origin(transport_network, &session.caller).await?;
            network::dispatch(&network).await?;
            session.caller.verify_in_transaction(&mut tx).await?;
            anyhow::ensure!(
                !resources.handles.lifecycle.is_stopping()
                    && crate::storage::db::queries::runs::original_authority::current_in(
                        &mut tx,
                        &exchange.run,
                        &exchange.request,
                    )
                    .await?,
                "Original accepted authority changed before transcription."
            );
            crate::configuration::media_settings::require_audio_upload_in(&mut tx, principal)
                .await?;
            let reserved = dispatch::reserve_model_in(&mut tx, &exchange.run, task)
                .await
                .map_err(TranscriptionBudgetRefused)?;
            if reserved == Some(true) {
                exchange.reservation.begin_send_in(&mut tx).await?;
            }

            // Hang Up may win during any of the waits above. If it does,
            // dropping this writer rolls back both the debit and the marker.
            let append = session.first_append.lock().await;
            if !session.is_live() {
                return Err(MediaEnded.into());
            }
            tx.commit().await?;
            if reserved != Some(true) {
                drop(append);
                return Err(TranscriptionBudgetRefused(
                    dispatch::require_model_reservation(database, &exchange.run, task, reserved)
                        .await
                        .err()
                        .unwrap_or_else(|| {
                            anyhow::anyhow!("No transcription attempt was reserved.")
                        }),
                )
                .into());
            }
            exchange.reservation.mark_dispatching().await;

            // Start the append before releasing Hang Up, without holding it
            // behind a slow socket flush.
            let send = tokio::time::timeout(Duration::from_secs(10), socket.send(message));
            tokio::pin!(send);
            let polled = futures_util::poll!(&mut send);
            drop(append);
            match polled {
                std::task::Poll::Ready(result) => result??,
                std::task::Poll::Pending => send.await??,
            }
        } else {
            current_origin(transport_network, &session.caller).await?;
            exchange
                .guard
                .authorize_effect(HttpDispatchEffect::Current)
                .await?;
            require_audio_upload(database, principal).await?;
            anyhow::ensure!(session.is_live(), "Call ended before transcription upload.");
            tokio::time::timeout(Duration::from_secs(10), socket.send(message)).await??;
        }
    }
    transport::websocket_dispatch(
        &network,
        exchange.guard.as_ref(),
        HttpDispatchEffect::Current,
    )
    .await?;
    session.caller.verify().await?;
    current_origin(transport_network, &session.caller).await?;
    exchange
        .guard
        .authorize_effect(HttpDispatchEffect::Current)
        .await?;
    crate::configuration::media_settings::require_audio_upload(
        &resources.store.database,
        session.caller.principal().user_id(),
    )
    .await?;
    anyhow::ensure!(session.is_live(), "Call ended before transcription commit.");
    tokio::time::timeout(
        Duration::from_secs(10),
        socket.send(Message::Text(
            json!({"type":"input_audio_buffer.commit"})
                .to_string()
                .into(),
        )),
    )
    .await??;
    let mut item = None;
    let result=tokio::time::timeout(Duration::from_secs(60),async {
        loop {
            exchange.guard.authorize_effect(HttpDispatchEffect::Current).await?;
            session.caller.verify().await?;
            anyhow::ensure!(session.is_live(),"Call ended during input transcription; outcome is unknown.");
            let message=tokio::select! {message=socket.next()=>message,_=tokio::time::sleep(Duration::from_millis(75))=>continue};
            let message=message.ok_or_else(||anyhow::anyhow!("Transcription socket closed."))??;
            if let Message::Text(text)=message {
                match decode(text.as_bytes(),&view.model)? {
                    Event::Committed(id)=>item=Some(id),
                    Event::Transcript{item:id,text,usage}=>{
                        anyhow::ensure!(item.as_deref()==Some(id.as_str()),"Transcription input identity changed.");
                        // ASR items never become server-side model history. The
                        // native request still supplies its complete inline input.
                        transport::websocket_dispatch(&network,exchange.guard.as_ref(),HttpDispatchEffect::Current).await?;
                        session.caller.verify().await?;
                        exchange.guard.authorize_effect(HttpDispatchEffect::Current).await?;
                        tokio::time::timeout(Duration::from_secs(5),socket.send(Message::Text(json!({"type":"conversation.item.delete","item_id":id}).to_string().into()))).await??;
                        return Ok((text,usage));
                    },_=>{},
                }
            }
        }
    }).await??;
    Ok(result)
}

impl HttpDispatchGuard for Session {
    fn authorize(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            anyhow::ensure!(self.is_live(), "Call ended before media transport opened.");
            let view = self.snapshot()?;
            let mut tx = self
                .caller
                .resources()
                .store
                .database
                .write_transaction()
                .await?;
            self.caller.verify_in_transaction(&mut tx).await?;
            crate::storage::db::queries::conversations::calls::require_live(
                &mut tx,
                self.caller.principal().user_id(),
                &view.id,
                view.chat_id,
            )
            .await?;
            self.caller.verify_in_transaction(&mut tx).await?;
            tx.commit().await
        })
    }
    fn authorize_effect(
        &self,
        effect: HttpDispatchEffect,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        if effect == HttpDispatchEffect::Generation {
            Box::pin(async {
                anyhow::bail!("Media session admission cannot authorize a model generation.")
            })
        } else {
            HttpDispatchGuard::authorize(self)
        }
    }
}
#[cfg(test)]
mod press_tests {
    use super::PressState;
    #[test]
    fn a_late_interrupt_for_a_closed_press_holds_nothing() {
        let mut fence = PressState::default();
        assert!(fence.interrupt(1));
        assert!(fence.close(1));
        assert!(
            !fence.interrupt(1),
            "a late interrupt for the released press must be refused"
        );
        assert!(!fence.held());
        assert!(
            fence.interrupt(2),
            "the next press is not blocked by the closed one"
        );
        assert!(fence.held());
        assert!(fence.interrupt(3), "a newer press takes the hold");
        assert!(
            !fence.interrupt(2),
            "a delayed interrupt for an older press must not replace the newer hold"
        );
        assert!(fence.held());
        assert!(
            !fence.close(2),
            "releasing the older press must not clear the newer hold"
        );
        assert!(fence.held());
    }
    #[test]
    fn a_release_clears_only_its_own_or_an_older_hold() {
        let mut fence = PressState::default();
        assert!(fence.interrupt(3));
        assert!(
            !fence.close(2),
            "an older release must not clear a newer press"
        );
        assert!(fence.held());
        assert!(fence.close(3));
        assert!(!fence.held());
    }
    #[test]
    fn ending_the_call_closes_every_press() {
        let mut fence = PressState::default();
        assert!(fence.interrupt(4));
        assert!(fence.close_all());
        assert!(!fence.interrupt(5));
        assert!(!fence.held());
    }
}
